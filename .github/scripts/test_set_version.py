"""Tries set_version.py: `python3 test_set_version.py`. It needs cargo."""

import difflib
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import unittest

import set_version

ROOT = set_version.ROOT
LOCKS = ("Cargo.lock", "apps/parties-android/Cargo.lock")
FILES = ("Cargo.toml", "apps/parties-android/Cargo.toml", *LOCKS, set_version.GRADLE)


def cargo(folder):
    command = ["cargo", "metadata", "--locked", "--offline", "--format-version", "1"]
    return subprocess.run(command, cwd=folder, capture_output=True, text=True, check=False)


class SetVersion(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = pathlib.Path(folder.name)
        for name in FILES:
            (self.folder / name).parent.mkdir(parents=True, exist_ok=True)

    def texts(self):
        return {name: (self.folder / name).read_bytes() for name in FILES}

    def test_only_the_versions_of_our_crates_change(self):
        for ends in (b"\n", b"\r\n"):
            for name in FILES:
                text = (ROOT / name).read_bytes().replace(b"\r\n", b"\n").replace(b"\n", ends)
                (self.folder / name).write_bytes(text)
            before = self.texts()
            set_version.set_version(self.folder, "2.1.0-beta.1")
            after = self.texts()
            for name in FILES:
                changed = [
                    line
                    for line in difflib.ndiff(
                        before[name].decode().split("\n"), after[name].decode().split("\n")
                    )
                    if line[0] in "+-"
                ]
                old = [line[2:].strip() for line in changed if line[0] == "-"]
                new = [line[2:].strip() for line in changed if line[0] == "+"]
                self.assertEqual(before[name].count(b"\r"), after[name].count(b"\r"))
                if name == set_version.GRADLE:
                    self.assertEqual(old, ["versionCode 9000", "versionName '0.0.0'"])
                    self.assertEqual(new, ["versionCode 201003001", "versionName '2.1.0-beta.1'"])
                    continue
                self.assertEqual(set(old), {'version = "0.0.0"'}, name)
                self.assertEqual(new, ['version = "2.1.0-beta.1"'] * len(old), name)
                ours = before[name].count(b'\nname = "parties') if name in LOCKS else 1
                self.assertEqual(len(old), ours, name)
            # A second time, and with another one, as if it had never run.
            set_version.set_version(self.folder, "2.1.0-beta.1")
            self.assertEqual(self.texts(), after)
            # One that a crate of somebody else has too: theirs stays.
            lock = before["Cargo.lock"].decode()
            theirs = re.search(r'version = "(2\.\d+\.\d+)"\r?\nsource = ', lock)[1]
            set_version.set_version(self.folder, theirs)
            set_version.set_version(self.folder, "0.0.0")
            self.assertEqual(self.texts(), before)

    def test_the_number_for_android_rises_with_the_version(self):
        # As semantic versioning orders them, and so do the clients that look for an update.
        rising = (
            "0.0.0-beta.1 0.0.0 0.0.1 0.1.0 1.99.99 2.0.0-alpha 2.0.0-alpha.1 2.0.0-beta 2.0.0-beta.1 2.0.0-beta.2"
            " 2.0.0-beta.10 2.0.0-beta.999 2.0.0-camera.1 2.0.0-rc 2.0.0-rc.1 2.0.0-video.3 2.0.0-wide-av1.4 2.0.0 2.0.1-beta.1 2.0.1"
            " 2.0.10-beta.1 2.0.10 2.0.99 2.1.0-beta.2 2.1.0 2.1.1-beta.1 2.10.0 2.99.99 3.0.0-alpha.1 20.99.99"
        ).split()
        codes = [set_version.version_code(version) for version in rising]
        self.assertEqual(codes, sorted(set(codes)))
        self.assertGreater(codes[0], 0)
        self.assertLess(codes[-1], 2_100_000_000)
        self.assertEqual(set_version.version_code("2.1.0-beta.2"), 201_003_002)

    def test_a_version_android_has_no_number_for_is_written_with_0(self):
        for name in FILES:
            shutil.copy(ROOT / name, self.folder / name)
        too_large = ("21.0.0", "2.100.0", "2.0.100", "2.1.0-beta.1000", "2.65535.65535")
        # Two of these would have one number, or one below the version before.
        without_order = ("2.1.0-beta.0", "2.1.0-beta.01", "2.1.0-beta.1.2", "2.1.0-video", "2.1.0-7")
        without_order += ("2.1.0-video-3", "2.1.0-beta-2", "2.1.0-beta2", "2.1.0-beta2.1", "2.1.0-rc-2.1")
        # With one that has a number behind each: the 0 is replaced.
        for version in too_large + without_order + ("2.1.0-RC.1",):
            for written, code in ((version, 0), ("2.1.0-beta.1", 201_003_001)):
                set_version.set_version(self.folder, written)
                texts = {name: text.decode() for name, text in self.texts().items()}
                gradle = texts.pop(set_version.GRADLE)
                self.assertRegex(gradle, rf"(?m)^    versionCode {code}\r?$", version)
                self.assertIn(f"versionName '{written}'", gradle)
                for name, text in texts.items():
                    self.assertIn(f'\nversion = "{written}"', text, name)

    def test_cargo_takes_the_lock_file_as_it_is(self):
        (self.folder / "Cargo.toml").write_text(
            '[workspace]\nresolver = "3"\nmembers = ["one", "two"]\n\n[workspace.package]\n'
            'edition = "2024"\nversion = "0.0.0"\n',
            encoding="utf-8",
        )
        for name, more in (("one", ""), ("two", 'one = { path = "../one" }\n')):
            (self.folder / name / "src").mkdir(parents=True)
            (self.folder / name / "src/lib.rs").write_text("", encoding="utf-8")
            (self.folder / name / "Cargo.toml").write_text(
                f'[package]\nname = "{name}"\nversion.workspace = true\nedition.workspace = true\n\n'
                f"[dependencies]\n{more}",
                encoding="utf-8",
            )
        # The client for Android: outside the workspace, and built from its crates.
        android = self.folder / "apps/parties-android"
        (android / "src").mkdir()
        (android / "src/lib.rs").write_text("", encoding="utf-8")
        (android / "Cargo.toml").write_text(
            '[package]\nname = "outside"\nversion = "0.0.0"\nedition = "2024"\n\n[workspace]\n\n'
            '[dependencies]\ntwo = { path = "../../two" }\n',
            encoding="utf-8",
        )
        shutil.copy(ROOT / set_version.GRADLE, self.folder / set_version.GRADLE)
        for folder, crates in ((self.folder, 2), (android, 3)):
            subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=folder, check=True)
            self.assertEqual(cargo(folder).stdout.count('"version":"0.0.0"'), crates)
        manifest = (self.folder / "Cargo.toml").read_bytes()
        set_version.set_version(self.folder, "2.1.0-beta.1")
        for folder, crates in ((self.folder, 2), (android, 3)):
            said = cargo(folder)
            self.assertEqual(said.returncode, 0, said.stderr)
            self.assertEqual(said.stdout.count('"version":"2.1.0-beta.1"'), crates)
        # The check of `--locked` is one: with the old version it fails.
        (self.folder / "Cargo.toml").write_bytes(manifest)
        for folder in (self.folder, android):
            self.assertNotEqual(cargo(folder).returncode, 0)

    def test_only_a_version_gets_into_the_files(self):
        script = pathlib.Path(set_version.__file__)
        for name in FILES:
            shutil.copy(ROOT / name, self.folder / name)
        for bad in ("", "2.1", "2.1.0 ", '2.1.0"\nevil = "', "2.1.0-$(id)", "v2.1.0", "2.1.0\n", "../2.1.0"):
            done = subprocess.run([sys.executable, script, bad], capture_output=True, text=True, check=False)
            self.assertNotEqual(done.returncode, 0, bad)
        for name in FILES:
            self.assertEqual((ROOT / name).read_bytes(), (self.folder / name).read_bytes())


if __name__ == "__main__":
    unittest.main()
