# Contributing to Ocula

Contributions, bug reports, decoder fixes, and packaging improvements are welcome. Because Ocula runs inside Windows host processes (`dllhost.exe`, Windows Photos, and Windows Media Player), every change follows strict memory-safety and stability rules.

## Prerequisites

- Windows 10 (19041+) or Windows 11 (`x64`, `arm64`, or `x86`)
- Rust toolchain `1.92+` with `rustfmt` and `clippy` (`x86_64-pc-windows-msvc`)
- Visual Studio Build Tools (C/C++ MSVC toolchain) for compiling the FFmpeg C shim

## Local Setup and Verification

```powershell
# 1. Download LGPL FFmpeg shared libraries into vendor/ffmpeg/
powershell -ExecutionPolicy Bypass -File scripts\fetch-ffmpeg-lgpl.ps1 -Arch x64

# 2. Run formatting, Clippy (-D warnings), build, and full test suite
powershell -ExecutionPolicy Bypass -File scripts\verify-fast.ps1 -Clippy
```

Run `scripts\verify-fast.ps1 -Clippy` before opening a pull request. CI runs the same script on `windows-2022` and rejects warnings or test failures.

## Engineering Rules

1. **Zero Panics Across COM/FFI Boundaries**: Wrap every COM, WinRT, and C-ABI entry point in `std::panic::catch_unwind`. Production code denies `.unwrap()`, `.expect()`, `panic!()`, and unchecked slice indexing.
2. **Strict `unsafe` Isolation**: Keep `ocula-core` and `ocula-decoders-image` at `#![forbid(unsafe_code)]`. Every `unsafe` block in FFI or COM crates requires a specific `// SAFETY:` comment explaining why memory and lifetime invariants hold.
3. **Offline Only**: Never add networking crates or spawn external subprocesses inside DLLs or `ocula-ctl.exe`. `deny.toml` blocks HTTP/network dependencies.
4. **Resource Guards**: Enforce the `32,768 px` per-axis ceiling, `512 MiB` decoded buffer cap, checked arithmetic, and fallible allocations (`try_reserve`) for untrusted inputs.
5. **LGPL Compliance**: Keep FFmpeg dynamically linked as separate LGPL DLLs (no `--enable-gpl` or `--enable-nonfree`) and isolate `rawler` behind the `format-raw` Cargo feature.

## Submitting a Pull Request

- Keep pull requests focused on a single bug fix, decoder improvement, or packaging change.
- Add unit tests or malformed/valid fixtures under `tests/fixtures/` when fixing a decoder bug.
- Paste the passing output of `scripts\verify-fast.ps1 -Clippy` in the pull request description.
- Report security issues privately via [SECURITY.md](SECURITY.md) instead of opening a public issue or pull request.

## Licensing

By contributing to Ocula, you agree that your contributions will be dual-licensed under MIT or Apache-2.0, matching [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE).
