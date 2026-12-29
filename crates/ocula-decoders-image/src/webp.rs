use std::io::Cursor;

use image_webp::WebPDecoder;
use ocula_core::{
    apply_orientation, parse_orientation, sniff_format, try_alloc_buffer, validate_dimensions,
    DecodeOptions, DecodedFrame, ExifOrientation, ImageDecoder, ImageFormat, ImageInfo, OculaError,
    Result,
};

/// Pure-Rust WebP decoder backed by `image-webp`.
#[derive(Debug, Default, Clone, Copy)]
pub struct WebpDecoder;

impl WebpDecoder {
    fn map_err(err: impl std::fmt::Display) -> OculaError {
        OculaError::DecodeFailed {
            format: "WebP",
            message: err.to_string(),
        }
    }

    fn read_orientation(decoder: &mut WebPDecoder<Cursor<&[u8]>>) -> ExifOrientation {
        decoder
            .exif_metadata()
            .ok()
            .flatten()
            .and_then(|bytes| parse_orientation(&bytes))
            .unwrap_or(ExifOrientation::Normal)
    }
}

impl ImageDecoder for WebpDecoder {
    fn format(&self) -> ImageFormat {
        ImageFormat::WebP
    }

    fn can_decode(&self, header: &[u8]) -> bool {
        sniff_format(header) == Some(ImageFormat::WebP)
    }

    fn probe(&self, data: &[u8]) -> Result<ImageInfo> {
        let mut decoder = WebPDecoder::new(Cursor::new(data)).map_err(Self::map_err)?;
        let (width, height) = decoder.dimensions();
        validate_dimensions(width, height)?;
        let has_alpha = decoder.has_alpha();
        let orientation = Self::read_orientation(&mut decoder);
        Ok(ImageInfo {
            format: ImageFormat::WebP,
            width,
            height,
            has_alpha,
            orientation,
        })
    }

    fn decode(&self, data: &[u8], _options: &DecodeOptions) -> Result<DecodedFrame> {
        let mut decoder = WebPDecoder::new(Cursor::new(data)).map_err(Self::map_err)?;
        let (width, height) = decoder.dimensions();
        validate_dimensions(width, height)?;

        let has_alpha = decoder.has_alpha();
        let orientation = Self::read_orientation(&mut decoder);
        let buf_len = decoder
            .output_buffer_size()
            .ok_or_else(|| Self::map_err("output buffer size overflow"))?;
        let mut buf = try_alloc_buffer(buf_len)?;

        decoder.read_image(&mut buf).map_err(Self::map_err)?;

        let frame = if has_alpha {
            DecodedFrame::from_rgba8(width, height, buf)?
        } else {
            DecodedFrame::from_rgb8(width, height, &buf)?
        };

        apply_orientation(frame, orientation)
    }
}
