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
FILES = ("Cargo.toml", "Cargo.lock")


def cargo(folder):
    command = ["cargo", "metadata", "--locked", "--offline", "--format-version", "1"]
    return subprocess.run(command, cwd=folder, capture_output=True, text=True, check=False)


class SetVersion(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = pathlib.Path(folder.name)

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
                self.assertEqual(set(old), {'version = "0.0.0"'}, name)
                self.assertEqual(new, ['version = "2.1.0-beta.1"'] * len(old), name)
                self.assertEqual(before[name].count(b"\r"), after[name].count(b"\r"))
                if name == "Cargo.lock":
                    crates = list(ROOT.glob("crates/*/Cargo.toml")) + list(ROOT.glob("apps/*/Cargo.toml"))
                    self.assertEqual(len(old), len(crates))
            # A second time, and with another one, as if it had never run.
            set_version.set_version(self.folder, "2.1.0-beta.1")
            self.assertEqual(self.texts(), after)
            # One that a crate of somebody else has too: theirs stays.
            lock = before["Cargo.lock"].decode()
            theirs = re.search(r'version = "(2\.\d+\.\d+)"\r?\nsource = ', lock)[1]
            set_version.set_version(self.folder, theirs)
            set_version.set_version(self.folder, "0.0.0")
            self.assertEqual(self.texts(), before)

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
        subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=self.folder, check=True)
        self.assertEqual(cargo(self.folder).returncode, 0)
        manifest = (self.folder / "Cargo.toml").read_bytes()
        set_version.set_version(self.folder, "2.1.0-beta.1")
        said = cargo(self.folder)
        self.assertEqual(said.returncode, 0, said.stderr)
        self.assertEqual(said.stdout.count('"version":"2.1.0-beta.1"'), 2)
        # The check of `--locked` is one: with the old lock file it fails.
        shutil.copy(self.folder / "Cargo.lock", self.folder / "new.lock")
        (self.folder / "Cargo.toml").write_bytes(manifest)
        self.assertNotEqual(cargo(self.folder).returncode, 0)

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
