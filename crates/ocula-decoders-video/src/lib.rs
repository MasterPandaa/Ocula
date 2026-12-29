#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic
    )
)]

mod ffi;

use std::panic::AssertUnwindSafe;
use std::time::Duration;

use ocula_core::{
    catch_panic, DecodedFrame, Result, VideoDecoder, VideoMetadata, VideoThumbnailOptions,
};

pub use ffi::{
    allowed_codec_mask, verify_lgpl_license, PacketReceiveStatus, PacketSendStatus,
    VideoPacketDecoder, VideoPlaybackSession, VideoStreamSource,
};

/// Demuxes compressed video packets and codec extradata safely with panic guarding.
pub fn demux_video_packets(
    data: &[u8],
    max_packets: u32,
) -> Result<ocula_core::DemuxedVideoStream> {
    catch_panic(AssertUnwindSafe(|| {
        ffi::demux_video_packets(data, max_packets)
    }))
}

/// FFmpeg (LGPL-only) video prober and representative keyframe thumbnail extractor.
#[derive(Debug, Default, Clone, Copy)]
pub struct FfmpegVideoDecoder;

impl FfmpegVideoDecoder {
    /// Probes video metadata incrementally via FFmpeg's 256 KiB streaming `AVIOContext`.
    pub fn probe_stream<S: VideoStreamSource>(
        &self,
        source: &mut S,
        timeout: Duration,
    ) -> Result<VideoMetadata> {
        catch_panic(AssertUnwindSafe(|| ffi::probe_stream(source, timeout)))
    }

    /// Decodes a representative keyframe thumbnail incrementally via FFmpeg's 256 KiB `AVIOContext`.
    pub fn decode_thumbnail_stream<S: VideoStreamSource>(
        &self,
        source: &mut S,
        options: &VideoThumbnailOptions,
        timeout: Duration,
    ) -> Result<DecodedFrame> {
        catch_panic(AssertUnwindSafe(|| {
            ffi::decode_thumbnail_stream(source, options, timeout)
        }))
    }
}

impl VideoDecoder for FfmpegVideoDecoder {
    fn probe(&self, data: &[u8]) -> Result<VideoMetadata> {
        catch_panic(AssertUnwindSafe(|| ffi::probe_memory(data)))
    }

    fn decode_thumbnail(
        &self,
        data: &[u8],
        options: &VideoThumbnailOptions,
    ) -> Result<DecodedFrame> {
        catch_panic(AssertUnwindSafe(|| {
            ffi::decode_thumbnail_memory(data, options)
        }))
    }
}
