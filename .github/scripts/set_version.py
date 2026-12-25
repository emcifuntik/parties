"""Puts the version of a release into the workspace: `set_version.py <version>`.

The repository says 0.0.0, and nothing in it is changed for a release. Every
job that builds runs this after its checkout, so all of them build the same
thing: the commit, with the version that was typed. It writes the version of
the workspace in Cargo.toml and the ones of its crates in Cargo.lock, and
nothing else, so that `--locked` goes on to mean what it says. The client for
Android is a workspace of its own with a lock file of its own, which has our
crates too, and Gradle has the version once more, with a number beside it.
"""

import bisect
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
# The rule is the one of `parties_update::parse_version`, and the release
# command judged the version by it before. This one is for what a file takes.
VERSION = re.compile(r"\d{1,9}\.\d{1,9}\.\d{1,9}(-[0-9A-Za-z.-]{1,64})?", re.ASCII)
OF_THE_WORKSPACE = re.compile(r'(?m)^(\[(?:workspace\.)?package\]\r?\n(?:(?!\[).*\n)*?version = ")([^"]+)(")')
WORKSPACES = (".", "apps/parties-android")
GRADLE = "apps/parties-android/host/app/build.gradle"

# What Android compares, and takes an update by, is a whole number. The digits
# of ours are major, minor (2), patch (2), kind (1) and count (3): 2.1.0-beta.2
# is 2 01 00 3 002. The most Google Play takes is 2 100 000 000.
MOST = (20, 99, 99, 999)
TESTS = ("alpha", "beta", "rc")
# `beta-2` and `beta2` would be names like any other, and not the second beta.
NAME = rf"(?!(?:{'|'.join(TESTS)})[0-9-])[a-z][a-z0-9-]*"
FOR_ANDROID = re.compile(rf"(\d+)\.(\d+)\.(\d+)(?:-({NAME})(?:\.([1-9]\d*))?)?", re.ASCII)
RELEASE = 9


def write(path, text):
    # The ends of the lines stay as they are.
    with path.open("w", encoding="utf-8", newline="") as file:
        file.write(text)


def read(path):
    with path.open(encoding="utf-8", newline="") as file:
        return file.read()


def version_code(version):
    """The number of a version for Android: higher for every version that is.

    A name that is none of `TESTS` is one of a feature. It has the place that
    semantic versioning gives it among them, and may share it with another
    feature. So it needs a count: `video.3`, and not `video-3`.

    0 says that there is none. The other systems are released with such a
    version all the same, and the Android plugin refuses to pack a 0.
    """
    found = FOR_ANDROID.fullmatch(version)
    if found:
        *numbers, name, count = found.groups()
        numbers = [*map(int, numbers), int(count or 0)]
        fits = all(number <= most for number, most in zip(numbers, MOST))
        if fits and (count or name is None or name in TESTS):
            kind = 2 * bisect.bisect_left(TESTS, name) + (name in TESTS) if name else RELEASE
            major, minor, patch, count = numbers
            return ((major * 100 + minor) * 100 + patch) * 10_000 + kind * 1_000 + count
    return 0


def set_in_workspace(root, version):
    manifest = read(root / "Cargo.toml")
    found = OF_THE_WORKSPACE.search(manifest)
    if not found:
        raise SystemExit(f"::error::{root / 'Cargo.toml'} names no version")
    before = found[2]

    def of_a_crate(block):
        # What comes from somewhere else has a source.
        if re.search(r"(?m)^source = ", block[0]):
            return block[0]
        return block[0].replace(f'\nversion = "{before}"', f'\nversion = "{version}"', 1)

    lock = re.sub(r"\[\[package\]\]\r?\n(?:[^\r\n]+\r?\n)+", of_a_crate, read(root / "Cargo.lock"))
    write(root / "Cargo.toml", OF_THE_WORKSPACE.sub(rf"\g<1>{version}\g<3>", manifest, count=1))
    write(root / "Cargo.lock", lock)


def set_in_gradle(path, version):
    code = version_code(version)
    text, names = re.subn(r"(?m)^( *versionName ')[^']*'", rf"\g<1>{version}'", read(path))
    text, codes = re.subn(r"(?m)^( *versionCode )\d+", rf"\g<1>{code}", text)
    if (names, codes) != (1, 1):
        raise SystemExit(f"::error::{path} does not name one version and one number of it")
    write(path, text)


def set_version(root, version):
    for workspace in WORKSPACES:
        set_in_workspace(root / workspace, version)
    set_in_gradle(root / GRADLE, version)


if __name__ == "__main__":
    if len(sys.argv) != 2 or not VERSION.fullmatch(sys.argv[1]):
        raise SystemExit("::error::set_version.py takes one version, such as 2.1.0-beta.1")
    set_version(ROOT, sys.argv[1])
    print(f"The version of the workspace is {sys.argv[1]}")
