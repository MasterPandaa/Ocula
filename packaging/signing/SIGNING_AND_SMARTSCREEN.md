# Code Signing & Windows Defender SmartScreen Guide — Ocula

To keep Ocula **clean, trusted, and free of SmartScreen / antivirus false positives** on Windows 10 and 11, every public release follows this checklist.

---

## 1. Anti-False-Positive Engineering Practices (Built In)
- **Native Rust & Minimal C Shim**: No packers (UPX), no script-to-EXE wrappers, no obfuscation.
- **Zero Network & Zero Subprocesses**: Ocula DLLs and `ocula-ctl.exe` contain zero HTTP/socket code and never spawn `cmd.exe`, `powershell.exe`, or `ffmpeg.exe`.
- **Minimal Hardened FFmpeg**: Compiled with `--disable-network`, `--disable-programs`, `--disable-avdevice`, `--disable-avfilter`; C shim compiled with `/GS /sdl` and strict `protocol_whitelist=none` + `format_whitelist`.
- **Complete PE Metadata**: All DLLs (`ocula_shell.dll`, `ocula_wic.dll`, `ocula_mf.dll`) and EXEs (`ocula-ctl.exe`, `ocula-cli.exe`) embed `VERSIONINFO` (`CompanyName`, `ProductName`, `FileDescription`, `FileVersion`) and `asInvoker` UAC manifests.
- **Reproducible Checksums**: Every release publishes `SHA256SUMS.txt`.

---

## 2. Production Authenticode Signing (Required for SmartScreen Reputation)

Sign **internal DLLs/EXEs first** (`ocula_shell.dll`, `ocula_wic.dll`, `ocula_mf.dll`, `ocula-ctl.exe`), then pack and sign the final **installers** (`.msi`, `.exe`, `.msix`).

### Option A — Microsoft Azure Trusted Signing (Recommended)
1. Provision a Public Trust certificate profile in Azure Trusted Signing.
2. Copy `azure-trusted-signing.metadata.example.json` to `metadata.json` and fill in your account/profile names (never commit credentials).
3. Authenticate via Azure CLI (`az login`) or CI OIDC federated credentials.
4. Sign with `sign-release.ps1`:
   ```powershell
   powershell -ExecutionPolicy Bypass -File packaging\signing\sign-release.ps1 `
     -Mode AzureTrustedSigning `
     -DlibPath "C:\path\to\Azure.CodeSigning.Dlib.dll" `
     -MetadataPath "C:\path\to\metadata.json" `
     -Files @("target\release-dist\Ocula-Setup-0.1.0.0-x64.exe")
   ```

### Option B — OV / EV Code Signing PFX
Set `$env:OCULA_PFX_PASSWORD` via your secret store (never pass passwords on the CLI):
```powershell
powershell -ExecutionPolicy Bypass -File packaging\signing\sign-release.ps1 `
  -Mode Pfx `
  -PfxPath "C:\secure\ocula-release.pfx" `
  -Files @("target\release-dist\Ocula_0.1.0.0_x64.msi")
```

### Option C — Local Development Self-Signed Testing
For local VM testing only (not trusted by SmartScreen on other machines):
```powershell
powershell -ExecutionPolicy Bypass -File packaging\signing\sign-release.ps1 `
  -Mode DevSelfSigned `
  -Files @("target\release-msix\Ocula_0.1.0.0_x64.msix")
```

---

## 3. Pre-Release Trust & Verification Steps
1. Verify every signed binary and installer: `signtool verify /pa <file>`.
2. Upload the release artifacts to **VirusTotal** and confirm clean detections.
3. If Microsoft Defender flags a false positive on a brand-new unsigned/newly-signed binary, submit it to the **Microsoft Security Intelligence portal** (Developer submission) with the `SHA256SUMS.txt` and build provenance.
4. Publish `THIRD_PARTY_NOTICES.md` and the FFmpeg minimal source tarball alongside the GitHub Release assets.
