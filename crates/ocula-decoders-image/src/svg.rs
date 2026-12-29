use std::sync::{Arc, OnceLock};

use ocula_core::{
    sniff_format, validate_dimensions, DecodeOptions, DecodedFrame, ExifOrientation, ImageDecoder,
    ImageFormat, ImageInfo, OculaError, Result,
};
use resvg::{tiny_skia, usvg};

static SYSTEM_FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();

/// Pure-Rust SVG decoder backed by `resvg`, `usvg`, and `tiny-skia`.
#[derive(Debug, Default, Clone, Copy)]
pub struct SvgDecoder;

impl SvgDecoder {
    fn map_err(err: impl std::fmt::Display) -> OculaError {
        OculaError::DecodeFailed {
            format: "SVG",
            message: err.to_string(),
        }
    }

    fn contains_text_elements(data: &[u8]) -> bool {
        contains_ascii_ci(data, b"<text") || contains_ascii_ci(data, b"<tspan")
    }

    fn build_options(data: &[u8]) -> usvg::Options<'static> {
        let mut opt = usvg::Options {
            // Security (F-16): forbid resolving local filesystem paths and external URLs
            // from SVG `<image href="...">` references; allow only inline `data:` URLs.
            resources_dir: None,
            image_href_resolver: usvg::ImageHrefResolver {
                resolve_data: usvg::ImageHrefResolver::default_data_resolver(),
                resolve_string: Box::new(|_href, _opts| None),
            },
            ..usvg::Options::default()
        };
        if Self::contains_text_elements(data) {
            let db = SYSTEM_FONTS.get_or_init(|| {
                let mut fontdb = usvg::fontdb::Database::new();
                fontdb.load_system_fonts();
                Arc::new(fontdb)
            });
            opt.fontdb = Arc::clone(db);
        }
        opt
    }

    fn target_dimensions(tree: &usvg::Tree, max_edge: Option<u32>) -> Result<(u32, u32, f32, f32)> {
        let size = tree.size();
        let src_w = size.width();
        let src_h = size.height();
        if !src_w.is_finite() || !src_h.is_finite() || src_w <= 0.0 || src_h <= 0.0 {
            return Err(OculaError::ZeroDimensions {
                width: 0,
                height: 0,
            });
        }

        let (dst_w, dst_h) = if let Some(limit) = max_edge {
            if limit == 0 {
                return Err(OculaError::ZeroDimensions {
                    width: 0,
                    height: 0,
                });
            }
            let max_src = src_w.max(src_h);
            let scale = if max_src > limit as f32 {
                limit as f32 / max_src
            } else {
                1.0
            };
            let w = (src_w * scale).round().max(1.0);
            let h = (src_h * scale).round().max(1.0);
            (to_u32_checked(w)?, to_u32_checked(h)?)
        } else {
            (
                to_u32_checked(src_w.round().max(1.0))?,
                to_u32_checked(src_h.round().max(1.0))?,
            )
        };

        validate_dimensions(dst_w, dst_h)?;
        let scale_x = dst_w as f32 / src_w;
        let scale_y = dst_h as f32 / src_h;
        Ok((dst_w, dst_h, scale_x, scale_y))
    }
}

fn to_u32_checked(val: f32) -> Result<u32> {
    if !val.is_finite() || val < 1.0 || val > u32::MAX as f32 {
        return Err(OculaError::DimensionsExceeded {
            width: u32::MAX,
            height: 1,
            max_dimension: ocula_core::MAX_DIMENSION,
        });
    }
    Ok(val as u32)
}

fn contains_ascii_ci(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || needle.len() > haystack.len() {
        return false;
    }
    haystack
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle))
}

impl ImageDecoder for SvgDecoder {
    fn format(&self) -> ImageFormat {
        ImageFormat::Svg
    }

    fn can_decode(&self, header: &[u8]) -> bool {
        sniff_format(header) == Some(ImageFormat::Svg)
    }

    fn probe(&self, data: &[u8]) -> Result<ImageInfo> {
        let opt = Self::build_options(data);
        let tree = usvg::Tree::from_data(data, &opt).map_err(Self::map_err)?;
        let (width, height, _, _) = Self::target_dimensions(&tree, None)?;
        Ok(ImageInfo {
            format: ImageFormat::Svg,
            width,
            height,
            has_alpha: true,
            orientation: ExifOrientation::Normal,
        })
    }

    fn decode(&self, data: &[u8], options: &DecodeOptions) -> Result<DecodedFrame> {
        let opt = Self::build_options(data);
        let tree = usvg::Tree::from_data(data, &opt).map_err(Self::map_err)?;
        let (width, height, scale_x, scale_y) = Self::target_dimensions(&tree, options.max_edge)?;

        let mut pixmap = tiny_skia::Pixmap::new(width, height)
            .ok_or_else(|| Self::map_err("failed to allocate rendering pixmap"))?;

        let transform = tiny_skia::Transform::from_scale(scale_x, scale_y);
        resvg::render(&tree, transform, &mut pixmap.as_mut());

        DecodedFrame::from_premultiplied_rgba8(width, height, pixmap.data())
    }
}
