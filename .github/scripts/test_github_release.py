"""Tries github_release.py against a stand-in for the API of GitHub:
`python3 test_github_release.py`. It listens on this machine only. That GitHub
itself does the same is not shown by this.
"""

import hashlib
import http.server
import json
import os
import pathlib
import re
import subprocess
import sys
import tempfile
import threading
import unittest
import urllib.parse

HERE = pathlib.Path(__file__).resolve().parent
COMMIT, OTHER = "01" * 20, "ab" * 20
NAMES = (
    "Parties-{0}-windows-x86_64-setup.exe",
    "Parties-{0}-macos-arm64.dmg",
    "Parties-{0}-macos-x86_64.dmg",
    "parties-{0}-x86_64-pc-windows-msvc.cdx.json",
)


class GitHub(http.server.BaseHTTPRequestHandler):
    """What the pages "REST API endpoints for releases" and "for Git tags" of
    GitHub's documentation say about the few requests that are made."""

    protocol_version = "HTTP/1.1"

    def answer(self):
        path = urllib.parse.urlsplit(self.path)
        body = self.rfile.read(int(self.headers["Content-Length"] or 0))
        there = self.server.there
        there.asked.append(f"{self.command} {path.path}")
        assert self.headers["Authorization"] == "Bearer of the job"
        for number, (asked, status) in enumerate(there.failures):
            if re.fullmatch(asked, f"{self.command} {path.path}"):
                del there.failures[number]
                self.reply(status, {"message": "failed"})
                return
        query = dict(urllib.parse.parse_qsl(path.query))
        for method, form, act in there.routes:
            if method == self.command and (found := re.fullmatch(form, path.path)):
                self.reply(*act(*found.groups(), query=query, body=body))
                return
        self.reply(404, {"message": "Not Found"})

    do_GET = do_POST = do_PATCH = do_DELETE = answer

    def reply(self, status, value):
        body = b"" if value is None else json.dumps(value).encode()
        self.send_response(status)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


class There:
    """The state of the repository."""

    def __init__(self, address):
        self.address = address
        self.tags, self.releases, self.failures, self.asked = {}, {}, [], []
        self.may_tag, self.latest, self.count = True, None, 0
        repo = "/repos/octo/parties"
        self.routes = [
            ("GET", f"{repo}/git/ref/tags/(.+)", self.tag),
            ("GET", f"{repo}/git/tags/(.+)", self.annotated),
            ("GET", f"{repo}/releases", self.list),
            ("GET", f"{repo}/releases/([0-9]+)", self.get),
            ("POST", f"{repo}/releases", self.make),
            ("PATCH", f"{repo}/releases/([0-9]+)", self.change),
            ("DELETE", f"{repo}/releases/assets/([0-9]+)", self.remove),
            ("POST", "/uploads/([0-9]+)", self.upload),
        ]

    def number(self):
        self.count += 1
        return self.count

    def tag(self, name, **_):
        if name not in self.tags:
            return 404, {}
        kind, sha = self.tags[name]
        return 200, {"object": {"type": kind, "sha": sha}}

    def annotated(self, sha, **_):
        return 200, {"object": {"type": "commit", "sha": sha.removeprefix("of-")}}

    def list(self, query, **_):
        first = (int(query["page"]) - 1) * int(query["per_page"])
        newest = sorted(self.releases.values(), key=lambda one: -one["id"])
        return 200, newest[first : first + int(query["per_page"])]

    def get(self, number, **_):
        return 200, self.releases[int(number)]

    def make(self, body, **_):
        number = self.number()
        release = {
            "id": number,
            "assets": [],
            "html_url": f"https://example.org/{number}",
            "upload_url": f"{self.address}/uploads/{number}{{?name,label}}",
        }
        return self.take(release, json.loads(body), 201)

    def change(self, number, body, **_):
        return self.take(self.releases[int(number)], json.loads(body), 200)

    def take(self, release, value, status):
        if value["tag_name"] not in self.tags:
            if not self.may_tag:
                return 404, {"message": "Not Found"}
            if not value["draft"]:
                self.tags[value["tag_name"]] = "commit", value["target_commitish"]
        if value["prerelease"] or value["draft"]:
            assert value["draft"] or value["make_latest"] == "false", "refused by GitHub"
            assert not value["draft"] or value["make_latest"] == "false", "a draft is never the latest"
        elif value["make_latest"] == "true":
            self.latest = value["tag_name"]
        release.update({name: value[name] for name in ("tag_name", "name", "body", "draft", "prerelease")})
        self.releases[release["id"]] = release
        return status, release

    def upload(self, number, query, body):
        release = self.releases[int(number)]
        if any(asset["name"] == query["name"] for asset in release["assets"]):
            return 422, {"message": "already_exists"}
        release["assets"].append(asset(self.number(), query["name"], body))
        return 201, release["assets"][-1]

    def remove(self, number, **_):
        for release in self.releases.values():
            release["assets"] = [asset for asset in release["assets"] if asset["id"] != int(number)]
        return 204, None


