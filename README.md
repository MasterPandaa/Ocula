<div align="center">

![Ocula — Native Windows Image & Video Extensions](assets/brand/ocula-banner.png)

# Ocula

**Native Windows codec extensions in Rust for File Explorer, Windows Photos, and Windows Media Player.**

[![CI](https://github.com/MasterPandaa/Ocula/actions/workflows/ci.yml/badge.svg)](https://github.com/MasterPandaa/Ocula/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/MasterPandaa/Ocula?style=flat-square&color=2B7FFF)](https://github.com/MasterPandaa/Ocula/releases/latest)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/License-MIT%20%2F%20Apache--2.0-2B7FFF.svg?style=flat-square)](LICENSE-MIT)
[![Rust: 1.92+](https://img.shields.io/badge/Rust-1.92%2B-DEA584.svg?style=flat-square)](#building-from-source)
[![OS: Windows 10/11](https://img.shields.io/badge/OS-Windows%2010%2F11-0078D6.svg?style=flat-square)](#installation)
[![Idle RAM: 0 MB](https://img.shields.io/badge/Idle%20RAM-0%20MB-2EA043.svg?style=flat-square)](#architecture)

</div>

---

Windows leaves blank icons for `.heic`, `.jxl`, `.psd`, `.svg`, Camera RAW, `.mkv`, and ProRes `.mov` files. Opening them usually forces a Microsoft Store codec prompt or a bloated third-party media suite.

Ocula fixes this inside the OS layer. It is a free, open-source Windows codec extension suite written in Rust (`windows-rs`) that plugs directly into **Windows Shell**, **Windows Imaging Component (WIC)**, and **Media Foundation**. Double-click a file in File Explorer, and it opens straight in Windows Photos or Windows Media Player. No tray app. No background daemon. **0 MB idle RAM**.

---

## Before and After

| Everyday Friction | Default Windows Behavior | With Ocula |
| :--- | :--- | :--- |
| **Designer & camera files** (`.psd`, `.ai`, `.svg`, `.jxl`, `.cr3`, `.dng`) | Generic file icons in Explorer; Photos refuses to open them. | Crisp thumbnails, metadata, and native viewing in Windows Photos. |
| **Modern phone & web media** (`.heic`, `.avif`, `.webp`, HEVC/AV1) | Paid Store extension prompts or broken stub decoders. | Pure-Rust WIC image decoding and LGPL FFmpeg video decoding, 100% offline. |
| **Resource overhead** | Third-party viewers run startup updaters, tray agents, and context-menu entries. | On-demand COM/WinRT DLLs that unload when `DllCanUnloadNow() == S_OK`. |
| **Host stability** | C/C++ shell extensions risk crashing `explorer.exe` on malformed files. | Pure-Rust image decoders (`#![forbid(unsafe_code)]`), `DllSurrogate` isolation, and `catch_unwind` on every boundary. |
| **Uninstall cleanliness** | Legacy codec packs overwrite registry keys permanently. | Pre-existing `ShellEx` and `Content Type` entries back up to `Software\Ocula\Backup` and restore on uninstall. |

---

## Supported Formats

### Images (9 Format Families, Pure Rust, `#![forbid(unsafe_code)]`)

| Format | Extensions | Notes |
| :--- | :--- | :--- |
| **HEIC / HEIF** | `.heic`, `.heif` | 8 ISO BMFF brand patterns registered for WIC auto-detection |
| **WebP** | `.webp` | Lossy and lossless, including misnamed WebP-in-`.jpeg` files |
| **AVIF** | `.avif` | Native WIC and Explorer thumbnail support |
| **Camera RAW** | `.cr2`, `.cr3`, `.nef`, `.arw`, `.dng`, `.orf`, `.rw2` | Powered by `rawler` (`LGPL-2.1`, optional via `format-raw`) |
| **Adobe Photoshop** | `.psd`, `.psb` | Composite image fast-path |
| **Adobe Illustrator** | `.ai` | Reads embedded PDF-compatible stream |
| **EPS** | `.eps` | Reads embedded TIFF/WMF/EPSI preview |
| **SVG** | `.svg`, `.svgz` | Local paths and external URLs in `<image href>` blocked |
| **JPEG XL** | `.jxl` | Pure-Rust `jxl-oxide` decoder |

### Videos (9 Codec Families, FFmpeg LGPL + D3D11VA Hardware Acceleration)

| Codec / Format | Containers | Notes |
| :--- | :--- | :--- |
| **HEVC / H.265** | `.mp4`, `.mov`, `.mkv` | D3D11VA hardware decode with software fallback |
| **AV1** | `.mp4`, `.mkv`, `.webm` | Hardware acceleration when supported by GPU |
| **VP9** | `.webm` | Hardware or software decode to `NV12` |
| **MPEG-2** | `.mpg`, `.mpeg`, `.vob`, `.ts`, `.m2ts` | Legacy broadcast and DVD streams |
| **Flash Video** | `.flv` | H.264, Sorenson Spark (`FLV1`), and `VP6F` |
| **Apple ProRes** | `.mov` | `apcn`, `apch`, `ap4h`, `apcs`, `apco`, and `ap4x` |
| **Avid DNxHD / DNxHR** | `.mov`, `.mxf` | `AVdn` broadcast intermediates |
| **RealMedia** | `.rmvb`, `.rm` | `RV30` and `RV40` streams |
| **Ogg Theora** | `.ogv` | `THEO` streams |

---

## Architecture

Windows loads each Ocula DLL only when an application requests a thumbnail, image frame, or video stream. To keep the install footprint compact, `ocula_shell.dll` (`0.22 MB` on x64 release) forwards image decoding to sibling `ocula_wic.dll` over a panic-guarded C ABI instead of duplicating image decoders.

```mermaid
flowchart LR
    EX["File Explorer<br/>(dllhost.exe)"] --> SH["ocula_shell.dll<br/>Thumbnails & Properties"]
    PH["Windows Photos<br/>(WIC)"] --> WIC["ocula_wic.dll<br/>9 Pure-Rust Decoders"]
    MP["Media Player<br/>(Media Foundation)"] --> MF["ocula_mf.dll<br/>MFT + WinRT Codec"]

    SH -->|Image C ABI| WIC
    SH -->|Video Keyframe| VID["ocula-decoders-video<br/>FFmpeg LGPL + D3D11VA"]
    MF --> VID
    WIC --> CORE["ocula-core<br/>Sniffer, EXIF, Limits"]
```

### Security and Safety Invariants

- **Memory safety**: `ocula-core` and `ocula-decoders-image` compile with `#![forbid(unsafe_code)]`. Every `unsafe` block in COM or FFmpeg crates requires an explicit `// SAFETY:` comment (`clippy::undocumented_unsafe_blocks = "deny"`).
- **Zero boundary panics**: Every COM, WinRT, and C-ABI export runs inside `std::panic::catch_unwind`. Production crates deny `.unwrap()`, `.expect()`, `panic!()`, and unchecked indexing.
- **Resource caps**: `32,768 px` per axis and `512 MiB` max decoded pixel buffer with checked arithmetic and fallible allocation (`try_reserve`). Video streams read through a `256 KiB` `AVIOContext` so multi-gigabyte clips never load wholly into RAM.
- **Non-destructive media routing**: Media Foundation byte-stream handlers register only for `.flv`, `.ogv`, `.rmvb`, `.rm`, and `.mxf`. Built-in Windows demuxers for `.mp4`, `.mov`, `.mkv`, `.webm`, and MPEG-2 stay untouched so native audio tracks keep working.
- **Strictly offline**: Zero networking crates (`reqwest`, `hyper`, `ureq`, `surf`, `curl` banned in `deny.toml`) and zero subprocesses inside DLLs or `ocula-ctl.exe`.

---

## Codebase at a Glance

```text
crates/
├── ocula-core/             # Magic-byte sniffer, EXIF orientation, 32k/512 MiB guards, timeout pool
├── ocula-decoders-image/   # 9 feature-gated pure-Rust image decoders (#![forbid(unsafe_code)])
├── ocula-decoders-video/   # Hardened FFmpeg LGPL C shim (/GS /sdl, protocol_whitelist=none)
├── ocula-shell/            # cdylib: IThumbnailProvider & read-only IPropertyStore (0.22 MB x64)
├── ocula-wic/              # cdylib: IWICBitmapDecoder, IWICBitmapFrameDecode & shared C bridge
├── ocula-mf/               # cdylib: IMFByteStreamHandler, IMFMediaSource, IMFTransform & WinRT
├── ocula-ctl/              # bin: Per-machine/per-user registry, backup/restore & AppContainer ACLs
└── ocula-cli/              # bin: Decode CLI, COM/WIC/MF/WinRT verification & leak stress runner
packaging/                  # .exe (Inno Setup 6), .msi (WiX v5), .msix, .zip, signing & winget
fuzz/                       # Standalone nightly cargo-fuzz targets (sniffer, image, video)
tests/fixtures/             # 37 valid, truncated, corrupt, and bomb fixtures (~186 KB total)
```

---

## Installation

Download the latest binaries and `SHA256SUMS.txt` from **[GitHub Releases](https://github.com/MasterPandaa/Ocula/releases/latest)** and pick the package matching your Windows architecture (`x64` for standard 64-bit Windows, `arm64` for Windows on ARM, `x86` for 32-bit Windows):

| Format | Usage |
| :--- | :--- |
| **`.exe` Setup** | Run `Ocula-Setup-<ver>-<arch>.exe` (supports per-machine or per-user installs, repair/uninstall wizard, and `/SILENT`). |
| **`.msi`** | Run `Ocula_<ver>_<arch>.msi` for enterprise or GPO rollout. |
| **`.msix`** | Install `Ocula_<ver>_<arch>.msix` for an atomic AppContainer package lifecycle. |
| **`.zip` (Portable PnP)** | Extract to a folder and run `Install-Ocula.cmd`. Choose **All Users** (`%ProgramFiles%\Ocula`) or **Current User** from the interactive menu. |

---

## Building from Source

Requires Windows 10 (19041+) or Windows 11, Rust `1.92+` (`msvc` toolchain), and Visual Studio C/C++ Build Tools.

```powershell
# 1. Fetch LGPL FFmpeg shared libraries (x64 or arm64)
powershell -ExecutionPolicy Bypass -File scripts\fetch-ffmpeg-lgpl.ps1 -Arch x64

# 2. Verify formatting, Clippy (-D warnings), build, all tests, and release binaries
powershell -ExecutionPolicy Bypass -File scripts\verify-fast.ps1 -Clippy -Release
# => VERIFY_FAST_OK

# 3. Package installers (.zip and .msix)
powershell -ExecutionPolicy Bypass -File packaging\zip\build-zip.ps1 -Architectures @("x64") -SkipCargoBuild
powershell -ExecutionPolicy Bypass -File packaging\msix\build-release.ps1 -Architectures @("x64") -SkipCargoBuild
```

To shrink installers from ~60 MB down to ~15-25 MB, run [`.github/workflows/build-ffmpeg-minimal.yml`](.github/workflows/build-ffmpeg-minimal.yml) (compiles FFmpeg LGPL without networking, CLI tools, `avdevice`, `avfilter`, or unused codecs).

---

## Scope and Known Limitations

- **Windows only**: Targets Windows 10 (`19041+`) and Windows 11 native COM/WIC/Media Foundation APIs.
- **64-bit Explorer rule**: 64-bit Windows File Explorer only loads 64-bit shell extensions. Install `x64` on 64-bit Windows even if you use 32-bit apps.
- **Vector and print formats**: `.ai` files saved without "Create PDF Compatible File" and `.eps` files lacking an embedded TIFF/WMF/EPSI preview return a clean decode error by design.
- **Explorer Preview Pane**: `IThumbnailProvider` and `IPropertyStore` are implemented; `IPreviewHandler` is not yet included in `0.1.0`.
- **SmartScreen and signing**: Public binaries should be signed with Azure Trusted Signing or an OV/EV Authenticode certificate. See [`packaging/signing/SIGNING_AND_SMARTSCREEN.md`](packaging/signing/SIGNING_AND_SMARTSCREEN.md).

---

## Frequently Asked Questions

### Is Ocula a free alternative to the Microsoft Store HEVC and HEIF extensions?
Yes. Ocula is MIT/Apache-2.0 open-source software (with dynamically linked LGPL FFmpeg) that enables HEIC, HEIF, AVIF, WebP, JPEG XL, PSD, SVG, Camera RAW, HEVC, AV1, VP9, and ProRes directly in Windows File Explorer, Windows Photos, and Windows Media Player with no Microsoft Store purchase required.

### Does Ocula run a background service or add startup overhead?
No. Ocula installs zero background daemons, tray icons, or context-menu entries. Windows loads its COM and WinRT DLLs on demand and unloads them once `DllCanUnloadNow() == S_OK`, keeping idle RAM at `0 MB`.

### Can a corrupt or malicious image or video crash File Explorer?
Ocula isolates shell handlers inside `dllhost.exe` (`DllSurrogate`), enforces `#![forbid(unsafe_code)]` across all 9 pure-Rust image decoders, wraps every COM/WinRT/C-ABI boundary in `std::panic::catch_unwind`, and caps decoding at `32,768 px` per axis and `512 MiB` with timeouts.

### Does Ocula collect telemetry or connect to the internet?
Never. Ocula runs 100% offline. Networking crates (`reqwest`, `hyper`, `ureq`, `surf`, `curl`) are banned in `deny.toml`, FFmpeg runs with `protocol_whitelist=none`, and SVG decoding blocks external URLs and local filesystem paths in `<image href>`.

### How do I uninstall Ocula and restore original Windows handlers?
Run the standard Windows uninstaller (for `.exe`, `.msi`, or `.msix`) or `Uninstall-Ocula.cmd` (for `.zip`). `ocula-ctl.exe` removes Ocula's COM/WIC/Media Foundation keys and restores any backed-up `ShellEx` or `Content Type` values from `Software\Ocula\Backup`.

---

## Contributing and Security

- **Contributions**: Bug reports, format fixtures, and pull requests are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) before opening a PR.
- **Security disclosures**: Never open a public issue for memory corruption, malformed-file crashes, or privilege issues. Follow [SECURITY.md](SECURITY.md) to report privately via GitHub Security Advisories.
- **Changelog**: Release notes live in [CHANGELOG.md](CHANGELOG.md).

---

## Licensing

Ocula's Rust and C source code is dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).

See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for dynamically linked FFmpeg (`LGPL-3.0+` with written source offer) and `rawler` (`LGPL-2.1`, isolated behind the `format-raw` Cargo feature).

---

*Disclaimer: Ocula is an independent open-source project and is not affiliated with, endorsed by, or sponsored by Microsoft, Adobe, Apple, or Avid.*
