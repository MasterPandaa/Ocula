use std::ffi::c_void;
use std::fs::File;
use std::path::Path;
use std::time::Instant;

use ocula_core::{read_bounded, DecodedFrame, MAX_BUFFER_BYTES};
use windows::core::{Interface, GUID, HRESULT, PCSTR, PCWSTR};
use windows::Win32::Foundation::{FreeLibrary, HMODULE, S_OK};
use windows::Win32::Graphics::Imaging::{
    GUID_WICPixelFormat32bppBGRA, IWICBitmapDecoder, WICDecodeMetadataCacheOnDemand, WICRect,
};
use windows::Win32::System::Com::{
    CoInitializeEx, CoUninitialize, IClassFactory, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
};
use windows::Win32::UI::Shell::SHCreateMemStream;

// Match the unified auto-detecting WIC CLSID exported by `ocula_wic.dll` without static linking.
const CLSID_OCULA_WIC_DECODER: GUID = GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E400);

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

struct LibraryGuard(HMODULE);
impl Drop for LibraryGuard {
    fn drop(&mut self) {
        // SAFETY: `self.0` was loaded by `LoadLibraryExW` and all COM objects from it are dropped first.
        unsafe {
            let _ = FreeLibrary(self.0);
        }
    }
}

fn to_wide_nul(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn create_decoder(get_class_obj: DllGetClassObjectFn) -> Result<IWICBitmapDecoder, String> {
    let mut factory_ptr: *mut c_void = std::ptr::null_mut();
    // SAFETY: `get_class_obj` is the resolved `DllGetClassObject` export and pointers are valid stack slots.
    let hr = unsafe {
        get_class_obj(
            &CLSID_OCULA_WIC_DECODER,
            &IClassFactory::IID,
            &mut factory_ptr,
        )
    };
    if hr != S_OK || factory_ptr.is_null() {
        return Err(format!(
            "DllGetClassObject failed: HRESULT 0x{:08X}",
            hr.0 as u32
        ));
    }
    // SAFETY: `factory_ptr` holds an AddRef'd `IClassFactory` returned by `DllGetClassObject`.
    let factory = unsafe { IClassFactory::from_raw(factory_ptr) };
    // SAFETY: `factory` is a valid COM `IClassFactory`.
    unsafe { factory.CreateInstance(None) }
        .map_err(|err| format!("IClassFactory::CreateInstance failed: {err}"))
}

pub fn run_test_wic<F>(
    dll_path: &Path,
    file_path: &Path,
    out_png: Option<&Path>,
    expect_fail: bool,
    write_png: F,
) -> Result<(), String>
where
    F: Fn(&Path, &DecodedFrame) -> Result<(), String>,
{
    let dll_abs = std::fs::canonicalize(dll_path)
        .map_err(|err| format!("failed to resolve DLL {}: {err}", dll_path.display()))?;
    let mut file = File::open(file_path)
        .map_err(|err| format!("failed to open {}: {err}", file_path.display()))?;
    let bytes = read_bounded(&mut file, MAX_BUFFER_BYTES)
        .map_err(|err| format!("failed to read {}: {err}", file_path.display()))?;

    // SAFETY: Initializes COM STA for this test harness thread.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(|err| format!("CoInitializeEx failed: {err}"))?;
    }
    let _com = ComGuard;

    let dll_wide = to_wide_nul(&dll_abs.to_string_lossy());
    // SAFETY: Loads the specified WIC DLL in isolation with its own folder on the search path.
    let hmod = unsafe {
        LoadLibraryExW(
            PCWSTR(dll_wide.as_ptr()),
            None,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
        )
    }
    .map_err(|err| format!("LoadLibraryExW failed for {}: {err}", dll_abs.display()))?;
    let lib = LibraryGuard(hmod);

    // SAFETY: Resolves the two mandatory COM in-proc server exports from the loaded DLL.
    let (get_class_obj, can_unload_now) = unsafe {
        let p_get = GetProcAddress(lib.0, PCSTR(c"DllGetClassObject".as_ptr().cast::<u8>()))
            .ok_or_else(|| "missing DllGetClassObject export".to_string())?;
        let p_unload = GetProcAddress(lib.0, PCSTR(c"DllCanUnloadNow".as_ptr().cast::<u8>()))
            .ok_or_else(|| "missing DllCanUnloadNow export".to_string())?;
        let get_fn: DllGetClassObjectFn = std::mem::transmute(p_get);
        let unload_fn: DllCanUnloadNowFn = std::mem::transmute(p_unload);
        (get_fn, unload_fn)
    };

    // Scope all COM wrappers so they release before `DllCanUnloadNow` / `FreeLibrary`.
    let test_result: Result<(), String> = (|| {
        // SAFETY: `bytes` remains alive for `SHCreateMemStream`, which copies the slice.
        let stream = unsafe { SHCreateMemStream(Some(&bytes)) }
            .ok_or_else(|| "SHCreateMemStream returned null".to_string())?;

        let decoder = create_decoder(get_class_obj)?;

        // SAFETY: `stream` is a valid COM `IStream`.
        let caps = unsafe { decoder.QueryCapability(&stream) }
            .map_err(|err| format!("QueryCapability failed: {err}"))?;

        let start = Instant::now();
        // SAFETY: `stream` is a valid COM `IStream`.
        let init_res = unsafe { decoder.Initialize(&stream, WICDecodeMetadataCacheOnDemand) };
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;

        match init_res {
            Err(err) => {
                if !expect_fail {
                    return Err(format!("IWICBitmapDecoder::Initialize failed: {err}"));
                }
                println!("wic=EXPECTED_FAIL err={err} caps=0x{caps:X}");
                return Ok(());
            }
            Ok(()) if expect_fail => {
                return Err(format!(
                    "expected WIC failure for {}, but Initialize succeeded",
                    file_path.display()
                ));
            }
            Ok(()) => {}
        }

        // SAFETY: Decoder was just initialized successfully.
        let container_guid = unsafe { decoder.GetContainerFormat() }
            .map_err(|err| format!("GetContainerFormat failed: {err}"))?;
        // SAFETY: Decoder was just initialized successfully.
        let frame_count = unsafe { decoder.GetFrameCount() }
            .map_err(|err| format!("GetFrameCount failed: {err}"))?;
        if frame_count != 1 {
            return Err(format!("expected 1 frame, got {frame_count}"));
        }

        // SAFETY: `frame_count == 1`, so index 0 is valid.
        let frame =
            unsafe { decoder.GetFrame(0) }.map_err(|err| format!("GetFrame(0) failed: {err}"))?;

        let mut width: u32 = 0;
        let mut height: u32 = 0;
        // SAFETY: Output pointers are valid stack locations.
        unsafe { frame.GetSize(&mut width, &mut height) }
            .map_err(|err| format!("GetSize failed: {err}"))?;
        // SAFETY: `frame` is a valid `IWICBitmapFrameDecode`.
        let pixel_format = unsafe { frame.GetPixelFormat() }
            .map_err(|err| format!("GetPixelFormat failed: {err}"))?;
        if pixel_format != GUID_WICPixelFormat32bppBGRA {
            return Err(format!("unexpected WIC pixel format: {pixel_format:?}"));
        }

        let mut dpi_x: f64 = 0.0;
        let mut dpi_y: f64 = 0.0;
        // SAFETY: Output pointers are valid stack locations.
        unsafe { frame.GetResolution(&mut dpi_x, &mut dpi_y) }
            .map_err(|err| format!("GetResolution failed: {err}"))?;

        let byte_len = ocula_core::validate_dimensions(width, height)
            .map_err(|err| format!("invalid frame dimensions: {err}"))?;
        let stride = width
            .checked_mul(4)
            .ok_or_else(|| "frame stride overflow".to_string())?;
        let mut bgra = ocula_core::try_alloc_buffer(byte_len)
            .map_err(|err| format!("failed to allocate BGRA8 buffer: {err}"))?;

        // SAFETY: `bgra` has exact length `stride * height`.
        unsafe { frame.CopyPixels(std::ptr::null(), stride, &mut bgra) }
            .map_err(|err| format!("full CopyPixels failed: {err}"))?;

        // Also verify sub-rectangle `CopyPixels`.
        let sub_w = width.min(8);
        let sub_h = height.min(8);
        let sub_stride = sub_w * 4;
        let sub_len = (sub_stride * sub_h) as usize;
        let mut sub_buf = vec![0u8; sub_len];
        let sub_rect = WICRect {
            X: 0,
            Y: 0,
            Width: sub_w as i32,
            Height: sub_h as i32,
        };
        // SAFETY: `sub_buf` has exact length `sub_stride * sub_h` matching `sub_rect`.
        unsafe { frame.CopyPixels(&sub_rect, sub_stride, &mut sub_buf) }
            .map_err(|err| format!("sub-rect CopyPixels failed: {err}"))?;

        // Verify top-left sub-rect matches full frame row 0.
        let check_len = sub_stride as usize;
        if bgra.get(..check_len) != sub_buf.get(..check_len) {
            return Err("sub-rect CopyPixels output mismatched full frame row 0".to_string());
        }

        let decoded = DecodedFrame::new_bgra8(width, height, bgra)
            .map_err(|err| format!("failed to wrap decoded frame: {err}"))?;
        if let Some(out) = out_png {
            write_png(out, &decoded)?;
        }

        println!(
            "wic=OK dims={width}x{height} caps=0x{caps:X} dpi={dpi_x}x{dpi_y} container={container_guid:?} decode_ms={elapsed_ms:.3}"
        );
        Ok(())
    })();

    // SAFETY: All COM interface wrappers created from this DLL were dropped at the end of the closure.
    let unload_hr = unsafe { can_unload_now() };
    println!("dll_can_unload_now=0x{:08X}", unload_hr.0 as u32);
    if unload_hr != S_OK {
        return Err(format!(
            "DllCanUnloadNow returned 0x{:08X} instead of S_OK (possible COM object leak)",
            unload_hr.0 as u32
        ));
    }

    test_result
}
