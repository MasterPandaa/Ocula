#!/usr/bin/env python3
"""
Deterministic Ocula Brand Asset Pipeline.
Renders master SVGs in assets/brand/ via headless Microsoft Edge (difference-matted
for exact 32-bit RGBA alpha) and produces:
  - assets/windows/ocula.ico           (16, 20, 24, 32, 40, 48, 64 BMP + 128, 256 PNG)
  - assets/windows/ocula-icon-{256,512,1024}.png
  - assets/brand/ocula-banner.png      (1280x640 GitHub / release hero banner)
  - packaging/msix/Assets/{StoreLogo,Square44x44Logo,Square150x150Logo}.png
  - packaging/exe/assets/wizard-sidebar{,-200}.bmp  (164x314, 328x628)
  - packaging/exe/assets/wizard-small{,-200}.bmp    (55x58, 110x116)
"""

from __future__ import annotations

import io
import os
import shutil
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

from PIL import Image


REPO_ROOT = Path(__file__).resolve().parent.parent
BRAND_DIR = REPO_ROOT / "assets" / "brand"
WIN_DIR = REPO_ROOT / "assets" / "windows"
MSIX_ASSETS_DIR = REPO_ROOT / "packaging" / "msix" / "Assets"
EXE_ASSETS_DIR = REPO_ROOT / "packaging" / "exe" / "assets"


