# Changelog

All notable changes to Ocula live here. Ocula follows Semantic Versioning (`MAJOR.MINOR.PATCH`).

## [0.1.0] - 2026-12-29

### Highlights
First public release. Ocula brings native Windows Shell, WIC, and Media Foundation codec support in Rust, completely offline and at 0 MB idle RAM.

### Added & Optimized
- **Core Engine (`ocula-core`)**: Added pure-Rust magic-byte sniffing, EXIF orientation (`1..=8`), `32,768 px` / `512 MiB` memory guards, and a bounded 4-worker timeout pool under `#![forbid(unsafe_code)]`.
- **Image Decoders (`ocula-decoders-image`)**: Shipped 9 pure-Rust, feature-gated decoders covering HEIC/HEIF, WebP, AVIF, Camera RAW, PSD/PSB, AI, EPS, SVG/SVGZ (blocking external `<image href>`), and JPEG XL.
- **Video Engine (`ocula-decoders-video`)**: Built an FFmpeg LGPL C shim (`/GS /sdl`, `protocol_whitelist=none`, `format_whitelist`) with streaming `256 KiB` `AVIOContext`, D3D11VA hardware decode, and 9 codec flags.
- **Native Windows DLLs**: Implemented `ocula_shell.dll` (`IThumbnailProvider`, read-only `IPropertyStore`), `ocula_wic.dll` (`IWICBitmapDecoder`, `IWICBitmapFrameDecode`, shared C bridge), and `ocula_mf.dll` (`IMFByteStreamHandler`, `IMFMediaSource`, `IMFTransform`, WinRT `Ocula.VideoDecoder`).
- **Installer & CLI Tooling (`ocula-ctl`, `packaging/`)**: Added per-machine/per-user registration, `Software\Ocula\Backup` restore, `S-1-15-2-1` AppContainer ACL grants, and `.exe`, `.msi`, `.msix`, and `.zip` build scripts.
- **Verification & CI (`ocula-cli`, `.github/workflows/`)**: Added COM, WIC, Media Foundation, WinRT, and leak-checked stress suites alongside `proptest`, `cargo-fuzz` targets, and GitHub Actions pipelines.

### Fixed & Hardened
- **WIC & Explorer Compatibility**: Set `ArbitrationPriority = 0` on all 9 WIC decoders, dropped unsigned-blocking `Flags = 1`, normalized `\\?\` paths, and registered 8 HEIF brand patterns.
- **Non-Destructive Media Routing**: Limited Media Foundation byte-stream registration to `.flv`, `.ogv`, `.rmvb`, `.rm`, and `.mxf` so native Windows demuxers keep handling `.mp4`, `.mov`, `.mkv`, `.webm`, and MPEG-2 audio.
- **Release Footprint**: Switched to `opt-level = "s"` with thin LTO and shared image decoding via `ocula_wic.dll`, shrinking `ocula_shell.dll` from `21.57 MB` to `0.22 MB` on x64.
