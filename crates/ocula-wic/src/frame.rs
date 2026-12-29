use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Arc;

use ocula_core::DecodedFrame;
use windows::core::{implement, Error, Result, GUID};
use windows::Win32::Foundation::{
    E_FAIL, E_INVALIDARG, E_POINTER, WINCODEC_ERR_CODECNOTHUMBNAIL,
    WINCODEC_ERR_INSUFFICIENTBUFFER, WINCODEC_ERR_PALETTEUNAVAILABLE,
    WINCODEC_ERR_UNSUPPORTEDOPERATION,
};
use windows::Win32::Graphics::Imaging::{
    GUID_WICPixelFormat32bppBGRA, IWICBitmapFrameDecode, IWICBitmapFrameDecode_Impl,
    IWICBitmapSource, IWICBitmapSource_Impl, IWICColorContext, IWICMetadataQueryReader,
    IWICPalette, WICRect,
};

use crate::{debug_log, decrement_active_objects, increment_active_objects};

const DEFAULT_DPI: f64 = 96.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CopyRect {
    x: usize,
    y: usize,
    width: usize,
    height: usize,
}

fn validate_copy_params(
    frame_w: u32,
    frame_h: u32,
    rect: Option<&WICRect>,
    cbstride: u32,
    cbbuffersize: u32,
) -> Result<CopyRect> {
    let copy_rect = if let Some(rc) = rect {
        if rc.X < 0 || rc.Y < 0 || rc.Width <= 0 || rc.Height <= 0 {
            return Err(Error::from(E_INVALIDARG));
        }
        let x = rc.X as u32;
        let y = rc.Y as u32;
        let w = rc.Width as u32;
        let h = rc.Height as u32;
        let x_end = x.checked_add(w).ok_or_else(|| Error::from(E_INVALIDARG))?;
        let y_end = y.checked_add(h).ok_or_else(|| Error::from(E_INVALIDARG))?;
        if x_end > frame_w || y_end > frame_h {
            return Err(Error::from(E_INVALIDARG));
        }
        CopyRect {
            x: x as usize,
            y: y as usize,
            width: w as usize,
            height: h as usize,
        }
    } else {
        CopyRect {
            x: 0,
            y: 0,
            width: frame_w as usize,
            height: frame_h as usize,
        }
    };

    let row_bytes = copy_rect
        .width
        .checked_mul(4)
        .ok_or_else(|| Error::from(E_INVALIDARG))?;
    let stride = cbstride as usize;
    if stride < row_bytes {
        return Err(Error::from(E_INVALIDARG));
    }

    let required_bytes = if copy_rect.height == 0 {
        0usize
    } else {
        (copy_rect.height - 1)
            .checked_mul(stride)
            .and_then(|n| n.checked_add(row_bytes))
            .ok_or_else(|| Error::from(WINCODEC_ERR_INSUFFICIENTBUFFER))?
    };

    if (cbbuffersize as usize) < required_bytes {
        return Err(Error::from(WINCODEC_ERR_INSUFFICIENTBUFFER));
    }

    Ok(copy_rect)
}

#[implement(IWICBitmapFrameDecode, IWICBitmapSource)]
pub struct OculaWicFrame {
    frame: Arc<DecodedFrame>,
}

impl OculaWicFrame {
    pub fn new(frame: Arc<DecodedFrame>) -> Self {
        increment_active_objects();
        Self { frame }
    }
}

impl Drop for OculaWicFrame {
    fn drop(&mut self) {
        decrement_active_objects();
    }
}

