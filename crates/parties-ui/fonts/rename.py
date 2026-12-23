"""Gives the fonts of the client family names of their own.

    python crates/parties-ui/fonts/rename.py <folder>

`<folder>` has the two files as their projects release them, `Inter.ttf` and
`GeistMono.ttf`, both variable. Needs fontTools (`pip install fonttools`).
Writes the two files with the same names beside this script, and
`versions.txt`, from which the notices of the client take the versions.

Why: a text names its font by the family, and a system may have a font of the
same family installed. The text engine would then draw the interface in that
one. No system has a family of the names given here.

What changes: the records of the table `name` that carry the family (the
family, the full name, the identifier and the PostScript names, those of the
instances too), and the checksum of the file in `head`. Every other table is
compared with the original, byte for byte. The records of the copyright, the
trademark and the licence stay. Both fonts are under the SIL Open Font License
1.1 and reserve no name, and so they stay under it.
"""

import io
import sys
from pathlib import Path

from fontTools.ttLib import TTFont

PREFIX = "Parties"
FAMILIES = {"Inter.ttf": "Inter", "GeistMono.ttf": "Geist Mono"}

FAMILY, IDENTIFIER, FULL_NAME, VERSION, POSTSCRIPT = 1, 3, 4, 5, 6
TYPOGRAPHIC_FAMILY, WWS_FAMILY, POSTSCRIPT_PREFIX = 16, 21, 25
# With a space between the words of the family, and without.
SPACED = {FAMILY, FULL_NAME, TYPOGRAPHIC_FAMILY, WWS_FAMILY}
COMPACT = {IDENTIFIER, POSTSCRIPT, POSTSCRIPT_PREFIX}


def renamed(font, family):
    """Renames `font` and returns the version it states."""
    compact = family.replace(" ", "")
    instances = {instance.postscriptNameID for instance in font["fvar"].instances}
    for record in font["name"].names:
        text = record.toUnicode()
        if record.nameID in SPACED:
            text = text.replace(family, f"{PREFIX} {family}")
        elif record.nameID in COMPACT | instances:
            text = text.replace(compact, PREFIX + compact)
        else:
            continue
        if PREFIX not in text:
            sys.exit(f"{family}: the name {record.nameID} does not carry the family")
        record.string = text
    # "Version 4.001;git-66647c0bb"
    return font["name"].getDebugName(VERSION).removeprefix("Version ").split(";")[0]


def tables(data):
    """The tables of a font file, without what renaming changes."""
    reader = TTFont(io.BytesIO(data), lazy=True).reader
    found = {tag: reader[tag] for tag in reader.keys() if tag != "name"}
    # The checksum of the whole file is in bytes 8 to 11 of `head`.
    found["head"] = found["head"][:8] + found["head"][12:]
    return found


def main(originals):
    here = Path(__file__).parent
    versions = []
    for file, family in FAMILIES.items():
        original = (originals / file).read_bytes()
        font = TTFont(io.BytesIO(original), recalcBBoxes=False, recalcTimestamp=False)
        versions.append(f"{family} {renamed(font, family)}\n")
        made = io.BytesIO()
        font.save(made, reorderTables=False)
        if tables(original) != tables(made.getvalue()):
            sys.exit(f"{file}: more than the names has changed")
        (here / file).write_bytes(made.getvalue())
    (here / "versions.txt").write_text("".join(versions), encoding="ascii", newline="\n")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    main(Path(sys.argv[1]))
