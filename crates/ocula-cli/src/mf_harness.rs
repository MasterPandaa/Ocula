use std::ffi::c_void;
use std::fs::File;
use std::mem::ManuallyDrop;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use ocula_core::{read_bounded, VideoCodec, MAX_BUFFER_BYTES};
use ocula_decoders_video::demux_video_packets;
use windows::core::{implement, Interface, GUID, HRESULT, HSTRING, PCSTR, PCWSTR};
use windows::Media::IMediaExtension;
use windows::Win32::Foundation::{FreeLibrary, CLASS_E_CLASSNOTAVAILABLE, HMODULE, S_OK};
use windows::Win32::Media::MediaFoundation::{
    IMFAsyncCallback, IMFAsyncCallback_Impl, IMFAsyncResult, IMFByteStreamHandler,
    IMFMediaEventGenerator, IMFMediaSource, IMFMediaStream, IMFTransform, MEEndOfStream,
    MEMediaSample, MENewStream, MESourcePaused, MESourceSeeked, MESourceStarted, MESourceStopped,
    MEStreamPaused, MEStreamSeeked, MEStreamStarted, MEStreamStopped, MFCreateMFByteStreamOnStream,
    MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample, MFMediaType_Video, MFShutdown,
    MFStartup, MFVideoFormat_AV1, MFVideoFormat_H264, MFVideoFormat_HEVC, MFVideoFormat_MPEG2,
    MFVideoFormat_NV12, MFVideoFormat_VP90, MFVideoInterlace_Progressive, MFMEDIASOURCE_CAN_PAUSE,
    MFMEDIASOURCE_CAN_SEEK, MFSTARTUP_FULL, MFT_MESSAGE_COMMAND_DRAIN, MFT_MESSAGE_COMMAND_FLUSH,
    MFT_OUTPUT_DATA_BUFFER, MFT_OUTPUT_DATA_BUFFER_INCOMPLETE, MF_EVENT_FLAG_NO_WAIT,
    MF_E_SHUTDOWN, MF_E_TRANSFORM_NEED_MORE_INPUT, MF_MT_ALL_SAMPLES_INDEPENDENT,
    MF_MT_DEFAULT_STRIDE, MF_MT_FIXED_SIZE_SAMPLES, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
    MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_SAMPLE_SIZE, MF_MT_SUBTYPE, MF_MT_USER_DATA,
    MF_OBJECT_MEDIASOURCE, MF_OBJECT_TYPE, MF_RESOLUTION_MEDIASOURCE, MF_SA_D3D11_AWARE,
    MF_VERSION,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    CoInitializeEx, CoUninitialize, IClassFactory, COINIT_MULTITHREADED,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
};
use windows::Win32::System::Variant::VT_I8;
use windows::Win32::System::WinRT::IActivationFactory;
use windows::Win32::UI::Shell::SHCreateMemStream;

// Match CLSIDs exported by `ocula_mf.dll` without static linking.
const CLSID_OCULA_MF_BYTESTREAM_HANDLER: GUID =
    GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E601);
const CLSID_OCULA_MF_VIDEO_TRANSFORM: GUID =
    GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E602);
const WINRT_VIDEO_DECODER_CLASS_ID: &str = "Ocula.VideoDecoder";

type DllGetClassObjectFn =
    unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;
type DllGetActivationFactoryFn =
    unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT;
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

struct LibraryGuard(HMODULE);
impl Drop for LibraryGuard {
    fn drop(&mut self) {
        // SAFETY: `self.0` was loaded by `LoadLibraryExW` and all COM wrappers are dropped first.
        unsafe {
            let _ = FreeLibrary(self.0);
        }
    }
}

struct SendAsyncResult(IMFAsyncResult);

// SAFETY: `IMFAsyncResult` is an MTA-safe Media Foundation object guarded by `Mutex`.
unsafe impl Send for SendAsyncResult {}
// SAFETY: See `Send` invariant above.
unsafe impl Sync for SendAsyncResult {}

struct SourceGuard(IMFMediaSource);
impl Drop for SourceGuard {
    fn drop(&mut self) {
        // SAFETY: Ensures `IMFMediaSource::Shutdown` runs even on early error return to break internal refs.
        unsafe {
            let _ = self.0.Shutdown();
        }
    }
}

#[implement(IMFAsyncCallback)]
struct SyncAsyncCallback {
    result: Arc<(Mutex<Option<SendAsyncResult>>, Condvar)>,
}

impl SyncAsyncCallback {
    fn new(slot: Arc<(Mutex<Option<SendAsyncResult>>, Condvar)>) -> Self {
        Self { result: slot }
    }
}

