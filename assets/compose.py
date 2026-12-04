#!/usr/bin/env python3
"""Builds the README hero, social preview and feature icons from the artwork.

The artwork in assets/art/ has no text in it (made with ChatGPT image generation,
prompts in assets/README.md). All text is drawn here, so wording and spelling stay
under our control and can change without regenerating any art.

Every image comes in a light and a dark variant whose background matches GitHub's
page colour exactly (#FFFFFF and #0D1117), so on GitHub the art sits directly on
the page with no visible box. The icons are cut out to transparent PNGs so they
also sit cleanly on striped table rows.

    python3 assets/compose.py

Needs Pillow, numpy, and the Inter and DejaVu Sans Mono fonts (paths below).
"""
import pathlib

import numpy as np
from PIL import Image, ImageDraw, ImageFont

HERE = pathlib.Path(__file__).resolve().parent
ART = HERE / "art"
ICONS = HERE / "icons"

FONTS = pathlib.Path("/usr/share/fonts/opentype/inter")
DISPLAY = FONTS / "InterDisplay-ExtraBold.otf"
BOLD = FONTS / "InterDisplay-Bold.otf"
MEDIUM = FONTS / "Inter-Medium.otf"
MONO = pathlib.Path("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf")

AMBER = (245, 158, 11)
THEMES = {
    "light": {"page": (255, 255, 255), "ink": (15, 23, 42), "muted": (100, 116, 139), "chip": (246, 248, 250),
              "chip_line": (209, 217, 224), "code": (31, 35, 40)},
    "dark": {"page": (13, 17, 23), "ink": (240, 246, 252), "muted": (145, 152, 161), "chip": (21, 27, 35),
             "chip_line": (61, 68, 77), "code": (230, 237, 243)},
}

TITLE = "Build Shopify apps\nin Rust."
SUBTITLE = "Auth · Tokens · Webhooks · Billing · Extensions"
INSTALL = "cargo add laravel-shopkit"
ICON_NAMES = ["auth", "tokens", "webhooks", "billing", "extensions", "testing"]


def font(path, size):
    return ImageFont.truetype(str(path), round(size))


