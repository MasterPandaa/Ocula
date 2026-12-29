# Ocula Fuzzing Targets (`cargo-fuzz`)

This directory contains standalone `libFuzzer` targets excluded from the main Cargo workspace so stable MSVC builds remain fast and warning-free.

## Targets

- `fuzz_sniffer` — `sniff_format`, `sniff_video_container`, `parse_orientation`, `validate_dimensions`
- `fuzz_image_auto` — `probe_auto`, `probe_camera_info`, `decode_auto`
- `fuzz_image_each` — directly invokes all 9 image decoders bypassing the magic-byte sniffer
- `fuzz_video` — `FfmpegVideoDecoder::probe`, `decode_thumbnail`, `VideoPlaybackSession`, and `demux_video_packets`

## Running with Nightly `cargo-fuzz`

```bash
rustup toolchain install nightly
cargo install cargo-fuzz
cargo +nightly fuzz run fuzz_sniffer -- -max_total_time=60
cargo +nightly fuzz run fuzz_image_auto -- -max_total_time=60
cargo +nightly fuzz run fuzz_image_each -- -max_total_time=60
cargo +nightly fuzz run fuzz_video -- -max_total_time=60
```

## Continuous Stable Verification (`proptest`)

For stable Windows MSVC without LLVM ASan/libFuzzer, deterministic property-based fuzz suites run directly inside `cargo test --workspace`:

- `crates/ocula-core/tests/fuzz_sniffer.rs`
- `crates/ocula-decoders-image/tests/fuzz_decoders.rs`
- `crates/ocula-decoders-video/tests/fuzz_video.rs`
