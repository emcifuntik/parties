"""Tries server_image.py against a stand-in for a registry of images:
`python3 test_server_image.py`. It listens on this machine only. That the
registry of GitHub does the same is not shown by this.
"""

import base64
import hashlib
import http.server
import io
import json
import os
import pathlib
import re
import subprocess
import sys
import tarfile
import tempfile
import threading
import unittest
import urllib.parse

from server_image import INDEX, MANIFEST, precedence

HERE = pathlib.Path(__file__).resolve().parent
COMMIT, OTHER = "01" * 20, "ab" * 20
WHO = "Basic " + base64.b64encode(b"somebody:of the job").decode()
NAME = "/v2/octo/parties-server"


def sha256(data):
    return f"sha256:{hashlib.sha256(data).hexdigest()}"


class Registry(http.server.BaseHTTPRequestHandler):
    """What https://github.com/opencontainers/distribution-spec says about the
    few requests that are made, and what the registry of GitHub was seen to
    answer to whoever only reads."""

    protocol_version = "HTTP/1.1"

    def answer(self):
        there, path = self.server.there, urllib.parse.urlsplit(self.path)
        body = self.rfile.read(int(self.headers["Content-Length"] or 0))
        asked = f"{self.command} {path.path}"
        there.asked.append(asked)
        query = dict(urllib.parse.parse_qsl(path.query))
        for number, (form, status) in enumerate(there.failures):
            if re.fullmatch(form, asked):
                del there.failures[number]
                return self.reply(status, b"failed")
        if path.path == "/token":
            return self.sign_in(query)
        rights = there.tokens.get(self.headers["Authorization"])
        if rights is None:
            return self.reply(401, b"authentication required")
        if self.command not in ("GET", "HEAD") and (rights != "pull,push" or not there.may_write):
            return self.reply(403, b"denied: permission_denied: write_package")
        for method, form, act in self.ROUTES:
            if method == self.command and (found := re.fullmatch(form, path.path)):
                return act(self, *found.groups(), query=query, body=body)
        return self.reply(404)

    do_GET = do_HEAD = do_POST = do_PUT = answer

    def sign_in(self, query):
        there, (name, rights) = self.server.there, query["scope"].removeprefix("repository:").split(":")
        assert name == "octo/parties-server" and query["service"] == self.headers["Host"]
        if self.headers["Authorization"] not in (None, WHO):
            return self.reply(403)
        if self.headers["Authorization"] is None and not there.is_public:
            return self.reply(403, b'{"errors":[{"code":"DENIED"}]}')
        token = f"{rights}-{len(there.asked)}"
        there.tokens[f"Bearer {token}"] = rights
        return self.reply(200, json.dumps({"token": token}).encode())

    def tags(self, query, **_):
        # Not in an order that says anything, and a few at a time.
        tags = sorted(self.server.there.tags, reverse=True)
        first = tags.index(query["last"]) + 1 if "last" in query else 0
        some = tags[first : first + 2]
        more = {}
        if tags[first + 2 :]:
            more["Link"] = f'<{NAME}/tags/list?last={some[-1]}&n={query["n"]}>; rel="next"'
        self.reply(200, json.dumps({"name": "octo/parties-server", "tags": some}).encode(), **more)

    def manifest(self, tag, **_):
        there = self.server.there
        digest = there.tags.get(tag, tag)
        if digest not in there.manifests:
            return self.reply(404)
        kind, body = there.manifests[digest]
        return self.reply(200 if kind in self.headers["Accept"] else 404, body)

    def put_manifest(self, tag, body, **_):
        there, said = self.server.there, json.loads(body)
        assert said["mediaType"] == self.headers["Content-Type"]
        if said["mediaType"] == INDEX:
            parts = all(one["digest"] in there.manifests for one in said["manifests"])
        else:
            parts = all(one["digest"] in there.blobs for one in [said["config"], *said["layers"]])
        if not parts:
            return self.reply(400, b"MANIFEST_BLOB_UNKNOWN")
        there.manifests[sha256(body)] = said["mediaType"], body
        if not tag.startswith("sha256:") and tag not in there.stuck:
            there.tags[tag] = sha256(body)
        return self.reply(201)

    def blob(self, digest, **_):
        self.reply(200 if digest in self.server.there.blobs else 404)

    def upload(self, **_):
        # With a query of its own, as some registries have it.
        self.reply(202, Location=f"{self.server.there.uploads}/7?state=x")

    def take(self, query, body, **_):
        assert query["state"] == "x" and self.headers["Content-Type"] == "application/octet-stream"
        if sha256(body) != query["digest"]:
            return self.reply(400, b"DIGEST_INVALID")
        self.server.there.blobs.add(query["digest"])
        return self.reply(201)

    ROUTES = (
        ("GET", f"{NAME}/tags/list", tags),
        ("GET", f"{NAME}/manifests/(.+)", manifest),
        ("PUT", f"{NAME}/manifests/(.+)", put_manifest),
        ("HEAD", f"{NAME}/blobs/(.+)", blob),
        ("POST", f"{NAME}/blobs/uploads/", upload),
        ("PUT", f"{NAME}/blobs/uploads/7", take),
    )

    def reply(self, status, body=b"", **headers):
        self.send_response(status)
        for name, value in headers.items():
            self.send_header(name, value)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(body)

    def log_message(self, *_):
        pass


