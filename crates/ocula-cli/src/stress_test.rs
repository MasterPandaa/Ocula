use std::ffi::c_void;
use std::fs::File;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use ocula_core::{read_bounded, DecodeOptions, VideoDecoder, MAX_BUFFER_BYTES};
use ocula_decoders_image::decode_auto;
use ocula_decoders_video::FfmpegVideoDecoder;
use windows::core::{implement, Interface, GUID, HRESULT, PCSTR, PCWSTR};
use windows::Win32::Foundation::{FreeLibrary, HMODULE, S_OK};
use windows::Win32::Graphics::Gdi::{DeleteObject, HBITMAP, HGDIOBJ};
use windows::Win32::Graphics::Imaging::{IWICBitmapDecoder, WICDecodeMetadataCacheOnDemand};
use windows::Win32::Media::MediaFoundation::{
    IMFAsyncCallback, IMFAsyncCallback_Impl, IMFAsyncResult, IMFByteStreamHandler,
    IMFMediaEventGenerator, IMFMediaSource, IMFMediaStream, MEEndOfStream, MEMediaSample,
    MENewStream, MESourceStarted, MEStreamStarted, MFCreateMFByteStreamOnStream, MFShutdown,
    MFStartup, MFSTARTUP_FULL, MF_EVENT_FLAG_NO_WAIT, MF_RESOLUTION_MEDIASOURCE, MF_VERSION,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    CoInitializeEx, CoUninitialize, IClassFactory, COINIT_MULTITHREADED,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetGuiResources, GetProcessHandleCount, GR_GDIOBJECTS,
};
use windows::Win32::UI::Shell::PropertiesSystem::{IInitializeWithStream, IPropertyStore};
use windows::Win32::UI::Shell::{IThumbnailProvider, SHCreateMemStream, WTS_ALPHATYPE};

const CLSID_OCULA_THUMBNAIL_PROVIDER: GUID =
    GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E301);
const CLSID_OCULA_PROPERTY_STORE: GUID = GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E302);
const CLSID_OCULA_WIC_DECODER: GUID = GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E400);
const CLSID_OCULA_MF_BYTESTREAM_HANDLER: GUID =
    GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E601);

type DllGetClassObjectFn =
    unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;
type DllCanUnloadNowFn = unsafe extern "system" fn() -> HRESULT;

struct ComGuard;
impl Drop for ComGuard {
    fn drop(&mut self) {
        // SAFETY: Pairs with a successful `CoInitializeEx` on this thread.
        unsafe {
            CoUninitialize();
        }
    }
}

struct MfGuard;
impl Drop for MfGuard {
    fn drop(&mut self) {
        // SAFETY: Pairs with a successful `MFStartup` on this thread.
        unsafe {
            let _ = MFShutdown();
        }
    }
}

