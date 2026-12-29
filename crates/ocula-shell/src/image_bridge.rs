use std::path::PathBuf;
use std::time::Duration;

use ocula_core::{
    try_alloc_buffer, DecodedFrame, ImageFormat, ImageInfo, MediaCameraInfo, OculaError, Result,
    MAX_BUFFER_BYTES,
};
use windows::core::{PCSTR, PCWSTR};
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{
    GetModuleFileNameW, GetModuleHandleExW, GetProcAddress, LoadLibraryExW,
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
};

const OCULA_BRIDGE_OK: i32 = 0;
const OCULA_BRIDGE_ERR_TIMEOUT: i32 = 2;
const OCULA_BRIDGE_ERR_OOM: i32 = 3;
const OCULA_BRIDGE_ERR_UNSUPPORTED: i32 = 4;
const CAMERA_FIELD_CAP: usize = 128;

#[repr(C)]
struct OculaWicImageResult {
    width: u32,
    height: u32,
    ptr: *mut u8,
    len: usize,
    cap: usize,
}

#[repr(C)]
struct OculaWicProbeResult {
    width: u32,
    height: u32,
    make_len: u32,
    model_len: u32,
    make: [u8; CAMERA_FIELD_CAP],
    model: [u8; CAMERA_FIELD_CAP],
}

type DecodeImageFn =
    unsafe extern "C" fn(*const u8, usize, u32, u8, u64, *mut OculaWicImageResult) -> i32;
type ProbeImageFn = unsafe extern "C" fn(*const u8, usize, u64, *mut OculaWicProbeResult) -> i32;
type FreeImageFn = unsafe extern "C" fn(*mut u8, usize, usize);

struct LibraryGuard(HMODULE);

impl Drop for LibraryGuard {
    fn drop(&mut self) {
        // SAFETY: `self.0` was loaded by `LoadLibraryExW` and no borrowed buffers or pointers remain.
        unsafe {
            let _ = FreeLibrary(self.0);
        }
    }
}

