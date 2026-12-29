use std::ffi::c_void;

use ocula_core::{try_alloc_buffer, validate_dimensions, DecodedFrame, Result};
use windows::core::Error;
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Graphics::Gdi::{
    CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP,
    HGDIOBJ,
};

/// Downscales a BGRA8 frame proportionally when either dimension exceeds `max_edge`.
pub fn downscale_bgra8_if_needed(frame: DecodedFrame, max_edge: u32) -> Result<DecodedFrame> {
    if max_edge == 0 {
        return Ok(frame);
    }
    let src_w = frame.width();
    let src_h = frame.height();
    let max_src = src_w.max(src_h);
    if max_src <= max_edge {
        return Ok(frame);
    }

    let scale = max_edge as f64 / max_src as f64;
    let dst_w = ((src_w as f64 * scale).round() as u32).max(1);
    let dst_h = ((src_h as f64 * scale).round() as u32).max(1);
    let dst_len = validate_dimensions(dst_w, dst_h)?;
    let mut dst = try_alloc_buffer(dst_len)?;

    let src = frame.data();
    let sw = src_w as usize;
    let sh = src_h as usize;
    let dw = dst_w as usize;
    let dh = dst_h as usize;

    for dy in 0..dh {
        let sy = ((dy as f64 + 0.5) * sh as f64 / dh as f64 - 0.5).clamp(0.0, (sh - 1) as f64);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let wy = sy - y0 as f64;

        for dx in 0..dw {
            let sx = ((dx as f64 + 0.5) * sw as f64 / dw as f64 - 0.5).clamp(0.0, (sw - 1) as f64);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let wx = sx - x0 as f64;

            let i00 = (y0 * sw + x0) * 4;
            let i10 = (y0 * sw + x1) * 4;
            let i01 = (y1 * sw + x0) * 4;
            let i11 = (y1 * sw + x1) * 4;
            let out_idx = (dy * dw + dx) * 4;

            if let (Some(p00), Some(p10), Some(p01), Some(p11), Some(out_px)) = (
                src.get(i00..i00 + 4),
                src.get(i10..i10 + 4),
                src.get(i01..i01 + 4),
                src.get(i11..i11 + 4),
                dst.get_mut(out_idx..out_idx + 4),
            ) {
                for ch in 0..4 {
                    if let (Some(&c00), Some(&c10), Some(&c01), Some(&c11), Some(slot)) = (
                        p00.get(ch),
                        p10.get(ch),
                        p01.get(ch),
                        p11.get(ch),
                        out_px.get_mut(ch),
                    ) {
                        let top = c00 as f64 * (1.0 - wx) + c10 as f64 * wx;
                        let bot = c01 as f64 * (1.0 - wx) + c11 as f64 * wx;
                        let val = top * (1.0 - wy) + bot * wy;
                        *slot = val.round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }
    }

    DecodedFrame::new_bgra8(dst_w, dst_h, dst)
}

/// Converts a `BGRA8` [`DecodedFrame`] into a top-down 32-bit GDI `HBITMAP` DIB section.
pub fn create_hbitmap_from_bgra8(frame: &DecodedFrame) -> windows::core::Result<HBITMAP> {
    let width = i32::try_from(frame.width()).map_err(|_| Error::from(E_FAIL))?;
    let height = i32::try_from(frame.height()).map_err(|_| Error::from(E_FAIL))?;
    if width <= 0 || height <= 0 {
        return Err(Error::from(E_FAIL));
    }

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            // Negative height creates a top-down DIB matching BGRA8 row order.
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        bmiColors: [Default::default(); 1],
    };

    let mut bits_ptr: *mut c_void = std::ptr::null_mut();
    // SAFETY: `bmi` is properly initialized and `bits_ptr` is a valid stack pointer.
    let hbitmap = unsafe { CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) }?;

    if bits_ptr.is_null() || hbitmap.is_invalid() {
        if !hbitmap.is_invalid() {
            // SAFETY: `hbitmap` was just created by `CreateDIBSection` and is not selected into a DC.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(hbitmap.0));
            }
        }
        return Err(Error::from(E_FAIL));
    }

    let src = frame.data();
    // SAFETY: `CreateDIBSection` allocated `width * height * 4 == src.len()` writable bytes at `bits_ptr`.
    unsafe {
        std::ptr::copy_nonoverlapping(src.as_ptr(), bits_ptr.cast::<u8>(), src.len());
    }

    Ok(hbitmap)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downscales_larger_bgra8_frame_and_preserves_smaller() {
        let small = DecodedFrame::new_bgra8(16, 8, vec![255; 16 * 8 * 4]).unwrap();
        let kept = downscale_bgra8_if_needed(small, 64).unwrap();
        assert_eq!((kept.width(), kept.height()), (16, 8));

        let large = DecodedFrame::new_bgra8(200, 100, vec![128; 200 * 100 * 4]).unwrap();
        let scaled = downscale_bgra8_if_needed(large, 50).unwrap();
        assert_eq!((scaled.width(), scaled.height()), (50, 25));
    }
}
