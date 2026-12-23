"""Tries github_release.py against a stand-in for the API of GitHub
(local_github.py): `python3 test_github_release.py`. That GitHub itself does the
same is not shown by this.
"""

import json
import subprocess
import unittest

import local_github
from local_github import COMMIT, OTHER, asset


class Release(local_github.Page):
    def test_stable_is_a_release_and_beta_is_none_that_becomes_the_latest(self):
        beta = self.files("2.1.0-beta.1")
        self.works(self.publish("2.1.0-beta.1", "beta", beta))
        release = self.only()
        self.assertTrue(release["prerelease"])
        self.assertEqual(release["name"], "Parties 2.1.0-beta.1")
        self.assertIn("A test version", release["body"])
        self.assertIsNone(self.there.latest)
        self.is_whole(release, beta)
        self.assertEqual(self.there.tags, {"v2.1.0-beta.1": ("commit", COMMIT)})
        stable = self.files("2.1.0")
        self.works(self.publish("2.1.0", "stable", stable, OTHER))
        release = self.there.releases[max(self.there.releases)]
        self.assertFalse(release["prerelease"])
        self.assertEqual(self.there.latest, "v2.1.0")
        self.assertEqual(self.there.tags["v2.1.0"], ("commit", OTHER))
        self.is_whole(release, stable)
        # Nothing an updater looks for.
        for one in release["assets"]:
            self.assertNotRegex(one["name"], "manifest|appcast|parties-client-windows")

    def test_the_page_says_what_to_install_on_what(self):
        self.works(self.publish("2.1.0", "stable", self.files("2.1.0")))
        body = self.only()["body"]
        application, server = body.split("## The server")
        for text in (
            "| Windows, on a PC with a 64-bit processor of Intel or AMD | `Parties-2.1.0-windows-x86_64-setup.exe` |",
            "| Mac with Apple silicon (M1 and later), macOS 13 or later | `Parties-2.1.0-macos-arm64.dmg` |",
            "does not update to version 2 by itself",
        ):
            self.assertIn(text, application)
        for text in (
            "| Windows 10, Windows Server 2019 or later, with a 64-bit processor of Intel or AMD "
            "| `parties-server-2.1.0-windows-x86_64.zip` |",
            "| Debian 12, Ubuntu 24.04 or later, with a 64-bit processor of ARM | `parties-server-2.1.0-linux-arm64.deb` |",
            "| Fedora, with a 64-bit processor of Intel or AMD | `parties-server-2.1.0-linux-x86_64.rpm` |",
            "\ndocker pull ghcr.io/octo/parties-server:2.1.0\n",
            "(https://github.com/Octo/parties/blob/v2.1.0/docs/self-hosting.md)",
        ):
            self.assertIn(text, server)
        self.assertNotRegex(body, r"\{\w*\}|Depot")

    def test_an_older_release_never_becomes_the_latest(self):
        # Its first try fails, a higher one comes out, and it is tried again.
        # What is no release, or lower, as those of version 1 are, is not in its way.
        others = (("v9.0.0", 1, 0), ("v9.0.0-beta.1", 0, 1), ("client-9.0.0", 0, 0), ("v1.9.99", 0, 0), ("v0.1.0.56", 0, 0))
        for name, is_draft, is_beta in others:
            number = self.there.number()
            self.there.releases[number] = {
                "id": number, "tag_name": name, "assets": [], "draft": bool(is_draft), "prerelease": bool(is_beta),
            }
        first = self.files("2.1.9")
        self.there.failures = [("PATCH .*", 422)]
        self.refused(self.publish("2.1.9", "stable", first), "answered 422")
        self.works(self.publish("2.1.10", "stable", self.files("2.1.10")))
        self.assertEqual(self.there.latest, "v2.1.10")
        self.works(self.publish("2.1.9", "stable", first))
        self.assertIn("v2.1.9", self.there.tags)
        self.assertEqual(self.there.latest, "v2.1.10")
        # Depot has a higher one, whose page is not there yet.
        self.newest = "false"
        self.works(self.publish("2.1.11", "stable", self.files("2.1.11")))
        self.assertEqual(self.there.latest, "v2.1.10")
        self.newest = "true"
        self.works(self.publish("2.1.12", "stable", self.files("2.1.12")))
        self.assertEqual(self.there.latest, "v2.1.12")

    def test_a_feature_has_none(self):
        folders = self.files("2.1.0")
        for command in ("check", "publish"):
            result = self.run_script(command, *map(str, folders), version="2.1.0", channel="video")
            self.refused(result, "in Depot alone")
        self.refused(self.run_script("look", version="2.1.0", channel="video"), "in Depot alone")
        self.assertEqual(self.there.asked, [])

    def test_a_second_try_finishes_and_a_third_changes_nothing(self):
        folders = self.files("2.1.0")
        # It ends while the files are brought.
        self.there.failures = [("POST /uploads/.*", 502)] * 60
        self.refused(self.publish("2.1.0", "stable", folders), "is missing: try again")
        self.assertTrue(self.only()["draft"])
        self.assertEqual(self.there.tags, {})
        # What broke off, what another build had, and what does not belong there.
        setup = folders[0] / self.CLIENT[0].format("2.1.0")
        package = folders[1] / self.SERVER[1].format("2.1.0")
        self.only()["assets"] = [
            asset(900, package.name, package.read_bytes(), "starter"),
            asset(901, setup.name, setup.read_bytes()[::-1]),
            asset(902, "appcast.xml", b"old"),
        ]
        # Now one upload in the middle fails, and the last request.
        self.there.failures = [("POST /uploads/.*", 500), ("PATCH .*", 502)]
        self.works(self.publish("2.1.0", "stable", folders))
        self.is_whole(self.only(), folders)
        self.there.asked.clear()
        self.works(self.publish("2.1.0", "stable", folders))
        self.assertEqual({asked.split()[0] for asked in self.there.asked}, {"GET"})

    def test_what_is_published_is_never_changed(self):
        folders = self.files("2.1.0")
        self.works(self.publish("2.1.0", "stable", folders))
        before = json.dumps(self.only())
        others = self.files("2.1.0", "-other")
        for mixed in (others, [folders[0], others[1]], [others[0], folders[1]]):
            self.refused(self.publish("2.1.0", "stable", mixed), "published with other files")
        self.refused(self.publish("2.1.0", "stable", folders, OTHER), "on another commit", "a higher version")
        self.assertEqual(json.dumps(self.only()), before)

    def test_a_tag_that_was_made_by_hand_is_used(self):
        for kind, sha, version in (("commit", COMMIT, "2.1.0"), ("tag", f"of-{COMMIT}", "2.1.1")):
            self.there.tags[f"v{version}"] = kind, sha
            self.there.may_tag = False
            self.works(self.publish(version, "stable", self.files(version)))
        self.there.tags["v2.1.2"] = "tag", f"of-{OTHER}"
        self.refused(self.publish("2.1.2", "stable", self.files("2.1.2")), "on another commit")

    def test_whoever_started_it_is_told_how_to_make_the_tag(self):
        self.there.may_tag = False
        folders = self.files("2.1.0")
        result = self.publish("2.1.0", "beta", folders)
        self.refused(result, f"git tag v2.1.0 {COMMIT}", "git push origin v2.1.0", "Re-run failed jobs")
        self.assertEqual(len(result[1].strip().splitlines()), 1, "one annotation")
        self.there.tags["v2.1.0"] = "commit", COMMIT
        self.works(self.publish("2.1.0", "beta", folders))
        self.is_whole(self.only(), folders)

    def test_an_older_draft_is_found_behind_many_releases(self):
        folders = self.files("2.1.0")
        self.there.failures = [("PATCH .*", 422)]
        self.refused(self.publish("2.1.0", "stable", folders), "answered 422")
        for _ in range(150):
            number = self.there.number()
            self.there.releases[number] = {"id": number, "tag_name": f"v{number}", "assets": [], "draft": False}
            self.there.releases[number]["prerelease"] = False
        self.works(self.publish("2.1.0", "stable", folders))
        self.assertEqual(len(self.there.releases), 151)

    def test_a_package_that_is_missing_stops_it(self):
        def check(folders):
            return self.run_script("check", *map(str, folders), version="2.1.0", channel="beta")

        folders = self.files("2.1.0")
        self.works(check(folders))
        self.assertFalse((folders[0] / "SHA256SUMS").exists(), "the folder of the client goes to Depot")
        # Everything but the bills of materials.
        packages = [folders[0] / name for name in self.CLIENT[:3]] + [folders[1] / name for name in self.SERVER[:5]]
        for package in packages:
            package = package.with_name(package.name.format("2.1.0"))
            content = package.read_bytes()
            package.unlink()
            for result in (check(folders), self.publish("2.1.0", "stable", folders)):
                self.refused(result, f"{package.name} is missing")
            package.write_bytes(content)
        self.refused(check(folders[:1]), "parties-server-2.1.0-windows-x86_64.zip is missing")
        self.refused(check([*folders, folders[1]]), "is there twice")
        self.assertEqual(self.there.asked, [])

    def test_a_tag_is_looked_for_before_anything_is_built(self):
        def git(*arguments, at):
            who = ("-c", "user.name=somebody", "-c", "user.email=somebody@example.org")
            done = subprocess.run(["git", *who, *arguments], cwd=at, capture_output=True, encoding="utf-8", check=True)
            return done.stdout.strip()

        def look(version, commit, branch="main"):
            return self.run_script("look", version=version, channel="beta", folder=clone, commit=commit, branch=branch)

        origin, clone = self.here / "origin", self.here / "clone"
        origin.mkdir()
        git("init", "--quiet", at=origin)
        commits = []
        for version, more in (("2.1.0", ()), ("2.1.1", ("--annotate", "--message", "it"))):
            git("commit", "--quiet", "--allow-empty", "--message", version, at=origin)
            git("tag", *more, f"v{version}", at=origin)
            commits.append(git("rev-parse", "HEAD", at=origin))
        git("clone", "--quiet", "--no-tags", str(origin), str(clone), at=self.here)
        for branch in ("main", "feature/rust-rewrite"):
            for version, commit in zip(("2.1.0", "2.1.1"), commits):
                self.works(look(version, commit, branch))
                self.refused(look(version, OTHER, branch), "on another commit", "a higher version")
        # The run makes one that is not there, where GitHub lets it.
        self.works(look("2.1.2", OTHER))
        for branch in ("feature/rust-rewrite", "feature/main"):
            result = look("2.1.2", OTHER, branch)
            self.refused(result, f"git tag v2.1.2 {OTHER}", "git push origin v2.1.2", "Re-run failed jobs")
            self.assertEqual(len(result[1].strip().splitlines()), 1, "one annotation")
        self.assertEqual(self.there.asked, [])
        git("remote", "set-url", "origin", str(self.here / "nowhere"), at=clone)
        self.refused(look("2.1.2", OTHER), "could not be read")


if __name__ == "__main__":
    unittest.main()