fn to_wide_nul(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn locate_sibling_wic_dll() -> Option<PathBuf> {
    let mut hmod = HMODULE::default();
    let addr = locate_sibling_wic_dll as *const () as *const u16;
    // SAFETY: Queries the module handle owning this function address without altering its refcount.
    let ok = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            PCWSTR(addr),
            &mut hmod,
        )
    }
    .is_ok();

    if ok {
        let mut buf = vec![0u16; 1024];
        // SAFETY: `buf` is a writable UTF-16 buffer for `GetModuleFileNameW`.
        let len = unsafe { GetModuleFileNameW(Some(hmod), &mut buf) } as usize;
        if len > 0 && len < buf.len() {
            if let Some(slice) = buf.get(..len) {
                let module_path = PathBuf::from(String::from_utf16_lossy(slice));
                if let Some(dir) = module_path.parent() {
                    let direct = dir.join("ocula_wic.dll");
                    if direct.is_file() {
                        return Some(direct);
                    }
                    // Support unit/integration test binaries nested under target/<profile>/{deps,build/...}.
                    for ancestor in dir.ancestors().skip(1).take(4) {
                        let candidate = ancestor.join("ocula_wic.dll");
                        if candidate.is_file() {
                            return Some(candidate);
                        }
                    }
                }
            }
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors().skip(1).take(5) {
            let candidate = ancestor.join("ocula_wic.dll");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn load_wic_bridge() -> Result<(LibraryGuard, DecodeImageFn, ProbeImageFn, FreeImageFn)> {
    let dll_path = locate_sibling_wic_dll().ok_or_else(|| OculaError::DecodeFailed {
        format: "WIC",
        message: "sibling ocula_wic.dll not found".to_string(),
    })?;
    let wide = to_wide_nul(&dll_path.to_string_lossy());
    // SAFETY: Loads sibling `ocula_wic.dll` with isolated DLL search path restricted to its own directory and system dirs.
    let hmod = unsafe {
        LoadLibraryExW(
            PCWSTR(wide.as_ptr()),
            None,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
        )
    }
    .map_err(|err| OculaError::DecodeFailed {
        format: "WIC",
        message: format!("LoadLibraryExW(ocula_wic.dll) failed: {err}"),
    })?;
    let lib = LibraryGuard(hmod);

    // SAFETY: Resolves private C-ABI bridge functions exported by `ocula_wic.dll`.
    let (decode_fn, probe_fn, free_fn) = unsafe {
        let p_dec = GetProcAddress(
            lib.0,
            PCSTR(c"ocula_wic_decode_image".as_ptr().cast::<u8>()),
        )
        .ok_or_else(|| OculaError::DecodeFailed {
            format: "WIC",
            message: "missing ocula_wic_decode_image export".to_string(),
        })?;
        let p_probe = GetProcAddress(lib.0, PCSTR(c"ocula_wic_probe_image".as_ptr().cast::<u8>()))
            .ok_or_else(|| OculaError::DecodeFailed {
                format: "WIC",
                message: "missing ocula_wic_probe_image export".to_string(),
            })?;
        let p_free = GetProcAddress(lib.0, PCSTR(c"ocula_wic_free_image".as_ptr().cast::<u8>()))
            .ok_or_else(|| OculaError::DecodeFailed {
                format: "WIC",
                message: "missing ocula_wic_free_image export".to_string(),
            })?;
        type FarProc = unsafe extern "system" fn() -> isize;
        (
            std::mem::transmute::<FarProc, DecodeImageFn>(p_dec),
            std::mem::transmute::<FarProc, ProbeImageFn>(p_probe),
            std::mem::transmute::<FarProc, FreeImageFn>(p_free),
        )
    };

    Ok((lib, decode_fn, probe_fn, free_fn))
}

fn map_bridge_error(code: i32, timeout: Duration, op: &'static str) -> OculaError {
    match code {
        OCULA_BRIDGE_ERR_TIMEOUT => OculaError::Timeout {
            timeout_ms: u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
        },
        OCULA_BRIDGE_ERR_OOM => OculaError::MemoryLimitExceeded {
            requested_bytes: MAX_BUFFER_BYTES as u64,
            max_bytes: MAX_BUFFER_BYTES as u64,
        },
        OCULA_BRIDGE_ERR_UNSUPPORTED => OculaError::UnsupportedFormat,
        _ => OculaError::DecodeFailed {
            format: op,
            message: format!("ocula_wic bridge failed with status {code}"),
        },
    }
}

fn parse_optional_utf8(bytes: &[u8; CAMERA_FIELD_CAP], len: u32) -> Option<String> {
    let clamped = (len as usize).min(CAMERA_FIELD_CAP);
    if clamped == 0 {
        return None;
    }
    let slice = bytes.get(..clamped)?;
    let text = std::str::from_utf8(slice).ok()?.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// Decodes an image buffer into BGRA8 via sibling `ocula_wic.dll`, avoiding duplicating
/// the ~21 MB pure-Rust image decoder stack inside `ocula_shell.dll`.
pub(crate) fn decode_image_via_wic(
    data: &[u8],
    max_edge: u32,
    prefer_thumb: bool,
    timeout: Duration,
) -> Result<DecodedFrame> {
    let (_lib, decode_fn, _probe_fn, free_fn) = load_wic_bridge()?;
    let timeout_ms = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX);
    let mut out = OculaWicImageResult {
        width: 0,
        height: 0,
        ptr: std::ptr::null_mut(),
        len: 0,
        cap: 0,
    };

    // SAFETY: `data` is readable for `data.len()` bytes and `out` is a valid writable stack struct.
    let rc = unsafe {
        decode_fn(
            data.as_ptr(),
            data.len(),
            max_edge,
            u8::from(prefer_thumb),
            timeout_ms,
            &mut out,
        )
    };
    if rc != OCULA_BRIDGE_OK {
        return Err(map_bridge_error(rc, timeout, "image-decode"));
    }

    if out.ptr.is_null() || out.len == 0 || out.len > MAX_BUFFER_BYTES {
        // SAFETY: Always releases any non-null buffer returned by `ocula_wic_decode_image`.
        unsafe {
            free_fn(out.ptr, out.len, out.cap);
        }
        return Err(OculaError::InvalidData(
            "invalid image buffer from ocula_wic".to_string(),
        ));
    }

    let copy_res = try_alloc_buffer(out.len).map(|mut local| {
        // SAFETY: `out.ptr` is valid for `out.len` bytes until `free_fn` runs below.
        let src = unsafe { std::slice::from_raw_parts(out.ptr, out.len) };
        local.copy_from_slice(src);
        local
    });

    // SAFETY: Releases `ocula_wic.dll`-owned allocation before `_lib` is unloaded.
    unsafe {
        free_fn(out.ptr, out.len, out.cap);
    }

    let pixels = copy_res?;
    DecodedFrame::new_bgra8(out.width, out.height, pixels)
}

/// Probes image dimensions and optional camera make/model via sibling `ocula_wic.dll`.
pub(crate) fn probe_image_via_wic(
    data: &[u8],
    timeout: Duration,
) -> Result<(ImageInfo, Option<MediaCameraInfo>)> {
    let (_lib, _decode_fn, probe_fn, _free_fn) = load_wic_bridge()?;
    let timeout_ms = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX);
    let mut out = OculaWicProbeResult {
        width: 0,
        height: 0,
        make_len: 0,
        model_len: 0,
        make: [0u8; CAMERA_FIELD_CAP],
        model: [0u8; CAMERA_FIELD_CAP],
    };

    // SAFETY: `data` is readable for `data.len()` bytes and `out` is a valid writable stack struct.
    let rc = unsafe { probe_fn(data.as_ptr(), data.len(), timeout_ms, &mut out) };
    if rc != OCULA_BRIDGE_OK {
        return Err(map_bridge_error(rc, timeout, "image-probe"));
    }

    let make = parse_optional_utf8(&out.make, out.make_len);
    let model = parse_optional_utf8(&out.model, out.model_len);
    let camera = if make.is_some() || model.is_some() {
        Some(MediaCameraInfo { make, model })
    } else {
        None
    };

    let info = ImageInfo {
        format: ImageFormat::WebP,
        width: out.width,
        height: out.height,
        has_alpha: true,
        orientation: ocula_core::ExifOrientation::Normal,
    };
    Ok((info, camera))
}