def find_edge() -> Path:
    candidates = [
        Path(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"),
        Path(r"C:\Program Files\Microsoft\Edge\Application\msedge.exe"),
        Path(r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
    ]
    for path in candidates:
        if path.is_file():
            return path
    raise RuntimeError("Microsoft Edge or Google Chrome not found for headless SVG rasterization.")


def render_html_to_png(edge: Path, html: str, width: int, height: int, out_png: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="ocula-render-") as tmp:
        tmp_path = Path(tmp)
        html_file = tmp_path / "render.html"
        profile_dir = tmp_path / "profile"
        html_file.write_text(html, encoding="utf-8")
        cmd = [
            str(edge),
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--hide-scrollbars",
            f"--user-data-dir={profile_dir}",
            f"--screenshot={out_png}",
            f"--window-size={width},{height}",
            "--force-device-scale-factor=1",
            html_file.as_uri(),
        ]
        res = subprocess.run(cmd, capture_output=True, text=True, check=False)
        if not out_png.is_file():
            raise RuntimeError(f"Headless render failed (exit {res.returncode}): {res.stderr}")


def render_svg_rgba(edge: Path, svg_markup: str, size: int) -> Image.Image:
    """Render an SVG with exact 32-bit RGBA alpha using black/white difference matting."""
    def make_html(bg: str) -> str:
        return (
            "<!DOCTYPE html><html><head><meta charset='utf-8'><style>"
            f"html,body{{margin:0;padding:0;width:{size}px;height:{size}px;overflow:hidden;background:{bg};}}"
            f"svg{{display:block;width:{size}px;height:{size}px;}}"
            "</style></head><body>"
            f"{svg_markup}</body></html>"
        )

    with tempfile.TemporaryDirectory(prefix="ocula-matte-") as tmp:
        tmp_path = Path(tmp)
        black_png = tmp_path / "black.png"
        white_png = tmp_path / "white.png"
        render_html_to_png(edge, make_html("#000000"), size, size, black_png)
        render_html_to_png(edge, make_html("#FFFFFF"), size, size, white_png)

        im_b = Image.open(black_png).convert("RGB")
        im_w = Image.open(white_png).convert("RGB")
        px_b = im_b.load()
        px_w = im_w.load()

        out = Image.new("RGBA", (size, size))
        px_o = out.load()
        for y in range(size):
            for x in range(size):
                rb, gb, bb = px_b[x, y]
                rw, gw, bw = px_w[x, y]
                # 1 - alpha = (Pw - Pb) / 255
                a_r = 255 - (rw - rb)
                a_g = 255 - (gw - gb)
                a_b = 255 - (bw - bb)
                alpha = max(0, min(255, round((a_r + a_g + a_b) / 3.0)))
                if alpha == 0:
                    px_o[x, y] = (0, 0, 0, 0)
                else:
                    r = max(0, min(255, round(rb * 255.0 / alpha)))
                    g = max(0, min(255, round(gb * 255.0 / alpha)))
                    b = max(0, min(255, round(bb * 255.0 / alpha)))
                    px_o[x, y] = (r, g, b, alpha)
        return out


def encode_ico_bmp_frame(img: Image.Image) -> bytes:
    """Encode a 32-bit BGRA DIB (BITMAPINFOHEADER + XOR + AND mask) for classic ICO slots."""
    rgba = img.convert("RGBA")
    w, h = rgba.size
    header = struct.pack(
        "<IIIHHIIIIII",
        40,          # biSize
        w,           # biWidth
        h * 2,       # biHeight (XOR + AND)
        1,           # biPlanes
        32,          # biBitCount
        0,           # biCompression (BI_RGB)
        0,           # biSizeImage
        0, 0, 0, 0,
    )
    px = rgba.load()
    xor_rows = bytearray()
    and_row_stride = ((w + 31) // 32) * 4
    and_rows = bytearray()
    for y in range(h - 1, -1, -1):
        and_row = bytearray(and_row_stride)
        for x in range(w):
            r, g, b, a = px[x, y]
            xor_rows.extend((b, g, r, a))
            if a < 128:
                and_row[x // 8] |= 1 << (7 - (x % 8))
        and_rows.extend(and_row)
    return header + bytes(xor_rows) + bytes(and_rows)


def write_hybrid_ico(frames: list[tuple[int, Image.Image]], out_path: Path) -> None:
    """Write a multi-size Windows ICO (32-bit BMP for <=64px, PNG for >=128px)."""
    blobs: list[tuple[int, bytes]] = []
    for size, img in frames:
        if size <= 64:
            blob = encode_ico_bmp_frame(img)
        else:
            buf = io.BytesIO()
            img.save(buf, format="PNG", optimize=True)
            blob = buf.getvalue()
        blobs.append((size, blob))

    count = len(blobs)
    header = struct.pack("<HHH", 0, 1, count)
    offset = 6 + count * 16
    entries = bytearray()
    payload = bytearray()
    for size, blob in blobs:
        dim = 0 if size >= 256 else size
        entries.extend(struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(blob), offset))
        payload.extend(blob)
        offset += len(blob)

    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_bytes(header + bytes(entries) + bytes(payload))


def make_msix_tile_html(size: int, padding_pct: float = 0.16) -> str:
    """Full-bleed Cobalt Optical Glass MSIX tile (no nested inner squircle border)."""
    mark_size = round(size * (1.0 - 2 * padding_pct))
    return f"""<!DOCTYPE html>
<html><head><meta charset="utf-8"><style>
  html, body {{
    margin: 0; padding: 0; width: {size}px; height: {size}px; overflow: hidden;
    background: linear-gradient(135deg, #1A2436 0%, #111722 55%, #0D1117 100%);
    display: flex; align-items: center; justify-content: center;
  }}
</style></head><body>
  <svg xmlns="http://www.w3.org/2000/svg" width="{mark_size}" height="{mark_size}" viewBox="0 0 100 100" fill="none">
    <defs>
      <linearGradient id="h" x1="50" y1="9" x2="50" y2="91" gradientUnits="userSpaceOnUse">
        <stop offset="0%" stop-color="#F7F9FC"/>
        <stop offset="100%" stop-color="#D7E1EE"/>
      </linearGradient>
      <linearGradient id="c" x1="38" y1="38" x2="62" y2="62" gradientUnits="userSpaceOnUse">
        <stop offset="0%" stop-color="#6EB0FF"/>
        <stop offset="55%" stop-color="#2B7FFF"/>
        <stop offset="100%" stop-color="#1962D6"/>
      </linearGradient>
    </defs>
    <path fill="url(#h)" d="M9.5 43A41 41 0 0 1 90.5 43H74A25 25 0 0 0 26 43H9.5Z"/>
    <path fill="url(#h)" d="M90.5 57A41 41 0 0 1 9.5 57H26A25 25 0 0 0 74 57H90.5Z"/>
    <rect x="38" y="38" width="24" height="24" rx="6" fill="url(#c)"/>
  </svg>
</body></html>"""


def make_wizard_sidebar_html(app_icon_svg: str, lockup_dark_svg: str, scale: int) -> str:
    w = 164 * scale
    h = 314 * scale
    icon_sz = 76 * scale
    lockup_w = 110 * scale
    pad_x = 22 * scale
    foot_px = 10 * scale
    return f"""<!DOCTYPE html>
<html><head><meta charset="utf-8"><style>
  * {{ box-sizing: border-box; margin: 0; padding: 0; }}
  html, body {{
    width: {w}px; height: {h}px; overflow: hidden;
    font-family: 'Segoe UI', -apple-system, BlinkMacSystemFont, sans-serif;
    background: linear-gradient(180deg, #141B26 0%, #0D1117 100%);
    display: flex; flex-direction: column; align-items: center; justify-content: space-between;
    padding: {48 * scale}px {pad_x}px {24 * scale}px;
  }}
  .top-group {{
    display: flex; flex-direction: column; align-items: center; gap: {20 * scale}px;
  }}
  .icon-wrap {{ width: {icon_sz}px; height: {icon_sz}px; }}
  .icon-wrap svg {{ width: 100%; height: 100%; display: block; }}
  .wordmark {{ width: {lockup_w}px; height: auto; }}
  .wordmark svg {{ width: 100%; height: auto; display: block; }}
  .foot {{
    font-size: {foot_px}px; font-weight: 500; letter-spacing: 0.04em;
    color: #8B98AD; text-align: center;
  }}
</style></head><body>
  <div class="top-group">
    <div class="icon-wrap">{app_icon_svg}</div>
    <div class="wordmark">{lockup_dark_svg}</div>
  </div>
  <div class="foot">Native Windows Codecs</div>
</body></html>"""


def make_wizard_small_html(app_icon_svg: str, scale: int) -> str:
    w = 55 * scale
    h = 58 * scale
    icon_sz = 44 * scale
    return f"""<!DOCTYPE html>
<html><head><meta charset="utf-8"><style>
  html, body {{
    margin: 0; padding: 0; width: {w}px; height: {h}px; overflow: hidden;
    background: #FFFFFF;
    display: flex; align-items: center; justify-content: center;
  }}
  svg {{ width: {icon_sz}px; height: {icon_sz}px; display: block; }}
</style></head><body>{app_icon_svg}</body></html>"""


def make_github_banner_html(app_icon_svg: str, lockup_dark_svg: str) -> str:
    return f"""<!DOCTYPE html>
<html><head><meta charset="utf-8"><style>
  * {{ box-sizing: border-box; margin: 0; padding: 0; }}
  html, body {{
    width: 1280px; height: 640px; overflow: hidden;
    font-family: 'Segoe UI', -apple-system, BlinkMacSystemFont, sans-serif;
    background: linear-gradient(155deg, #141B26 0%, #0D1117 100%);
    color: #EFF2F7;
    display: flex; align-items: center; justify-content: center;
  }}
  .wrap {{
    display: flex; align-items: center; justify-content: center; gap: 60px;
    padding: 80px 96px; max-width: 100%;
  }}
  .icon-box {{
    width: 208px; height: 208px; flex-shrink: 0;
    filter: drop-shadow(0 16px 32px rgba(0, 0, 0, 0.45));
  }}
  .icon-box svg {{ width: 100%; height: 100%; display: block; }}
  .copy {{ display: flex; flex-direction: column; gap: 20px; }}
  .wordmark-only {{ height: 64px; }}
  .wordmark-only svg {{ height: 100%; width: auto; display: block; }}
  .tagline {{
    font-size: 24px; font-weight: 500; line-height: 1.35;
    color: #D7E1EE; white-space: nowrap; letter-spacing: -0.01em;
  }}
  .specs {{
    font-size: 15px; font-weight: 500; letter-spacing: 0.01em;
    color: #8B98AD;
  }}
  .specs span {{ color: #5BA0FF; margin: 0 10px; }}
</style></head><body>
  <div class="wrap">
    <div class="icon-box">{app_icon_svg}</div>
    <div class="copy">
      <div class="wordmark-only">
        <svg xmlns="http://www.w3.org/2000/svg" viewBox="118 24 246 52" fill="none">
          <path fill="#EFF2F7" fill-rule="evenodd" clip-rule="evenodd" d="M143 27A23 23 0 1 1 143 73A23 23 0 1 1 143 27ZM143 35A15 15 0 1 0 143 65A15 15 0 1 0 143 35Z"/>
          <path fill="#EFF2F7" d="M217 33.5A23 23 0 1 0 217 66.5L211.5 60.5A15 15 0 1 1 211.5 39.5Z"/>
          <path fill="#EFF2F7" d="M230 28H238V54A11 11 0 0 0 260 54V28H268V54A19 19 0 0 1 230 54V28Z"/>
          <path fill="#EFF2F7" d="M282 28H290V64H312V72H282V28Z"/>
          <path fill="#EFF2F7" fill-rule="evenodd" clip-rule="evenodd" d="M335 28H343L360 72H351L347 61H331L327 72H318L335 28ZM339 38L333.5 54H344.5L339 38Z"/>
        </svg>
      </div>
      <div class="tagline">See every pixel, vector, and frame natively on Windows.</div>
      <div class="specs">Pure Rust WIC<span>&middot;</span>Media Foundation<span>&middot;</span>0 MB Idle RAM<span>&middot;</span>100% Offline</div>
    </div>
  </div>
</body></html>"""


def main() -> int:
    edge = find_edge()
    app_icon_svg = (BRAND_DIR / "ocula-app-icon.svg").read_text(encoding="utf-8")
    wordmark_only_svg = (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="118 24 246 52" fill="none">'
        '<path fill="#EFF2F7" fill-rule="evenodd" clip-rule="evenodd" d="M143 27A23 23 0 1 1 143 73A23 23 0 1 1 143 27ZM143 35A15 15 0 1 0 143 65A15 15 0 1 0 143 35Z"/>'
        '<path fill="#EFF2F7" d="M217 33.5A23 23 0 1 0 217 66.5L211.5 60.5A15 15 0 1 1 211.5 39.5Z"/>'
        '<path fill="#EFF2F7" d="M230 28H238V54A11 11 0 0 0 260 54V28H268V54A19 19 0 0 1 230 54V28Z"/>'
        '<path fill="#EFF2F7" d="M282 28H290V64H312V72H282V28Z"/>'
        '<path fill="#EFF2F7" fill-rule="evenodd" clip-rule="evenodd" d="M335 28H343L360 72H351L347 61H331L327 72H318L335 28ZM339 38L333.5 54H344.5L339 38Z"/>'
        "</svg>"
    )

    WIN_DIR.mkdir(parents=True, exist_ok=True)
    MSIX_ASSETS_DIR.mkdir(parents=True, exist_ok=True)
    EXE_ASSETS_DIR.mkdir(parents=True, exist_ok=True)

    # 1. Master 1024x1024 RGBA app icon + crisp multi-size ICO frames
    print("Rendering 1024x1024 RGBA app icon master...")
    master_1024 = render_svg_rgba(edge, app_icon_svg, 1024)
    master_1024.save(WIN_DIR / "ocula-icon-1024.png", optimize=True)
    master_1024.resize((512, 512), Image.Resampling.LANCZOS).save(WIN_DIR / "ocula-icon-512.png", optimize=True)
    master_1024.resize((256, 256), Image.Resampling.LANCZOS).save(WIN_DIR / "ocula-icon-256.png", optimize=True)

    ico_sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    ico_frames: list[tuple[int, Image.Image]] = []
    for sz in ico_sizes:
        if sz <= 32:
            # Render small sizes directly at 4x then Lanczos-downsample for ultra-crisp edges
            hi = render_svg_rgba(edge, app_icon_svg, sz * 4)
            frame = hi.resize((sz, sz), Image.Resampling.LANCZOS)
        else:
            frame = master_1024.resize((sz, sz), Image.Resampling.LANCZOS)
        ico_frames.append((sz, frame))

    ico_path = WIN_DIR / "ocula.ico"
    write_hybrid_ico(ico_frames, ico_path)
    print(f"Wrote {ico_path} ({ico_path.stat().st_size} bytes, {len(ico_frames)} sizes)")

    # 2. MSIX Assets (exact manifest dimensions, full-bleed Cobalt Optical Glass tile)
    with tempfile.TemporaryDirectory(prefix="ocula-msix-") as tmp:
        tmp_path = Path(tmp)
        msix_specs = [
            ("StoreLogo.png", 50, 0.16),
            ("Square44x44Logo.png", 44, 0.14),
            ("Square150x150Logo.png", 150, 0.20),
        ]
        for fname, sz, pad in msix_specs:
            # Render at 4x for crisp supersampled anti-aliasing
            hi_png = tmp_path / f"hi_{fname}"
            render_html_to_png(edge, make_msix_tile_html(sz * 4, pad), sz * 4, sz * 4, hi_png)
            out_file = MSIX_ASSETS_DIR / fname
            Image.open(hi_png).convert("RGBA").resize((sz, sz), Image.Resampling.LANCZOS).save(out_file, optimize=True)
            print(f"Wrote {out_file} ({sz}x{sz}, {out_file.stat().st_size} bytes)")

        # 3. Inno Setup Wizard Bitmaps (24-bit uncompressed BMP required by Inno Setup)
        for suffix, scale in [("", 1), ("-200", 2)]:
            sb_png = tmp_path / f"sidebar{suffix}.png"
            render_html_to_png(edge, make_wizard_sidebar_html(app_icon_svg, wordmark_only_svg, scale), 164 * scale, 314 * scale, sb_png)
            sb_bmp = EXE_ASSETS_DIR / f"wizard-sidebar{suffix}.bmp"
            Image.open(sb_png).convert("RGB").save(sb_bmp, format="BMP")
            print(f"Wrote {sb_bmp} ({164 * scale}x{314 * scale}, {sb_bmp.stat().st_size} bytes)")

            sm_png = tmp_path / f"small{suffix}.png"
            render_html_to_png(edge, make_wizard_small_html(app_icon_svg, scale), 55 * scale, 58 * scale, sm_png)
            sm_bmp = EXE_ASSETS_DIR / f"wizard-small{suffix}.bmp"
            Image.open(sm_png).convert("RGB").save(sm_bmp, format="BMP")
            print(f"Wrote {sm_bmp} ({55 * scale}x{58 * scale}, {sm_bmp.stat().st_size} bytes)")

    # 4. GitHub / Release Hero Banner (1280x640)
    banner_png = BRAND_DIR / "ocula-banner.png"
    render_html_to_png(edge, make_github_banner_html(app_icon_svg, wordmark_only_svg), 1280, 640, banner_png)
    print(f"Wrote {banner_png} (1280x640, {banner_png.stat().st_size} bytes)")

    return 0


if __name__ == "__main__":
    sys.exit(main())