#[allow(clippy::not_unsafe_ptr_arg_deref)]
impl IWICBitmapSource_Impl for OculaWicFrame_Impl {
    fn GetSize(&self, puiwidth: *mut u32, puiheight: *mut u32) -> Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if puiwidth.is_null() || puiheight.is_null() {
                return Err(Error::from(E_POINTER));
            }
            // SAFETY: Both output pointers were validated non-null above.
            unsafe {
                *puiwidth = self.frame.width();
                *puiheight = self.frame.height();
            }
            Ok(())
        }));

        match outcome {
            Ok(res) => res,
            Err(_) => {
                debug_log("caught panic in OculaWicFrame::GetSize");
                Err(Error::from(E_FAIL))
            }
        }
    }

    fn GetPixelFormat(&self) -> Result<GUID> {
        let outcome = catch_unwind(AssertUnwindSafe(|| Ok(GUID_WICPixelFormat32bppBGRA)));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaWicFrame::GetPixelFormat");
            Err(Error::from(E_FAIL))
        })
    }

    fn GetResolution(&self, pdpix: *mut f64, pdpiy: *mut f64) -> Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if pdpix.is_null() || pdpiy.is_null() {
                return Err(Error::from(E_POINTER));
            }
            // SAFETY: Both output pointers were validated non-null above.
            unsafe {
                *pdpix = DEFAULT_DPI;
                *pdpiy = DEFAULT_DPI;
            }
            Ok(())
        }));

        match outcome {
            Ok(res) => res,
            Err(_) => {
                debug_log("caught panic in OculaWicFrame::GetResolution");
                Err(Error::from(E_FAIL))
            }
        }
    }

    fn CopyPalette(&self, _pipalette: windows_core::Ref<IWICPalette>) -> Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            Err(Error::from(WINCODEC_ERR_PALETTEUNAVAILABLE))
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn CopyPixels(
        &self,
        prc: *const WICRect,
        cbstride: u32,
        cbbuffersize: u32,
        pbbuffer: *mut u8,
    ) -> Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if pbbuffer.is_null() {
                return Err(Error::from(E_POINTER));
            }
            let rect_opt = if prc.is_null() {
                None
            } else {
                // SAFETY: `prc` was checked non-null above and points to a caller-provided readable `WICRect`.
                Some(unsafe { &*prc })
            };

            let copy_rect = validate_copy_params(
                self.frame.width(),
                self.frame.height(),
                rect_opt,
                cbstride,
                cbbuffersize,
            )?;

            let src = self.frame.data();
            let src_stride = self.frame.stride() as usize;
            let dst_stride = cbstride as usize;
            let row_bytes = copy_rect.width * 4;
            let x_offset_bytes = copy_rect.x * 4;

            for row in 0..copy_rect.height {
                let src_start = (copy_rect.y + row) * src_stride + x_offset_bytes;
                let src_slice = src
                    .get(src_start..src_start + row_bytes)
                    .ok_or_else(|| Error::from(E_FAIL))?;
                let dst_offset = row * dst_stride;
                // SAFETY: `validate_copy_params` verified `dst_offset + row_bytes <= cbbuffersize`
                // and `pbbuffer` is non-null.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        src_slice.as_ptr(),
                        pbbuffer.add(dst_offset),
                        row_bytes,
                    );
                }
            }

            Ok(())
        }));

        match outcome {
            Ok(res) => res,
            Err(_) => {
                debug_log("caught panic in OculaWicFrame::CopyPixels");
                Err(Error::from(E_FAIL))
            }
        }
    }
}

#[allow(clippy::not_unsafe_ptr_arg_deref)]
impl IWICBitmapFrameDecode_Impl for OculaWicFrame_Impl {
    fn GetMetadataQueryReader(&self) -> Result<IWICMetadataQueryReader> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            Err(Error::from(WINCODEC_ERR_UNSUPPORTEDOPERATION))
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn GetColorContexts(
        &self,
        _ccount: u32,
        _ppicolorcontexts: *mut Option<IWICColorContext>,
        pcactualcount: *mut u32,
    ) -> Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if pcactualcount.is_null() {
                return Err(Error::from(E_POINTER));
            }
            // SAFETY: `pcactualcount` was validated non-null above.
            unsafe {
                *pcactualcount = 0;
            }
            Ok(())
        }));

        match outcome {
            Ok(res) => res,
            Err(_) => {
                debug_log("caught panic in OculaWicFrame::GetColorContexts");
                Err(Error::from(E_FAIL))
            }
        }
    }

    fn GetThumbnail(&self) -> Result<IWICBitmapSource> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            Err(Error::from(WINCODEC_ERR_CODECNOTHUMBNAIL))
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_full_and_subrect_copy_params() {
        let full = validate_copy_params(16, 8, None, 64, 512).unwrap();
        assert_eq!(
            full,
            CopyRect {
                x: 0,
                y: 0,
                width: 16,
                height: 8
            }
        );

        let sub = WICRect {
            X: 4,
            Y: 2,
            Width: 8,
            Height: 4,
        };
        let parsed = validate_copy_params(16, 8, Some(&sub), 32, 128).unwrap();
        assert_eq!(
            parsed,
            CopyRect {
                x: 4,
                y: 2,
                width: 8,
                height: 4
            }
        );
    }

    #[test]
    fn rejects_out_of_bounds_stride_and_small_buffer() {
        let oob = WICRect {
            X: 10,
            Y: 0,
            Width: 8,
            Height: 4,
        };
        assert!(validate_copy_params(16, 8, Some(&oob), 32, 512).is_err());

        let neg = WICRect {
            X: -1,
            Y: 0,
            Width: 4,
            Height: 4,
        };
        assert!(validate_copy_params(16, 8, Some(&neg), 16, 64).is_err());

        // Stride smaller than row width * 4
        assert!(validate_copy_params(16, 8, None, 60, 512).is_err());

        // Buffer smaller than required
        let err = validate_copy_params(16, 8, None, 64, 511).unwrap_err();
        assert_eq!(err.code(), WINCODEC_ERR_INSUFFICIENTBUFFER);
    }
}
