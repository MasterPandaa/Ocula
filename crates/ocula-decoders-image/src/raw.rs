use image::DynamicImage;
use ocula_core::{
    apply_orientation, sniff_format, validate_dimensions, DecodeOptions, DecodedFrame,
    ExifOrientation, ImageDecoder, ImageFormat, ImageInfo, MediaCameraInfo, OculaError, Result,
};
use rawler::decoders::RawDecodeParams;
use rawler::imgop::develop::RawDevelop;
use rawler::rawsource::RawSource;
use rawler::Orientation;

/// Pure-Rust camera RAW decoder backed by `rawler` with embedded-preview fast-path.
#[derive(Debug, Default, Clone, Copy)]
pub struct RawDecoder;

impl RawDecoder {
    pub fn probe_camera_info(data: &[u8]) -> Option<MediaCameraInfo> {
        let source = RawSource::new_from_slice(data);
        let decoder = rawler::get_decoder(&source).ok()?;
        let meta = decoder
            .raw_metadata(&source, &RawDecodeParams::default())
            .ok()?;
        let make = (!meta.make.trim().is_empty()).then(|| meta.make.trim().to_string());
        let model = (!meta.model.trim().is_empty()).then(|| meta.model.trim().to_string());
        if make.is_none() && model.is_none() {
            return None;
        }
        Some(MediaCameraInfo { make, model })
    }

    fn map_err(err: impl std::fmt::Display) -> OculaError {
        OculaError::DecodeFailed {
            format: "RAW",
            message: err.to_string(),
        }
    }

    const fn map_orientation(orientation: Orientation) -> ExifOrientation {
        match orientation {
            Orientation::Normal | Orientation::Unknown => ExifOrientation::Normal,
            Orientation::HorizontalFlip => ExifOrientation::FlipHorizontal,
            Orientation::Rotate180 => ExifOrientation::Rotate180,
            Orientation::VerticalFlip => ExifOrientation::FlipVertical,
            Orientation::Transpose => ExifOrientation::Transpose,
            Orientation::Rotate90 => ExifOrientation::Rotate90,
            Orientation::Transverse => ExifOrientation::Transverse,
            Orientation::Rotate270 => ExifOrientation::Rotate270,
        }
    }

    fn dynamic_image_to_frame(
        img: DynamicImage,
        orientation: ExifOrientation,
    ) -> Result<DecodedFrame> {
        let width = img.width();
        let height = img.height();
        validate_dimensions(width, height)?;
        let rgba = img.to_rgba8().into_raw();
        let frame = DecodedFrame::from_rgba8(width, height, rgba)?;
        apply_orientation(frame, orientation)
    }

    fn try_embedded_preview(
        decoder: &dyn rawler::decoders::Decoder,
        source: &RawSource,
        params: &RawDecodeParams,
        max_edge: Option<u32>,
    ) -> Option<DynamicImage> {
        let prefer_small = max_edge.is_some_and(|edge| edge <= 256);
        let candidates = if prefer_small {
            [
                decoder.thumbnail_image(source, params),
                decoder.preview_image(source, params),
                decoder.full_image(source, params),
            ]
        } else {
            [
                decoder.preview_image(source, params),
                decoder.full_image(source, params),
                decoder.thumbnail_image(source, params),
            ]
        };

        for candidate in candidates {
            if let Ok(Some(img)) = candidate {
                return Some(img);
            }
        }
        None
    }
}

impl ImageDecoder for RawDecoder {
    fn format(&self) -> ImageFormat {
        ImageFormat::Raw
    }

    fn can_decode(&self, header: &[u8]) -> bool {
        sniff_format(header) == Some(ImageFormat::Raw)
    }

    fn probe(&self, data: &[u8]) -> Result<ImageInfo> {
        let source = RawSource::new_from_slice(data);
        let decoder = rawler::get_decoder(&source).map_err(Self::map_err)?;
        let raw = decoder
            .raw_image(&source, &RawDecodeParams::default(), true)
            .map_err(Self::map_err)?;
        let width = u32::try_from(raw.width).map_err(|_| Self::map_err("RAW width exceeds u32"))?;
        let height =
            u32::try_from(raw.height).map_err(|_| Self::map_err("RAW height exceeds u32"))?;
        validate_dimensions(width, height)?;
        Ok(ImageInfo {
            format: ImageFormat::Raw,
            width,
            height,
            has_alpha: false,
            orientation: Self::map_orientation(raw.orientation),
        })
    }

    fn decode(&self, data: &[u8], options: &DecodeOptions) -> Result<DecodedFrame> {
        let source = RawSource::new_from_slice(data);
        let decoder = rawler::get_decoder(&source).map_err(Self::map_err)?;
        let params = RawDecodeParams::default();

        let orientation = decoder
            .raw_metadata(&source, &params)
            .map(|meta| {
                Self::map_orientation(
                    meta.exif
                        .orientation
                        .map_or(Orientation::Normal, Orientation::from_u16),
                )
            })
            .unwrap_or(ExifOrientation::Normal);

        if options.prefer_thumbnail_fast_path {
            if let Some(preview) =
                Self::try_embedded_preview(decoder.as_ref(), &source, &params, options.max_edge)
            {
                return Self::dynamic_image_to_frame(preview, orientation);
            }
        }

        // Validate RAW dimensions using a dummy/header-only parse before allocating full CFA data.
        let header_probe = decoder
            .raw_image(&source, &params, true)
            .map_err(Self::map_err)?;
        let probe_w = u32::try_from(header_probe.width)
            .map_err(|_| Self::map_err("RAW width exceeds u32"))?;
        let probe_h = u32::try_from(header_probe.height)
            .map_err(|_| Self::map_err("RAW height exceeds u32"))?;
        validate_dimensions(probe_w, probe_h)?;

        let raw = decoder
            .raw_image(&source, &params, false)
            .map_err(Self::map_err)?;
        let raw_w = u32::try_from(raw.width).map_err(|_| Self::map_err("RAW width exceeds u32"))?;
        let raw_h =
            u32::try_from(raw.height).map_err(|_| Self::map_err("RAW height exceeds u32"))?;
        validate_dimensions(raw_w, raw_h)?;
        let raw_orientation = Self::map_orientation(raw.orientation);

        let developed = RawDevelop::default()
            .develop_intermediate(&raw)
            .map_err(Self::map_err)?;
        let dynamic = developed
            .to_dynamic_image()
            .ok_or_else(|| Self::map_err("failed to materialize developed RAW image"))?;

        Self::dynamic_image_to_frame(dynamic, raw_orientation)
    }
}
