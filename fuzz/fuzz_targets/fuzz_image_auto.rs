#![no_main]

use libfuzzer_sys::fuzz_target;
use ocula_core::DecodeOptions;
use ocula_decoders_image::{decode_auto, probe_auto, probe_camera_info};

fuzz_target!(|data: &[u8]| {
    let options = DecodeOptions {
        max_edge: Some(128),
        prefer_thumbnail_fast_path: true,
    };
    let _ = probe_auto(data);
    let _ = probe_camera_info(data);
    let _ = decode_auto(data, &options);
});
