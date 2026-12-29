use std::sync::Arc;

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{render, PixmapSettings, RenderCache, RenderSettings};
use ocula_core::{
    sniff_format, try_alloc_buffer, validate_dimensions, DecodeOptions, DecodedFrame,
    ExifOrientation, ImageDecoder, ImageFormat, ImageInfo, OculaError, Result, MAX_BUFFER_BYTES,
};

/// Pure-Rust Adobe Illustrator decoder backed by `hayro` (PDF-compatible stream).
#[derive(Debug, Default, Clone, Copy)]
pub struct AiDecoder;

impl AiDecoder {
    fn map_err(err: impl std::fmt::Display) -> OculaError {
        OculaError::DecodeFailed {
            format: "Adobe Illustrator",
            message: err.to_string(),
        }
    }

    fn target_scale_and_dims(
        src_w: f32,
        src_h: f32,
        max_edge: Option<u32>,
    ) -> Result<(u32, u32, f32, f32)> {
        if !src_w.is_finite() || !src_h.is_finite() || src_w <= 0.0 || src_h <= 0.0 {
            return Err(OculaError::ZeroDimensions {
                width: 0,
                height: 0,
            });
        }

        let max_supported = f32::from(u16::MAX).min(ocula_core::MAX_DIMENSION as f32);
        let max_src = src_w.max(src_h);
        let mut scale = if let Some(limit) = max_edge {
            if limit == 0 {
                return Err(OculaError::ZeroDimensions {
                    width: 0,
                    height: 0,
                });
            }
            if max_src > limit as f32 {
                limit as f32 / max_src
            } else {
                1.0
            }
        } else {
            1.0
        };

        if max_src * scale > max_supported {
            scale = max_supported / max_src;
        }

        let dst_w = (src_w * scale).round().max(1.0) as u32;
        let dst_h = (src_h * scale).round().max(1.0) as u32;
        validate_dimensions(dst_w, dst_h)?;
        Ok((dst_w, dst_h, dst_w as f32 / src_w, dst_h as f32 / src_h))
    }

    fn parse_pdf(data: &[u8]) -> Result<Pdf> {
        if !data.starts_with(b"%PDF-") {
            return Err(OculaError::DecodeFailed {
                format: "Adobe Illustrator",
                message: "AI file was saved without PDF compatibility".to_string(),
            });
        }
        if data.len() > MAX_BUFFER_BYTES {
            return Err(OculaError::MemoryLimitExceeded {
                requested_bytes: data.len() as u64,
                max_bytes: MAX_BUFFER_BYTES as u64,
            });
        }
        let mut owned = try_alloc_buffer(data.len())?;
        owned.copy_from_slice(data);
        Pdf::new(Arc::new(owned)).map_err(|err| Self::map_err(format!("{err:?}")))
    }
}

impl ImageDecoder for AiDecoder {
    fn format(&self) -> ImageFormat {
        ImageFormat::Ai
    }

    fn can_decode(&self, header: &[u8]) -> bool {
        sniff_format(header) == Some(ImageFormat::Ai)
    }

    fn probe(&self, data: &[u8]) -> Result<ImageInfo> {
        let pdf = Self::parse_pdf(data)?;
        let page = pdf
            .pages()
            .first()
            .ok_or_else(|| Self::map_err("AI PDF stream contains no pages"))?;
        let (src_w, src_h) = page.render_dimensions();
        let (width, height, _, _) = Self::target_scale_and_dims(src_w, src_h, None)?;
        Ok(ImageInfo {
            format: ImageFormat::Ai,
            width,
            height,
            has_alpha: false,
            orientation: ExifOrientation::Normal,
        })
    }

    fn decode(&self, data: &[u8], options: &DecodeOptions) -> Result<DecodedFrame> {
        let pdf = Self::parse_pdf(data)?;
        let page = pdf
            .pages()
            .first()
            .ok_or_else(|| Self::map_err("AI PDF stream contains no pages"))?;
        let (src_w, src_h) = page.render_dimensions();
        let (_dst_w, _dst_h, x_scale, y_scale) =
            Self::target_scale_and_dims(src_w, src_h, options.max_edge)?;

        let cache = RenderCache::new();
        let pixmap = render(
            page,
            &cache,
            &InterpreterSettings::default(),
            &RenderSettings::default(),
            &PixmapSettings {
                x_scale,
                y_scale,
                bg_color: WHITE,
            },
        );

        let w = u32::from(pixmap.width());
        let h = u32::from(pixmap.height());
        validate_dimensions(w, h)?;
        DecodedFrame::from_premultiplied_rgba8(w, h, pixmap.data_as_u8_slice())
    }
}
