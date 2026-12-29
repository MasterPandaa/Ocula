#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic
    )
)]

use std::panic::AssertUnwindSafe;

use ocula_core::{
    catch_panic, DecodeOptions, DecodedFrame, ImageDecoder, ImageFormat, ImageInfo,
    MediaCameraInfo, OculaError, Result,
};

#[cfg(feature = "format-ai")]
pub mod ai;
#[cfg(feature = "format-eps")]
pub mod eps;
#[cfg(any(feature = "format-heif", feature = "format-avif"))]
pub mod heif;
#[cfg(feature = "format-jxl")]
pub mod jxl;
#[cfg(feature = "format-psd")]
pub mod psd;
#[cfg(feature = "format-raw")]
pub mod raw;
#[cfg(feature = "format-svg")]
pub mod svg;
#[cfg(feature = "format-webp")]
pub mod webp;

#[cfg(feature = "format-ai")]
pub use ai::AiDecoder;
#[cfg(feature = "format-eps")]
pub use eps::EpsDecoder;
#[cfg(feature = "format-avif")]
pub use heif::AvifDecoder;
#[cfg(feature = "format-heif")]
pub use heif::HeifDecoder;
#[cfg(feature = "format-jxl")]
pub use jxl::JxlDecoder;
#[cfg(feature = "format-psd")]
pub use psd::PsdDecoder;
#[cfg(feature = "format-raw")]
pub use raw::RawDecoder;
#[cfg(feature = "format-svg")]
pub use svg::SvgDecoder;
#[cfg(feature = "format-webp")]
pub use webp::WebpDecoder;

const SNIFF_HEADER_LEN: usize = 65_536;

/// Registry dispatching image payloads to the matching compiled-in decoder.
pub struct DecoderRegistry {
    decoders: Vec<Box<dyn ImageDecoder>>,
}

impl Default for DecoderRegistry {
    fn default() -> Self {
        Self::with_defaults()
    }
}

impl DecoderRegistry {
    pub fn empty() -> Self {
        Self {
            decoders: Vec::new(),
        }
    }

    pub fn with_defaults() -> Self {
        let decoders: Vec<Box<dyn ImageDecoder>> = vec![
            #[cfg(feature = "format-webp")]
            Box::new(WebpDecoder),
            #[cfg(feature = "format-svg")]
            Box::new(SvgDecoder),
            #[cfg(feature = "format-jxl")]
            Box::new(JxlDecoder),
            #[cfg(feature = "format-psd")]
            Box::new(PsdDecoder),
            #[cfg(feature = "format-heif")]
            Box::new(HeifDecoder),
            #[cfg(feature = "format-avif")]
            Box::new(AvifDecoder),
            #[cfg(feature = "format-raw")]
            Box::new(RawDecoder),
            #[cfg(feature = "format-ai")]
            Box::new(AiDecoder),
            #[cfg(feature = "format-eps")]
            Box::new(EpsDecoder),
        ];
        Self { decoders }
    }

    pub fn register(&mut self, decoder: Box<dyn ImageDecoder>) {
        self.decoders.push(decoder);
    }

    pub fn find(&self, data: &[u8]) -> Option<&dyn ImageDecoder> {
        let header_len = data.len().min(SNIFF_HEADER_LEN);
        let header = data.get(..header_len)?;
        self.decoders
            .iter()
            .find(|decoder| decoder.can_decode(header))
            .map(|decoder| decoder.as_ref())
    }

    pub fn probe(&self, data: &[u8]) -> Result<ImageInfo> {
        let decoder = self.find(data).ok_or(OculaError::UnsupportedFormat)?;
        catch_panic(AssertUnwindSafe(|| decoder.probe(data)))
    }

    pub fn decode(
        &self,
        data: &[u8],
        options: &DecodeOptions,
    ) -> Result<(ImageFormat, DecodedFrame)> {
        let decoder = self.find(data).ok_or(OculaError::UnsupportedFormat)?;
        let format = decoder.format();
        let frame = catch_panic(AssertUnwindSafe(|| decoder.decode(data, options)))?;
        Ok((format, frame))
    }
}

/// Probes image metadata using the default compiled-in decoder registry.
pub fn probe_auto(data: &[u8]) -> Result<ImageInfo> {
    DecoderRegistry::with_defaults().probe(data)
}

/// Probes image metadata on the global bounded worker pool with a hard `timeout`.
pub fn probe_auto_with_timeout(data: Vec<u8>, timeout: std::time::Duration) -> Result<ImageInfo> {
    ocula_core::run_with_timeout(timeout, move || probe_auto(&data))
}

/// Decodes image bytes using the default compiled-in decoder registry.
pub fn decode_auto(data: &[u8], options: &DecodeOptions) -> Result<(ImageFormat, DecodedFrame)> {
    DecoderRegistry::with_defaults().decode(data, options)
}

/// Decodes image bytes on the global bounded worker pool with a hard `timeout`.
pub fn decode_auto_with_timeout(
    data: Vec<u8>,
    options: DecodeOptions,
    timeout: std::time::Duration,
) -> Result<(ImageFormat, DecodedFrame)> {
    ocula_core::run_with_timeout(timeout, move || decode_auto(&data, &options))
}

/// Extracts optional camera make/model metadata (currently populated for RAW files).
pub fn probe_camera_info(data: &[u8]) -> Option<MediaCameraInfo> {
    #[cfg(feature = "format-raw")]
    {
        if ocula_core::sniff_format(data.get(..data.len().min(SNIFF_HEADER_LEN))?)
            == Some(ImageFormat::Raw)
        {
            return catch_panic(AssertUnwindSafe(|| {
                Ok(raw::RawDecoder::probe_camera_info(data))
            }))
            .ok()
            .flatten();
        }
    }
    let _ = data;
    None
}