struct HBitmapGuard(HBITMAP);
impl Drop for HBitmapGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` is an owned GDI `HBITMAP` not selected into any DC.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.0 .0));
            }
        }
    }
}

struct SourceGuard(IMFMediaSource);
impl Drop for SourceGuard {
    fn drop(&mut self) {
        // SAFETY: Always shuts down `IMFMediaSource` to break parent-child COM references.
        unsafe {
            let _ = self.0.Shutdown();
        }
    }
}

struct SendAsyncResult(IMFAsyncResult);
// SAFETY: `IMFAsyncResult` is an MTA-safe Media Foundation object protected by `Mutex`.
unsafe impl Send for SendAsyncResult {}
// SAFETY: See `Send` invariant above.
unsafe impl Sync for SendAsyncResult {}

#[implement(IMFAsyncCallback)]
struct StressAsyncCallback {
    result: Arc<(Mutex<Option<SendAsyncResult>>, Condvar)>,
}

impl StressAsyncCallback {
    fn new(slot: Arc<(Mutex<Option<SendAsyncResult>>, Condvar)>) -> Self {
        Self { result: slot }
    }
}

#[allow(clippy::not_unsafe_ptr_arg_deref)]
impl IMFAsyncCallback_Impl for StressAsyncCallback_Impl {
    fn GetParameters(&self, pdwflags: *mut u32, pdwqueue: *mut u32) -> windows::core::Result<()> {
        if !pdwflags.is_null() {
            // SAFETY: Validated non-null above.
            unsafe {
                *pdwflags = 0;
            }
        }
        if !pdwqueue.is_null() {
            // SAFETY: Validated non-null above.
            unsafe {
                *pdwqueue = 0;
            }
        }
        Ok(())
    }

    fn Invoke(&self, pasyncresult: windows_core::Ref<IMFAsyncResult>) -> windows::core::Result<()> {
        if let Some(res) = pasyncresult.as_ref() {
            let (lock, cvar) = &*self.result;
            if let Ok(mut guard) = lock.lock() {
                *guard = Some(SendAsyncResult(res.clone()));
                cvar.notify_all();
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
struct ProcessMetrics {
    working_set_kb: usize,
    private_kb: usize,
    handles: u32,
    gdi_objects: u32,
}

fn sample_process_metrics() -> Result<ProcessMetrics, String> {
    // SAFETY: Queries current process memory, kernel handle count, and GDI object count.
    unsafe {
        let proc_handle = GetCurrentProcess();
        let mut pmc = PROCESS_MEMORY_COUNTERS {
            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ..Default::default()
        };
        GetProcessMemoryInfo(proc_handle, &mut pmc, pmc.cb)
            .map_err(|err| format!("GetProcessMemoryInfo failed: {err}"))?;

        let mut handles: u32 = 0;
        GetProcessHandleCount(proc_handle, &mut handles)
            .map_err(|err| format!("GetProcessHandleCount failed: {err}"))?;
        let gdi_objects = GetGuiResources(proc_handle, GR_GDIOBJECTS);

        Ok(ProcessMetrics {
            working_set_kb: pmc.WorkingSetSize / 1024,
            private_kb: pmc.PagefileUsage / 1024,
            handles,
            gdi_objects,
        })
    }
}

fn to_wide_nul(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

struct LoadedComDll {
    name: &'static str,
    module: HMODULE,
    get_class_obj: DllGetClassObjectFn,
    can_unload_now: DllCanUnloadNowFn,
}

impl LoadedComDll {
    fn load(name: &'static str, path: &Path) -> Result<Self, String> {
        let abs = std::fs::canonicalize(path)
            .map_err(|err| format!("failed to resolve {name} at {}: {err}", path.display()))?;
        let wide = to_wide_nul(&abs.to_string_lossy());
        // SAFETY: Loads the DLL in isolation with its own folder on the search path.
        let module = unsafe {
            LoadLibraryExW(
                PCWSTR(wide.as_ptr()),
                None,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
            )
        }
        .map_err(|err| format!("LoadLibraryExW failed for {name}: {err}"))?;

        // SAFETY: Resolves mandatory COM exports from the freshly loaded DLL.
        let (get_class_obj, can_unload_now) = unsafe {
            let Some(p_get) =
                GetProcAddress(module, PCSTR(c"DllGetClassObject".as_ptr().cast::<u8>()))
            else {
                let _ = FreeLibrary(module);
                return Err(format!("{name} missing DllGetClassObject export"));
            };
            let Some(p_unload) =
                GetProcAddress(module, PCSTR(c"DllCanUnloadNow".as_ptr().cast::<u8>()))
            else {
                let _ = FreeLibrary(module);
                return Err(format!("{name} missing DllCanUnloadNow export"));
            };
            (
                std::mem::transmute::<unsafe extern "system" fn() -> isize, DllGetClassObjectFn>(
                    p_get,
                ),
                std::mem::transmute::<unsafe extern "system" fn() -> isize, DllCanUnloadNowFn>(
                    p_unload,
                ),
            )
        };

        Ok(Self {
            name,
            module,
            get_class_obj,
            can_unload_now,
        })
    }

    fn create_instance<T: Interface>(&self, clsid: &GUID) -> Result<T, String> {
        let mut factory_ptr: *mut c_void = std::ptr::null_mut();
        // SAFETY: Valid resolved `DllGetClassObject` pointer and output slot.
        let hr = unsafe { (self.get_class_obj)(clsid, &IClassFactory::IID, &mut factory_ptr) };
        if hr != S_OK || factory_ptr.is_null() {
            return Err(format!(
                "{} DllGetClassObject failed: 0x{:08X}",
                self.name, hr.0 as u32
            ));
        }
        // SAFETY: `factory_ptr` holds an AddRef'd `IClassFactory`.
        let factory = unsafe { IClassFactory::from_raw(factory_ptr) };
        // SAFETY: Instantiates requested COM interface.
        unsafe { factory.CreateInstance(None) }
            .map_err(|err| format!("{} CreateInstance failed: {err}", self.name))
    }

    fn unload_and_verify(self) -> Result<(), String> {
        // SAFETY: All COM interface pointers created from this DLL must already be dropped by the caller.
        let hr = unsafe { (self.can_unload_now)() };
        if hr != S_OK {
            // SAFETY: Still release the module handle cleanly before returning error.
            unsafe {
                let _ = FreeLibrary(self.module);
            }
            return Err(format!(
                "{} DllCanUnloadNow returned 0x{:08X} instead of S_OK (COM ref leak)",
                self.name, hr.0 as u32
            ));
        }
        // SAFETY: `DllCanUnloadNow` returned `S_OK`, so unloading is safe.
        unsafe {
            FreeLibrary(self.module)
                .map_err(|err| format!("FreeLibrary failed for {}: {err}", self.name))?;
        }
        Ok(())
    }
}

struct StressFixtures {
    valid_images: Vec<(&'static str, Vec<u8>)>,
    corrupt_images: Vec<(&'static str, Vec<u8>)>,
    valid_videos: Vec<(&'static str, Vec<u8>)>,
    corrupt_videos: Vec<(&'static str, Vec<u8>)>,
}

fn load_fixture_list(
    dir: &Path,
    names: &[&'static str],
) -> Result<Vec<(&'static str, Vec<u8>)>, String> {
    let mut out = Vec::new();
    for &name in names {
        let path = dir.join(name);
        let mut file =
            File::open(&path).map_err(|err| format!("failed to open {}: {err}", path.display()))?;
        let data = read_bounded(&mut file, MAX_BUFFER_BYTES)
            .map_err(|err| format!("failed to read {}: {err}", path.display()))?;
        out.push((name, data));
    }
    Ok(out)
}

fn run_shell_cycle(dll: &LoadedComDll, data: &[u8], expect_ok: bool) -> Result<(), String> {
    // SAFETY: `SHCreateMemStream` copies the slice bytes into an OS-managed `IStream`.
    let stream = unsafe { SHCreateMemStream(Some(data)) }
        .ok_or_else(|| "SHCreateMemStream returned null".to_string())?;

    let thumb: IThumbnailProvider = dll.create_instance(&CLSID_OCULA_THUMBNAIL_PROVIDER)?;
    let init: IInitializeWithStream = thumb
        .cast()
        .map_err(|err| format!("shell QI IInitializeWithStream failed: {err}"))?;
    // SAFETY: Valid `IStream` passed to `IInitializeWithStream::Initialize`.
    let init_res = unsafe { init.Initialize(&stream, 0) };
    if init_res.is_ok() {
        let mut hbmp = HBITMAP::default();
        let mut alpha = WTS_ALPHATYPE::default();
        // SAFETY: Output pointers are valid stack locations; `HBitmapGuard` deletes the bitmap.
        let res = unsafe { thumb.GetThumbnail(64, &mut hbmp, &mut alpha) };
        if res.is_ok() {
            let _bmp = HBitmapGuard(hbmp);
        } else if expect_ok {
            return Err(format!("shell GetThumbnail unexpectedly failed: {res:?}"));
        }
    } else if expect_ok {
        return Err(format!(
            "shell Initialize unexpectedly failed: {init_res:?}"
        ));
    }

    let props: IPropertyStore = dll.create_instance(&CLSID_OCULA_PROPERTY_STORE)?;
    let prop_init: IInitializeWithStream = props
        .cast()
        .map_err(|err| format!("shell prop QI failed: {err}"))?;
    // SAFETY: Reuses the valid `IStream`; `ocula_shell.dll` rewinds before reading.
    if unsafe { prop_init.Initialize(&stream, 0) }.is_ok() {
        // SAFETY: Reads property count on initialized `IPropertyStore`.
        let _ = unsafe { props.GetCount() };
    }
    Ok(())
}

fn run_wic_cycle(dll: &LoadedComDll, data: &[u8], expect_ok: bool) -> Result<(), String> {
    // SAFETY: `SHCreateMemStream` copies the slice bytes into an OS-managed `IStream`.
    let stream = unsafe { SHCreateMemStream(Some(data)) }
        .ok_or_else(|| "SHCreateMemStream returned null".to_string())?;

    let decoder: IWICBitmapDecoder = dll.create_instance(&CLSID_OCULA_WIC_DECODER)?;
    // SAFETY: Queries WIC capability and initializes decoder on the memory stream.
    let _ = unsafe { decoder.QueryCapability(&stream) };
    // SAFETY: Valid `IStream` passed to `IWICBitmapDecoder::Initialize`.
    let init_res = unsafe { decoder.Initialize(&stream, WICDecodeMetadataCacheOnDemand) };
    match init_res {
        Ok(()) => {
            // SAFETY: Decoder initialized successfully; read frame 0 and pixels.
            let frame =
                unsafe { decoder.GetFrame(0) }.map_err(|err| format!("WIC GetFrame: {err}"))?;
            let mut w = 0u32;
            let mut h = 0u32;
            // SAFETY: Output pointers are valid stack locations.
            unsafe { frame.GetSize(&mut w, &mut h) }
                .map_err(|err| format!("WIC GetSize: {err}"))?;
            let byte_len = ocula_core::validate_dimensions(w, h)
                .map_err(|err| format!("WIC invalid dims: {err}"))?;
            let mut buf = vec![0u8; byte_len];
            // SAFETY: `buf` matches `w * h * 4` bytes.
            unsafe { frame.CopyPixels(std::ptr::null(), w * 4, &mut buf) }
                .map_err(|err| format!("WIC CopyPixels: {err}"))?;
        }
        Err(err) if expect_ok => {
            return Err(format!("WIC Initialize unexpectedly failed: {err}"));
        }
        Err(_) => {}
    }
    Ok(())
}

fn run_mf_cycle(dll: &LoadedComDll, data: &[u8], expect_ok: bool) -> Result<(), String> {
    // SAFETY: Wraps memory bytes in an OS `IStream` and MF `IMFByteStream`.
    let istream = unsafe { SHCreateMemStream(Some(data)) }
        .ok_or_else(|| "SHCreateMemStream returned null".to_string())?;
    // SAFETY: `istream` is a valid `IStream`.
    let mf_stream = unsafe { MFCreateMFByteStreamOnStream(&istream) }
        .map_err(|err| format!("MFCreateMFByteStreamOnStream failed: {err}"))?;

    let handler: IMFByteStreamHandler = dll.create_instance(&CLSID_OCULA_MF_BYTESTREAM_HANDLER)?;
    let slot = Arc::new((Mutex::new(None), Condvar::new()));
    let cb: IMFAsyncCallback = StressAsyncCallback::new(Arc::clone(&slot)).into();

    // SAFETY: Initiates MF source creation with valid stream and callback.
    let begin_res = unsafe {
        handler.BeginCreateObject(
            &mf_stream,
            PCWSTR::null(),
            MF_RESOLUTION_MEDIASOURCE.0 as u32,
            None,
            None,
            &cb,
            None,
        )
    };
    if let Err(err) = begin_res {
        if expect_ok {
            return Err(format!("MF BeginCreateObject unexpectedly failed: {err}"));
        }
        return Ok(());
    }

    let async_res = {
        let (lock, cvar) = &*slot;
        let guard = lock
            .lock()
            .map_err(|_| "MF callback mutex poisoned".to_string())?;
        let (mut guard, _) = cvar
            .wait_timeout_while(guard, Duration::from_secs(5), |s| s.is_none())
            .map_err(|_| "MF callback condvar poisoned".to_string())?;
        guard
            .take()
            .map(|w| w.0)
            .ok_or_else(|| "MF async callback timed out".to_string())?
    };

    let mut obj_type = windows::Win32::Media::MediaFoundation::MF_OBJECT_TYPE(0);
    let mut obj = None;
    // SAFETY: Retrieves created media source from `IMFAsyncResult`.
    unsafe { handler.EndCreateObject(&async_res, &mut obj_type, &mut obj) }
        .map_err(|err| format!("MF EndCreateObject failed: {err}"))?;
    let source_iface: IMFMediaSource = obj
        .ok_or_else(|| "MF EndCreateObject returned null".to_string())?
        .cast()
        .map_err(|err| format!("MF QI IMFMediaSource failed: {err}"))?;
    let source_guard = SourceGuard(source_iface.clone());
    let source = &source_guard.0;
    let src_gen: IMFMediaEventGenerator = source
        .cast()
        .map_err(|err| format!("MF QI source event gen failed: {err}"))?;

    // SAFETY: Creates presentation descriptor and starts playback from 0.
    unsafe {
        let pd = source
            .CreatePresentationDescriptor()
            .map_err(|err| format!("MF CreatePresentationDescriptor: {err}"))?;
        let empty_pv = PROPVARIANT::default();
        source
            .Start(&pd, std::ptr::null(), &empty_pv)
            .map_err(|err| format!("MF Start: {err}"))?;

        let ev = src_gen
            .GetEvent(MF_EVENT_FLAG_NO_WAIT)
            .map_err(|err| format!("MF GetEvent(MENewStream): {err}"))?;
        if ev.GetType().unwrap_or(0) == MENewStream.0 as u32 {
            if let Ok(pv) = ev.GetValue() {
                if let Some(unk) = pv.Anonymous.Anonymous.Anonymous.punkVal.as_ref() {
                    if let Ok(stream) = unk.cast::<IMFMediaStream>() {
                        if let Ok(stm_gen) = stream.cast::<IMFMediaEventGenerator>() {
                            let _ = src_gen.GetEvent(MF_EVENT_FLAG_NO_WAIT); // MESourceStarted
                            let _ = stm_gen.GetEvent(MF_EVENT_FLAG_NO_WAIT); // MEStreamStarted
                            let _ = stream.RequestSample(None);
                            if let Ok(s_ev) = stm_gen.GetEvent(MF_EVENT_FLAG_NO_WAIT) {
                                let met = s_ev.GetType().unwrap_or(0);
                                if met != MEMediaSample.0 as u32 && met != MEEndOfStream.0 as u32 {
                                    return Err(format!("MF unexpected stream event {met}"));
                                }
                            }
                            let _ = MESourceStarted;
                            let _ = MEStreamStarted;
                        }
                    }
                }
            }
        }
        let _ = source.Stop();
        let _ = source.Shutdown();
    }
    Ok(())
}

#[derive(Default)]
struct StressCounters {
    direct_ops: usize,
    shell_ops: usize,
    wic_ops: usize,
    mf_ops: usize,
    unload_cycles: usize,
}

type LoadedDllTriple = (
    Option<LoadedComDll>,
    Option<LoadedComDll>,
    Option<LoadedComDll>,
);

fn reload_dlls(
    shell_path: Option<&Path>,
    wic_path: Option<&Path>,
    mf_path: Option<&Path>,
) -> Result<LoadedDllTriple, String> {
    let shell = match shell_path {
        Some(p) => Some(LoadedComDll::load("ocula_shell.dll", p)?),
        None => None,
    };
    let wic = match wic_path {
        Some(p) => Some(LoadedComDll::load("ocula_wic.dll", p)?),
        None => None,
    };
    let mf = match mf_path {
        Some(p) => Some(LoadedComDll::load("ocula_mf.dll", p)?),
        None => None,
    };
    Ok((shell, wic, mf))
}

fn unload_dlls(
    shell: &mut Option<LoadedComDll>,
    wic: &mut Option<LoadedComDll>,
    mf: &mut Option<LoadedComDll>,
) -> Result<(), String> {
    if let Some(d) = shell.take() {
        d.unload_and_verify()?;
    }
    if let Some(d) = wic.take() {
        d.unload_and_verify()?;
    }
    if let Some(d) = mf.take() {
        d.unload_and_verify()?;
    }
    Ok(())
}

fn execute_one_iteration(
    iter: usize,
    fixtures: &StressFixtures,
    shell: Option<&LoadedComDll>,
    wic: Option<&LoadedComDll>,
    mf: Option<&LoadedComDll>,
    counters: &mut StressCounters,
) -> Result<(), String> {
    let opts = DecodeOptions {
        max_edge: Some(64),
        prefer_thumbnail_fast_path: true,
    };

    // Rotate across fast image decodes, corrupt inputs, COM WIC/Shell, and periodic FFmpeg/MF ops.
    match iter % 20 {
        0 | 4 | 8 | 12 | 16 => {
            if let Some((_, data)) = fixtures
                .valid_images
                .get(iter % fixtures.valid_images.len().max(1))
            {
                let _ = decode_auto(data, &opts)
                    .map_err(|err| format!("direct decode_auto failed at iter {iter}: {err}"))?;
                counters.direct_ops += 1;
            }
        }
        1 | 9 => {
            if let Some((_, data)) = fixtures
                .corrupt_images
                .get(iter % fixtures.corrupt_images.len().max(1))
            {
                let _ = decode_auto(data, &opts);
                counters.direct_ops += 1;
            }
        }
        2 | 6 | 10 | 14 | 18 => {
            if let Some(dll) = wic {
                let is_corrupt = iter % 10 == 6;
                let entry = if is_corrupt {
                    fixtures
                        .corrupt_images
                        .get(iter % fixtures.corrupt_images.len().max(1))
                } else {
                    fixtures
                        .valid_images
                        .get(iter % fixtures.valid_images.len().max(1))
                };
                if let Some((_, data)) = entry {
                    run_wic_cycle(dll, data, !is_corrupt)?;
                    counters.wic_ops += 1;
                }
            } else if let Some((_, data)) = fixtures
                .valid_images
                .get(iter % fixtures.valid_images.len().max(1))
            {
                let _ = decode_auto(data, &opts);
                counters.direct_ops += 1;
            }
        }
        3 | 7 | 11 | 15 | 19 => {
            if let Some(dll) = shell {
                let is_corrupt = iter % 15 == 7;
                let entry = if is_corrupt {
                    fixtures
                        .corrupt_images
                        .get(iter % fixtures.corrupt_images.len().max(1))
                } else {
                    fixtures
                        .valid_images
                        .get(iter % fixtures.valid_images.len().max(1))
                };
                if let Some((_, data)) = entry {
                    run_shell_cycle(dll, data, !is_corrupt)?;
                    counters.shell_ops += 1;
                }
            } else if let Some((_, data)) = fixtures
                .valid_images
                .get(iter % fixtures.valid_images.len().max(1))
            {
                let _ = decode_auto(data, &opts);
                counters.direct_ops += 1;
            }
        }
        5 | 13 => {
            if let Some((_, data)) = fixtures
                .valid_videos
                .get(iter % fixtures.valid_videos.len().max(1))
            {
                let _ = FfmpegVideoDecoder.probe(data);
                counters.direct_ops += 1;
            }
        }
        17 => {
            if let Some(dll) = mf {
                let is_corrupt = iter % 6 == 5;
                let entry = if is_corrupt {
                    fixtures
                        .corrupt_videos
                        .get(iter % fixtures.corrupt_videos.len().max(1))
                } else {
                    fixtures
                        .valid_videos
                        .get(iter % fixtures.valid_videos.len().max(1))
                };
                if let Some((_, data)) = entry {
                    run_mf_cycle(dll, data, !is_corrupt)?;
                    counters.mf_ops += 1;
                }
            } else if let Some((_, data)) = fixtures
                .valid_videos
                .get(iter % fixtures.valid_videos.len().max(1))
            {
                let _ = FfmpegVideoDecoder.probe(data);
                counters.direct_ops += 1;
            }
        }
        _ => {}
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn run_stress_test(
    iterations: usize,
    unload_every: usize,
    fixtures_dir: &Path,
    shell_dll: Option<&Path>,
    wic_dll: Option<&Path>,
    mf_dll: Option<&Path>,
    max_mem_growth_mb: usize,
    max_handle_delta: i64,
) -> Result<(), String> {
    if iterations == 0 {
        return Err("iterations must be >= 1".to_string());
    }
    let unload_interval = unload_every.max(1);

    let fixtures = StressFixtures {
        valid_images: load_fixture_list(
            fixtures_dir,
            &[
                "valid.webp",
                "valid.psd",
                "valid.eps",
                "valid.svg",
                "valid.heic",
                "valid.avif",
                "valid.ai",
            ],
        )?,
        corrupt_images: load_fixture_list(
            fixtures_dir,
            &["truncated.webp", "bomb_oversized.psd", "empty.bin"],
        )?,
        valid_videos: load_fixture_list(
            fixtures_dir,
            &["valid_flv.flv", "valid_prores.mov", "valid_theora.ogv"],
        )?,
        corrupt_videos: load_fixture_list(fixtures_dir, &["truncated.mp4", "corrupt_video.webm"])?,
    };

    // SAFETY: Initializes COM MTA for this stress-test thread.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED)
            .ok()
            .map_err(|err| format!("CoInitializeEx failed: {err}"))?;
    }
    let _com = ComGuard;

    let _mf_guard = if mf_dll.is_some() {
        // SAFETY: Initializes Media Foundation before loading/exercising `ocula_mf.dll`.
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) }
            .map_err(|err| format!("MFStartup failed: {err}"))?;
        Some(MfGuard)
    } else {
        None
    };

    let (mut shell, mut wic, mut mf) = reload_dlls(shell_dll, wic_dll, mf_dll)?;
    let has_dlls = shell.is_some() || wic.is_some() || mf.is_some();

    // Warm-up phase to settle CRT/COM/FFmpeg/MF internal thread pools & caches before baseline.
    let warmup = (iterations / 20).clamp(20, 200);
    let mut warmup_counters = StressCounters::default();
    for i in 0..warmup {
        execute_one_iteration(
            i,
            &fixtures,
            shell.as_ref(),
            wic.as_ref(),
            mf.as_ref(),
            &mut warmup_counters,
        )?;
    }
    if has_dlls {
        unload_dlls(&mut shell, &mut wic, &mut mf)?;
    }
    let baseline = sample_process_metrics()?;

    // Reload DLLs for the measured stress loop.
    let (s2, w2, m2) = reload_dlls(shell_dll, wic_dll, mf_dll)?;
    shell = s2;
    wic = w2;
    mf = m2;

    let mut counters = StressCounters::default();
    let start = Instant::now();
    for i in 0..iterations {
        execute_one_iteration(
            i,
            &fixtures,
            shell.as_ref(),
            wic.as_ref(),
            mf.as_ref(),
            &mut counters,
        )?;

        if has_dlls && (i + 1) % unload_interval == 0 {
            unload_dlls(&mut shell, &mut wic, &mut mf)?;
            counters.unload_cycles += 1;
            if i + 1 < iterations {
                let (ns, nw, nm) = reload_dlls(shell_dll, wic_dll, mf_dll)?;
                shell = ns;
                wic = nw;
                mf = nm;
            }
        }
    }
    if has_dlls && (shell.is_some() || wic.is_some() || mf.is_some()) {
        unload_dlls(&mut shell, &mut wic, &mut mf)?;
        counters.unload_cycles += 1;
    }
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    let final_m = sample_process_metrics()?;

    let ws_delta_kb = final_m.working_set_kb as i64 - baseline.working_set_kb as i64;
    let priv_delta_kb = final_m.private_kb as i64 - baseline.private_kb as i64;
    let handle_delta = i64::from(final_m.handles) - i64::from(baseline.handles);
    let gdi_delta = i64::from(final_m.gdi_objects) - i64::from(baseline.gdi_objects);
    let max_kb = (max_mem_growth_mb as i64).saturating_mul(1024);

    println!(
        "stress=OK iterations={iterations} unload_cycles={} direct_ops={} shell_ops={} wic_ops={} mf_ops={} \
         ws_baseline_kb={} ws_final_kb={} ws_delta_kb={ws_delta_kb} \
         priv_baseline_kb={} priv_final_kb={} priv_delta_kb={priv_delta_kb} \
         handles_baseline={} handles_final={} handle_delta={handle_delta} \
         gdi_baseline={} gdi_final={} gdi_delta={gdi_delta} elapsed_ms={elapsed_ms:.3}",
        counters.unload_cycles,
        counters.direct_ops,
        counters.shell_ops,
        counters.wic_ops,
        counters.mf_ops,
        baseline.working_set_kb,
        final_m.working_set_kb,
        baseline.private_kb,
        final_m.private_kb,
        baseline.handles,
        final_m.handles,
        baseline.gdi_objects,
        final_m.gdi_objects,
    );

    if gdi_delta > 0 {
        return Err(format!("GDI object leak detected: gdi_delta={gdi_delta}"));
    }
    if handle_delta > max_handle_delta {
        return Err(format!(
            "OS handle leak detected: handle_delta={handle_delta} > max={max_handle_delta}"
        ));
    }
    if priv_delta_kb > max_kb {
        return Err(format!(
            "private memory growth exceeded limit: priv_delta_kb={priv_delta_kb} > max_kb={max_kb}"
        ));
    }
    if ws_delta_kb > max_kb {
        return Err(format!(
            "working-set memory growth exceeded limit: ws_delta_kb={ws_delta_kb} > max_kb={max_kb}"
        ));
    }
    Ok(())
}
