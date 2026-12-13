"""Apex's brand mark: the authentic faceted panther derived directly from `docs/assets/icon.png`.

Running this script writes into `rust/crates/apex/assets/brand/`:

- `mark-dark@2x.png`, `mark-light@2x.png`: the title-bar mark, 40 px, drawn at 20;
- `emblem-dark@2x.png`, `emblem-light@2x.png`: the Start screen's engraved emblem, 104 px, drawn at 52;

and a contact sheet for review into `rust/target/brand/sheet.png`.

    python -I rust/tools/brand/make_mark.py        (from the repository root)

Every variant keeps the exact geometry and facet shading of `docs/assets/icon.png` while optically lifting contrast
for dark title bars, grounding slate facets for light bars, and engraving the Start screen emblem cleanly onto the
active card surface. Eye hues follow `titanium/tokens/themes.json`.
"""

import json
import math
import os
import sys

from PIL import Image, ImageDraw, ImageFilter, ImageFont

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", "..", ".."))
OUT = os.path.join(ROOT, "rust", "crates", "apex", "assets", "brand")
SHEET = os.path.join(ROOT, "rust", "target", "brand")
THEMES = os.path.join(os.path.dirname(ROOT), "titanium-kit", "crates", "titanium", "tokens", "themes.json")
OLD_LOGO = os.path.join(ROOT, "docs", "assets", "icon.png")


# ── Colour ──────────────────────────────────────────────────────────────────────────────────────────────────────────

def oklch_to_srgb(l, c, h):
    """OKLCH to gamma-encoded sRGB 0-255, clipped to gamut (the same maths as titanium's color.rs)."""
    a, b = c * math.cos(math.radians(h)), c * math.sin(math.radians(h))
    l_ = l + 0.3963377774 * a + 0.2158037573 * b
    m_ = l - 0.1055613458 * a - 0.0638541728 * b
    s_ = l - 0.0894841775 * a - 1.2914855480 * b
    lc, mc, sc = l_ ** 3, m_ ** 3, s_ ** 3
    rgb = (
        4.0767416621 * lc - 3.3077115913 * mc + 0.2309699292 * sc,
        -1.2684380046 * lc + 2.6097574011 * mc - 0.3413193965 * sc,
        -0.0041960863 * lc - 0.7034186147 * mc + 1.7076147010 * sc,
    )

    def enc(v):
        v = min(max(v, 0.0), 1.0)
        return 12.92 * v if v <= 0.0031308 else 1.055 * v ** (1 / 2.4) - 0.055

    return tuple(round(enc(v) * 255) for v in rgb)


def load_themes():
    with open(THEMES, encoding="utf-8") as f:
        return json.load(f)


