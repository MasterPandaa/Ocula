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

pub mod decoder;
pub mod error;
pub mod exif;
pub mod format;
pub mod frame;
pub mod guard;
pub mod limits;
pub mod timeout;
pub mod video;

pub use decoder::{DecodeOptions, ImageDecoder, ImageInfo};
pub use error::{OculaError, Result};
pub use exif::{apply_orientation, parse_orientation, ExifOrientation};
pub use format::{sniff_format, sniff_video_container, ImageFormat};
pub use frame::{DecodedFrame, PixelFormat};
pub use guard::catch_panic;
pub use limits::{
    read_bounded, try_alloc_buffer, validate_dimensions, validate_dimensions_with_bpp,
    BGRA8_BYTES_PER_PIXEL, MAX_BUFFER_BYTES, MAX_DIMENSION,
};
pub use timeout::{
    active_decode_workers, decode_with_timeout, global_decode_pool, run_with_timeout,
    BoundedDecodePool, DEFAULT_IMAGE_DECODE_TIMEOUT, DEFAULT_IMAGE_THUMBNAIL_TIMEOUT,
    DEFAULT_VIDEO_OPEN_TIMEOUT, DEFAULT_VIDEO_THUMBNAIL_TIMEOUT, MAX_DECODE_WORKERS,
};
pub use video::{
    CompressedVideoPacket, DemuxedVideoStream, MediaCameraInfo, Nv12Frame, VideoCodec,
    VideoDecoder, VideoMetadata, VideoThumbnailOptions,
};
