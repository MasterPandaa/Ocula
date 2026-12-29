# Security Policy — Ocula

## Supported Versions

| Version | Supported |
| :--- | :--- |
| `0.1.x` | Yes |

## Security Architecture

Ocula parses untrusted binary image and video containers inside native Windows host processes (`explorer.exe` via `dllhost.exe`, Windows Photos, Windows Media Player). Key hard guarantees enforced in CI and source code:

- **Memory safety**: `ocula-core` and `ocula-decoders-image` enforce `#![forbid(unsafe_code)]`. All `unsafe` blocks in FFmpeg/COM crates require explicit `// SAFETY:` comments (`clippy::undocumented_unsafe_blocks = "deny"`).
- **Zero panics across boundaries**: Every COM, WinRT, and C-ABI entry point is wrapped in `std::panic::catch_unwind`. Production code denies `.unwrap()`, `.expect()`, `panic!()`, and unchecked indexing.
- **Process isolation**: Shell handlers (`ocula_shell.dll`) run inside COM Surrogate (`dllhost.exe`) so a native codec fault does not crash `explorer.exe`.
- **Resource & bomb guards**:
  - Max decoded dimension: `32,768 px` per axis; max decoded pixel buffer: `512 MiB` with checked arithmetic and fallible allocation (`try_reserve`).
  - Streaming I/O (`256 KiB` `AVIOContext` over `IStream` / `IMFByteStream`) prevents buffering multi-gigabyte videos into RAM.
  - Decode timeouts enforced via bounded 4-worker pool and FFmpeg `interrupt_callback` / AVIO deadlines.
- **Zero network & zero subprocesses**: Ocula DLLs and `ocula-ctl.exe` contain zero networking code and never spawn external executables. SVG `<image href>` blocks local filesystem paths and external URLs, allowing only inline `data:` URLs.
- **Hardened FFmpeg shim**: Compiled with `/GS /sdl` and invokes `avformat_open_input` with `protocol_whitelist=none` and a strict container `format_whitelist`.

## Reporting a Vulnerability

Please do **not** open a public GitHub issue for security vulnerabilities (malformed file crashes, memory corruption, arbitrary file read, or privilege escalation).

Instead, report privately via **GitHub Security Advisories** (`Security -> Report a vulnerability`) with:
- A minimal reproducing file (if safe to share) or generator script
- Ocula version, Windows version, and architecture (`x64`, `x86`, or `arm64`)
- Expected vs. actual behavior (or crash dump / WinDbg stack trace)

We aim to acknowledge reports within 72 hours and ship fixes promptly with regression tests.
