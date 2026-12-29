# Ocula Brand Identity & Icon System

**Mark:** Optical Shutter (Concept B): symmetric twin lens hoods framing a centered rounded-square pixel sensor.
**Palette:** Cobalt Optical Glass (OKLCH 60/30/10 system built for Windows 11).

## 1. Canonical Vector Assets (`assets/brand/`)

| Asset | File | Purpose |
| :--- | :--- | :--- |
| Monochrome Mark | `ocula-mark-mono.svg` | Single-color `currentColor` master (`100x100`, 3 primitives) |
| Color Mark (Light) | `ocula-mark-color.svg` | Transparent mark for light surfaces and docs |
| Color Mark (Dark) | `ocula-mark-color-dark.svg` | High-contrast dark-surface mark |
| Windows App Icon | `ocula-app-icon.svg` | Squircle optical glass tile master for `.ico`, MSIX, `.exe`, `.msi` |
| Horizontal Lockup (Light) | `ocula-lockup-light.svg` | Outlined geometric `OCULA` wordmark + mark (`374x100`, zero `<text>`) |
| Horizontal Lockup (Dark) | `ocula-lockup-dark.svg` | Dark-mode horizontal lockup (`374x100`, zero `<text>`) |
| Hero Banner | `ocula-banner.png` | `1280x640` repository and release header |
| Design Tokens | `tokens.json` | 3-layer W3C DTCG tokens (primitive -> semantic -> component) |

## 2. Color System (60 / 30 / 10)

| Role | Token | Hex | OKLCH | Contrast |
| :--- | :--- | :--- | :--- | :--- |
| 60% Dark Canvas | `obsidian-950` | `#0D1117` | `oklch(0.175 0.014 252)` | Base dark |
| 60% Light Canvas | `ivory-50` | `#F4F5F7` | `oklch(0.968 0.005 255)` | Base light |
| 30% Dark Surface | `obsidian-800` | `#1A2436` | `oklch(0.258 0.028 256)` | Elevated tile |
| 30% Dark Ink | `obsidian-900` | `#121821` | `oklch(0.205 0.018 252)` | `16.4:1` on `ivory-50` |
| 30% Light Ink | `ivory-100` | `#EFF2F7` | `oklch(0.958 0.008 252)` | `16.8:1` on `obsidian-950` |
| 10% Brand Accent | `cobalt-500` | `#2B7FFF` | `oklch(0.615 0.195 256)` | `4.8:1` on `obsidian-950` |
| Accent (Dark Text) | `cobalt-400` | `#5BA0FF` | `oklch(0.705 0.165 252)` | `7.1:1` on `obsidian-950` |
| Accent (Light Text) | `cobalt-600` | `#1962D6` | `oklch(0.515 0.185 259)` | `5.4:1` on `ivory-50` |

## 3. Windows Packaging & Binary Integration

- **Multi-Size ICO (`assets/windows/ocula.ico`)**: Contains `16, 20, 24, 32, 40, 48, 64` (32-bit BMP) and `128, 256` (PNG) frames; linked into `ocula-ctl.exe`, `ocula-cli.exe`, Inno Setup (`Ocula.iss`), and WiX MSI (`Ocula.wxs`).
- **Inno Setup Wizard Bitmaps (`packaging/exe/assets/`)**:
  - `wizard-sidebar.bmp` (`164x314`) and `wizard-sidebar-200.bmp` (`328x628` HiDPI)
  - `wizard-small.bmp` (`55x58`) and `wizard-small-200.bmp` (`110x116` HiDPI)
- **MSIX Visual Assets (`packaging/msix/Assets/`)**:
  - `StoreLogo.png` (`50x50`), `Square44x44Logo.png` (`44x44`), `Square150x150Logo.png` (`150x150`)
  - `AppxManifest.xml` tile `BackgroundColor="#0D1117"`
- **Regeneration**: Run `scripts/build-brand-assets.ps1` whenever any master SVG changes.