def on_page(art, page):
    """Lifts the subject off the generated background and puts it on the exact page colour.

    Generated backgrounds are never perfectly flat (faint gradients and vignettes), and
    any difference from GitHub's page colour shows as a box. A soft mask around
    everything that differs from the background keeps the subject and its glow and
    drops the rest.
    """
    from PIL import ImageFilter
    a = np.asarray(art).astype("int16")
    border = np.concatenate([a[:6].reshape(-1, 3), a[-6:].reshape(-1, 3), a[:, :6].reshape(-1, 3), a[:, -6:].reshape(-1, 3)])
    bg = np.median(border, axis=0)
    diff = np.abs(a - bg).max(axis=2)
    mask = Image.fromarray(((diff > 14) * 255).astype("uint8"))
    r = max(art.width // 60, 4)
    mask = mask.filter(ImageFilter.MaxFilter(2 * (r // 2) + 1)).filter(ImageFilter.GaussianBlur(r * 2))
    base = Image.new("RGB", art.size, page)
    return Image.composite(art, base, mask)


def wordmark(draw, x, y, size, ink):
    f = font(DISPLAY, size)
    draw.text((x, y), "Shop", font=f, fill=ink)
    draw.text((x + draw.textlength("Shop", font=f), y), "Kit", font=f, fill=AMBER)


def code_chip(draw, x, y, size, t):
    f = font(MONO, size)
    text = "$ " + INSTALL
    w = draw.textlength(text, font=f)
    pad = size * 0.9
    h = size * 2.4
    draw.rounded_rectangle([x, y, x + w + pad * 2, y + h], radius=h * 0.28, fill=t["chip"],
                           outline=t["chip_line"], width=2)
    draw.text((x + pad, y + h / 2), "$", font=f, fill=AMBER, anchor="lm")
    draw.text((x + pad + draw.textlength("$ ", font=f), y + h / 2), INSTALL, font=f, fill=t["code"], anchor="lm")


def hero(theme, width=1600, height=640, unit=24, out=None, art_scale=1.0, art_right=0.0):
    t = THEMES[theme]
    art = Image.open(ART / f"hero-{theme}.png").convert("RGB")
    h = round(height * art_scale)
    w = round(art.width * h / art.height)
    art = on_page(art.resize((w, h), Image.LANCZOS), t["page"])
    img = Image.new("RGB", (width, height), t["page"])
    img.paste(art, (width - w + round(w * art_right), (height - h) // 2))
    draw = ImageDraw.Draw(img)

    x = round(width * 0.06)
    title = font(BOLD, unit * 3.1)
    block = unit * (4.2 + 8.0 + 3.2 + 3.0)
    y = round((height - block) / 2)
    wordmark(draw, x, y, unit * 2.2, t["ink"])
    y += unit * 4.2
    draw.multiline_text((x, y), TITLE, font=title, fill=t["ink"], spacing=unit * 0.35)
    y += unit * 8.0
    draw.text((x, y), SUBTITLE, font=font(MEDIUM, unit * 1.05), fill=t["muted"])
    y += unit * 3.2
    code_chip(draw, x, y, unit * 0.95, t)
    name = out or f"hero-{theme}.png"
    img.save(HERE / name, optimize=True)
    print("wrote", name, img.size)


def color_to_alpha(rgb, bg):
    """GIMP-style colour-to-alpha: removes the background colour, keeping glows and shadows."""
    c = rgb.astype("float32")
    b = np.array(bg, dtype="float32")
    above = np.where(b < 255, (c - b) / np.maximum(255 - b, 1), 0)
    below = np.where(b > 0, (b - c) / np.maximum(b, 1), 0)
    a = np.clip(np.max(np.where(c > b, above, below), axis=2), 0, 1)
    safe = np.maximum(a, 1e-4)[..., None]
    out = np.clip((c - b) / safe + b, 0, 255)
    return np.dstack([out, a * 255]).astype("uint8")


def icons(theme, size=160):
    t = THEMES[theme]
    sheet = np.asarray(Image.open(ART / f"icons-{theme}.png").convert("RGB"))
    bg = np.median(np.concatenate([sheet[:8].reshape(-1, 3), sheet[-8:].reshape(-1, 3)]), axis=0)
    diff = np.abs(sheet.astype("int16") - bg.astype("int16")).max(axis=2) > 18
    H, W = diff.shape
    ICONS.mkdir(exist_ok=True)
    for i, name in enumerate(ICON_NAMES):
        col, row = i % 3, i // 3
        x0, x1 = col * W // 3, (col + 1) * W // 3
        y0, y1 = row * H // 2, (row + 1) * H // 2
        ys, xs = np.nonzero(diff[y0:y1, x0:x1])
        # Bounding box of the icon inside its cell, made square with a little air.
        cx, cy = x0 + (xs.min() + xs.max()) / 2, y0 + (ys.min() + ys.max()) / 2
        half = max(xs.max() - xs.min(), ys.max() - ys.min()) / 2 * 1.12
        box = [int(cx - half), int(cy - half), int(cx + half), int(cy + half)]
        crop = sheet[max(box[1], 0):box[3], max(box[0], 0):box[2]]
        rgba = Image.fromarray(color_to_alpha(crop, bg), "RGBA").resize((size, size), Image.LANCZOS)
        rgba.save(ICONS / f"{name}-{theme}.png", optimize=True)
    print("wrote icons", theme, "background", bg.astype(int).tolist())


if __name__ == "__main__":
    for theme in THEMES:
        hero(theme, art_scale=1.18, art_right=-0.03)
        icons(theme)
    hero("dark", 1280, 640, 21, out="social-preview.png", art_scale=1.02, art_right=-0.03)
