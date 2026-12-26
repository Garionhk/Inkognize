"""Draws synthetic notebook photos, to try the app before real photos exist.

They are easier than real pages: computer fonts, flat paper, no curl.
Usage: python scripts/make_samples.py samples        (needs Pillow and numpy)
"""
import random
import sys
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter, ImageFont

FONTS = Path("C:/Windows/Fonts")
HANDS = ["Inkfree.ttf", "segoepr.ttf", "comic.ttf"]
NOTES = ["Ideas for the garden shelf", "call the printer about paper", "budget: 1200 for March",
         "try a lighter blue for the logo", "meeting moved to Thursday", "why does the hinge squeak?",
         "read chapter 4 again", "sketch three layouts first", "ask about the delivery date"]
ZH = ["今日開會討論新產品", "記得買墨水同筆記本", "星期四交設計初稿", "書架尺寸要再量一次", "下個月去台北"]
W, H = 1500, 2100
# Line distance and paper color for each notebook. A01 and A02 are identical.
BOOKS = {"A01": (63, (246, 243, 232)), "A02": (63, (246, 243, 232)), "A03": (80, (250, 250, 250)),
         "A04": (52, (240, 244, 246)), "A05": (0, (247, 240, 222))}


def font(name, size):
    return ImageFont.truetype(str(FONTS / name), size)


def page(rng, book, code, side):
    gap, paper = BOOKS[book]
    img = Image.new("RGB", (W, H), paper)
    d = ImageDraw.Draw(img)
    if gap:
        for y in range(260, H - 60, gap):
            d.line([(0, y), (W, y)], fill=tuple(int(c * .8) for c in paper), width=3)
    hand = rng.choice(HANDS)
    step = gap or 70
    ink = rng.choice([(28, 34, 74), (25, 25, 28), (30, 60, 130)])
    y = 260 + step * 2
    while y < H - 300:
        text, face = (rng.choice(ZH), "kaiu.ttf") if rng.random() < .35 else (rng.choice(NOTES), hand)
        d.text((130 + rng.randint(0, 60), y), text, font=font(face, int(step * .8)), fill=ink, anchor="ls")
        y += step * rng.choice([1, 1, 2, 3])
    if code:
        f = font(hand, 74)
        width = int(d.textlength(code, font=f))
        x0 = 70 if side == "left" else W - 70 - width - 60
        y0, x1, y1 = 60, x0 + width + 60, 175
        j = lambda: rng.randint(-5, 5)
        p = [(x0 + j(), y0 + j()), (x1 + j(), y0 + j()), (x1 + j(), y1 + j()), (x0 + j(), y1 + j())]
        d.line(p + [p[0], p[1]], fill=ink, width=7, joint="curve")
        d.text(((x0 + x1) // 2, (y0 + y1) // 2), code, font=f, fill=ink, anchor="mm")
    return img


def photo(rng, sheet, dark=False):
    w, h = sheet.size
    cw, ch = int(w * 1.25), int(h * 1.2)
    j = lambda: rng.randint(-int(w * .035), int(w * .035))
    x0, y0 = (cw - w) // 2, (ch - h) // 2
    dst = [(x0 + j(), y0 + j()), (x0 + w + j(), y0 + j()), (x0 + w + j(), y0 + h + j()), (x0 + j(), y0 + h + j())]
    src = [(0, 0), (w, 0), (w, h), (0, h)]
    rows, rhs = [], []
    for (x, y), (u, v) in zip(dst, src):
        rows += [[x, y, 1, 0, 0, 0, -u * x, -u * y], [0, 0, 0, x, y, 1, -v * x, -v * y]]
        rhs += [u, v]
    coeffs = np.linalg.solve(np.array(rows, float), np.array(rhs, float))
    warp = lambda im: im.transform((cw, ch), Image.Transform.PERSPECTIVE, coeffs, Image.Resampling.BICUBIC)
    desk = Image.new("RGB", (cw, ch), rng.choice([(92, 62, 40), (60, 62, 66), (120, 84, 52)]))
    desk.paste(warp(sheet), (0, 0), warp(Image.new("L", sheet.size, 255)))
    a = np.asarray(desk.filter(ImageFilter.GaussianBlur(1.1 if dark else .6)), float)
    yy, xx = np.mgrid[0:ch, 0:cw]
    angle = rng.random() * 6.28
    light = 1 + (.32 if dark else .15) * ((xx / cw - .5) * np.cos(angle) + (yy / ch - .5) * np.sin(angle)) * 2
    a = a * light[..., None] * (.55 if dark else .95) * np.array([1.03, 1, .9 if dark else .97])
    a += np.random.default_rng(rng.randint(0, 9999)).normal(0, 7 if dark else 3, a.shape)
    return Image.fromarray(a.clip(0, 255).astype("uint8"))


def spread(left, right):
    sheet = Image.new("RGB", (W * 2, H))
    sheet.paste(left, (0, 0))
    sheet.paste(right, (W, 0))
    a = np.asarray(sheet, float)
    a *= (1 - .4 * np.exp(-((np.arange(W * 2) - W) / 45.) ** 2))[None, :, None]
    return Image.fromarray(a.astype("uint8"))


def main(out):
    rng = random.Random(7)
    out.mkdir(parents=True, exist_ok=True)
    save = lambda im, name: im.save(out / f"{name}.jpg", quality=90)
    for book in BOOKS:
        for n in (3, 12, 47, 108):
            side = "left" if n % 2 == 0 else "right"
            save(photo(rng, page(rng, book, f"{book}-{n}", side), dark=n in (12, 47)), f"{book}-{n}")
        save(photo(rng, page(rng, book, None, "left")), f"none {book}")
    both = lambda b, l, r: spread(page(rng, b, l, "left"), page(rng, b, r, "right"))
    save(photo(rng, both("A03", "A03-20", "A03-21")), "A03-20+A03-21")
    save(photo(rng, both("A01", "A01-30", None)), "A01-30+none")
    save(photo(rng, both("A04", None, "A04-9"), dark=True), "none+A04-9")


main(Path(sys.argv[1] if len(sys.argv) > 1 else "samples"))
