use crate::error::Result;
use crate::frame::DecodedFrame;

/// Video codec categories supported by Ocula.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VideoCodec {
    Hevc,
    Av1,
    Vp9,
    Mpeg2,
    H264,
    Flv1,
    Vp6,
    ProRes,
    Dnxhd,
    RealVideo,
    Theora,
    Other,
}

impl VideoCodec {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Hevc => "HEVC",
            Self::Av1 => "AV1",
            Self::Vp9 => "VP9",
            Self::Mpeg2 => "MPEG-2",
            Self::H264 => "H.264",
            Self::Flv1 => "FLV1",
            Self::Vp6 => "VP6",
            Self::ProRes => "ProRes",
            Self::Dnxhd => "DNxHD/DNxHR",
            Self::RealVideo => "RealVideo",
            Self::Theora => "Theora",
            Self::Other => "Unknown",
        }
    }
}

/// Probed video stream metadata extracted without full playback decoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoMetadata {
    pub width: u32,
    pub height: u32,
    pub duration_us: Option<u64>,
    pub frame_rate_num: u32,
    pub frame_rate_den: u32,
    pub bit_rate: Option<u64>,
    pub codec: VideoCodec,
    pub codec_name: String,
    pub container_name: String,
}

impl VideoMetadata {
    /// Returns duration in Windows `PKEY_Media_Duration` units (100-nanosecond ticks).
    pub fn duration_100ns(&self) -> Option<u64> {
        self.duration_us.and_then(|us| us.checked_mul(10))
    }

    /// Returns frame rate in Windows `PKEY_Video_FrameRate` units (frames per 1000 seconds).
    pub fn frame_rate_millihz(&self) -> Option<u32> {
        if self.frame_rate_num == 0 || self.frame_rate_den == 0 {
            return None;
        }
        let num = u64::from(self.frame_rate_num).checked_mul(1000)?;
        let den = u64::from(self.frame_rate_den);
        let rate = num / den;
        u32::try_from(rate).ok()
    }
}

/// Options controlling video keyframe thumbnail extraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoThumbnailOptions {
    /// Optional target maximum edge length in pixels.
    pub max_edge: Option<u32>,
    /// Target seek position as a percentage of duration (0..=100; capped internally to avoid long seeks).
    pub seek_percent: u8,
}

impl Default for VideoThumbnailOptions {
    fn default() -> Self {
        Self {
            max_edge: None,
            seek_percent: 10,
        }
    }
}

/// Common interface implemented by Ocula video decoders.
pub trait VideoDecoder: Send + Sync {
    fn probe(&self, data: &[u8]) -> Result<VideoMetadata>;

    fn decode_thumbnail(
        &self,
        data: &[u8],
        options: &VideoThumbnailOptions,
    ) -> Result<DecodedFrame>;
}

/// Decoded NV12 (YUV 4:2:0 semi-planar) video frame for Media Foundation output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Nv12Frame {
    width: u32,
    height: u32,
    pts_100ns: i64,
    duration_100ns: i64,
    is_keyframe: bool,
    hw_accelerated: bool,
    data: Vec<u8>,
}

impl Nv12Frame {
    /// Validates NV12 dimensions, buffer limits, and exact byte length (`width * height * 3 / 2`).
    pub fn new(
        width: u32,
        height: u32,
        pts_100ns: i64,
        duration_100ns: i64,
        is_keyframe: bool,
        hw_accelerated: bool,
        data: Vec<u8>,
    ) -> Result<Self> {
        use crate::error::OculaError;
        use crate::limits::{MAX_BUFFER_BYTES, MAX_DIMENSION};

        if width == 0 || height == 0 {
            return Err(OculaError::ZeroDimensions { width, height });
        }
        if width > MAX_DIMENSION || height > MAX_DIMENSION {
            return Err(OculaError::DimensionsExceeded {
                width,
                height,
                max_dimension: MAX_DIMENSION,
            });
        }
        if width < 2 || height < 2 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
            return Err(OculaError::InvalidData(format!(
                "NV12 dimensions must be even and >= 2, got {width}x{height}"
            )));
        }

