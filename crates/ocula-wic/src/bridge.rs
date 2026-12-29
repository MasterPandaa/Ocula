use std::mem::ManuallyDrop;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::Duration;

use ocula_core::{try_alloc_buffer, DecodeOptions, OculaError, MAX_BUFFER_BYTES};

pub const OCULA_BRIDGE_OK: i32 = 0;
pub const OCULA_BRIDGE_ERR_INVALID: i32 = 1;
pub const OCULA_BRIDGE_ERR_TIMEOUT: i32 = 2;
pub const OCULA_BRIDGE_ERR_OOM: i32 = 3;
pub const OCULA_BRIDGE_ERR_UNSUPPORTED: i32 = 4;
pub const OCULA_BRIDGE_ERR_DECODE: i32 = 5;

const CAMERA_FIELD_CAP: usize = 128;

/// Owned BGRA8 image buffer transferred from `ocula_wic.dll` to sibling `ocula_shell.dll`.
/// Callers must release `ptr`/`len`/`cap` exclusively via [`ocula_wic_free_image`].
#[repr(C)]
pub struct OculaWicImageResult {
    pub width: u32,
    pub height: u32,
    pub ptr: *mut u8,
    pub len: usize,
    pub cap: usize,
}

/// Fixed-size image metadata probe result transferred across the C ABI without heap strings.
#[repr(C)]
pub struct OculaWicProbeResult {
    pub width: u32,
    pub height: u32,
    pub make_len: u32,
    pub model_len: u32,
    pub make: [u8; CAMERA_FIELD_CAP],
    pub model: [u8; CAMERA_FIELD_CAP],
}

fn map_error_code(err: &OculaError) -> i32 {
    match err {
        OculaError::Timeout { .. } => OCULA_BRIDGE_ERR_TIMEOUT,
        OculaError::MemoryLimitExceeded { .. } | OculaError::AllocationFailed { .. } => {
            OCULA_BRIDGE_ERR_OOM
        }
        OculaError::UnsupportedFormat => OCULA_BRIDGE_ERR_UNSUPPORTED,
        _ => OCULA_BRIDGE_ERR_DECODE,
    }
}

fn copy_utf8_field(src: &str, dst: &mut [u8; CAMERA_FIELD_CAP]) -> u32 {
    let mut end = src.len().min(CAMERA_FIELD_CAP);
    while end > 0 && !src.is_char_boundary(end) {
        end -= 1;
    }
    if let (Some(src_slice), Some(dst_slice)) = (src.as_bytes().get(..end), dst.get_mut(..end)) {
        dst_slice.copy_from_slice(src_slice);
        end as u32
    } else {
        0
    }
}

/// Decodes image bytes into an owned BGRA8 buffer using `ocula_wic.dll`'s compiled decoders.
///
/// # Safety
/// - `data` must be readable for `len` bytes.
/// - `out` must be a valid writable pointer to an [`OculaWicImageResult`].
/// - On `OCULA_BRIDGE_OK`, the caller owns `(out.ptr, out.len, out.cap)` and must release it
///   using [`ocula_wic_free_image`].
#[no_mangle]
pub unsafe extern "C" fn ocula_wic_decode_image(
    data: *const u8,
    len: usize,
    max_edge: u32,
    prefer_thumb: u8,
    timeout_ms: u64,
    out: *mut OculaWicImageResult,
) -> i32 {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        if out.is_null() {
            return OCULA_BRIDGE_ERR_INVALID;
        }
        // SAFETY: `out` was validated non-null above.
        unsafe {
            *out = OculaWicImageResult {
                width: 0,
                height: 0,
                ptr: std::ptr::null_mut(),
                len: 0,
                cap: 0,
            };
        }
        if data.is_null() || len == 0 || len > MAX_BUFFER_BYTES {
            return OCULA_BRIDGE_ERR_INVALID;
        }

        let mut owned_input = match try_alloc_buffer(len) {
            Ok(buf) => buf,
            Err(_) => return OCULA_BRIDGE_ERR_OOM,
        };
        // SAFETY: `data` is non-null and caller guarantees `len` readable bytes.
        let src = unsafe { std::slice::from_raw_parts(data, len) };
        owned_input.copy_from_slice(src);

        let options = DecodeOptions {
            max_edge: (max_edge > 0).then_some(max_edge),
            prefer_thumbnail_fast_path: prefer_thumb != 0,
        };
        let timeout = Duration::from_millis(timeout_ms.max(1));

        let (_fmt, frame) =
            match ocula_decoders_image::decode_auto_with_timeout(owned_input, options, timeout) {
                Ok(pair) => pair,
                Err(err) => return map_error_code(&err),
            };

        let width = frame.width();
        let height = frame.height();
        let mut pixels = ManuallyDrop::new(frame.into_data());
        let res = OculaWicImageResult {
            width,
            height,
            ptr: pixels.as_mut_ptr(),
            len: pixels.len(),
            cap: pixels.capacity(),
        };
        // SAFETY: `out` was validated non-null above and receives ownership of `pixels`.
        unsafe {
            *out = res;
        }
        OCULA_BRIDGE_OK
    }));

    outcome.unwrap_or(OCULA_BRIDGE_ERR_DECODE)
}