def asset(number, name, body, state="uploaded"):
    digest = f"sha256:{hashlib.sha256(body).hexdigest()}"
    return {"id": number, "name": name, "size": len(body), "digest": digest, "state": state}


class Page(unittest.TestCase):
    def setUp(self):
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), GitHub)
        self.address = f"http://127.0.0.1:{self.server.server_port}"
        self.there = self.server.there = There(self.address)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.here = pathlib.Path(folder.name)
        self.newest = "true"

    def files(self, version, mark=""):
        folder = self.here / f"files-{version}{mark}"
        folder.mkdir()
        for name in NAMES:
            name = name.format(version)
            (folder / name).write_text(f"{name}{mark}", encoding="ascii", newline="\n")
        return folder

    def run_script(self, *arguments, version, channel, folder=None, commit=COMMIT):
        environment = {
            **os.environ, "GITHUB_API_URL": self.address, "GITHUB_REPOSITORY": "octo/parties",
            "GITHUB_TOKEN": "of the job", "VERSION": version, "CHANNEL": channel, "COMMIT": commit, "PAUSE": "0.01",
            "NEWEST": self.newest,
        }
        done = subprocess.run(
            [sys.executable, HERE / "github_release.py", *arguments],
            env=environment, cwd=folder, capture_output=True, encoding="utf-8", check=False,
        )
        return done.returncode == 0, done.stdout + done.stderr

    def publish(self, version, channel, folder, commit=COMMIT):
        return self.run_script("publish", str(folder), version=version, channel=channel, commit=commit)

    def works(self, result):
        self.assertTrue(result[0], result[1])

    def refused(self, result, *words):
        self.assertFalse(result[0], result[1])
        for word in ("::error::", *words):
            self.assertIn(word, result[1])
        self.assertNotIn("Traceback", result[1])

    def only(self):
        self.assertEqual(len(self.there.releases), 1)
        return next(iter(self.there.releases.values()))

    def is_whole(self, release, folder):
        self.assertFalse(release["draft"])
        assets = {one["name"]: one["digest"] for one in release["assets"]}
        expected = {
            path.name: f"sha256:{hashlib.sha256(path.read_bytes()).hexdigest()}" for path in folder.iterdir()
        }
        self.assertEqual(assets, expected)
        self.assertEqual(len(release["assets"]), len(NAMES) + 1)
        self.assertEqual({one["state"] for one in release["assets"]}, {"uploaded"})

    def test_stable_is_a_release_and_beta_is_none_that_becomes_the_latest(self):
        beta = self.files("2.1.0-beta.1")
        self.works(self.publish("2.1.0-beta.1", "beta", beta))
        release = self.only()
        self.assertTrue(release["prerelease"])
        self.assertIsNone(self.there.latest)
        self.is_whole(release, beta)
        self.assertEqual(self.there.tags, {"client-v2.1.0-beta.1": ("commit", COMMIT)})
        stable = self.files("2.1.0")
        self.works(self.publish("2.1.0", "stable", stable, OTHER))
        release = self.there.releases[max(self.there.releases)]
        self.assertFalse(release["prerelease"])
        self.assertEqual(self.there.latest, "client-v2.1.0")
        self.assertEqual(self.there.tags["client-v2.1.0"], ("commit", OTHER))
        self.is_whole(release, stable)
        for text in ("| `Parties-2.1.0-windows-x86_64-setup.exe` |", "Apple silicon", "Intel processor"):
            self.assertIn(text, release["body"])
        self.assertIn("does not update to version 2 by itself", release["body"])
        # What `sha256sum -c` reads, and nothing an updater looks for.
        sums = (stable / "SHA256SUMS").read_bytes()
        self.assertEqual(len(re.findall(rb"(?m)^[0-9a-f]{64}  \S+$", sums)), len(NAMES))
        for one in release["assets"]:
            self.assertNotRegex(one["name"], "manifest|appcast|parties-client-windows")

    def test_an_older_release_never_becomes_the_latest(self):
        # Its first try fails, a higher one comes out, and it is tried again.
        # What is no release of a client, or no whole one, is not in its way.
        for name, is_draft, is_beta in (("v9.0.0", 0, 0), ("client-v9.0.0", 1, 0), ("client-v9.0.0-beta.1", 0, 1)):
            number = self.there.number()
            self.there.releases[number] = {
                "id": number, "tag_name": name, "assets": [], "draft": bool(is_draft), "prerelease": bool(is_beta),
            }
        first = self.files("2.1.9")
        self.there.failures = [("PATCH .*", 422)]
        self.refused(self.publish("2.1.9", "stable", first), "answered 422")
        self.works(self.publish("2.1.10", "stable", self.files("2.1.10")))
        self.assertEqual(self.there.latest, "client-v2.1.10")
        self.works(self.publish("2.1.9", "stable", first))
        self.assertIn("client-v2.1.9", self.there.tags)
        self.assertEqual(self.there.latest, "client-v2.1.10")
        # Depot has a higher one, whose page is not there yet.
        self.newest = "false"
        self.works(self.publish("2.1.11", "stable", self.files("2.1.11")))
        self.assertEqual(self.there.latest, "client-v2.1.10")
        self.newest = "true"
        self.works(self.publish("2.1.12", "stable", self.files("2.1.12")))
        self.assertEqual(self.there.latest, "client-v2.1.12")

    def test_a_feature_has_none(self):
        self.refused(self.publish("2.1.0", "video", self.files("2.1.0")), "in Depot alone")
        self.assertEqual(self.there.asked, [])

    def test_a_second_try_finishes_and_a_third_changes_nothing(self):
        folder = self.files("2.1.0")
        # It ends while the files are brought.
        self.there.failures = [("POST /uploads/.*", 502)] * 40
        self.refused(self.publish("2.1.0", "stable", folder), "is missing: try again")
        self.assertTrue(self.only()["draft"])
        self.assertEqual(self.there.tags, {})
        # What broke off, what another build had, and what does not belong there.
        setup, image = (folder / name.format("2.1.0") for name in NAMES[:2])
        self.only()["assets"] = [
            asset(900, image.name, image.read_bytes(), "starter"),
            asset(901, setup.name, setup.read_bytes()[::-1]),
            asset(902, "appcast.xml", b"old"),
        ]
        # Now one upload in the middle fails, and the last request.
        self.there.failures = [("POST /uploads/.*", 500), ("PATCH .*", 502)]
        self.works(self.publish("2.1.0", "stable", folder))
        self.is_whole(self.only(), folder)
        self.there.asked.clear()
        self.works(self.publish("2.1.0", "stable", folder))
        self.assertEqual({asked.split()[0] for asked in self.there.asked}, {"GET"})

    def test_what_is_published_is_never_changed(self):
        folder = self.files("2.1.0")
        self.works(self.publish("2.1.0", "stable", folder))
        before = json.dumps(self.only())
        self.refused(self.publish("2.1.0", "stable", self.files("2.1.0", "-other")), "published with other files")
        self.refused(self.publish("2.1.0", "stable", folder, OTHER), "on another commit", "a higher version")
        self.assertEqual(json.dumps(self.only()), before)

    def test_a_tag_that_was_made_by_hand_is_used(self):
        for kind, sha, version in (("commit", COMMIT, "2.1.0"), ("tag", f"of-{COMMIT}", "2.1.1")):
            self.there.tags[f"client-v{version}"] = kind, sha
            self.there.may_tag = False
            self.works(self.publish(version, "stable", self.files(version)))
        self.there.tags["client-v2.1.2"] = "tag", f"of-{OTHER}"
        self.refused(self.publish("2.1.2", "stable", self.files("2.1.2")), "on another commit")

    def test_whoever_started_it_is_told_how_to_make_the_tag(self):
        self.there.may_tag = False
        folder = self.files("2.1.0")
        result = self.publish("2.1.0", "beta", folder)
        self.refused(result, f"git tag client-v2.1.0 {COMMIT}", "git push origin client-v2.1.0", "Re-run failed jobs")
        self.assertEqual(len(result[1].strip().splitlines()), 1, "one annotation")
        self.there.tags["client-v2.1.0"] = "commit", COMMIT
        self.works(self.publish("2.1.0", "beta", folder))
        self.is_whole(self.only(), folder)

    def test_an_older_draft_is_found_behind_many_releases(self):
        folder = self.files("2.1.0")
        self.there.failures = [("PATCH .*", 422)]
        self.refused(self.publish("2.1.0", "stable", folder), "answered 422")
        for _ in range(150):
            number = self.there.number()
            self.there.releases[number] = {"id": number, "tag_name": f"v{number}", "assets": [], "draft": False}
            self.there.releases[number]["prerelease"] = False
        self.works(self.publish("2.1.0", "stable", folder))
        self.assertEqual(len(self.there.releases), 151)

    def test_a_package_that_is_missing_stops_it(self):
        folder = self.files("2.1.0")
        (folder / NAMES[2].format("2.1.0")).unlink()
        self.refused(self.publish("2.1.0", "stable", folder), "macos-x86_64.dmg is missing")
        self.assertEqual(self.there.asked, [])

    def test_a_tag_is_looked_for_before_anything_is_built(self):
        def git(*arguments, at):
            who = ("-c", "user.name=somebody", "-c", "user.email=somebody@example.org")
            done = subprocess.run(["git", *who, *arguments], cwd=at, capture_output=True, encoding="utf-8", check=True)
            return done.stdout.strip()

        def look(version, commit):
            return self.run_script("look", version=version, channel="beta", folder=clone, commit=commit)

        origin, clone = self.here / "origin", self.here / "clone"
        origin.mkdir()
        git("init", "--quiet", at=origin)
        commits = []
        for version, more in (("2.1.0", ()), ("2.1.1", ("--annotate", "--message", "it"))):
            git("commit", "--quiet", "--allow-empty", "--message", version, at=origin)
            git("tag", *more, f"client-v{version}", at=origin)
            commits.append(git("rev-parse", "HEAD", at=origin))
        git("clone", "--quiet", "--no-tags", str(origin), str(clone), at=self.here)
        for version, commit in zip(("2.1.0", "2.1.1"), commits):
            self.works(look(version, commit))
            self.refused(look(version, OTHER), "a higher version")
        self.works(look("2.1.2", OTHER))
        self.assertEqual(self.there.asked, [])
        git("remote", "set-url", "origin", str(self.here / "nowhere"), at=clone)
        self.refused(look("2.1.2", OTHER), "could not be read")


if __name__ == "__main__":
    unittest.main()