#[allow(clippy::not_unsafe_ptr_arg_deref)]
impl IMFAsyncCallback_Impl for SyncAsyncCallback_Impl {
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

fn to_wide_nul(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn mf_fourcc_guid(fourcc: [u8; 4]) -> GUID {
    GUID::from_values(
        u32::from_le_bytes(fourcc),
        0x0000,
        0x0010,
        [0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71],
    )
}

fn subtype_for_codec(codec: VideoCodec) -> GUID {
    match codec {
        VideoCodec::Hevc => MFVideoFormat_HEVC,
        VideoCodec::Av1 => MFVideoFormat_AV1,
        VideoCodec::Vp9 => MFVideoFormat_VP90,
        VideoCodec::Mpeg2 => MFVideoFormat_MPEG2,
        VideoCodec::H264 => MFVideoFormat_H264,
        VideoCodec::Flv1 => mf_fourcc_guid(*b"FLV1"),
        VideoCodec::Vp6 => mf_fourcc_guid(*b"VP6F"),
        VideoCodec::ProRes => mf_fourcc_guid(*b"apcn"),
        VideoCodec::Dnxhd => mf_fourcc_guid(*b"AVdn"),
        VideoCodec::RealVideo => mf_fourcc_guid(*b"RV40"),
        VideoCodec::Theora => mf_fourcc_guid(*b"THEO"),
        VideoCodec::Other => GUID::zeroed(),
    }
}

fn make_i64_propvariant(val: i64) -> PROPVARIANT {
    let mut pv = PROPVARIANT::default();
    // SAFETY: Initializes a freshly zeroed `PROPVARIANT` as `VT_I8`.
    unsafe {
        let inner = &mut (*pv.Anonymous.Anonymous);
        inner.vt = VT_I8;
        inner.Anonymous.hVal = val;
    }
    pv
}

fn create_mf_instance<T: Interface>(
    get_class_obj: DllGetClassObjectFn,
    clsid: &GUID,
) -> Result<T, String> {
    let mut factory_ptr: *mut c_void = std::ptr::null_mut();
    // SAFETY: Calls resolved `DllGetClassObject` export with valid stack output pointer.
    let hr = unsafe { get_class_obj(clsid, &IClassFactory::IID, &mut factory_ptr) };
    if hr != S_OK || factory_ptr.is_null() {
        return Err(format!(
            "DllGetClassObject failed: HRESULT 0x{:08X}",
            hr.0 as u32
        ));
    }
    // SAFETY: `factory_ptr` holds an AddRef'd `IClassFactory`.
    let factory = unsafe { IClassFactory::from_raw(factory_ptr) };
    // SAFETY: Instantiates the requested MF interface via the class factory.
    unsafe { factory.CreateInstance(None) }
        .map_err(|err| format!("IClassFactory::CreateInstance failed: {err}"))
}

fn wait_for_event(
    gen: &IMFMediaEventGenerator,
    expected_met: u32,
    label: &str,
) -> Result<windows::Win32::Media::MediaFoundation::IMFMediaEvent, String> {
    // SAFETY: Events are queued synchronously by `ocula_mf.dll`, so NO_WAIT returns immediately.
    let ev = unsafe { gen.GetEvent(MF_EVENT_FLAG_NO_WAIT) }
        .map_err(|err| format!("GetEvent({label}) failed: {err}"))?;
    // SAFETY: Reads the event type ID from the valid `IMFMediaEvent`.
    let met = unsafe { ev.GetType() }.map_err(|err| format!("GetType({label}) failed: {err}"))?;
    if met != expected_met {
        return Err(format!(
            "unexpected MF event for {label}: expected {expected_met}, got {met}"
        ));
    }
    Ok(ev)
}

fn verify_nv12_sample(
    sample: &windows::Win32::Media::MediaFoundation::IMFSample,
    expected_len: usize,
) -> Result<i64, String> {
    // SAFETY: Reads sample length and timestamp from a valid `IMFSample`.
    unsafe {
        let len = sample
            .GetTotalLength()
            .map_err(|err| format!("GetTotalLength failed: {err}"))? as usize;
        if len != expected_len {
            return Err(format!(
                "NV12 sample length mismatch: expected {expected_len}, got {len}"
            ));
        }
        sample
            .GetSampleTime()
            .map_err(|err| format!("GetSampleTime failed: {err}"))
    }
}

pub fn run_test_mf(
    dll_path: &Path,
    file_path: &Path,
    seek_ms: u64,
    expect_fail: bool,
) -> Result<(), String> {
    let dll_abs = std::fs::canonicalize(dll_path)
        .map_err(|err| format!("failed to resolve DLL {}: {err}", dll_path.display()))?;
    let mut file = File::open(file_path)
        .map_err(|err| format!("failed to open {}: {err}", file_path.display()))?;
    let bytes = read_bounded(&mut file, MAX_BUFFER_BYTES)
        .map_err(|err| format!("failed to read {}: {err}", file_path.display()))?;

    // SAFETY: Initializes COM MTA and Media Foundation for this test harness thread.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED)
            .ok()
            .map_err(|err| format!("CoInitializeEx failed: {err}"))?;
    }
    let _com = ComGuard;

    // SAFETY: Initializes Media Foundation platform before creating MF objects.
    unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) }
        .map_err(|err| format!("MFStartup failed: {err}"))?;
    let _mf = MfGuard;

    let dll_wide = to_wide_nul(&dll_abs.to_string_lossy());
    // SAFETY: Loads `ocula_mf.dll` in isolation with its own directory on the DLL search path.
    let hmod = unsafe {
        LoadLibraryExW(
            PCWSTR(dll_wide.as_ptr()),
            None,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
        )
    }
    .map_err(|err| format!("LoadLibraryExW failed for {}: {err}", dll_abs.display()))?;
    let lib = LibraryGuard(hmod);

    // SAFETY: Resolves the two mandatory COM in-proc server exports from `ocula_mf.dll`.
    let (get_class_obj, can_unload_now) = unsafe {
        let p_get = GetProcAddress(lib.0, PCSTR(c"DllGetClassObject".as_ptr().cast::<u8>()))
            .ok_or_else(|| "missing DllGetClassObject export".to_string())?;
        let p_unload = GetProcAddress(lib.0, PCSTR(c"DllCanUnloadNow".as_ptr().cast::<u8>()))
            .ok_or_else(|| "missing DllCanUnloadNow export".to_string())?;
        let get_fn: DllGetClassObjectFn = std::mem::transmute(p_get);
        let unload_fn: DllCanUnloadNowFn = std::mem::transmute(p_unload);
        (get_fn, unload_fn)
    };

    let start = Instant::now();
    // Scope all COM wrappers so they release cleanly before `DllCanUnloadNow` / `FreeLibrary`.
    let test_result: Result<(), String> = (|| {
        // --- Phase A: IMFByteStreamHandler -> IMFMediaSource -> IMFMediaStream ---
        // SAFETY: `SHCreateMemStream` copies the slice bytes into an OS-managed `IStream`.
        let istream = unsafe { SHCreateMemStream(Some(&bytes)) }
            .ok_or_else(|| "SHCreateMemStream returned null".to_string())?;
        // SAFETY: Wraps the `IStream` in a Media Foundation `IMFByteStream`.
        let mf_stream = unsafe { MFCreateMFByteStreamOnStream(&istream) }
            .map_err(|err| format!("MFCreateMFByteStreamOnStream failed: {err}"))?;

        let handler: IMFByteStreamHandler =
            create_mf_instance(get_class_obj, &CLSID_OCULA_MF_BYTESTREAM_HANDLER)?;
        let result_slot = Arc::new((Mutex::new(None), Condvar::new()));
        let callback_obj = SyncAsyncCallback::new(Arc::clone(&result_slot));
        let callback: IMFAsyncCallback = callback_obj.into();
        let cb_ref = callback.clone();

        // SAFETY: Invokes `BeginCreateObject` with valid MF byte stream and callback.
        let begin_res = unsafe {
            handler.BeginCreateObject(
                &mf_stream,
                PCWSTR::null(),
                MF_RESOLUTION_MEDIASOURCE.0 as u32,
                None,
                None,
                &cb_ref,
                None,
            )
        };

        if let Err(err) = begin_res {
            if expect_fail {
                println!("mf=EXPECTED_FAIL err={err}");
                return Ok(());
            }
            return Err(format!("BeginCreateObject failed: {err}"));
        }
        if expect_fail {
            return Err(format!(
                "expected MF failure for {}, but BeginCreateObject succeeded",
                file_path.display()
            ));
        }

        let async_result = {
            let (lock, cvar) = &*result_slot;
            let guard = lock
                .lock()
                .map_err(|_| "async callback mutex poisoned".to_string())?;
            let (mut guard, _) = cvar
                .wait_timeout_while(guard, Duration::from_secs(5), |slot| slot.is_none())
                .map_err(|_| "async callback condvar wait poisoned".to_string())?;
            guard.take().map(|w| w.0).ok_or_else(|| {
                "IMFAsyncCallback::Invoke timed out waiting for IMFAsyncResult".to_string()
            })?
        };

        let mut obj_type = MF_OBJECT_TYPE(0);
        let mut obj = None;
        // SAFETY: Completes object creation using the returned `IMFAsyncResult`.
        unsafe { handler.EndCreateObject(&async_result, &mut obj_type, &mut obj) }
            .map_err(|err| format!("EndCreateObject failed: {err}"))?;
        if obj_type != MF_OBJECT_MEDIASOURCE {
            return Err(format!("unexpected MF object type: {:?}", obj_type));
        }

        let source_iface: IMFMediaSource = obj
            .ok_or_else(|| "EndCreateObject returned null object".to_string())?
            .cast()
            .map_err(|err| format!("QueryInterface(IMFMediaSource) failed: {err}"))?;
        let source_guard = SourceGuard(source_iface.clone());
        let source = &source_guard.0;
        let source_gen: IMFMediaEventGenerator = source
            .cast()
            .map_err(|err| format!("QueryInterface(IMFMediaEventGenerator) failed: {err}"))?;

        // SAFETY: Queries source characteristics.
        let chars = unsafe { source.GetCharacteristics() }
            .map_err(|err| format!("GetCharacteristics failed: {err}"))?;
        let required_chars = (MFMEDIASOURCE_CAN_SEEK.0 | MFMEDIASOURCE_CAN_PAUSE.0) as u32;
        if (chars & required_chars) != required_chars {
            return Err(format!(
                "missing CAN_SEEK|CAN_PAUSE characteristics: 0x{chars:X}"
            ));
        }

        // SAFETY: Creates presentation descriptor and reads frame size from stream 0 media type.
        let pd = unsafe { source.CreatePresentationDescriptor() }
            .map_err(|err| format!("CreatePresentationDescriptor failed: {err}"))?;
        // SAFETY: Reads stream 0 descriptor and media type properties from the valid presentation descriptor.
        let (width, height, fps_num, fps_den) = unsafe {
            let mut selected = windows::core::BOOL(0);
            let mut sd_opt = None;
            pd.GetStreamDescriptorByIndex(0, &mut selected, &mut sd_opt)
                .map_err(|err| format!("GetStreamDescriptorByIndex failed: {err}"))?;
            let sd = sd_opt
                .ok_or_else(|| "GetStreamDescriptorByIndex returned null descriptor".to_string())?;
            let mth = sd
                .GetMediaTypeHandler()
                .map_err(|err| format!("GetMediaTypeHandler failed: {err}"))?;
            let mt = mth
                .GetCurrentMediaType()
                .map_err(|err| format!("GetCurrentMediaType failed: {err}"))?;
            let fs = mt
                .GetUINT64(&MF_MT_FRAME_SIZE)
                .map_err(|err| format!("GetUINT64(MF_MT_FRAME_SIZE) failed: {err}"))?;
            let fr = mt.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or((30u64 << 32) | 1);
            (
                (fs >> 32) as u32,
                (fs & 0xFFFF_FFFF) as u32,
                (fr >> 32) as u32,
                (fr & 0xFFFF_FFFF) as u32,
            )
        };
        let expected_nv12_len = (width as usize) * (height as usize) * 3 / 2;

        // Start playback from beginning (`VT_EMPTY`).
        let empty_pv = PROPVARIANT::default();
        // SAFETY: Starts the media source from its beginning.
        unsafe { source.Start(&pd, std::ptr::null(), &empty_pv) }
            .map_err(|err| format!("source.Start failed: {err}"))?;

        let new_stream_ev = wait_for_event(&source_gen, MENewStream.0 as u32, "MENewStream")?;
        // SAFETY: Extracts the `IMFMediaStream` attached to `MENewStream`.
        let stream: IMFMediaStream = unsafe { new_stream_ev.GetValue() }
            .ok()
            .and_then(|pv| {
                // `GetValue` returns VT_UNKNOWN for `QueueEventParamUnk`.
                // SAFETY: `MENewStream` carries a `VT_UNKNOWN` `PROPVARIANT` holding `IMFMediaStream`.
                let unk = unsafe { pv.Anonymous.Anonymous.Anonymous.punkVal.as_ref().cloned() };
                unk
            })
            .ok_or_else(|| "MENewStream did not carry IMFMediaStream".to_string())?
            .cast()
            .map_err(|err| format!("cast MENewStream to IMFMediaStream failed: {err}"))?;
        let stream_gen: IMFMediaEventGenerator = stream.cast().map_err(|err| {
            format!("stream QueryInterface(IMFMediaEventGenerator) failed: {err}")
        })?;

        let _ = wait_for_event(&source_gen, MESourceStarted.0 as u32, "MESourceStarted")?;
        let _ = wait_for_event(&stream_gen, MEStreamStarted.0 as u32, "MEStreamStarted")?;

        // Pull 2 sequential NV12 samples (or hit EOS gracefully on 1-frame clips).
        let mut source_frames = 0usize;
        for _ in 0..2 {
            // SAFETY: Requests next decoded NV12 sample from the media stream.
            unsafe { stream.RequestSample(None) }
                .map_err(|err| format!("RequestSample failed: {err}"))?;
            // SAFETY: Pulls the queued sample or EOS event.
            let ev = unsafe { stream_gen.GetEvent(MF_EVENT_FLAG_NO_WAIT) }
                .map_err(|err| format!("GetEvent(sample) failed: {err}"))?;
            // SAFETY: Reads the event type ID from the valid `IMFMediaEvent`.
            let met = unsafe { ev.GetType() }.map_err(|err| format!("GetType failed: {err}"))?;
            if met == MEEndOfStream.0 as u32 {
                break;
            }
            if met != MEMediaSample.0 as u32 {
                return Err(format!("expected MEMediaSample, got event {met}"));
            }
            // SAFETY: `MEMediaSample` carries a `VT_UNKNOWN` `PROPVARIANT` holding `IMFSample`.
            let sample: windows::Win32::Media::MediaFoundation::IMFSample = unsafe {
                ev.GetValue()
                    .ok()
                    .and_then(|pv| pv.Anonymous.Anonymous.Anonymous.punkVal.as_ref().cloned())
            }
            .ok_or_else(|| "MEMediaSample did not carry IMFSample".to_string())?
            .cast()
            .map_err(|err| format!("cast MEMediaSample to IMFSample failed: {err}"))?;
            let _ = verify_nv12_sample(&sample, expected_nv12_len)?;
            source_frames += 1;
        }
        if source_frames == 0 {
            return Err("media source produced 0 NV12 samples".to_string());
        }

        // Pause playback.
        // SAFETY: Transitions media source from Started -> Paused.
        unsafe { source.Pause() }.map_err(|err| format!("source.Pause failed: {err}"))?;
        let _ = wait_for_event(&source_gen, MESourcePaused.0 as u32, "MESourcePaused")?;
        let _ = wait_for_event(&stream_gen, MEStreamPaused.0 as u32, "MEStreamPaused")?;

        // Seek to `seek_ms` using `VT_I8` (100-ns ticks).
        let seek_target_100ns = (seek_ms as i64).saturating_mul(10_000);
        let seek_pv = make_i64_propvariant(seek_target_100ns);
        // SAFETY: Seeks the media source to `seek_target_100ns`.
        unsafe { source.Start(&pd, std::ptr::null(), &seek_pv) }
            .map_err(|err| format!("source.Start(seek) failed: {err}"))?;
        let _ = wait_for_event(&source_gen, MESourceSeeked.0 as u32, "MESourceSeeked")?;
        let _ = wait_for_event(&stream_gen, MEStreamSeeked.0 as u32, "MEStreamSeeked")?;

        // Read 1 post-seek NV12 sample.
        // SAFETY: Requests a decoded frame at the seek position.
        unsafe { stream.RequestSample(None) }
            .map_err(|err| format!("RequestSample(post-seek) failed: {err}"))?;
        let post_ev = wait_for_event(
            &stream_gen,
            MEMediaSample.0 as u32,
            "MEMediaSample(post-seek)",
        )?;
        // SAFETY: `MEMediaSample` carries a `VT_UNKNOWN` `PROPVARIANT` holding the post-seek `IMFSample`.
        let post_sample: windows::Win32::Media::MediaFoundation::IMFSample = unsafe {
            post_ev
                .GetValue()
                .ok()
                .and_then(|pv| pv.Anonymous.Anonymous.Anonymous.punkVal.as_ref().cloned())
        }
        .ok_or_else(|| "post-seek MEMediaSample missing IMFSample".to_string())?
        .cast()
        .map_err(|err| format!("cast post-seek IMFSample failed: {err}"))?;
        let seek_pts_100ns = verify_nv12_sample(&post_sample, expected_nv12_len)?;

        // Stop & Shutdown.
        // SAFETY: Stops and permanently shuts down the media source.
        unsafe { source.Stop() }.map_err(|err| format!("source.Stop failed: {err}"))?;
        let _ = wait_for_event(&source_gen, MESourceStopped.0 as u32, "MESourceStopped")?;
        let _ = wait_for_event(&stream_gen, MEStreamStopped.0 as u32, "MEStreamStopped")?;
        // SAFETY: Calls `Shutdown` to release internal references and close the media source.
        unsafe { source.Shutdown() }.map_err(|err| format!("source.Shutdown failed: {err}"))?;

        // SAFETY: Confirms post-shutdown calls return `MF_E_SHUTDOWN`.
        let post_shutdown = unsafe { source.CreatePresentationDescriptor() };
        match post_shutdown {
            Err(err) if err.code() == MF_E_SHUTDOWN => {}
            other => {
                return Err(format!(
                    "expected MF_E_SHUTDOWN after Shutdown(), got {other:?}"
                ));
            }
        }

        // --- Phase B: IMFTransform direct packet decoding ---
        let demux = demux_video_packets(&bytes, 16)
            .map_err(|err| format!("demux_video_packets failed: {err}"))?;
        let mft: IMFTransform = create_mf_instance(get_class_obj, &CLSID_OCULA_MF_VIDEO_TRANSFORM)?;

        // Verify D3D11 awareness attribute.
        // SAFETY: Reads `MF_SA_D3D11_AWARE` from MFT attribute store.
        let d3d11_aware = unsafe {
            let attrs = mft
                .GetAttributes()
                .map_err(|err| format!("MFT GetAttributes failed: {err}"))?;
            attrs
                .GetUINT32(&MF_SA_D3D11_AWARE)
                .map_err(|err| format!("MF_SA_D3D11_AWARE missing: {err}"))?
        };
        if d3d11_aware != 1 {
            return Err(format!(
                "expected MF_SA_D3D11_AWARE == 1, got {d3d11_aware}"
            ));
        }

        // Configure compressed input & NV12 output types.
        // SAFETY: Standard MF media type setup on `IMFTransform`.
        unsafe {
            let in_mt = MFCreateMediaType()
                .map_err(|err| format!("MFCreateMediaType(in) failed: {err}"))?;
            in_mt
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(|e| e.to_string())?;
            in_mt
                .SetGUID(&MF_MT_SUBTYPE, &subtype_for_codec(demux.metadata.codec))
                .map_err(|e| e.to_string())?;
            in_mt
                .SetUINT64(
                    &MF_MT_FRAME_SIZE,
                    (u64::from(width) << 32) | u64::from(height),
                )
                .map_err(|e| e.to_string())?;
            in_mt
                .SetUINT64(
                    &MF_MT_FRAME_RATE,
                    (u64::from(fps_num) << 32) | u64::from(fps_den),
                )
                .map_err(|e| e.to_string())?;
            if !demux.extradata.is_empty() {
                in_mt
                    .SetBlob(&MF_MT_USER_DATA, &demux.extradata)
                    .map_err(|e| e.to_string())?;
            }
            mft.SetInputType(0, &in_mt, 0)
                .map_err(|err| format!("MFT SetInputType failed: {err}"))?;

            let out_mt = MFCreateMediaType()
                .map_err(|err| format!("MFCreateMediaType(out) failed: {err}"))?;
            out_mt
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(|e| e.to_string())?;
            out_mt
                .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)
                .map_err(|e| e.to_string())?;
            out_mt
                .SetUINT64(
                    &MF_MT_FRAME_SIZE,
                    (u64::from(width) << 32) | u64::from(height),
                )
                .map_err(|e| e.to_string())?;
            out_mt
                .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
                .map_err(|e| e.to_string())?;
            out_mt
                .SetUINT32(&MF_MT_DEFAULT_STRIDE, width)
                .map_err(|e| e.to_string())?;
            out_mt
                .SetUINT32(&MF_MT_FIXED_SIZE_SAMPLES, 1)
                .map_err(|e| e.to_string())?;
            out_mt
                .SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)
                .map_err(|e| e.to_string())?;
            out_mt
                .SetUINT32(&MF_MT_SAMPLE_SIZE, expected_nv12_len as u32)
                .map_err(|e| e.to_string())?;
            mft.SetOutputType(0, &out_mt, 0)
                .map_err(|err| format!("MFT SetOutputType failed: {err}"))?;
        }

        let mut mft_frames = 0usize;
        let drain_outputs = |mft_ref: &IMFTransform, counter: &mut usize| -> Result<(), String> {
            loop {
                let mut out_buf = [MFT_OUTPUT_DATA_BUFFER {
                    dwStreamID: 0,
                    pSample: ManuallyDrop::new(None),
                    dwStatus: 0,
                    pEvents: ManuallyDrop::new(None),
                }];
                let mut status: u32 = 0;
                // SAFETY: `out_buf` is a valid 1-element array and `status` is a valid stack slot.
                let res = unsafe { mft_ref.ProcessOutput(0, &mut out_buf, &mut status) };
                match res {
                    Ok(()) => {
                        // SAFETY: Reclaims ownership of the MFT-allocated `IMFSample` so it drops cleanly.
                        let sample_opt = unsafe { ManuallyDrop::take(&mut out_buf[0].pSample) };
                        // SAFETY: Releases optional event collection returned alongside `pSample`.
                        let _ = unsafe { ManuallyDrop::take(&mut out_buf[0].pEvents) };
                        let sample = sample_opt
                            .ok_or_else(|| "MFT ProcessOutput returned null sample".to_string())?;
                        let _ = verify_nv12_sample(&sample, expected_nv12_len)?;
                        *counter += 1;
                        if (out_buf[0].dwStatus & MFT_OUTPUT_DATA_BUFFER_INCOMPLETE.0 as u32) == 0 {
                            break;
                        }
                    }
                    Err(err) if err.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => break,
                    Err(err) => return Err(format!("MFT ProcessOutput failed: {err}")),
                }
            }
            Ok(())
        };

        for pkt in &demux.packets {
            // SAFETY: Packages compressed packet payload into an MF input sample.
            unsafe {
                let sample = MFCreateSample().map_err(|e| e.to_string())?;
                let buffer =
                    MFCreateMemoryBuffer(pkt.data.len() as u32).map_err(|e| e.to_string())?;
                let mut ptr: *mut u8 = std::ptr::null_mut();
                buffer
                    .Lock(&mut ptr, None, None)
                    .map_err(|e| e.to_string())?;
                std::slice::from_raw_parts_mut(ptr, pkt.data.len()).copy_from_slice(&pkt.data);
                buffer.Unlock().map_err(|e| e.to_string())?;
                buffer
                    .SetCurrentLength(pkt.data.len() as u32)
                    .map_err(|e| e.to_string())?;
                sample.AddBuffer(&buffer).map_err(|e| e.to_string())?;
                sample
                    .SetSampleTime(pkt.pts_100ns)
                    .map_err(|e| e.to_string())?;
                sample
                    .SetSampleDuration(pkt.duration_100ns)
                    .map_err(|e| e.to_string())?;
                mft.ProcessInput(0, &sample, 0)
                    .map_err(|err| format!("MFT ProcessInput failed: {err}"))?;
            }
            drain_outputs(&mft, &mut mft_frames)?;
        }

        // SAFETY: Drains delayed frames and verifies flush resets output readiness.
        unsafe {
            mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)
                .map_err(|err| format!("MFT DRAIN failed: {err}"))?;
        }
        drain_outputs(&mft, &mut mft_frames)?;
        if mft_frames == 0 {
            return Err("MFT produced 0 decoded NV12 samples".to_string());
        }

        // SAFETY: Flushes decoder queues and checks output status.
        unsafe {
            mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0)
                .map_err(|err| format!("MFT FLUSH failed: {err}"))?;
            let out_status = mft
                .GetOutputStatus()
                .map_err(|err| format!("MFT GetOutputStatus failed: {err}"))?;
            if out_status != 0 {
                return Err(format!(
                    "expected GetOutputStatus == 0 after FLUSH, got {out_status}"
                ));
            }
        }

        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        println!(
            "mf=OK codec={} dims={width}x{height} source_frames={source_frames} seek_pts_100ns={seek_pts_100ns} mft_frames={mft_frames} d3d11_aware={d3d11_aware} elapsed_ms={elapsed_ms:.3}",
            demux.metadata.codec.name()
        );
        Ok(())
    })();

    // SAFETY: All COM interface wrappers created from `ocula_mf.dll` were dropped above.
    let unload_hr = unsafe { can_unload_now() };
    println!("dll_can_unload_now=0x{:08X}", unload_hr.0 as u32);
    if let Err(err) = test_result {
        return Err(if unload_hr != S_OK {
            format!(
                "{err} (and DllCanUnloadNow returned 0x{:08X})",
                unload_hr.0 as u32
            )
        } else {
            err
        });
    }
    if unload_hr != S_OK {
        return Err(format!(
            "DllCanUnloadNow returned 0x{:08X} instead of S_OK (possible COM object leak)",
            unload_hr.0 as u32
        ));
    }

    Ok(())
}

