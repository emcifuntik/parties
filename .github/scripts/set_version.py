"""Puts the version of a release into the workspace: `set_version.py <version>`.

The repository says 0.0.0, and nothing in it is changed for a release. Every
job that builds runs this after its checkout, so all of them build the same
thing: the commit, with the version that was typed. It writes the version of
the workspace in Cargo.toml and the ones of its crates in Cargo.lock, and
nothing else, so that `--locked` goes on to mean what it says.
"""

import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
# The rule is the one of `parties_update::parse_version`, and the release
# command judged the version by it before. This one is for what a file takes.
VERSION = re.compile(r"\d{1,9}\.\d{1,9}\.\d{1,9}(-[0-9A-Za-z.-]{1,64})?", re.ASCII)
OF_THE_WORKSPACE = re.compile(r'(?m)^(\[workspace\.package\]\r?\n(?:(?!\[).*\n)*?version = ")([^"]+)(")')


def write(path, text):
    # The ends of the lines stay as they are.
    with path.open("w", encoding="utf-8", newline="") as file:
        file.write(text)


def read(path):
    with path.open(encoding="utf-8", newline="") as file:
        return file.read()


def set_version(root, version):
    manifest = read(root / "Cargo.toml")
    found = OF_THE_WORKSPACE.search(manifest)
    if not found:
        raise SystemExit("::error::Cargo.toml names no version of the workspace")
    before = found[2]

    def of_a_crate(block):
        # What comes from somewhere else has a source.
        if re.search(r"(?m)^source = ", block[0]):
            return block[0]
        return block[0].replace(f'\nversion = "{before}"', f'\nversion = "{version}"', 1)

    lock = re.sub(r"\[\[package\]\]\r?\n(?:[^\r\n]+\r?\n)+", of_a_crate, read(root / "Cargo.lock"))
    write(root / "Cargo.toml", OF_THE_WORKSPACE.sub(rf"\g<1>{version}\g<3>", manifest, count=1))
    write(root / "Cargo.lock", lock)


if __name__ == "__main__":
    if len(sys.argv) != 2 or not VERSION.fullmatch(sys.argv[1]):
        raise SystemExit("::error::set_version.py takes one version, such as 2.1.0-beta.1")
    set_version(ROOT, sys.argv[1])
    print(f"The version of the workspace is {sys.argv[1]}")
