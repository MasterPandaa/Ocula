use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex};

use ocula_core::{
    sniff_format, DecodeOptions, DecodedFrame, ImageFormat, DEFAULT_IMAGE_DECODE_TIMEOUT,
};
use windows::core::{implement, Error, Interface, Result, GUID};
use windows::Win32::Foundation::{
    E_FAIL, E_POINTER, E_UNEXPECTED, WINCODEC_ERR_CODECNOTHUMBNAIL, WINCODEC_ERR_COMPONENTNOTFOUND,
    WINCODEC_ERR_FRAMEMISSING, WINCODEC_ERR_PALETTEUNAVAILABLE, WINCODEC_ERR_UNSUPPORTEDOPERATION,
    WINCODEC_ERR_WRONGSTATE,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, IWICBitmapDecoder, IWICBitmapDecoderInfo, IWICBitmapDecoder_Impl,
    IWICBitmapFrameDecode, IWICBitmapSource, IWICColorContext, IWICImagingFactory,
    IWICMetadataQueryReader, IWICPalette, WICBitmapDecoderCapabilityCanDecodeAllImages,
    WICBitmapDecoderCapabilityCanDecodeSomeImages, WICDecodeOptions,
};
use windows::Win32::System::Com::{CoCreateInstance, IStream, CLSCTX_INPROC_SERVER};

use crate::clsid::{clsid_for_format, container_guid_for_format, CLSID_OCULA_WIC_DECODER};
use crate::error::ocula_err_to_wic;
use crate::frame::OculaWicFrame;
use crate::stream::{read_istream_prefix, read_istream_streaming};
use crate::{debug_log, decrement_active_objects, increment_active_objects};

const SNIFF_PREFIX_LEN: usize = 65_536;

struct DecodedState {
    format: ImageFormat,
    frame: Arc<DecodedFrame>,
}

#[implement(IWICBitmapDecoder)]
pub struct OculaWicDecoder {
    expected_format: Option<ImageFormat>,
    state: Mutex<Option<DecodedState>>,
}

impl OculaWicDecoder {
    pub fn new(expected_format: Option<ImageFormat>) -> Self {
        increment_active_objects();
        Self {
            expected_format,
            state: Mutex::new(None),
        }
    }

    fn is_supported_format(format: ImageFormat) -> bool {
        matches!(
            format,
            ImageFormat::WebP
                | ImageFormat::Svg
                | ImageFormat::Jxl
                | ImageFormat::Psd
                | ImageFormat::Heif
                | ImageFormat::Avif
                | ImageFormat::Raw
                | ImageFormat::Ai
                | ImageFormat::Eps
        )
    }
}

impl Drop for OculaWicDecoder {
    fn drop(&mut self) {
        decrement_active_objects();
    }
}

#[allow(clippy::not_unsafe_ptr_arg_deref)]
impl IWICBitmapDecoder_Impl for OculaWicDecoder_Impl {
    fn QueryCapability(&self, pistream: windows_core::Ref<IStream>) -> Result<u32> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let stream = pistream.as_ref().ok_or_else(|| Error::from(E_POINTER))?;
            let prefix = read_istream_prefix(stream, SNIFF_PREFIX_LEN)
                .map_err(|err| ocula_err_to_wic(&err))?;

            let Some(detected) = sniff_format(&prefix) else {
                return Ok(0);
            };
            if !OculaWicDecoder::is_supported_format(detected) {
                return Ok(0);
            }
            if let Some(pinned) = self.expected_format {
                if detected != pinned {
                    return Ok(0);
                }
            }

