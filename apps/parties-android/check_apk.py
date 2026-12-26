#!/usr/bin/env python3
"""Looks into a release APK: `check_apk.py <apk>..`. It ends with 1 when something is wrong.

- Our library names no folder of the computer it was built on (build.ps1).
- No call is left that writes to the log what is typed (host/app/proguard-rules.pro).
- What the library and the C++ in it call in Java by its name still has that name. The names are read from the sources,
  so one that is new there and missing in the rules is found here, and not on a phone.
- The licences of other people's work and our own are in it, as text and for the page of the client
  (host/app/licences.gradle).

It needs ANDROID_HOME, cargo, and the crates of Cargo.lock on this computer, which a build leaves there.
"""

import collections
import json
import os
import pathlib
import re
import subprocess
import sys
import tempfile
import zipfile

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parents[1]
LIBRARY = re.compile(r"lib/[^/]+/libparties_android\.so")

OURS = "Lapp/parties/client/"
GAMES = "Lcom/google/androidgamesdk/"
# The folders of users on Windows, Linux and macOS, and cargo's by another name than build.ps1 gives them.
FOLDERS = re.compile(
    rb"(?i)[\\/](?:users|home)[\\/][\w.-]+[\\/][\x20-\x7e]{0,80}"
    rb"|(?<!/cargo)[\\/](?:registry[\\/]src|git[\\/]checkouts)(?:[\\/][\w.-]+){2}[\x20-\x7e]{0,80}"
)
# The levels of android.util.Log that the libraries write what is typed with.
LOG_CALL = re.compile(r"Landroid/util/Log;\.([vd]|println):")

# The classes that the C++ of `android-activity` looks into, by the names of its variables for them.
LOOKED_INTO = {
    "activity_class": f"{GAMES}GameActivity;",
    "insets_class": "Landroidx/core/graphics/Insets;",
    "inputConnectionClass_": f"{GAMES}gametextinput/InputConnection;",
    "stateJavaClass_": f"{GAMES}gametextinput/State;",
}
KINDS_OF_INSETS = "Landroidx/core/view/WindowInsetsCompat$Type;"
# For Java of the keystore's crate, which we do not take: it finds the application by itself.
NOT_USED = "Lio/crates/keyring/"
# One of each kind that is packed: a crate, a work inside of one, a Java library, and the C++ library of the NDK.
MUST_BE_NAMED = ("lurq", "Opus", "androidx.games:games-activity", "Android NDK: libc++")
# Android's own, which GameActivity inherits.
OF_THE_SYSTEM = {"finish", "getAssets"}


def folders_named(library):
    """The places where the library names a folder of the computer it was built on."""
    found = [match[0] for match in FOLDERS.finditer(library)]
    lower = library.lower().replace(b"\\", b"/")
    for folder in {ROOT, pathlib.Path.home()}:
        count = lower.count(folder.as_posix().lower().encode())
        found += [folder.as_posix().encode()] * count
    return [text.decode("ascii", "replace") for text in found]


def code_of(apk):
    """What dexdump says of the classes of a package."""
    tools = pathlib.Path(os.environ["ANDROID_HOME"], "build-tools")
    newest = max(tools.iterdir(), key=lambda path: [int(part) for part in re.findall(r"\d+", path.name)])
    with tempfile.TemporaryDirectory() as folder:
        # On Windows dexdump reads the code of a package only once it is out of it.
        dex = [apk.extract(name, folder) for name in apk.namelist() if re.fullmatch(r"classes\d*\.dex", name)]
        command = [newest / "dexdump", "-d", *dex]
        done = subprocess.run(command, capture_output=True, encoding="utf-8", errors="replace", check=True)
    return done.stdout


def members(code):
    """Every class of the code with its members, each as (name, type, whether it is native)."""
    classes = {}
    member = re.compile(r"name +: '(.*)'\n +type +: '(.*)'\n +access +: 0x\w+ \((.*)\)")
    for text in re.split(r"(?m)^Class #\d+ +-\n", code)[1:]:
        name = re.search(r"Class descriptor +: '(.*)'", text)[1]
        classes[name] = {(m[1], m[2], "NATIVE" in m[3]) for m in member.finditer(text)}
    return classes


def called_by_our_library():
    """What src/ calls, as (class, name, type or None, whether it is native)."""
    call = re.compile(r'([\w.&*()]*)\s*,?\s*jni_str!\(\s*"(\w+)"\s*\)(?:\s*,\s*jni_sig!\(\s*"([^"]+)"\s*\))?')
    named = set()
    for file in (HERE / "src").rglob("*.rs"):
        text = file.read_text(encoding="utf-8")
        calls = call.findall(text)
        assert len(calls) == text.count("jni_str!("), f"{file.name} calls Java in a way this script does not read"
        own = [kind[2:] for _, _, kind in calls if kind.startswith(f"(){OURS}")]
        for receiver, name, kind in calls:
            # The activity, or the object the file asked it for.
            of = own[0] if receiver.endswith("self.0") else f"{OURS}MainActivity;"
            named.add((of, name, kind or "()[Ljava/lang/String;", False))
    return named


