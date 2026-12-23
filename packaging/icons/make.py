#!/usr/bin/env python3
"""
Make the icons of the client from the mark of the title bar:

    apps/parties-setup/res/parties.ico       Windows, 16 to 256 pixels
    apps/parties-release/res/AppIcon.icns    macOS, 16 to 1024 pixels

Requirements:
    pip install pillow
    ImageMagick with librsvg, `magick` in PATH

Usage:
    python packaging/icons/make.py
"""

import io
import re
import struct
import subprocess
from pathlib import Path

from PIL import Image

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
ICO = ROOT / "apps/parties-setup/res/parties.ico"
ICNS = ROOT / "apps/parties-release/res/AppIcon.icns"

# `Tokens::accent` and `Tokens::on_accent` of the light Night.
ACCENT = "#8FDCFF"
ON_ACCENT = "#0A0A0C"

# The radius of the corners, as a part of the side: what macOS has.
CORNER = 185.4 / 824

# Every picture is drawn this many times larger and averaged down.
OVERSAMPLING = 8

# Up to this side of the square the bits of the mark run together, and the
# simplified drawing takes its place.
SMALL_UP_TO = 20

# A picture of an `.ico` below this side is a bitmap, which every reader knows.
ICO_PNG_FROM = 256
ICO_SIDES = (16, 20, 24, 32, 40, 48, 64, 128, 256)

# The kinds of picture in an `.icns` with the side of each: 16, 32, 128, 256
# and 512 points, at one and two pixels to the point.
ICNS_PNG = (
    (b"ic11", 32),
    (b"ic12", 64),
    (b"ic07", 128),
    (b"ic13", 256),
    (b"ic08", 256),
    (b"ic14", 512),
    (b"ic09", 512),
    (b"ic10", 1024),
)
ICNS_ARGB = ((b"ic04", 16), (b"ic05", 32))

# What macOS leaves free around the square, in pixels of a side of 1024. The
# small sides are rounded down to whole pixels, so that the edges stay sharp.
MAC_MARGIN = 100 / 1024


def drawing(name):
    """The paths of a drawing."""
    text = (HERE / name).read_text(encoding="utf-8")
    return "".join(re.findall(r"<path[^>]*/>", text))


def picture(side, margin=0):
    """The icon as a picture of `side` pixels, `margin` of them free all around."""
    square = side - 2 * margin
    if square <= SMALL_UP_TO:
        place, paths = f"scale({square / 16})", drawing("mark-small.svg")
    else:
        # The mark takes 0.66 of the square. Its middle is at 141, 116.
        scale = 0.66 * square / 218
        place = f"translate({square / 2} {square / 2}) scale({scale}) translate(-141 -116)"
        paths = drawing("mark.svg")
    svg = (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {side} {side}"'
        f' width="{side * OVERSAMPLING}" height="{side * OVERSAMPLING}">'
        f'<g transform="translate({margin} {margin})">'
        f'<rect width="{square}" height="{square}" rx="{square * CORNER}" fill="{ACCENT}"/>'
        f'<g fill="{ON_ACCENT}" transform="{place}">{paths}</g></g></svg>'
    )
    drawn = subprocess.run(
        ["magick", "-background", "none", "svg:-", "-depth", "8", "png32:-"],
        input=svg.encode(),
        stdout=subprocess.PIPE,
        check=True,
    )
    large = Image.open(io.BytesIO(drawn.stdout)).convert("RGBA")
    return large.reduce(OVERSAMPLING)


def png(image):
    out = io.BytesIO()
    image.save(out, "PNG", optimize=True)
    return out.getvalue()


def bitmap(image):
    """A picture of an `.ico` as a bitmap: rows from the bottom, then the mask."""
    side = image.width
    head = struct.pack("<IiiHHIIiiII", 40, side, 2 * side, 1, 32, 0, 0, 0, 0, 0, 0)
    pixels = image.transpose(Image.Transpose.FLIP_TOP_BOTTOM).tobytes("raw", "BGRA")
    alpha = image.getchannel("A").transpose(Image.Transpose.FLIP_TOP_BOTTOM)
    row = (side + 31) // 32 * 4
    mask = b"".join(
        sum(1 << (row * 8 - 1 - x) for x in range(side) if alpha.getpixel((x, y)) == 0)
        .to_bytes(row, "big")
        for y in range(side)
    )
    return head + pixels + mask


def ico():
    pictures = []
    for side in ICO_SIDES:
        image = picture(side)
        pictures.append(png(image) if side >= ICO_PNG_FROM else bitmap(image))
    out = struct.pack("<HHH", 0, 1, len(pictures))
    start = len(out) + 16 * len(pictures)
    for side, data in zip(ICO_SIDES, pictures):
        out += struct.pack("<BBBBHHII", side % 256, side % 256, 0, 0, 1, 32, len(data), start)
        start += len(data)
    return out + b"".join(pictures)


def packed(channel):
    """A channel as `ic04` and `ic05` have it: runs of 3 to 130, or up to 128 as they are."""
    out, plain, at = b"", b"", 0

    def flush(plain):
        return bytes([len(plain) - 1]) + plain if plain else b""

    while at < len(channel):
        run = 1
        while run < 130 and channel[at : at + 1] == channel[at + run : at + run + 1]:
            run += 1
        if run >= 3:
            out += flush(plain) + bytes([run + 125]) + channel[at : at + 1]
            plain, at = b"", at + run
            continue
        plain, at = plain + channel[at : at + 1], at + 1
        if len(plain) == 128:
            out, plain = out + flush(plain), b""
    return out + flush(plain)


def argb(image):
    red, green, blue, alpha = image.split()
    return b"ARGB" + b"".join(packed(channel.tobytes()) for channel in (alpha, red, green, blue))


def icns():
    def entry(kind, data):
        return kind + struct.pack(">I", 8 + len(data)) + data

    def mac(side):
        return picture(side, int(side * MAC_MARGIN))

    body = b"".join(entry(kind, argb(mac(side))) for kind, side in ICNS_ARGB)
    body += b"".join(entry(kind, png(mac(side))) for kind, side in ICNS_PNG)
    return entry(b"icns", body)


if __name__ == "__main__":
    ICO.write_bytes(ico())
    ICNS.write_bytes(icns())
