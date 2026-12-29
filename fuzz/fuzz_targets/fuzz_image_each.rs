#![no_main]

use libfuzzer_sys::fuzz_target;
use ocula_core::{DecodeOptions, ImageDecoder};
use ocula_decoders_image::{
    AiDecoder, AvifDecoder, EpsDecoder, HeifDecoder, JxlDecoder, PsdDecoder, RawDecoder,
    SvgDecoder, WebpDecoder,
};

fuzz_target!(|data: &[u8]| {
    let options = DecodeOptions {
        max_edge: Some(64),
        prefer_thumbnail_fast_path: true,
    };
    let decoders: [&dyn ImageDecoder; 9] = [
        &WebpDecoder,
        &SvgDecoder,
        &JxlDecoder,
        &PsdDecoder,
        &HeifDecoder,
        &AvifDecoder,
        &RawDecoder,
        &AiDecoder,
        &EpsDecoder,
    ];
    for decoder in decoders {
        let _ = decoder.can_decode(data);
        let _ = decoder.probe(data);
        let _ = decoder.decode(data, &options);
    }
});
