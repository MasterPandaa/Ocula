use std::io::Cursor;

use jxl_oxide::JxlImage;
use ocula_core::{
    sniff_format, try_alloc_buffer, validate_dimensions, DecodeOptions, DecodedFrame,
    ExifOrientation, ImageDecoder, ImageFormat, ImageInfo, OculaError, Result,
};

/// Pure-Rust JPEG XL decoder backed by `jxl-oxide`.
#[derive(Debug, Default, Clone, Copy)]
pub struct JxlDecoder;

impl JxlDecoder {
    fn map_err(err: impl std::fmt::Display) -> OculaError {
        OculaError::DecodeFailed {
            format: "JPEG XL",
            message: err.to_string(),
        }
    }

    fn float_to_u8(sample: f32) -> u8 {
        if !sample.is_finite() {
            return 0;
        }
        (sample.clamp(0.0, 1.0) * 255.0).round() as u8
    }
}

impl ImageDecoder for JxlDecoder {
    fn format(&self) -> ImageFormat {
        ImageFormat::Jxl
    }

    fn can_decode(&self, header: &[u8]) -> bool {
        sniff_format(header) == Some(ImageFormat::Jxl)
    }

    fn probe(&self, data: &[u8]) -> Result<ImageInfo> {
        let image = JxlImage::builder()
            .read(Cursor::new(data))
            .map_err(Self::map_err)?;
        let width = image.width();
        let height = image.height();
        validate_dimensions(width, height)?;
        let has_alpha = image
            .image_header()
            .metadata
            .ec_info
            .iter()
            .any(|ec| ec.is_alpha());
        Ok(ImageInfo {
            format: ImageFormat::Jxl,
            width,
            height,
            has_alpha,
            orientation: ExifOrientation::Normal,
        })
    }

    fn decode(&self, data: &[u8], _options: &DecodeOptions) -> Result<DecodedFrame> {
        let image = JxlImage::builder()
            .read(Cursor::new(data))
            .map_err(Self::map_err)?;
        let width = image.width();
        let height = image.height();
        validate_dimensions(width, height)?;

        let render = image.render_frame(0).map_err(Self::map_err)?;
        let fb = render.image_all_channels();
        let fb_w =
            u32::try_from(fb.width()).map_err(|_| Self::map_err("rendered width exceeds u32"))?;
        let fb_h =
            u32::try_from(fb.height()).map_err(|_| Self::map_err("rendered height exceeds u32"))?;
        let bgra_len = validate_dimensions(fb_w, fb_h)?;
        let channels = fb.channels();
        if channels == 0 {
            return Err(Self::map_err("rendered frame has zero channels"));
        }

        let src = fb.buf();
        let mut bgra = try_alloc_buffer(bgra_len)?;
        for (px_src, [out_b, out_g, out_r, out_a]) in
            src.chunks_exact(channels).zip(bgra.as_chunks_mut::<4>().0)
        {
            let (r, g, b, a) = match px_src {
                [gray] => (*gray, *gray, *gray, 1.0),
                [gray, alpha] => (*gray, *gray, *gray, *alpha),
                [r, g, b] => (*r, *g, *b, 1.0),
                [r, g, b, a, ..] => (*r, *g, *b, *a),
                [] => (0.0, 0.0, 0.0, 1.0),
            };
            *out_b = Self::float_to_u8(b);
            *out_g = Self::float_to_u8(g);
            *out_r = Self::float_to_u8(r);
            *out_a = Self::float_to_u8(a);
        }

        DecodedFrame::new_bgra8(fb_w, fb_h, bgra)
    }
}
