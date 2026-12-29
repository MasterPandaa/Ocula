use std::ffi::c_void;
use std::fs::File;
use std::path::Path;
use std::time::Instant;

use ocula_core::{read_bounded, MAX_BUFFER_BYTES};
use windows::core::{Interface, GUID, HRESULT, PCSTR, PCWSTR};
use windows::Win32::Foundation::{FreeLibrary, HMODULE, PROPERTYKEY, STG_E_ACCESSDENIED, S_OK};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS, HBITMAP, HGDIOBJ,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    CoInitializeEx, CoUninitialize, IClassFactory, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
};
use windows::Win32::UI::Shell::PropertiesSystem::{IInitializeWithStream, IPropertyStore};
use windows::Win32::UI::Shell::{IThumbnailProvider, SHCreateMemStream, WTS_ALPHATYPE};

// Match the CLSIDs exported by `ocula_shell.dll` without statically linking it.
const CLSID_OCULA_THUMBNAIL_PROVIDER: GUID =
    GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E301);
const CLSID_OCULA_PROPERTY_STORE: GUID = GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E302);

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

struct HBitmapGuard(HBITMAP);
impl Drop for HBitmapGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` is an owned GDI `HBITMAP` not selected into any device context.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.0 .0));
            }
        }
    }
}

fn to_wide_nul(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn create_instance<T: Interface>(
    get_class_obj: DllGetClassObjectFn,
    clsid: &GUID,
) -> Result<T, String> {
    let mut factory_ptr: *mut c_void = std::ptr::null_mut();
    // SAFETY: `get_class_obj` is the resolved `DllGetClassObject` export and pointers are valid stack slots.
    let hr = unsafe { get_class_obj(clsid, &IClassFactory::IID, &mut factory_ptr) };
    if hr != S_OK || factory_ptr.is_null() {
        return Err(format!(
            "DllGetClassObject failed: HRESULT 0x{:08X}",
            hr.0 as u32
        ));
    }

    // SAFETY: `factory_ptr` holds an AddRef'd `IClassFactory` interface returned by `DllGetClassObject`.
    let factory = unsafe { IClassFactory::from_raw(factory_ptr) };
    // SAFETY: `factory` is a valid COM `IClassFactory`; `CreateInstance` returns an AddRef'd `T`.
    unsafe { factory.CreateInstance(None) }
        .map_err(|err| format!("IClassFactory::CreateInstance failed: {err}"))
}

fn hbitmap_to_bgra_frame(hbmp: HBITMAP) -> Result<ocula_core::DecodedFrame, String> {
    let mut bm = BITMAP::default();
    // SAFETY: `hbmp` is a valid `HBITMAP` and `bm` matches `sizeof(BITMAP)`.
    let copied = unsafe {
        GetObjectW(
            HGDIOBJ(hbmp.0),
            std::mem::size_of::<BITMAP>() as i32,
            Some((&mut bm as *mut BITMAP).cast::<c_void>()),
        )
    };
    if copied == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 {
        return Err("GetObjectW failed on returned HBITMAP".to_string());
    }

    let width = bm.bmWidth as u32;
    let height = bm.bmHeight as u32;
    let byte_len = ocula_core::validate_dimensions(width, height)
        .map_err(|err| format!("invalid HBITMAP dimensions: {err}"))?;
    let mut bgra = ocula_core::try_alloc_buffer(byte_len)
        .map_err(|err| format!("failed to allocate BGRA8 readback buffer: {err}"))?;

    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        bmiColors: [Default::default(); 1],
    };

    // SAFETY: Passing `None` requests the screen DC for `GetDIBits`; released immediately after.
    let hdc = unsafe { GetDC(None) };
    // SAFETY: `bgra` has exact length `width * height * 4` for top-down 32-bit `BI_RGB` output.
    let scanlines = unsafe {
        GetDIBits(
            hdc,
            hbmp,
            0,
            height,
            Some(bgra.as_mut_ptr().cast::<c_void>()),
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };
    // SAFETY: Matches the `GetDC(None)` call above.
    unsafe {
        let _ = ReleaseDC(None, hdc);
    }

    if scanlines == 0 {
        return Err("GetDIBits failed to read HBITMAP pixels".to_string());
    }

    ocula_core::DecodedFrame::new_bgra8(width, height, bgra)
        .map_err(|err| format!("failed to wrap readback frame: {err}"))
}

pub fn run_test_com<F>(
    dll_path: &Path,
    file_path: &Path,
    size: u32,
    out_png: Option<&Path>,
    expect_fail: bool,
    write_png: F,
) -> Result<(), String>
where
    F: Fn(&Path, &ocula_core::DecodedFrame) -> Result<(), String>,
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
    // SAFETY: Loads the specified DLL with its own directory on the DLL search path for FFmpeg LGPL deps.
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

    // Scope all COM interface pointers so they drop before calling `DllCanUnloadNow` / `FreeLibrary`.
    let test_result: Result<(), String> = (|| {
        // SAFETY: `bytes` remains alive for the duration of `SHCreateMemStream` which copies the slice.
        let stream = unsafe { SHCreateMemStream(Some(&bytes)) }
            .ok_or_else(|| "SHCreateMemStream returned null".to_string())?;

        // 1. Test IThumbnailProvider
        let thumb_provider: IThumbnailProvider =
            create_instance(get_class_obj, &CLSID_OCULA_THUMBNAIL_PROVIDER)?;
        let thumb_init: IInitializeWithStream = thumb_provider
            .cast()
            .map_err(|err| format!("QueryInterface(IInitializeWithStream) failed: {err}"))?;
        // SAFETY: `stream` is a valid COM `IStream`.
        let thumb_init_res = unsafe { thumb_init.Initialize(&stream, 0) };

        let mut thumb_ok = false;
        match thumb_init_res {
            Ok(()) => {
                let mut hbmp = HBITMAP::default();
                let mut alpha = WTS_ALPHATYPE::default();
                let start = Instant::now();
                // SAFETY: Output pointers are valid stack locations.
                let thumb_res = unsafe { thumb_provider.GetThumbnail(size, &mut hbmp, &mut alpha) };
                let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
                if let Err(err) = thumb_res {
                    if !expect_fail {
                        return Err(format!("GetThumbnail failed: {err}"));
                    }
                    println!("thumbnail=EXPECTED_FAIL err={err}");
                } else {
                    let _bmp_guard = HBitmapGuard(hbmp);
                    let frame = hbitmap_to_bgra_frame(hbmp)?;
                    if let Some(out) = out_png {
                        write_png(out, &frame)?;
                    }
                    println!(
                        "thumbnail=OK dims={}x{} alpha={} com_ms={elapsed_ms:.3}",
                        frame.width(),
                        frame.height(),
                        alpha.0
                    );
                    thumb_ok = true;
                }
            }
            Err(err) if !expect_fail => {
                return Err(format!("IThumbnailProvider::Initialize failed: {err}"));
            }
            Err(_) => {}
        }

        // 2. Test IPropertyStore
        let prop_store: IPropertyStore =
            create_instance(get_class_obj, &CLSID_OCULA_PROPERTY_STORE)?;
        let prop_init: IInitializeWithStream = prop_store
            .cast()
            .map_err(|err| format!("QueryInterface(IInitializeWithStream) failed: {err}"))?;
        // SAFETY: `stream` is a valid COM `IStream`; DLL rewinds it before reading.
        let prop_init_res = unsafe { prop_init.Initialize(&stream, 0) };

        let mut prop_ok = false;
        match prop_init_res {
            Ok(()) => {
                // SAFETY: `prop_store` is an initialized `IPropertyStore`.
                let count = unsafe { prop_store.GetCount() }
                    .map_err(|err| format!("IPropertyStore::GetCount failed: {err}"))?;
                println!("properties_count={count}");
                for i in 0..count {
                    let mut key = PROPERTYKEY::default();
                    // SAFETY: `key` is a valid writable stack `PROPERTYKEY`.
                    unsafe { prop_store.GetAt(i, &mut key) }
                        .map_err(|err| format!("IPropertyStore::GetAt({i}) failed: {err}"))?;
                    // SAFETY: `key` is a valid initialized `PROPERTYKEY`.
                    let val: PROPVARIANT = unsafe { prop_store.GetValue(&key) }
                        .map_err(|err| format!("IPropertyStore::GetValue({i}) failed: {err}"))?;
                    println!(
                        "  prop[{i}] fmtid={:?} pid={} value={val}",
                        key.fmtid, key.pid
                    );
                }

                // Confirm property store is strictly read-only.
                let dummy_key = PROPERTYKEY::default();
                let dummy_val = PROPVARIANT::default();
                // SAFETY: Valid references passed to read-only COM stubs.
                let set_hr = unsafe { prop_store.SetValue(&dummy_key, &dummy_val) };
                if set_hr.as_ref().err().map(|e| e.code()) != Some(STG_E_ACCESSDENIED) {
                    return Err(format!(
                        "expected STG_E_ACCESSDENIED from SetValue, got {set_hr:?}"
                    ));
                }
                // SAFETY: Calling read-only `Commit` stub.
                let commit_hr = unsafe { prop_store.Commit() };
                if commit_hr.as_ref().err().map(|e| e.code()) != Some(STG_E_ACCESSDENIED) {
                    return Err(format!(
                        "expected STG_E_ACCESSDENIED from Commit, got {commit_hr:?}"
                    ));
                }
                prop_ok = true;
            }
            Err(err) if !expect_fail => {
                return Err(format!("IPropertyStore::Initialize failed: {err}"));
            }
            Err(_) => {}
        }

        if expect_fail && (thumb_ok || prop_ok) {
            return Err(format!(
                "expected failure for {}, but COM returned success (thumb_ok={thumb_ok}, prop_ok={prop_ok})",
                file_path.display()
            ));
        }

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
