"""Generate official SONAIRE by BenniX application, tray, and Inno Setup wizard assets
from the verified brand kit (`brand/SONAIRE-by-BenniX/SONAIRE`)."""

import shutil
import struct
import sys
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw

if hasattr(sys.stdout, "reconfigure"):
    sys.stdout.reconfigure(encoding="utf-8")

ROOT = Path(__file__).resolve().parents[2]
BRAND = ROOT / "brand" / "SONAIRE-by-BenniX" / "SONAIRE"
ASSETS = ROOT / "soundcard" / "assets"
BRAND_OUT = ASSETS / "brand"
BRAND_OUT.mkdir(parents=True, exist_ok=True)


def write_bmp_24(path: Path, rgb: np.ndarray) -> None:
    h, w, _ = rgb.shape
    row_stride = (w * 3 + 3) & ~3
    buf = bytearray(row_stride * h)
    for y in range(h):
        by = h - 1 - y
        off = by * row_stride
        buf[off : off + w * 3] = rgb[y, :, ::-1].tobytes()
    file_size = 54 + len(buf)
    hdr = struct.pack("<2sIHHI", b"BM", file_size, 0, 0, 54)
    dib = struct.pack("<IIIHHIIIIII", 40, w, h, 1, 24, 0, len(buf), 2835, 2835, 0, 0)
    path.write_bytes(hdr + dib + bytes(buf))


def apply_luxury_squircle(img_rgba: Image.Image, size: int) -> Image.Image:
    """Apply continuous-curvature Apple macOS 27 squircle + delicate champagne specular rim."""
    im = img_rgba.convert("RGBA").resize((size, size), Image.Resampling.LANCZOS)
    arr = np.array(im, dtype=np.float32)

    yy, xx = np.mgrid[0:size, 0:size].astype(np.float32)
    nx = (xx + 0.5) / size * 2.0 - 1.0
    ny = (yy + 0.5) / size * 2.0 - 1.0

    d = (np.abs(nx) ** 5.0 + np.abs(ny) ** 5.0) ** 0.2
    edge = 0.96
    mask = np.clip((edge - d) * size * 0.45 + 0.5, 0.0, 1.0)

    # Subtle brushed champagne-gold top-left glass rim (#FFE5AF -> #C99E60)
    rim_outer = mask
    rim_inner = np.clip((edge - 0.032 - d) * size * 0.45 + 0.5, 0.0, 1.0)
    rim = np.clip(rim_outer - rim_inner, 0.0, 1.0)
    light = np.clip((-ny * 0.7 - nx * 0.45) * 0.6 + 0.55, 0.18, 1.0)
    rim_strength = rim * 0.42 * light

    arr[..., 0] = np.clip(arr[..., 0] * (1.0 - rim_strength) + 245.0 * rim_strength, 0, 255)
    arr[..., 1] = np.clip(arr[..., 1] * (1.0 - rim_strength) + 218.0 * rim_strength, 0, 255)
    arr[..., 2] = np.clip(arr[..., 2] * (1.0 - rim_strength) + 162.0 * rim_strength, 0, 255)
    arr[..., 3] = np.clip(arr[..., 3] * mask, 0, 255)
    return Image.fromarray(arr.astype(np.uint8), mode="RGBA")


def trim_transparent(im: Image.Image) -> Image.Image:
    bbox = im.getbbox()
    return im.crop(bbox) if bbox else im