pub fn run_test_mf_winrt(dll_path: &Path) -> Result<(), String> {
    let dll_abs = std::fs::canonicalize(dll_path)
        .map_err(|err| format!("failed to resolve DLL {}: {err}", dll_path.display()))?;

    // SAFETY: Initializes COM MTA and Media Foundation for this test harness thread.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED)
            .ok()
            .map_err(|err| format!("CoInitializeEx failed: {err}"))?;
    }
    let _com = ComGuard;

    // SAFETY: Initializes Media Foundation platform before creating MF objects.
    unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) }
        .map_err(|err| format!("MFStartup failed: {err}"))?;
    let _mf = MfGuard;

    let dll_wide = to_wide_nul(&dll_abs.to_string_lossy());
    // SAFETY: Loads `ocula_mf.dll` in isolation with its own directory on the DLL search path.
    let hmod = unsafe {
        LoadLibraryExW(
            PCWSTR(dll_wide.as_ptr()),
            None,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
        )
    }
    .map_err(|err| format!("LoadLibraryExW failed for {}: {err}", dll_abs.display()))?;
    let lib = LibraryGuard(hmod);

    // SAFETY: Resolves WinRT activation and COM unload exports from `ocula_mf.dll`.
    let (get_factory, can_unload_now) = unsafe {
        let p_get = GetProcAddress(
            lib.0,
            PCSTR(c"DllGetActivationFactory".as_ptr().cast::<u8>()),
        )
        .ok_or_else(|| "missing DllGetActivationFactory export".to_string())?;
        let p_unload = GetProcAddress(lib.0, PCSTR(c"DllCanUnloadNow".as_ptr().cast::<u8>()))
            .ok_or_else(|| "missing DllCanUnloadNow export".to_string())?;
        let get_fn: DllGetActivationFactoryFn = std::mem::transmute(p_get);
        let unload_fn: DllCanUnloadNowFn = std::mem::transmute(p_unload);
        (get_fn, unload_fn)
    };

    let test_result: Result<(), String> = (|| {
        // 1. Verify unknown class ID is rejected cleanly.
        let unknown_id = HSTRING::from("Ocula.Unknown");
        let mut unknown_ptr: *mut c_void = std::ptr::null_mut();
        // SAFETY: Borrows valid `HSTRING` handle for the duration of `DllGetActivationFactory`.
        let unknown_hr = unsafe {
            let raw: *mut c_void = std::mem::transmute_copy(&unknown_id);
            get_factory(raw, &mut unknown_ptr)
        };
        if unknown_hr != CLASS_E_CLASSNOTAVAILABLE || !unknown_ptr.is_null() {
            return Err(format!(
                "expected CLASS_E_CLASSNOTAVAILABLE for Ocula.Unknown, got 0x{:08X}",
                unknown_hr.0 as u32
            ));
        }

        // 2. Activate `Ocula.VideoDecoder` factory.
        let class_id = HSTRING::from(WINRT_VIDEO_DECODER_CLASS_ID);
        let mut factory_ptr: *mut c_void = std::ptr::null_mut();
        // SAFETY: Borrows valid `HSTRING` handle for the duration of `DllGetActivationFactory`.
        let hr = unsafe {
            let raw: *mut c_void = std::mem::transmute_copy(&class_id);
            get_factory(raw, &mut factory_ptr)
        };
        if hr != S_OK || factory_ptr.is_null() {
            return Err(format!(
                "DllGetActivationFactory({WINRT_VIDEO_DECODER_CLASS_ID}) failed: HRESULT 0x{:08X}",
                hr.0 as u32
            ));
        }
        // SAFETY: `factory_ptr` holds an AddRef'd `IActivationFactory`.
        let factory = unsafe { IActivationFactory::from_raw(factory_ptr) };

        // 3. Activate instance and verify `IMediaExtension` + `IMFTransform` contract.
        // SAFETY: Calls `IActivationFactory::ActivateInstance` on the returned factory.
        let inspectable = unsafe { factory.ActivateInstance() }
            .map_err(|err| format!("ActivateInstance failed: {err}"))?;
        let _media_ext: IMediaExtension = inspectable
            .cast()
            .map_err(|err| format!("QueryInterface(IMediaExtension) failed: {err}"))?;
        let mft: IMFTransform = inspectable
            .cast()
            .map_err(|err| format!("QueryInterface(IMFTransform) failed: {err}"))?;

        // SAFETY: Reads `MF_SA_D3D11_AWARE` attribute and stream counts from the MFT.
        let (d3d11_aware, in_streams, out_streams) = unsafe {
            let attrs = mft
                .GetAttributes()
                .map_err(|err| format!("MFT GetAttributes failed: {err}"))?;
            let aware = attrs
                .GetUINT32(&MF_SA_D3D11_AWARE)
                .map_err(|err| format!("MF_SA_D3D11_AWARE missing: {err}"))?;
            let mut inc = 0u32;
            let mut outc = 0u32;
            mft.GetStreamCount(&mut inc, &mut outc)
                .map_err(|err| format!("MFT GetStreamCount failed: {err}"))?;
            (aware, inc, outc)
        };
        if d3d11_aware != 1 {
            return Err(format!(
                "expected MF_SA_D3D11_AWARE == 1, got {d3d11_aware}"
            ));
        }
        if (in_streams, out_streams) != (1, 1) {
            return Err(format!(
                "expected stream counts (1, 1), got ({in_streams}, {out_streams})"
            ));
        }

        println!(
            "mf_winrt=OK class_id={WINRT_VIDEO_DECODER_CLASS_ID} d3d11_aware={d3d11_aware} streams={in_streams}/{out_streams}"
        );
        Ok(())
    })();

    // SAFETY: All WinRT/COM interface wrappers created from `ocula_mf.dll` were dropped above.
    let unload_hr = unsafe { can_unload_now() };
    println!("dll_can_unload_now=0x{:08X}", unload_hr.0 as u32);
    if let Err(err) = test_result {
        return Err(if unload_hr != S_OK {
            format!(
                "{err} (and DllCanUnloadNow returned 0x{:08X})",
                unload_hr.0 as u32
            )
        } else {
            err
        });
    }
    if unload_hr != S_OK {
        return Err(format!(
            "DllCanUnloadNow returned 0x{:08X} instead of S_OK (possible WinRT object leak)",
            unload_hr.0 as u32
        ));
    }
    Ok(())
}