def answered_by(library):
    """The native methods the library exports a function for, in the same form."""
    exported = re.findall(rb"\0Java_(\w+)_([A-Za-z]+)(?=\0)", library)
    named = {(f"L{of.decode().replace('_', '/')};", name.decode(), None, True) for of, name in exported}
    return {entry for entry in named if not entry[0].startswith(NOT_USED)}


def looked_up_by_the_activity():
    """What the C++ of `android-activity` looks up, in the same form."""
    command = ["cargo", "metadata", "--locked", "--format-version", "1", "--manifest-path", HERE / "Cargo.toml"]
    crates = json.loads(subprocess.run(command, stdout=subprocess.PIPE, encoding="utf-8", check=True).stdout)
    [crate] = [pathlib.Path(p["manifest_path"]) for p in crates["packages"] if p["name"] == "android-activity"]
    files = [file for name in ("GameActivity.cpp", "gametextinput.cpp") for file in crate.parent.rglob(name)]
    text = "\n".join(file.read_text(encoding="utf-8") for file in files)
    # The members of the classes, but not the macro that looks for them.
    looked = re.findall(r'(?:ID\(|, )(\w+),\s*"([\w<>]+)",\s*"([^"]+)"', text)
    named = {(LOOKED_INTO[of], name, kind, False) for of, name, kind in looked if of in LOOKED_INTO}
    assert {of for of, *_ in named} == set(LOOKED_INTO.values()), "android-activity looks into other classes"
    # The table of its native methods, and the names of the kinds of insets.
    natives = re.findall(r'\{\s*"(\w+)",\s*"(\([^"]*\)[^"]+)",\s*\(void\*\)', text)
    named |= {(f"{GAMES}GameActivity;", name, kind, True) for name, kind in natives}
    kinds = re.search(r"methodNames\[\w+\] =\s*\{([^}]*)\}", text)
    named |= {(KINDS_OF_INSETS, name, "()I", False) for name in re.findall(r'"(\w+)"', kinds[1])}
    return {entry for entry in named if entry[1] not in OF_THE_SYSTEM}


def wrong_licences(assets):
    """What is wrong with the files about licences, a line for each. `assets`: the files by name, as bytes."""
    expected = ("LICENSE.txt", "THIRD-PARTY-NOTICES.txt", "licences.json")
    missing = [name for name in expected if not assets.get(name)]
    if missing:
        yield from (f"it has no assets/{name}" for name in missing)
        return
    own, notices, page = (assets[name].decode("utf-8") for name in expected)
    if own.split() != (ROOT / "LICENSE").read_text(encoding="utf-8").split():
        yield "assets/LICENSE.txt is not our licence"
    try:
        named = [part["name"] for part in json.loads(page)["parts"]]
    except (ValueError, KeyError, TypeError) as error:
        yield f"assets/licences.json cannot be read: {error!r}"
        named = None
    for name in MUST_BE_NAMED:
        if f"\n{name}" not in notices:
            yield f"assets/THIRD-PARTY-NOTICES.txt does not name {name}"
        if named is not None and not any(one.startswith(name) for one in named):
            yield f"assets/licences.json does not name {name}"


def wrong_in(path):
    """What is wrong with a package, a line for each."""
    named = called_by_our_library() | looked_up_by_the_activity()
    with zipfile.ZipFile(path) as apk:
        libraries = {name: apk.read(name) for name in apk.namelist() if LIBRARY.fullmatch(name)}
        code = code_of(apk)
        folder = "assets/"
        assets = {name.removeprefix(folder): apk.read(name) for name in apk.namelist() if name.startswith(folder)}
    yield from wrong_licences(assets)
    if not libraries:
        yield "it has no library of ours"
    for name, library in libraries.items():
        named |= answered_by(library)
        for folder in folders_named(library):
            yield f"{name} names {folder}"
    for call in LOG_CALL.findall(code):
        yield f"a call of Log.{call} is left"
    classes = members(code)
    for of, name, kind, native in sorted(named, key=str):
        if not any((name, native) == (m[0], m[2]) and kind in (None, m[1]) for m in classes.get(of, ())):
            yield f"{of} has no {'native ' if native else ''}{name} {kind or ''}"
    print(f"{path}: {len(libraries)} libraries of ours, {len(classes)} classes, {len(named)} names looked for")


if __name__ == "__main__":
    if len(sys.argv) < 2:
        raise SystemExit("check_apk.py takes the packages to look into")
    wrong = collections.Counter(f"{path}: {line}" for path in sys.argv[1:] for line in wrong_in(path))
    for line, count in wrong.items():
        print(f"{line} ({count} times)")
    if wrong:
        raise SystemExit(f"{wrong.total()} things are wrong")
