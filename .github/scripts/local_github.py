"""A stand-in for the API of GitHub, for test_github_release.py. It listens on
this machine alone.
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
        repo = "/repos/Octo/parties"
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
    """What a test of the page "Releases" begins with. CLIENT and SERVER are the
    files of a release, with a place for the version."""

    CLIENT = (
        "Parties-{0}-windows-x86_64-setup.exe",
        "Parties-{0}-macos-arm64.dmg",
        "Parties-{0}-macos-x86_64.dmg",
        "parties-{0}-x86_64-pc-windows-msvc.cdx.json",
    )
    SERVER = (
        "parties-server-{0}-windows-x86_64.zip",
        "parties-server-{0}-linux-x86_64.deb",
        "parties-server-{0}-linux-arm64.deb",
        "parties-server-{0}-linux-x86_64.rpm",
        "parties-server-{0}-linux-arm64.rpm",
        "parties-server-{0}-x86_64-unknown-linux-gnu.cdx.json",
    )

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
        """The folder of the client and the one of the server."""
        folders = []
        for product, names in (("client", self.CLIENT), ("server", self.SERVER)):
            folder = self.here / f"{product}-{version}{mark}"
            folder.mkdir()
            for name in names:
                name = name.format(version)
                (folder / name).write_text(f"{name}{mark}", encoding="ascii", newline="\n")
            folders.append(folder)
        return folders

    def run_script(self, *arguments, version, channel, folder=None, commit=COMMIT, branch="main"):
        environment = {
            **os.environ, "GITHUB_API_URL": self.address, "GITHUB_REPOSITORY": "Octo/parties",
            "GITHUB_TOKEN": "of the job", "VERSION": version, "CHANNEL": channel, "COMMIT": commit, "PAUSE": "0.01",
            "NEWEST": self.newest, "GITHUB_REF": f"refs/heads/{branch}", "DEFAULT_BRANCH": "main",
        }
        done = subprocess.run(
            [sys.executable, HERE / "github_release.py", *arguments],
            env=environment, cwd=folder, capture_output=True, encoding="utf-8", check=False,
        )
        return done.returncode == 0, done.stdout + done.stderr

    def publish(self, version, channel, folders, commit=COMMIT):
        return self.run_script("publish", *map(str, folders), version=version, channel=channel, commit=commit)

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

    def is_whole(self, release, folders):
        """It has every file of both, and one with the checksums of them all."""
        self.assertFalse(release["draft"])
        assets = {one["name"]: one["digest"] for one in release["assets"]}
        digests = {
            path.name: hashlib.sha256(path.read_bytes()).hexdigest() for folder in folders for path in folder.iterdir()
        }
        self.assertEqual(len(digests), len(self.CLIENT) + len(self.SERVER))
        # What `sha256sum -c` reads.
        sums = "".join(f"{digest}  {name}\n" for name, digest in sorted(digests.items()))
        digests["SHA256SUMS"] = hashlib.sha256(sums.encode()).hexdigest()
        self.assertEqual(assets, {name: f"sha256:{digest}" for name, digest in digests.items()})
        self.assertEqual(len(release["assets"]), len(digests))
        self.assertEqual({one["state"] for one in release["assets"]}, {"uploaded"})