/// Probes image dimensions and optional camera make/model metadata via `ocula_wic.dll`.
///
/// # Safety
/// - `data` must be readable for `len` bytes.
/// - `out` must be a valid writable pointer to an [`OculaWicProbeResult`].
#[no_mangle]
pub unsafe extern "C" fn ocula_wic_probe_image(
    data: *const u8,
    len: usize,
    timeout_ms: u64,
    out: *mut OculaWicProbeResult,
) -> i32 {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        if out.is_null() {
            return OCULA_BRIDGE_ERR_INVALID;
        }
        // SAFETY: `out` was validated non-null above.
        unsafe {
            *out = OculaWicProbeResult {
                width: 0,
                height: 0,
                make_len: 0,
                model_len: 0,
                make: [0u8; CAMERA_FIELD_CAP],
                model: [0u8; CAMERA_FIELD_CAP],
            };
        }
        if data.is_null() || len == 0 || len > MAX_BUFFER_BYTES {
            return OCULA_BRIDGE_ERR_INVALID;
        }

        let mut owned_input = match try_alloc_buffer(len) {
            Ok(buf) => buf,
            Err(_) => return OCULA_BRIDGE_ERR_OOM,
        };
        // SAFETY: `data` is non-null and caller guarantees `len` readable bytes.
        let src = unsafe { std::slice::from_raw_parts(data, len) };
        owned_input.copy_from_slice(src);

        let timeout = Duration::from_millis(timeout_ms.max(1));
        let (info, camera) = match ocula_core::run_with_timeout(timeout, move || {
            let info = ocula_decoders_image::probe_auto(&owned_input)?;
            let cam = ocula_decoders_image::probe_camera_info(&owned_input);
            Ok((info, cam))
        }) {
            Ok(pair) => pair,
            Err(err) => return map_error_code(&err),
        };

        let mut result = OculaWicProbeResult {
            width: info.width,
            height: info.height,
            make_len: 0,
            model_len: 0,
            make: [0u8; CAMERA_FIELD_CAP],
            model: [0u8; CAMERA_FIELD_CAP],
        };
        if let Some(cam) = camera {
            if let Some(make) = cam.make.as_deref() {
                result.make_len = copy_utf8_field(make, &mut result.make);
            }
            if let Some(model) = cam.model.as_deref() {
                result.model_len = copy_utf8_field(model, &mut result.model);
            }
        }
        // SAFETY: `out` was validated non-null above.
        unsafe {
            *out = result;
        }
        OCULA_BRIDGE_OK
    }));

    outcome.unwrap_or(OCULA_BRIDGE_ERR_DECODE)
}

/// Releases a pixel buffer previously returned by [`ocula_wic_decode_image`].
///
/// # Safety
/// `(ptr, len, cap)` must be either null/0 or come verbatim from a prior successful
/// [`ocula_wic_decode_image`] call, and must be freed at most once.
#[no_mangle]
pub unsafe extern "C" fn ocula_wic_free_image(ptr: *mut u8, len: usize, cap: usize) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if !ptr.is_null() && cap > 0 && len <= cap {
            // SAFETY: Matches the `ManuallyDrop<Vec<u8>>` allocation created in `ocula_wic_decode_image`.
            let _ = unsafe { Vec::from_raw_parts(ptr, len, cap) };
        }
    }));
}