            let caps = WICBitmapDecoderCapabilityCanDecodeAllImages.0
                | WICBitmapDecoderCapabilityCanDecodeSomeImages.0;
            Ok(caps as u32)
        }));

        match outcome {
            Ok(res) => res,
            Err(_) => {
                debug_log("caught panic in OculaWicDecoder::QueryCapability");
                Err(Error::from(E_FAIL))
            }
        }
    }

    fn Initialize(
        &self,
        pistream: windows_core::Ref<IStream>,
        _cacheoptions: WICDecodeOptions,
    ) -> Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let stream = pistream.as_ref().ok_or_else(|| Error::from(E_POINTER))?;
            let prefix = read_istream_prefix(stream, SNIFF_PREFIX_LEN)
                .map_err(|err| ocula_err_to_wic(&err))?;
            let Some(detected) = sniff_format(&prefix) else {
                return Err(Error::from(WINCODEC_ERR_COMPONENTNOTFOUND));
            };
            if !OculaWicDecoder::is_supported_format(detected) {
                return Err(Error::from(WINCODEC_ERR_COMPONENTNOTFOUND));
            }
            if let Some(pinned) = self.expected_format {
                if detected != pinned {
                    return Err(Error::from(WINCODEC_ERR_WRONGSTATE));
                }
            }

            let bytes = read_istream_streaming(stream).map_err(|err| ocula_err_to_wic(&err))?;

            // Full-resolution decode for Windows Photos and WIC consumers with bounded timeout.
            let options = DecodeOptions {
                max_edge: None,
                prefer_thumbnail_fast_path: false,
            };
            let (format, frame) = ocula_decoders_image::decode_auto_with_timeout(
                bytes,
                options,
                DEFAULT_IMAGE_DECODE_TIMEOUT,
            )
            .map_err(|err| {
                debug_log(&format!("OculaWicDecoder::Initialize decode failed: {err}"));
                ocula_err_to_wic(&err)
            })?;

            if let Some(pinned) = self.expected_format {
                if format != pinned {
                    return Err(Error::from(WINCODEC_ERR_WRONGSTATE));
                }
            }

            let mut guard = self.state.lock().map_err(|_| Error::from(E_UNEXPECTED))?;
            *guard = Some(DecodedState {
                format,
                frame: Arc::new(frame),
            });
            Ok(())
        }));

        match outcome {
            Ok(res) => res,
            Err(_) => {
                debug_log("caught panic in OculaWicDecoder::Initialize");
                Err(Error::from(E_FAIL))
            }
        }
    }

    fn GetContainerFormat(&self) -> Result<GUID> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if let Some(pinned) = self.expected_format {
                return Ok(container_guid_for_format(pinned));
            }
            let guard = self.state.lock().map_err(|_| Error::from(E_UNEXPECTED))?;
            let state = guard
                .as_ref()
                .ok_or_else(|| Error::from(WINCODEC_ERR_WRONGSTATE))?;
            Ok(container_guid_for_format(state.format))
        }));

        match outcome {
            Ok(res) => res,
            Err(_) => {
                debug_log("caught panic in OculaWicDecoder::GetContainerFormat");
                Err(Error::from(E_FAIL))
            }
        }
    }

    fn GetDecoderInfo(&self) -> Result<IWICBitmapDecoderInfo> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let clsid = if let Some(pinned) = self.expected_format {
                clsid_for_format(pinned)
            } else if let Ok(guard) = self.state.lock() {
                guard
                    .as_ref()
                    .map(|s| clsid_for_format(s.format))
                    .unwrap_or(CLSID_OCULA_WIC_DECODER)
            } else {
                CLSID_OCULA_WIC_DECODER
            };

            // SAFETY: Queries WIC's in-proc imaging factory for registered component metadata.
            let factory: IWICImagingFactory =
                unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
                    .map_err(|_| Error::from(WINCODEC_ERR_COMPONENTNOTFOUND))?;
            // SAFETY: Looks up the component info for this decoder CLSID if registered in WIC.
            let info = unsafe { factory.CreateComponentInfo(&clsid) }
                .map_err(|_| Error::from(WINCODEC_ERR_COMPONENTNOTFOUND))?;
            info.cast::<IWICBitmapDecoderInfo>()
                .map_err(|_| Error::from(WINCODEC_ERR_COMPONENTNOTFOUND))
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaWicDecoder::GetDecoderInfo");
            Err(Error::from(E_FAIL))
        })
    }

    fn CopyPalette(&self, _pipalette: windows_core::Ref<IWICPalette>) -> Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            Err(Error::from(WINCODEC_ERR_PALETTEUNAVAILABLE))
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn GetMetadataQueryReader(&self) -> Result<IWICMetadataQueryReader> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            Err(Error::from(WINCODEC_ERR_UNSUPPORTEDOPERATION))
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn GetPreview(&self) -> Result<IWICBitmapSource> {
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
                debug_log("caught panic in OculaWicDecoder::GetColorContexts");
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

    fn GetFrameCount(&self) -> Result<u32> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let guard = self.state.lock().map_err(|_| Error::from(E_UNEXPECTED))?;
            if guard.is_some() {
                Ok(1)
            } else {
                Err(Error::from(WINCODEC_ERR_WRONGSTATE))
            }
        }));

        match outcome {
            Ok(res) => res,
            Err(_) => {
                debug_log("caught panic in OculaWicDecoder::GetFrameCount");
                Err(Error::from(E_FAIL))
            }
        }
    }

    fn GetFrame(&self, index: u32) -> Result<IWICBitmapFrameDecode> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let guard = self.state.lock().map_err(|_| Error::from(E_UNEXPECTED))?;
            let state = guard
                .as_ref()
                .ok_or_else(|| Error::from(WINCODEC_ERR_WRONGSTATE))?;
            if index != 0 {
                return Err(Error::from(WINCODEC_ERR_FRAMEMISSING));
            }
            let frame_obj: IWICBitmapFrameDecode =
                OculaWicFrame::new(Arc::clone(&state.frame)).into();
            Ok(frame_obj)
        }));

        match outcome {
            Ok(res) => res,
            Err(_) => {
                debug_log("caught panic in OculaWicDecoder::GetFrame");
                Err(Error::from(E_FAIL))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Shell::SHCreateMemStream;

    fn query_cap(bytes: &[u8]) -> u32 {
        let decoder: IWICBitmapDecoder = OculaWicDecoder::new(None).into();
        // SAFETY: `SHCreateMemStream` copies `bytes` into an OS-managed `IStream`.
        let stream = unsafe { SHCreateMemStream(Some(bytes)) }.expect("SHCreateMemStream failed");
        // SAFETY: Invokes `QueryCapability` on the local decoder with a valid `IStream`.
        unsafe { decoder.QueryCapability(&stream) }.expect("QueryCapability failed")
    }

    #[test]
    fn non_interference_rejects_plain_tiff_pdf_and_png() {
        // Plain TIFF (little-endian, single ImageWidth tag 0x0100 — no RAW/DNG/CFA tags).
        let mut plain_tiff = Vec::new();
        plain_tiff.extend_from_slice(b"II*\0");
        plain_tiff.extend_from_slice(&8u32.to_le_bytes());
        plain_tiff.extend_from_slice(&1u16.to_le_bytes());
        plain_tiff.extend_from_slice(&0x0100u16.to_le_bytes());
        plain_tiff.extend_from_slice(&4u16.to_le_bytes());
        plain_tiff.extend_from_slice(&1u32.to_le_bytes());
        plain_tiff.extend_from_slice(&16u32.to_le_bytes());
        plain_tiff.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(query_cap(&plain_tiff), 0);

        // Plain PDF (not Adobe Illustrator).
        let plain_pdf = b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog >>\nendobj\n";
        assert_eq!(query_cap(plain_pdf), 0);

        // Standard PNG.
        let png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x02\x00\x00\x00";
        assert_eq!(query_cap(png), 0);
    }
}
