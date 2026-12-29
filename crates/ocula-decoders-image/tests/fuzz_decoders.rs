use std::path::PathBuf;

use ocula_core::{DecodeOptions, ImageDecoder, MAX_BUFFER_BYTES, MAX_DIMENSION};
use ocula_decoders_image::{
    decode_auto, probe_auto, probe_camera_info, AiDecoder, AvifDecoder, EpsDecoder, HeifDecoder,
    JxlDecoder, PsdDecoder, RawDecoder, SvgDecoder, WebpDecoder,
};
use proptest::prelude::*;

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("fixtures")
        .join(name)
}

fn load_valid_fixtures() -> Vec<Vec<u8>> {
    [
        "valid.webp",
        "valid.svg",
        "valid.psd",
        "valid.heic",
        "valid.avif",
        "valid.dng",
        "valid.ai",
        "valid.eps",
    ]
    .iter()
    .map(|name| std::fs::read(fixture_path(name)).expect("valid fixture must exist"))
    .collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn fuzz_decode_and_probe_auto_arbitrary(data in proptest::collection::vec(any::<u8>(), 0..=4096)) {
        let options = DecodeOptions {
            max_edge: Some(64),
            prefer_thumbnail_fast_path: true,
        };
        let _ = probe_auto(&data);
        let _ = probe_camera_info(&data);
        if let Ok((_, frame)) = decode_auto(&data, &options) {
            prop_assert!(frame.width() > 0 && frame.width() <= MAX_DIMENSION);
            prop_assert!(frame.height() > 0 && frame.height() <= MAX_DIMENSION);
            prop_assert!(frame.byte_len() <= MAX_BUFFER_BYTES);
        }
    }

    #[test]
    fn fuzz_every_individual_image_decoder_arbitrary(data in proptest::collection::vec(any::<u8>(), 0..=4096)) {
        let options = DecodeOptions {
            max_edge: Some(64),
            prefer_thumbnail_fast_path: true,
        };
        let decoders: Vec<Box<dyn ImageDecoder>> = vec![
            Box::new(WebpDecoder),
            Box::new(SvgDecoder),
            Box::new(JxlDecoder),
            Box::new(PsdDecoder),
            Box::new(HeifDecoder),
            Box::new(AvifDecoder),
            Box::new(RawDecoder),
            Box::new(AiDecoder),
            Box::new(EpsDecoder),
        ];
        for decoder in &decoders {
            let _ = decoder.can_decode(&data);
            let _ = decoder.probe(&data);
            if let Ok(frame) = decoder.decode(&data, &options) {
                prop_assert!(frame.width() > 0 && frame.width() <= MAX_DIMENSION);
                prop_assert!(frame.height() > 0 && frame.height() <= MAX_DIMENSION);
                prop_assert!(frame.byte_len() <= MAX_BUFFER_BYTES);
            }
        }
    }

    #[test]
    fn fuzz_mutated_valid_image_fixtures(
        fixture_idx in 0usize..8,
        truncate_pct in 0usize..=100,
        flip_offset in 0usize..8192,
        flip_mask in any::<u8>(),
    ) {
        let fixtures = load_valid_fixtures();
        let mut data = fixtures[fixture_idx].clone();
        if !data.is_empty() {
            let idx = flip_offset % data.len();
            data[idx] ^= flip_mask;
            let keep_len = (data.len() * truncate_pct) / 100;
            data.truncate(keep_len);
        }
        let options = DecodeOptions {
            max_edge: Some(64),
            prefer_thumbnail_fast_path: true,
        };
        let _ = probe_auto(&data);
        if let Ok((_, frame)) = decode_auto(&data, &options) {
            prop_assert!(frame.width() > 0 && frame.width() <= MAX_DIMENSION);
            prop_assert!(frame.height() > 0 && frame.height() <= MAX_DIMENSION);
            prop_assert!(frame.byte_len() <= MAX_BUFFER_BYTES);
        }
    }
}