def square_trimmed(src, pad_frac=0.04):
    """Crops `src` to its opaque bounding box and centres it in a square canvas with a small margin."""
    rgba = src.convert("RGBA")
    bbox = rgba.getbbox()
    cropped = rgba.crop(bbox) if bbox else rgba
    side = max(cropped.width, cropped.height)
    pad = round(side * pad_frac)
    canvas = Image.new("RGBA", (side + 2 * pad, side + 2 * pad), (0, 0, 0, 0))
    canvas.paste(cropped, (pad + (side - cropped.width) // 2, pad + (side - cropped.height) // 2))
    return canvas


def recolor_panther(src, mode, dark_hue, light_hue):
    """Remaps the master faceted panther pixels for dark/light title bars and engraved Start emblems."""
    out = Image.new("RGBA", src.size, (0, 0, 0, 0))
    px_in = src.load()
    px_out = out.load()
    w, h = src.size

    eye_dark = oklch_to_srgb(0.88, 0.155, dark_hue)
    eye_light = oklch_to_srgb(0.68, 0.145, light_hue)
    eye_emb_dark = oklch_to_srgb(0.84, 0.135, dark_hue)
    eye_emb_light = oklch_to_srgb(0.55, 0.125, light_hue)

    for y in range(h):
        for x in range(w):
            r, g, b, a = px_in[x, y]
            if a == 0:
                continue
            luma = (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255.0
            is_eye = (b - r) > 45 and (g - r) > 35
            is_socket = (not is_eye) and luma < 0.16

            if mode == "mark-dark":
                if is_eye:
                    px_out[x, y] = eye_dark + (a,)
                elif is_socket:
                    px_out[x, y] = oklch_to_srgb(0.14, 0.01, 250) + (a,)
                else:
                    # Remap original slate facets (~0.26..0.68) into crisp bright anodized slate (0.58..0.90).
                    t = min(max((luma - 0.24) / 0.44, 0.0), 1.0)
                    px_out[x, y] = oklch_to_srgb(0.58 + 0.32 * t, 0.022, 250) + (a,)

            elif mode == "mark-light":
                if is_eye:
                    px_out[x, y] = eye_light + (a,)
                elif is_socket:
                    px_out[x, y] = oklch_to_srgb(0.16, 0.02, 255) + (a,)
                else:
                    # Rich deep slate facets (0.24..0.54) that read crisply on light alabaster chrome.
                    t = min(max((luma - 0.24) / 0.44, 0.0), 1.0)
                    px_out[x, y] = oklch_to_srgb(0.24 + 0.30 * t, 0.030, 255) + (a,)

            elif mode == "emblem-dark":
                if is_eye:
                    px_out[x, y] = eye_emb_dark + (round(a * 0.62),)
                elif is_socket:
                    px_out[x, y] = (0, 0, 0, round(a * 0.28))
                else:
                    # Subtle white engraving modulated by the original facet highlights.
                    t = min(max((luma - 0.24) / 0.44, 0.0), 1.0)
                    px_out[x, y] = (232, 238, 246, round(a * (0.09 + 0.14 * t)))

            elif mode == "emblem-light":
                if is_eye:
                    px_out[x, y] = eye_emb_light + (round(a * 0.65),)
                elif is_socket:
                    px_out[x, y] = (15, 20, 30, round(a * 0.24))
                else:
                    t = min(max((luma - 0.24) / 0.44, 0.0), 1.0)
                    # Darker facets etch slightly deeper than highlight plates on paper.
                    px_out[x, y] = (20, 26, 36, round(a * (0.19 - 0.09 * t)))

    return out


def downscale(img, size, sharpen=False):
    resized = img.convert("RGBa").resize((size, size), Image.LANCZOS).convert("RGBA")
    if sharpen:
        # Gentle unsharp pass on RGB channels only (preserving clean alpha edges).
        r, g, b, a = resized.split()
        rgb = Image.merge("RGB", (r, g, b)).filter(ImageFilter.UnsharpMask(radius=0.8, percent=75, threshold=2))
        r2, g2, b2 = rgb.split()
        resized = Image.merge("RGBA", (r2, g2, b2, a))
    return resized


def make_all(themes):
    dark_hue = themes["graphite"]["accent"][2]
    light_hue = themes["light"]["accent"][2]
    master = square_trimmed(Image.open(OLD_LOGO), pad_frac=0.04)
    return {
        "mark-dark@2x.png": downscale(recolor_panther(master, "mark-dark", dark_hue, light_hue), 40, sharpen=True),
        "mark-light@2x.png": downscale(recolor_panther(master, "mark-light", dark_hue, light_hue), 40, sharpen=True),
        "emblem-dark@2x.png": downscale(recolor_panther(master, "emblem-dark", dark_hue, light_hue), 104, sharpen=False),
        "emblem-light@2x.png": downscale(recolor_panther(master, "emblem-light", dark_hue, light_hue), 104, sharpen=False),
    }


# ── Contact sheet ───────────────────────────────────────────────────────────────────────────────────────────────────

def font(size, bold=False):
    path = os.path.join(os.environ.get("WINDIR", "C:\\Windows"), "Fonts", "segoeuib.ttf" if bold else "segoeui.ttf")
    try:
        return ImageFont.truetype(path, size)
    except OSError:
        return ImageFont.load_default()


def at_1x(png):
    return png.convert("RGBa").reduce(2).convert("RGBA")


def zoom(img, k):
    return img.resize((img.width * k, img.height * k), Image.NEAREST)


def sheet(pngs, themes):
    old = Image.open(OLD_LOGO).convert("RGBa").resize((20, 20), Image.LANCZOS).convert("RGBA")
    old96 = Image.open(OLD_LOGO).convert("RGBa").resize((96, 96), Image.LANCZOS).convert("RGBA")
    rows = []
    f, fb = font(13), font(12, True)
    for tid in ["graphite", "slate", "midnight", "treyarch", "light"]:
        t = themes[tid]
        bar = oklch_to_srgb(*t["base"])
        card = oklch_to_srgb(*t["card"])
        fg = oklch_to_srgb(*t["fg"])
        family = "light" if tid == "light" else "dark"
        mark2 = pngs["mark-%s@2x.png" % family]
        mark1 = at_1x(mark2)
        emb2 = pngs["emblem-%s@2x.png" % family]
        emb1 = at_1x(emb2)
        w, h = 1500, 200
        row = Image.new("RGBA", (w, h), bar + (255,))
        d = ImageDraw.Draw(row)
        d.text((8, 6), tid, fill=fg, font=fb)
        for i, (m, label) in enumerate([(old, "old"), (mark1, "new")]):
            y = 30 + i * 34
            row.alpha_composite(m, (14, y + 4))
            for j, word in enumerate(["File", "Edit", "View", "Asset"]):
                d.text((44 + j * 42, y + 5), word, fill=fg, font=f)
            d.text((230, y + 8), label, fill=oklch_to_srgb(*t["subtle"]), font=font(10))
        row.alpha_composite(mark2, (14, 104))
        d.text((60, 118), "@2x", fill=oklch_to_srgb(*t["subtle"]), font=font(10))
        row.alpha_composite(zoom(old, 8), (270, 20))
        row.alpha_composite(zoom(mark1, 8), (440, 20))
        d.rectangle((620, 0, w, h), fill=card)
        row.alpha_composite(emb1, (640, 20))
        row.alpha_composite(emb2, (710, 20))
        row.alpha_composite(zoom(emb1, 3), (830, 20))
        d.text((640, 80), "Black Ops III · 583 assets · 12 GDTs", fill=oklch_to_srgb(*t["subtle"]), font=font(12))
        d.text((640, 104), "Recent", fill=fg, font=font(14, True))
        row.alpha_composite(old96, (1190, 40))
        rows.append(row)
    out = Image.new("RGBA", (rows[0].width, sum(r.height for r in rows)))
    y = 0
    for r in rows:
        out.paste(r, (0, y))
        y += r.height
    return out


def main():
    themes = load_themes()
    pngs = make_all(themes)
    os.makedirs(OUT, exist_ok=True)
    for name, img in pngs.items():
        img.save(os.path.join(OUT, name), optimize=True)
    os.makedirs(SHEET, exist_ok=True)
    sheet(pngs, themes).save(os.path.join(SHEET, "sheet.png"))
    print("wrote", OUT, "and", os.path.join(SHEET, "sheet.png"))


if __name__ == "__main__":
    sys.exit(main())
