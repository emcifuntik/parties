#!/usr/bin/env python3
"""
Make the icons of the client from the mark of the title bar:

    apps/parties-setup/res/parties.ico       Windows, 16 to 256 pixels
    apps/parties-release/res/AppIcon.icns    macOS, 16 to 1024 pixels
    apps/parties-ios/res/Assets.xcassets/AppIcon.appiconset/icon.png
                                             iOS, 1024 pixels
    apps/parties-android/host/app/src/main/res/drawable/ic_launcher_mark.xml
    apps/parties-android/host/app/src/main/res/values/ic_launcher.xml
                                             Android, the mark and the colour behind it
    apps/parties-desktop/res/tray/*.rgba     the tray of Windows and the menu bar of macOS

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
IOS = ROOT / "apps/parties-ios/res/Assets.xcassets/AppIcon.appiconset/icon.png"
ANDROID = ROOT / "apps/parties-android/host/app/src/main/res"
TRAY = ROOT / "apps/parties-desktop/res/tray"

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


# iOS takes one picture, scales it, and rounds its corners by itself: it is
# filled to the edges and has no opacity.
IOS_SIDE = 1024

# Android draws the icon by itself, from paths: a picture of 108 dp, of which
# a phone shows a shape of its own. A circle of 66 dp in the middle is inside
# every such shape.
ANDROID_SIDE = 108
ANDROID_SAFE = 66

# An icon in the tray of Windows at 100, 125, 150, 175, 200, 225, 250 and 300 %.
TRAY_SIDES = (16, 20, 24, 28, 32, 36, 40, 48)

# Two of them have a drawing on their own pixels: a picture in the tray is
# seen all day, and the small bits of the other drawings are soft there.
TRAY_DRAWINGS = {20: "mark-20.svg", 24: "mark-24.svg"}

# The menu bar of macOS: 18 points, two pixels to the point. The mark takes
# 16 points of them.
MENU_BAR_SIDE = 36
MENU_BAR_MARK = 32 / 36

# The mark in its drawing: the longer side, the middle, and how far from the
# middle its farthest point is, which is on the round corner below on the left.
MARK_SIDE = 218
MARK_MIDDLE = (141, 116)
MARK_REACH = 147


def drawing(name):
    """The paths of a drawing."""
    text = (HERE / name).read_text(encoding="utf-8")
    return "".join(re.findall(r"<path[^>]*/>", text))


def whole_mark(square, part):
    """The mark in the middle of a square, as large as this part of it."""
    scale = part * square / MARK_SIDE
    x, y = (square / 2 - scale * middle for middle in MARK_MIDDLE)
    return f'<g transform="translate({x} {y}) scale({scale})">{drawing("mark.svg")}</g>'


def rendered(side, shapes):
    """The shapes, given in pixels, as a picture of `side` pixels."""
    svg = (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {side} {side}"'
        f' width="{side * OVERSAMPLING}" height="{side * OVERSAMPLING}">{shapes}</svg>'
    )
    drawn = subprocess.run(
        ["magick", "-background", "none", "svg:-", "-depth", "8", "png32:-"],
        input=svg.encode(),
        stdout=subprocess.PIPE,
        check=True,
    )
    large = Image.open(io.BytesIO(drawn.stdout)).convert("RGBA")
    return large.reduce(OVERSAMPLING)


def picture(side, margin=0, own=None):
    """The icon as a picture of `side` pixels, `margin` of them free all around.

    `own` names a drawing made for the pixels of exactly this picture.
    """
    square = side - 2 * margin
    if own:
        mark = drawing(own)
    elif square <= SMALL_UP_TO:
        mark = f'<g transform="scale({square / 16})">{drawing("mark-small.svg")}</g>'
    else:
        mark = whole_mark(square, 0.66)
    return rendered(
        side,
        f'<g transform="translate({margin} {margin})">'
        f'<rect width="{square}" height="{square}" rx="{square * CORNER}" fill="{ACCENT}"/>'
        f'<g fill="{ON_ACCENT}">{mark}</g></g>',
    )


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


def ios():
    square = f'<rect width="{IOS_SIDE}" height="{IOS_SIDE}" fill="{ACCENT}"/>'
    mark = f'<g fill="{ON_ACCENT}">{whole_mark(IOS_SIDE, 0.66)}</g>'
    return png(rendered(IOS_SIDE, square + mark).convert("RGB"))


def android_mark():
    """The mark for Android, reaching the edge of the safe circle.

    A launcher paints it in a colour of its own where the user asks for that,
    and looks at nothing but its shape then.
    """
    scale = ANDROID_SAFE / 2 / MARK_REACH
    x, y = (ANDROID_SIDE / 2 - scale * middle for middle in MARK_MIDDLE)
    paths = "".join(
        f'    <path android:fillColor="{ON_ACCENT}" android:pathData="{data}"/>\n'
        for data in re.findall(r'<path d="([^"]*)"', drawing("mark.svg"))
    )
    return (
        '<?xml version="1.0" encoding="utf-8"?>\n'
        "<!-- Made by packaging/icons/make.py from packaging/icons/mark.svg. -->\n"
        '<vector xmlns:android="http://schemas.android.com/apk/res/android"\n'
        f'  android:width="{ANDROID_SIDE}dp"\n'
        f'  android:height="{ANDROID_SIDE}dp"\n'
        f'  android:viewportWidth="{ANDROID_SIDE}"\n'
        f'  android:viewportHeight="{ANDROID_SIDE}">\n'
        "  <group\n"
        f'    android:scaleX="{scale:.5f}"\n'
        f'    android:scaleY="{scale:.5f}"\n'
        f'    android:translateX="{x:.3f}"\n'
        f'    android:translateY="{y:.3f}">\n'
        f"{paths}"
        "  </group>\n"
        "</vector>\n"
    )


def android_colour():
    return (
        '<?xml version="1.0" encoding="utf-8"?>\n'
        "<!-- Made by packaging/icons/make.py. -->\n"
        f'<resources>\n  <color name="ic_launcher_background">{ACCENT}</color>\n</resources>\n'
    )


def tray():
    """The pictures of the tray as rows of RGBA, which need no decoder."""
    pictures = {str(side): picture(side, own=TRAY_DRAWINGS.get(side)) for side in TRAY_SIDES}
    # The system reads nothing but the opacity, so all of it is black.
    alpha = rendered(MENU_BAR_SIDE, whole_mark(MENU_BAR_SIDE, MENU_BAR_MARK)).getchannel("A")
    black = Image.new("L", alpha.size)
    pictures["menu-bar"] = Image.merge("RGBA", (black, black, black, alpha))
    return pictures


if __name__ == "__main__":
    ICO.write_bytes(ico())
    ICNS.write_bytes(icns())
    IOS.write_bytes(ios())
    for name, text in (("drawable/ic_launcher_mark", android_mark()), ("values/ic_launcher", android_colour())):
        (ANDROID / f"{name}.xml").write_text(text, encoding="utf-8", newline="\n")
    TRAY.mkdir(parents=True, exist_ok=True)
    for name, image in tray().items():
        (TRAY / f"{name}.rgba").write_bytes(image.tobytes())
