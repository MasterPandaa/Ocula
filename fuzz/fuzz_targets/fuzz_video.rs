#![no_main]

use libfuzzer_sys::fuzz_target;
use ocula_core::{VideoDecoder, VideoThumbnailOptions};
use ocula_decoders_video::{demux_video_packets, FfmpegVideoDecoder, VideoPlaybackSession};

fuzz_target!(|data: &[u8]| {
    let decoder = FfmpegVideoDecoder;
    let opts = VideoThumbnailOptions {
        max_edge: Some(64),
        seek_percent: 10,
    };
    let _ = decoder.probe(data);
    let _ = decoder.decode_thumbnail(data, &opts);
    if let Ok(mut session) = VideoPlaybackSession::open(data, false) {
        let _ = session.next_nv12_frame();
    }
    let _ = demux_video_packets(data, 8);
});