def main() -> None:
    # 1. Copy official multi-size Windows .ico (10 sizes 16..256px, widened dial notch)
    shutil.copy2(BRAND / "App" / "SONAIRE.ico", ASSETS / "app.ico")

    # 2. Copy official vector brand marks for Dark & Light UI themes
    svg_map = {
        BRAND / "Logo" / "SONAIRE-Horizontal-on-Dark.svg": BRAND_OUT / "logo-horizontal-dark.svg",
        BRAND / "Logo" / "SONAIRE-Horizontal-on-Light.svg": BRAND_OUT / "logo-horizontal-light.svg",
        BRAND / "Logo" / "SONAIRE-by-BenniX-on-Dark.svg": BRAND_OUT / "logo-stacked-dark.svg",
        BRAND / "Logo" / "SONAIRE-by-BenniX-on-Light.svg": BRAND_OUT / "logo-stacked-light.svg",
        BRAND / "Symbol" / "SONAIRE-Champagne.svg": BRAND_OUT / "symbol-champagne.svg",
    }
    for src, dst in svg_map.items():
        shutil.copy2(src, dst)

    # 3. High-res 256px squircle icon + 64px window taskbar RGBA from official SONAIRE-1024.png
    src_app_1024 = Image.open(BRAND / "App" / "SONAIRE-1024.png").convert("RGBA")
    icon_256 = apply_luxury_squircle(src_app_1024, 256)
    icon_256.save(ASSETS / "app_icon_256.png", format="PNG", optimize=True)

    icon_64 = apply_luxury_squircle(src_app_1024, 64)
    (ASSETS / "icon_64.rgba").write_bytes(np.array(icon_64, dtype=np.uint8).tobytes())

    # 4. Crisp 64x64 transparent Champagne-Gold System Tray icon (zero black box in taskbar tray!)
    sym_champagne = trim_transparent(
        Image.open(BRAND / "Symbol" / "SONAIRE-Champagne.png").convert("RGBA")
    )
    tray_canvas = Image.new("RGBA", (64, 64), (0, 0, 0, 0))
    sym_fit = sym_champagne.resize((58, 58), Image.Resampling.LANCZOS)
    tray_canvas.alpha_composite(sym_fit, (3, 3))
    (ASSETS / "tray_64.rgba").write_bytes(np.array(tray_canvas, dtype=np.uint8).tobytes())

    # 5. Luxury Matte-Obsidian & Brushed Champagne Inno Setup Wizard Sidebar (164x314)
    w, h = 164, 314
    yy, xx = np.mgrid[0:h, 0:w].astype(np.float32)
    u, v = xx / w, yy / h
    bg = np.zeros((h, w, 3), dtype=np.float32)
    # Deep obsidian studio velvet (#0F0E0E -> #1A1612) with subtle champagne spotlight behind emblem
    spot = np.exp(-((u - 0.5) ** 2 * 3.8 + (v - 0.36) ** 2 * 5.2))
    bg[..., 0] = 15.0 + 34.0 * spot + 6.0 * (1.0 - v)
    bg[..., 1] = 14.0 + 25.0 * spot + 5.0 * (1.0 - v)
    bg[..., 2] = 14.0 + 14.0 * spot + 4.0 * (1.0 - v)
    # Fine vertical brushed champagne hairline on right edge (1px divider against wizard body)
    bg[:, w - 1, 0] = 148.0
    bg[:, w - 1, 1] = 120.0
    bg[:, w - 1, 2] = 74.0

    sidebar = Image.fromarray(np.clip(bg, 0, 255).astype(np.uint8), mode="RGB").convert("RGBA")

    # Place official stacked SONAIRE by BenniX on-Dark transparent lockup crisply centered!
    stacked_dark = trim_transparent(
        Image.open(BRAND / "Logo" / "SONAIRE-by-BenniX-on-Dark.png").convert("RGBA")
    )
    target_w = 132
    target_h = max(1, int(round(stacked_dark.height * (target_w / stacked_dark.width))))
    stacked_resized = stacked_dark.resize((target_w, target_h), Image.Resampling.LANCZOS)
    ox = (w - target_w) // 2
    oy = 78
    sidebar.alpha_composite(stacked_resized, (ox, oy))

    # Add refined minimalist champagne architectural rules below lockup
    draw = ImageDraw.Draw(sidebar, "RGBA")
    rule_y = oy + target_h + 26
    draw.line([(36, rule_y), (w - 36, rule_y)], fill=(206, 174, 120, 140), width=1)
    # Subtle geometric diamond hallmark centered on the hairline
    cx = w // 2
    draw.polygon([(cx, rule_y - 3), (cx + 3, rule_y), (cx, rule_y + 3), (cx - 3, rule_y)], fill=(235, 206, 152, 210))
    # Delicate bottom hairline border
    draw.line([(24, h - 22), (w - 24, h - 22)], fill=(206, 174, 120, 65), width=1)

    write_bmp_24(ASSETS / "wizard_sidebar.bmp", np.array(sidebar.convert("RGB"), dtype=np.uint8))

    # 6. Luxury 55x58 Header Icon Badge (wizard_small.bmp)
    sm = Image.new("RGBA", (55, 58), (246, 246, 248, 255))
    badge_50 = apply_luxury_squircle(src_app_1024, 50)
    sm.alpha_composite(badge_50, (2, 4))
    write_bmp_24(ASSETS / "wizard_small.bmp", np.array(sm.convert("RGB"), dtype=np.uint8))

    print("OK: Synced all official SONAIRE by BenniX brand assets!")
    for p in [
        ASSETS / "app.ico",
        ASSETS / "app_icon_256.png",
        ASSETS / "icon_64.rgba",
        ASSETS / "tray_64.rgba",
        ASSETS / "wizard_sidebar.bmp",
        ASSETS / "wizard_small.bmp",
    ]:
        print(f"  - {p.name}: {p.stat().st_size:,} bytes")


if __name__ == "__main__":
    main()
