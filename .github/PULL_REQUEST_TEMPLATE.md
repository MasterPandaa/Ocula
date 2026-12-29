## Summary

Describe the change and why it is needed.

## Verification Evidence

- [ ] `powershell -ExecutionPolicy Bypass -File scripts\verify-fast.ps1 -Clippy` passed with exit code `0`
- [ ] All `unsafe` blocks include explicit `// SAFETY:` comments (`ocula-core` and `ocula-decoders-image` remain `#![forbid(unsafe_code)]`)
- [ ] Every COM, WinRT, and C-ABI boundary wraps execution in `std::panic::catch_unwind`
- [ ] Zero networking crates or subprocess invocations added to DLLs or `ocula-ctl.exe`
- [ ] Relevant valid/malformed test fixtures or unit tests added for bug fixes

### Test Output

```text
Paste verify-fast.ps1 summary here
```
