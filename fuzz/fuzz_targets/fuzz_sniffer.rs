#![no_main]

use libfuzzer_sys::fuzz_target;
use ocula_core::{parse_orientation, sniff_format, sniff_video_container, validate_dimensions};

fuzz_target!(|data: &[u8]| {
    let _ = sniff_format(data);
    let _ = sniff_video_container(data);
    let _ = parse_orientation(data);

    if data.len() >= 8 {
        let width = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
        let height = u32::from_le_bytes([data[4], data[5], data[6], data[7]]);
        let _ = validate_dimensions(width, height);
    }
});
