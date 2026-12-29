use ocula_core::{
    sniff_format, validate_dimensions, DecodeOptions, DecodedFrame, ExifOrientation, ImageDecoder,
    ImageFormat, ImageInfo, OculaError, Result, MAX_BUFFER_BYTES,
};

fn build_options() -> heifer::Options {
    heifer::Options::new()
        .with_max_pixels((MAX_BUFFER_BYTES / 4) as u64)
        .with_max_memory_bytes(MAX_BUFFER_BYTES as u64)
        .with_fallback_to_coded_color(true)
}

fn map_err(format: &'static str, err: heifer::Error) -> OculaError {
    match err {
        heifer::Error::LimitExceeded(_) => OculaError::MemoryLimitExceeded {
            requested_bytes: (MAX_BUFFER_BYTES as u64).saturating_add(1),
            max_bytes: MAX_BUFFER_BYTES as u64,
        },
        other => OculaError::DecodeFailed {
            format,
            message: other.to_string(),
        },
    }
}

fn probe_heif(data: &[u8], format: ImageFormat) -> Result<ImageInfo> {
    let info = heifer::read_info(data).map_err(|err| map_err(format.name(), err))?;
    validate_dimensions(info.width, info.height)?;
    Ok(ImageInfo {
        format,
        width: info.width,
        height: info.height,
        has_alpha: info.has_alpha,
        // heifer applies ISOBMFF irot/imir transforms during decode.
        orientation: ExifOrientation::Normal,
    })
}

fn decode_heif(data: &[u8], options: &DecodeOptions, format: ImageFormat) -> Result<DecodedFrame> {
    let info = heifer::read_info(data).map_err(|err| map_err(format.name(), err))?;
    validate_dimensions(info.width, info.height)?;

    let opts = build_options();
    let img = if options.prefer_thumbnail_fast_path {
        match heifer::decode_thumbnail_srgb_rgba8(data, &opts) {
            Ok(Some(thumb)) => thumb,
            _ => {
                heifer::decode_srgb_rgba8(data, &opts).map_err(|err| map_err(format.name(), err))?
            }
        }
    } else {
        heifer::decode_srgb_rgba8(data, &opts).map_err(|err| map_err(format.name(), err))?
    };

    validate_dimensions(img.width, img.height)?;
    DecodedFrame::from_rgba8(img.width, img.height, img.data)
}

/// Pure-Rust HEIC/HEIF decoder backed by `heifer` (`heic` feature).
#[cfg(feature = "format-heif")]
#[derive(Debug, Default, Clone, Copy)]
pub struct HeifDecoder;

#[cfg(feature = "format-heif")]
impl ImageDecoder for HeifDecoder {
    fn format(&self) -> ImageFormat {
        ImageFormat::Heif
    }

    fn can_decode(&self, header: &[u8]) -> bool {
        sniff_format(header) == Some(ImageFormat::Heif)
    }

    fn probe(&self, data: &[u8]) -> Result<ImageInfo> {
        probe_heif(data, ImageFormat::Heif)
    }

    fn decode(&self, data: &[u8], options: &DecodeOptions) -> Result<DecodedFrame> {
        decode_heif(data, options, ImageFormat::Heif)
    }
}

/// Pure-Rust AVIF decoder backed by `heifer` (`avif` feature).
#[cfg(feature = "format-avif")]
#[derive(Debug, Default, Clone, Copy)]
pub struct AvifDecoder;

#[cfg(feature = "format-avif")]
impl ImageDecoder for AvifDecoder {
    fn format(&self) -> ImageFormat {
        ImageFormat::Avif
    }

    fn can_decode(&self, header: &[u8]) -> bool {
        sniff_format(header) == Some(ImageFormat::Avif)
    }

    fn probe(&self, data: &[u8]) -> Result<ImageInfo> {
        probe_heif(data, ImageFormat::Avif)
    }

    fn decode(&self, data: &[u8], options: &DecodeOptions) -> Result<DecodedFrame> {
        decode_heif(data, options, ImageFormat::Avif)
    }
}
