use std::path::PathBuf;

use ocula_core::{VideoDecoder, VideoThumbnailOptions, MAX_BUFFER_BYTES, MAX_DIMENSION};
use ocula_decoders_video::{demux_video_packets, FfmpegVideoDecoder, VideoPlaybackSession};
use proptest::prelude::*;

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("fixtures")
        .join(name)
}

fn load_valid_video_fixtures() -> Vec<Vec<u8>> {
    [
        "valid_hevc.mp4",
        "valid_vp9.webm",
        "valid_av1.mkv",
        "valid_prores.mov",
        "valid_mpeg2.mpg",
        "valid_flv.flv",
        "valid_theora.ogv",
    ]
    .iter()
    .map(|name| std::fs::read(fixture_path(name)).expect("valid video fixture must exist"))
    .collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn fuzz_video_decoder_arbitrary(data in proptest::collection::vec(any::<u8>(), 0..=4096)) {
        let decoder = FfmpegVideoDecoder;
        let opts = VideoThumbnailOptions {
            max_edge: Some(32),
            seek_percent: 10,
        };
        let _ = decoder.probe(&data);
        if let Ok(frame) = decoder.decode_thumbnail(&data, &opts) {
            prop_assert!(frame.width() > 0 && frame.width() <= MAX_DIMENSION);
            prop_assert!(frame.height() > 0 && frame.height() <= MAX_DIMENSION);
            prop_assert!(frame.byte_len() <= MAX_BUFFER_BYTES);
        }
        let _ = VideoPlaybackSession::open(&data, true);
        let _ = demux_video_packets(&data, 8);
    }

    #[test]
    fn fuzz_mutated_valid_video_fixtures(
        fixture_idx in 0usize..7,
        truncate_pct in 0usize..=100,
        flip_offset in 0usize..16_384,
        flip_mask in any::<u8>(),
    ) {
        let fixtures = load_valid_video_fixtures();
        let mut data = fixtures[fixture_idx].clone();
        if !data.is_empty() {
            let idx = flip_offset % data.len();
            data[idx] ^= flip_mask;
            let keep_len = (data.len() * truncate_pct) / 100;
            data.truncate(keep_len);
        }
        let decoder = FfmpegVideoDecoder;
        let opts = VideoThumbnailOptions {
            max_edge: Some(32),
            seek_percent: 10,
        };
        let _ = decoder.probe(&data);
        let _ = decoder.decode_thumbnail(&data, &opts);
        if let Ok(mut session) = VideoPlaybackSession::open(&data, false) {
            let _ = session.next_nv12_frame();
        }
    }
}
