# Third-Party Notices and Licensing — Ocula

Ocula's own source code is dual-licensed under **MIT OR Apache-2.0**.

This document summarizes weak-copyleft and permissive third-party components included in or linked by Ocula binary distributions.

---

## 1. FFmpeg (Dynamic Shared Libraries — LGPL v3.0 or later)

- **Files**: `avcodec-*.dll`, `avformat-*.dll`, `avutil-*.dll`, `swscale-*.dll`, `swresample-*.dll`
- **License**: **GNU Lesser General Public License (LGPL) version 3 or later** (no `--enable-gpl`, no `--enable-nonfree`)
- **Upstream Source**: https://ffmpeg.org/releases/ (version `8.1`)
- **Reproducible Minimal Build Script**: `scripts/build-ffmpeg-minimal-lgpl.sh`
- **Dynamic Linking / User Replacement**: Ocula links FFmpeg dynamically as separate DLL files in the installation directory. End users may replace those DLLs with ABI-compatible LGPL builds of their own.
- **Security Hardening**: Ocula compiles its C shim with `/GS /sdl` and invokes `avformat_open_input` with `protocol_whitelist=none` and a strict container `format_whitelist`. The minimal LGPL FFmpeg build disables networking, CLI tools, `avdevice`, `avfilter`, and `postproc`.
- **Written Source Offer**: Corresponding source code and exact build configuration for the FFmpeg DLLs distributed with any Ocula release are provided alongside the release assets or upon request via the project repository issue tracker.

---

## 2. `rawler` (`format-raw` Cargo feature — LGPL-2.1)

- **Crate**: `rawler` (`0.8.0`)
- **License**: **LGPL-2.1**
- **Upstream Source**: https://crates.io/crates/rawler
- **Opt-Out Build**: `rawler` is isolated behind the `format-raw` Cargo feature flag in `crates/ocula-decoders-image/Cargo.toml`. Distributing Ocula without `format-raw` produces a build containing only permissive Rust crates (plus dynamically linked FFmpeg LGPL).

---

## 3. Permissive Rust Dependencies

All remaining runtime and build dependencies in `Cargo.lock` use permissive licenses (`MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `Zlib`, `Unicode-3.0`, `Unlicense`, or `0BSD`), including:

- `windows` / `windows-core` (Microsoft, MIT OR Apache-2.0)
- `image-webp` (MIT OR Apache-2.0)
- `resvg` / `usvg` / `tiny-skia` (MPL-2.0 / Apache-2.0 / MIT — verify per `Cargo.lock` with `cargo deny check licenses`)
- `jxl-oxide` (MIT OR Apache-2.0)
- `psd` (MIT OR Apache-2.0)
- `heifer` (MIT OR Apache-2.0)
- `hayro` (Apache-2.0 OR MIT)
- `tiff` (MIT)
- `clap` (MIT OR Apache-2.0)
- `thiserror` (MIT OR Apache-2.0)
- `tracing` (MIT)

Run `cargo deny check licenses bans advisories sources` in CI (configured in `deny.toml`) before publishing a public release.

---

## 4. Codec Patent Notice

Certain video codecs (such as HEVC/H.265 and MPEG-2) are separated behind Cargo feature flags (`codec-hevc`, `codec-mpeg2`, etc.) in `ocula-decoders-video` so distributors can tailor binary builds to applicable regional licensing requirements.
