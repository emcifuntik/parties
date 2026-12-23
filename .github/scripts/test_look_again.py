"""Tries what depot.py makes of a feed that changed since the run began:
`python3 test_look_again.py`. The feed and the release command are stand-ins, so
it needs neither Depot nor a build. test_depot.py tries the same against Depot
itself.
"""

import contextlib
import hashlib
import io
import os
import pathlib
import tempfile
import unittest
from unittest import mock

import depot
from services import Answer, Refused

FEED = "https://updates.example.org/client"
PACKAGES = ("Parties-2.1.0-windows-x86_64-setup.exe", "Parties-2.1.0-macos-arm64.dmg")


class LookAgain(unittest.TestCase):
    """A run that built 2.1.0 for `stable`, to be offered to 10 % of the users.
    When it looked first, nothing was out."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.here = pathlib.Path(folder.name)
        self.packages = self.here / "packages"
        self.packages.mkdir()
        for name in PACKAGES:
            (self.packages / name).write_text(name, encoding="ascii")
        self.out = {}

    def manifest(self, rollout, version="2.1.0", mark=""):
        lines = ["PARTIES-UPDATE 1", "signed 2026-12-23T10:20:30Z", f"version {version}", f"rollout {rollout}"]
        for name in PACKAGES:
            lines.append(f"package any 1 {hashlib.sha256(f'{name}{mark}'.encode()).hexdigest()} {name}")
        return "\n".join([*lines, ""]).encode()

    def look(self, build="true", rollout="10", planned="stable beta", seen="stable:none beta:none"):
        """The outputs, and what is on the page of the run."""
        output, summary = self.here / "output", self.here / "summary"
        output.write_text("", encoding="utf-8")
        summary.write_text("", encoding="utf-8")
        environment = {
            "PARTIES_UPDATE_FEED": FEED, "PARTIES_UPDATE_KEY": "00", "VERSION": "2.1.0", "CHANNEL": "stable",
            "CHANNELS": "stable beta", "ROLLOUT": rollout, "BUILD": build, "SEEN": seen,
            "GITHUB_OUTPUT": str(output), "GITHUB_STEP_SUMMARY": str(summary),
        }

        def ask(method, address):
            self.assertEqual(method, "GET")
            body = self.out.get(address.removeprefix(f"{FEED}/").removesuffix("/manifest"))
            return Answer(404 if body is None else 200, body or b"", {})

        with (
            tempfile.TemporaryDirectory(dir=self.here) as folder,
            mock.patch.dict(os.environ, environment),
            mock.patch.object(depot, "ask", ask),
            mock.patch.object(depot, "release_command", lambda *_: f"channels={planned}"),
            contextlib.redirect_stdout(io.StringIO()),
        ):
            depot.look_again(pathlib.Path(folder), self.packages)
        said = dict(line.split("=", 1) for line in output.read_text(encoding="utf-8").splitlines())
        return said, summary.read_text(encoding="utf-8")

    def refused(self, words, **more):
        with self.assertRaisesRegex(Refused, words):
            self.look(**more)

    def test_another_share_of_what_this_run_built_stays(self):
        self.out = {"stable": self.manifest(100), "beta": self.manifest(100)}
        said, page = self.look()
        self.assertEqual(said["left"], "true")
        self.assertIn("- stable: 2.1.0 is out there, offered to 100 % of the users\n", page)
        self.assertIn("changed nothing in Depot", page)
        # The run that changed it ended between the two channels.
        self.out["beta"] = self.manifest(10)
        self.assertEqual(self.look()[0]["left"], "true")

    def test_what_is_still_to_be_published_is(self):
        share = self.manifest(10)
        for out in ({}, {"stable": share}, {"stable": share, "beta": share}):
            self.out = out
            said, page = self.look()
            self.assertEqual((said["left"], page), ("false", ""))

    def test_a_share_that_reached_one_channel_alone_is_not_overwritten(self):
        # `beta` still has nothing, and to sign for it would sign for `stable`.
        self.out = {"stable": self.manifest(100)}
        self.refused("stable was changed since this run began: 2.1.0 is out there, offered to 100 %")

    def test_anything_else_ends_the_run(self):
        good = self.manifest(100)
        for other, words in (
            (self.manifest(0), "beta was changed .* and was taken back"),
            (self.manifest(100, version="2.1.1"), "beta was changed .* 2.1.1 is out there"),
            (self.manifest(100, mark="another build"), "beta was changed .* offered to 100 %"),
        ):
            self.out = {"stable": good, "beta": other}
            self.refused("was changed since this run began")
            self.out = {"stable": self.manifest(10), "beta": other}
            self.refused(words)
        self.out = {"stable": good, "beta": good}
        self.refused("it would be stable: start a new one", planned="stable")

    def test_a_run_that_was_started_for_its_share_is_told(self):
        # It saw 10 % and was to make it 50; another one made it 100 meanwhile.
        seen = hashlib.sha256(self.manifest(10)).hexdigest()
        self.out = {"stable": self.manifest(100), "beta": self.manifest(100)}
        self.refused("offered to 100 %", build="false", rollout="50", seen=f"stable:{seen} beta:{seen}")
        self.out = {"stable": self.manifest(10), "beta": self.manifest(10)}
        said, _ = self.look(build="false", rollout="50", seen=f"stable:{seen} beta:{seen}")
        self.assertEqual(said["left"], "false")


if __name__ == "__main__":
    unittest.main()