        let pixels = u64::from(width).checked_mul(u64::from(height)).ok_or(
            OculaError::MemoryLimitExceeded {
                requested_bytes: u64::MAX,
                max_bytes: MAX_BUFFER_BYTES as u64,
            },
        )?;
        let expected_u64 =
            pixels
                .checked_mul(3)
                .map(|v| v / 2)
                .ok_or(OculaError::MemoryLimitExceeded {
                    requested_bytes: u64::MAX,
                    max_bytes: MAX_BUFFER_BYTES as u64,
                })?;
        if expected_u64 > MAX_BUFFER_BYTES as u64 {
            return Err(OculaError::MemoryLimitExceeded {
                requested_bytes: expected_u64,
                max_bytes: MAX_BUFFER_BYTES as u64,
            });
        }
        let expected =
            usize::try_from(expected_u64).map_err(|_| OculaError::MemoryLimitExceeded {
                requested_bytes: expected_u64,
                max_bytes: MAX_BUFFER_BYTES as u64,
            })?;
        if data.len() != expected {
            return Err(OculaError::InvalidData(format!(
                "NV12 buffer length mismatch: expected {expected} bytes for {width}x{height}, got {}",
                data.len()
            )));
        }

        Ok(Self {
            width,
            height,
            pts_100ns,
            duration_100ns,
            is_keyframe,
            hw_accelerated,
            data,
        })
    }

    pub const fn width(&self) -> u32 {
        self.width
    }

    pub const fn height(&self) -> u32 {
        self.height
    }

    pub const fn pts_100ns(&self) -> i64 {
        self.pts_100ns
    }

    pub const fn duration_100ns(&self) -> i64 {
        self.duration_100ns
    }

    pub const fn is_keyframe(&self) -> bool {
        self.is_keyframe
    }

    pub const fn hw_accelerated(&self) -> bool {
        self.hw_accelerated
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.data
    }

    pub fn byte_len(&self) -> usize {
        self.data.len()
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.data
    }
}

/// Demuxed compressed video packet carrying presentation timestamps in 100-ns units.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompressedVideoPacket {
    pub data: Vec<u8>,
    pub pts_100ns: i64,
    pub duration_100ns: i64,
    pub is_keyframe: bool,
}

/// Demuxed video stream payload used to feed packet-level decoders (`IMFTransform`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DemuxedVideoStream {
    pub metadata: VideoMetadata,
    pub extradata: Vec<u8>,
    pub packets: Vec<CompressedVideoPacket>,
}

/// Optional camera identification metadata extracted from image headers (e.g., RAW).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MediaCameraInfo {
    pub make: Option<String>,
    pub model: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_duration_and_framerate_for_windows_shell() {
        let meta = VideoMetadata {
            width: 1920,
            height: 1080,
            duration_us: Some(2_500_000),
            frame_rate_num: 30000,
            frame_rate_den: 1001,
            bit_rate: Some(5_000_000),
            codec: VideoCodec::Hevc,
            codec_name: "hevc".to_string(),
            container_name: "mov,mp4".to_string(),
        };
        assert_eq!(meta.duration_100ns(), Some(25_000_000));
        assert_eq!(meta.frame_rate_millihz(), Some(29_970));
        assert_eq!(meta.codec.name(), "HEVC");
    }

    #[test]
    fn handles_zero_framerate_and_missing_duration() {
        let meta = VideoMetadata {
            width: 64,
            height: 64,
            duration_us: None,
            frame_rate_num: 0,
            frame_rate_den: 0,
            bit_rate: None,
            codec: VideoCodec::Vp9,
            codec_name: "vp9".to_string(),
            container_name: "webm".to_string(),
        };
        assert_eq!(meta.duration_100ns(), None);
        assert_eq!(meta.frame_rate_millihz(), None);
    }

    #[test]
    fn validates_nv12_frame_dimensions_and_length() {
        let valid = Nv12Frame::new(
            64,
            64,
            1000,
            333_333,
            true,
            false,
            vec![0u8; 64 * 64 * 3 / 2],
        );
        assert!(valid.is_ok());
        let frame = valid.unwrap();
        assert_eq!((frame.width(), frame.height()), (64, 64));
        assert_eq!(frame.byte_len(), 6144);
        assert!(frame.is_keyframe());
        assert!(!frame.hw_accelerated());

        assert!(Nv12Frame::new(0, 64, 0, 0, false, false, Vec::new()).is_err());
        assert!(Nv12Frame::new(63, 64, 0, 0, false, false, vec![0u8; 63 * 64 * 3 / 2]).is_err());
        assert!(Nv12Frame::new(64, 64, 0, 0, false, false, vec![0u8; 10]).is_err());
        assert!(
            Nv12Frame::new(crate::MAX_DIMENSION + 2, 2, 0, 0, false, false, Vec::new()).is_err()
        );
    }
}
