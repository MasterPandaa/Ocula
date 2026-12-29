use crate::error::Result;
use crate::exif::ExifOrientation;
use crate::format::ImageFormat;
use crate::frame::DecodedFrame;

/// Options controlling how decoders produce output frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DecodeOptions {
    /// Optional target maximum edge length in pixels (hint for scalable/fast-path decoders).
    pub max_edge: Option<u32>,
    /// Prefer embedded/composite preview streams when available.
    pub prefer_thumbnail_fast_path: bool,
}

/// Lightweight image metadata extracted from headers without full pixel decode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageInfo {
    pub format: ImageFormat,
    pub width: u32,
    pub height: u32,
    pub has_alpha: bool,
    pub orientation: ExifOrientation,
}

/// Common interface implemented by all Ocula image decoders.
pub trait ImageDecoder: Send + Sync {
    fn format(&self) -> ImageFormat;

    fn can_decode(&self, header: &[u8]) -> bool;

    fn probe(&self, data: &[u8]) -> Result<ImageInfo>;

    fn decode(&self, data: &[u8], options: &DecodeOptions) -> Result<DecodedFrame>;
}