class There:
    """What the registry has."""

    def __init__(self):
        self.tags, self.manifests, self.blobs = {}, {}, set()
        self.tokens, self.asked, self.failures = {}, [], []
        self.is_public = self.may_write = True
        # Tags that it says it moved, and did not.
        self.stuck = set()
        self.uploads = f"{NAME}/blobs/uploads"


def archive(path, version, processor, mark="", spoil=None, kind=MANIFEST):
    """What `docker buildx build --output type=docker` makes, as far as it is read."""
    config = {
        "architecture": processor,
        "os": "linux",
        "config": {"Labels": {"org.opencontainers.image.version": version}},
    }
    if processor == "arm64":
        config["variant"] = "v8"
    parts = [json.dumps(config).encode(), b"the same system", f"{processor}{version}{mark}".encode()]
    manifest = {
        "schemaVersion": 2,
        "mediaType": kind,
        "config": {"digest": sha256(parts[0])},
        "layers": [{"digest": sha256(part)} for part in parts[1:]],
    }
    parts.append(json.dumps(manifest).encode())
    index = {"schemaVersion": 2, "manifests": [{"mediaType": kind, "digest": sha256(parts[-1])}]}
    files = {f"blobs/sha256/{sha256(part)[7:]}": part for part in parts}
    if spoil is not None:
        name = f"blobs/sha256/{sha256(parts[2])[7:]}"
        files[name] = spoil
    files |= {"index.json": json.dumps(index).encode(), "manifest.json": b"[]", "../outside": b"x"}
    with tarfile.open(path, "w") as made:
        for name, data in files.items():
            member = tarfile.TarInfo(name)
            member.size = len(data)
            made.addfile(member, io.BytesIO(data))


class Image(unittest.TestCase):
    def setUp(self):
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Registry)
        self.address = f"http://127.0.0.1:{self.server.server_port}"
        self.there = self.server.there = There()
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.here = pathlib.Path(folder.name)

    def built(self, version, mark="", **arm):
        folder = self.here / f"{version}{mark}"
        folder.mkdir()
        archive(folder / "parties-server-image-x86_64.tar", version, "amd64", mark)
        archive(folder / "parties-server-image-arm64.tar", version, **{"processor": "arm64", "mark": mark, **arm})
        return folder

    def publish(self, version, channel, folder=None, commit=COMMIT):
        environment = {
            **os.environ, "REGISTRY": self.address, "GITHUB_REPOSITORY": "Octo/parties", "GITHUB_ACTOR": "somebody",
            "GITHUB_TOKEN": "of the job", "VERSION": version, "CHANNEL": channel, "COMMIT": commit, "PAUSE": "0.01",
            "GITHUB_STEP_SUMMARY": str(self.here / "page"),
        }
        done = subprocess.run(
            [sys.executable, HERE / "server_image.py", "publish", str(folder or self.built(version))],
            env=environment, capture_output=True, encoding="utf-8", check=False,
        )
        self.assertNotIn("Traceback", done.stderr)
        self.assertNotIn("of the job", done.stdout + done.stderr)
        return done.returncode == 0, done.stdout + done.stderr

    def works(self, result):
        self.assertTrue(result[0], result[1])

    def refused(self, result, *words):
        self.assertFalse(result[0], result[1])
        for word in ("::error::", *words):
            self.assertIn(word, result[1])

    def stand(self, **tags):
        """Which version each tag that moves stands for."""
        found = {}
        for tag in {"beta", "latest"} & set(self.there.tags):
            _, body = self.there.manifests[self.there.tags[tag]]
            found[tag] = json.loads(body)["annotations"]["org.opencontainers.image.version"]
            self.assertEqual(self.there.tags[tag], self.there.tags[found[tag]])
        self.assertEqual(found, tags)

    def test_versions_are_in_order(self):
        order = "1.9.9 2.0.0-1 2.0.0-2 2.0.0-10 2.0.0-beta 2.0.0-beta.2 2.0.0-beta.10 2.0.0-beta.x 2.0.0-rc.1 2.0.0 2.0.1-beta 2.0.10"
        self.assertEqual(sorted(reversed(order.split()), key=precedence), order.split())

    def test_the_first_beta(self):
        folder = self.built("2.0.0-beta.1")
        self.works(self.publish("2.0.0-beta.1", "beta", folder))
        self.stand(beta="2.0.0-beta.1")
        self.assertEqual(set(self.there.tags), {"2.0.0-beta.1", "beta"})
        kind, body = self.there.manifests[self.there.tags["2.0.0-beta.1"]]
        index = json.loads(body)
        self.assertEqual(kind, INDEX)
        self.assertEqual(
            [one["platform"] for one in index["manifests"]],
            [{"architecture": "amd64", "os": "linux"}, {"architecture": "arm64", "os": "linux", "variant": "v8"}],
        )
        self.assertEqual(index["annotations"]["org.opencontainers.image.source"], "https://github.com/Octo/parties")
        self.assertEqual(index["annotations"]["org.opencontainers.image.revision"], COMMIT)
        # The very bytes of the files, and the layer both have only once.
        for one in index["manifests"]:
            _, manifest = self.there.manifests[one["digest"]]
            self.assertEqual(len(manifest), one["size"])
        self.assertEqual(len(self.there.blobs), 5)
        self.assertIn("/octo/parties-server:beta`", (self.here / "page").read_text(encoding="utf-8"))
        # Once more: nothing is brought again.
        self.there.asked.clear()
        self.works(self.publish("2.0.0-beta.1", "beta", folder))
        self.stand(beta="2.0.0-beta.1")
        self.assertFalse([one for one in self.there.asked if "blobs" in one])

    def test_beta_follows_every_higher_version_and_latest_the_stable_ones(self):
        self.works(self.publish("2.0.0-beta.9", "beta"))
        self.works(self.publish("2.0.0-beta.10", "beta"))
        self.stand(beta="2.0.0-beta.10")
        self.works(self.publish("2.0.0", "stable"))
        self.stand(beta="2.0.0", latest="2.0.0")
        self.works(self.publish("2.1.0-beta.1", "beta"))
        self.stand(beta="2.1.0-beta.1", latest="2.0.0")
        # A stable one while a test of the next is out.
        self.works(self.publish("2.0.1", "stable"))
        self.stand(beta="2.1.0-beta.1", latest="2.0.1")
        # No test version, and still for beta alone.
        self.works(self.publish("2.2.0", "beta"))
        self.stand(beta="2.2.0", latest="2.0.1")
        self.works(self.publish("2.1.1", "stable"))
        self.stand(beta="2.2.0", latest="2.1.1")

    def test_an_older_one_takes_no_tag_from_a_newer_one(self):
        # It fails, higher ones come out, and it is tried again.
        older = self.built("2.0.9")
        self.there.failures = [(f"PUT {NAME}/manifests/2.0.9", 403)]
        self.refused(self.publish("2.0.9", "stable", older))
        self.assertEqual(self.there.tags, {})
        self.works(self.publish("2.0.10", "stable"))
        self.works(self.publish("2.0.9", "stable", older))
        self.works(self.publish("2.0.10-beta.1", "beta"))
        self.stand(beta="2.0.10", latest="2.0.10")
        self.assertIn("2.0.9", self.there.tags)

    def test_a_tag_nobody_knows_is_not_replaced_by_an_older_one(self):
        # Brought by hand: it does not say which channel it was for.
        self.works(self.publish("2.0.0", "stable"))
        by_hand = json.dumps({"schemaVersion": 2, "mediaType": INDEX, "manifests": []}).encode()
        self.there.manifests[sha256(by_hand)] = INDEX, by_hand
        self.there.tags |= {"3.0.0": sha256(by_hand), "nightly": sha256(by_hand)}
        self.works(self.publish("2.0.1", "stable"))
        self.stand(beta="2.0.0", latest="2.0.0")

    def test_a_version_is_never_replaced(self):
        self.works(self.publish("2.0.0", "stable"))
        before = dict(self.there.tags)
        self.there.asked.clear()
        self.refused(self.publish("2.0.0", "stable", self.built("2.0.0", "-other")), "another content", "a higher version")
        self.refused(self.publish("2.0.0", "stable", self.here / "2.0.0", OTHER), "another content")
        self.assertEqual(self.there.tags, before)
        self.assertFalse([one for one in self.there.asked if one.startswith(("PUT", "POST"))])

    def test_a_second_try_finishes_what_the_first_began(self):
        folder = self.built("2.0.0")
        uploads = f"PUT {NAME}/blobs/uploads/7"
        self.there.failures = [(uploads, 500), (uploads, 404), (f"GET {NAME}/tags/list", 403)]
        self.refused(self.publish("2.0.0", "stable", folder), "the tags")
        self.assertEqual(set(self.there.tags), {"2.0.0"})
        self.works(self.publish("2.0.0", "stable", folder))
        self.stand(beta="2.0.0", latest="2.0.0")

    def test_a_tag_that_did_not_move_is_noticed(self):
        self.works(self.publish("2.0.0-beta.1", "beta"))
        self.there.stuck = {"beta"}
        self.refused(self.publish("2.0.0-beta.2", "beta"), "parties-server:beta does not stand for this version")

    def test_a_layer_that_does_not_arrive_publishes_nothing(self):
        self.there.failures = [(f"PUT {NAME}/blobs/uploads/7", 502)] * 40
        self.refused(self.publish("2.0.0", "stable"), "answered 404")
        self.assertEqual((self.there.tags, self.there.manifests), ({}, {}))

    def test_a_token_that_ran_out_is_asked_for_anew(self):
        self.there.failures = [(f"PUT {NAME}/manifests/2.0.0", 401)]
        self.works(self.publish("2.0.0", "stable"))

    def test_a_package_that_is_private_is_published_and_said(self):
        folder = self.built("2.0.0")
        self.there.is_public = False
        self.refused(self.publish("2.0.0", "stable", folder), "nobody else can fetch it", "Change visibility", "Re-run")
        self.stand(beta="2.0.0", latest="2.0.0")
        self.there.is_public = True
        self.works(self.publish("2.0.0", "stable", folder))

    def test_a_package_of_somebody_else(self):
        self.there.may_write = False
        self.refused(self.publish("2.0.0", "stable"), "Manage Actions access", "role Write")

    def test_the_token_goes_nowhere_else(self):
        self.there.uploads = "http://127.0.0.1:1/uploads"
        self.refused(self.publish("2.0.0", "stable"), "somewhere else")

    def test_a_file_that_is_not_the_image_stops_it(self):
        for mark, arm, why in (
            ("-a", {"processor": "amd64"}, "another image"),
            ("-b", {"spoil": b"else"}, "is not whole"),
            ("-c", {"kind": "application/vnd.docker.distribution.manifest.v2+json"}, "another kind"),
        ):
            self.refused(self.publish("2.0.0", "stable", self.built("2.0.0", mark, **arm)), "image-arm64.tar", why)
        self.refused(self.publish("2.0.1", "stable", self.here / "2.0.0-a"), "another image: 2.0.0 for")
        self.refused(self.publish("2.0.0", "video", self.here / "2.0.0-a"), "only a version for stable or beta")
        self.assertEqual(self.there.asked, [])


if __name__ == "__main__":
    unittest.main()
