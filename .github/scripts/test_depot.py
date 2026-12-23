"""Tries depot.py and sign-release.sh against Depot itself, in the local
runtime of Cloudflare: `python3 test_depot.py`.

It needs what the local tests of apps/parties-depot need. The stand-in for the
run of the workflow gives tokens that this Depot believes; the one for the cache
in front of Depot keeps old answers, and lets requests fail. Everything listens
on this machine alone.
"""

import http.client
import http.server
import json
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import urllib.parse

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parents[1]
COMMIT = "0123456789abcdef0123456789abcdef01234567"
ENDS = {
    "windows-x86_64-setup.exe": "x86_64-pc-windows-msvc",
    "macos-arm64.dmg": "aarch64-apple-darwin",
    "macos-x86_64.dmg": "x86_64-apple-darwin",
}


def build():
    """The release command, and what makes packages for a test."""
    command = ["cargo", "build", "--locked", "-p", "parties-release", "--bins", "--examples"]
    command += ["--message-format", "json-render-diagnostics"]
    done = subprocess.run(command, cwd=ROOT, stdout=subprocess.PIPE, encoding="utf-8", check=True)
    messages = [json.loads(line) for line in done.stdout.splitlines()]
    programs = {one["target"]["name"]: one["executable"] for one in messages if one.get("executable")}
    return programs["parties-release"], programs["stand_in_package"]


class Depot:
    """Depot, and the issuer of tokens it believes."""

    def __init__(self, storage, release_key):
        self.lock = threading.Lock()
        self.program = subprocess.Popen(
            ["node", "tests/local/service.mjs", storage],
            cwd=ROOT / "apps/parties-depot",
            env={**os.environ, "RELEASE_KEY": release_key},
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            encoding="utf-8",
        )
        ready = json.loads(self.program.stdout.readline())
        if "missing" in ready:
            raise SystemExit("these tests need more tools:\n  " + "\n  ".join(ready["missing"]))
        self.address, self.issuers = ready["address"], ready["issuers"]

    def token(self):
        now = int(time.time())
        claims = {
            "iss": self.issuers, "aud": self.address, "exp": now + 300, "nbf": now - 10,
            "repository": "octo/parties", "repository_id": "74", "event_name": "workflow_dispatch",
            "environment": "release", "ref": "refs/heads/main", "sha": COMMIT, "run_number": "12",
            "workflow_ref": "octo/parties/.github/workflows/release.yml@refs/heads/main",
        }
        line = {"key": "github", "header": {"alg": "RS256", "kid": "github"}, "claims": claims}
        with self.lock:
            self.program.stdin.write(json.dumps(line) + "\n")
            self.program.stdin.flush()
            return json.loads(self.program.stdout.readline())["token"]

    def stop(self):
        self.program.stdin.close()
        self.program.wait(30)
        self.program.stdout.close()


class Front(http.server.BaseHTTPRequestHandler):
    """The cache in front of Depot, and `/token` of the run of the workflow."""

    protocol_version = "HTTP/1.1"

    def do_GET(self):
        where = urllib.parse.urlsplit(self.path)
        if where.path == "/token":
            self.server.audiences.append(urllib.parse.parse_qs(where.query)["audience"])
            assert self.headers["Authorization"] == "Bearer of the run"
            self.reply(200, json.dumps({"value": self.server.depot.token()}).encode())
            return
        old = self.server.kept.get(self.path, [])
        self.reply(*(old.pop(0) if old else self.pass_on(None)))

    def do_PUT(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        self.server.brought.append((self.path, self.headers["Authorization"] is not None))
        if self.server.failures:
            self.reply(self.server.failures.pop(0), b"")
            return
        self.reply(*self.pass_on(body))

    def pass_on(self, body):
        there = http.client.HTTPConnection(urllib.parse.urlsplit(self.server.depot.address).netloc, timeout=60)
        names = ("Authorization", "Parties-Sha256", "Content-Length")
        headers = {name: self.headers[name] for name in names if self.headers[name]}
        there.request(self.command, self.path, body, headers)
        answer = there.getresponse()
        said = answer.status, answer.read()
        there.close()
        return said

    def reply(self, status, body):
        self.send_response(status)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


class Release(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        folder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(folder.cleanup)
        cls.root = pathlib.Path(folder.name)
        cls.command, cls.stand_in = build()
        key = cls.root / "release.key"
        subprocess.run([cls.command, "keygen", key], check=True, capture_output=True)
        said = subprocess.run([cls.command, "public-key", key], check=True, capture_output=True, encoding="utf-8")
        cls.key, cls.public = key.read_text(encoding="ascii"), said.stdout.strip()
        cls.depot = Depot(cls.root / "storage", cls.public)
        cls.addClassCleanup(cls.depot.stop)
        cls.front = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Front)
        cls.front.depot = cls.depot
        cls.addClassCleanup(cls.front.server_close)
        cls.addClassCleanup(cls.front.shutdown)
        threading.Thread(target=cls.front.serve_forever, daemon=True).start()
        cls.origin = f"http://127.0.0.1:{cls.front.server_port}"

    def setUp(self):
        folder = tempfile.TemporaryDirectory(dir=self.root)
        self.addCleanup(folder.cleanup)
        self.here = pathlib.Path(folder.name)
        self.front.audiences, self.front.brought = [], []
        self.front.kept, self.front.failures = {}, []

    # What the steps of the workflow do.

    def step(self, *command, **more):
        """Runs a step, and returns its outputs and what it said."""
        out = self.here / "outputs"
        out.write_text("", encoding="utf-8")
        environment = {
            **{name: value for name, value in os.environ.items() if name not in ("VERSION", "CHANNEL", "CHANNELS")},
            "PARTIES_UPDATE_FEED": f"{self.origin}/client/",
            "PARTIES_UPDATE_KEY": self.public,
            "RELEASE_COMMAND": self.command,
            "ACTIONS_ID_TOKEN_REQUEST_URL": f"{self.origin}/token?api-version=2.0",
            "ACTIONS_ID_TOKEN_REQUEST_TOKEN": "of the run",
            "GITHUB_OUTPUT": str(out),
            "PAUSE": "0.05",
            **more,
        }
        done = subprocess.run(
            command, env=environment, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, encoding="utf-8", check=False
        )
        said = dict(line.split("=", 1) for line in out.read_text(encoding="utf-8").splitlines())
        return done.returncode == 0, said, done.stdout

    def script(self, command, folder, **more):
        return self.step(sys.executable, str(HERE / "depot.py"), command, str(folder), **more)

    def works(self, result):
        is_good, outputs, said = result
        self.assertTrue(is_good, said)
        return outputs

    def refused(self, result, *words):
        is_good, _, said = result
        self.assertFalse(is_good, said)
        self.assertIn("::error::", said)
        for word in words:
            self.assertIn(word, said)
        return said

    def plan(self, version, channel, rollout="", **more):
        shutil.rmtree(self.here / "plan", ignore_errors=True)
        return self.script("plan", self.here / "plan", VERSION=version, CHANNEL=channel, ROLLOUT=rollout, **more)

    def packages(self, version, channel, folder="packages"):
        """What the building jobs hand over."""
        packages = self.here / folder
        packages.mkdir()
        for end, target in ENDS.items():
            package = packages / f"Parties-{version}-{end}"
            subprocess.run([self.stand_in, package, channel], check=True)
            (packages / f"parties-{version}-{target}.cdx.json").write_text("{}", encoding="ascii")
        (packages / f"parties-setup-{version}-{ENDS['windows-x86_64-setup.exe']}.cdx.json").write_text("{}")
        return packages

    def sign(self, packages, plan, data="4", key=None):
        more = {"CHANNELS": plan["channels"], "ROLLOUT": plan["rollout"], "DATA": data}
        key = self.key if key is None else key
        script = str(HERE / "sign-release.sh")
        feed = self.here / "plan/feed"
        return self.step(shutil.which("bash"), script, str(packages), str(feed), PARTIES_RELEASE_KEY=key, **more)

    def publish(self, plan):
        channels = {"CHANNELS": plan["channels"]}
        self.works(self.script("publish", self.here / "plan/feed", **channels))
        self.works(self.script("read-back", self.here / "plan/feed", **channels))
        shutil.rmtree(self.here / "plan/feed-served")

    def release(self, version, channel, rollout=""):
        """All of it. Returns the packages."""
        plan = self.works(self.plan(version, channel, rollout))
        self.assertEqual(plan["build"], "true")
        packages = self.packages(version, channel, f"packages-{version}")
        self.works(self.sign(packages, plan))
        self.works(self.script("upload", packages, CHANNELS=plan["channels"]))
        self.publish(plan)
        return packages

    def served(self, path):
        connection = http.client.HTTPConnection(urllib.parse.urlsplit(self.depot.address).netloc, timeout=60)
        connection.request("GET", f"/client/{path}")
        answer = connection.getresponse()
        said = answer.status, answer.read()
        connection.close()
        return said

    # The tests.

    def test_a_stable_release_from_its_plan_to_its_end(self):
        packages = self.release("2.0.1", "stable", "10")
        for channel in ("stable", "beta"):
            status, manifest = self.served(f"{channel}/manifest")
            self.assertEqual(status, 200)
            self.assertIn(b"\nrollout 10\n", manifest)
            self.assertIn(b"\ndata 4\n", manifest)
            for file in packages.iterdir():
                self.assertEqual(self.served(f"{channel}/{file.name}"), (200, file.read_bytes()))
        # The tokens are for the Depot that is asked, and every request has one:
        # with it a second try does what the first one left.
        self.assertEqual({tuple(one) for one in self.front.audiences}, {(self.origin,)})
        self.assertTrue(all(has_token for _, has_token in self.front.brought))

        # The same again builds nothing, and gives it to more users.
        plan = self.works(self.plan("2.0.1", "stable", "50"))
        self.assertEqual((plan["build"], plan["channels"], plan["data"]), ("false", "stable beta", "4"))
        fetched = self.here / "fetched"
        more = {"VERSION": "2.0.1", "CHANNELS": plan["channels"], "FILES": plan["files"]}
        said = self.works(self.script("fetch", fetched, **more))
        self.assertEqual(said["commit"], COMMIT)
        self.assertEqual(
            {file.name: file.read_bytes() for file in fetched.iterdir()},
            {file.name: file.read_bytes() for file in packages.iterdir()},
        )
        time.sleep(1.1)
        self.works(self.sign(fetched, plan, data=plan["data"]))
        self.works(self.script("upload", fetched, CHANNELS=plan["channels"]))
        self.publish(plan)
        self.assertIn(b"\nrollout 50\n", self.served("beta/manifest")[1])

        # And takes it back, without any package.
        plan = self.works(self.plan("2.0.1", "stable", "0"))
        time.sleep(1.1)
        self.works(self.sign(self.here / "nothing", plan))
        self.publish(plan)
        for channel in ("stable", "beta"):
            self.assertIn(b"\nrollout 0\n", self.served(f"{channel}/manifest")[1])

    def test_a_try_that_ended_half_way_is_finished(self):
        plan = self.works(self.plan("2.0.1", "half-way", "20"))
        planned = {f"PLANNED_{name.upper()}": plan[name] for name in ("build", "channels", "rollout")}
        packages = self.packages("2.0.1", "half-way")
        # The server fails now and then: that needs no second try.
        self.front.failures = [503, 502]
        some = self.here / "some"
        some.mkdir()
        for file in sorted(packages.iterdir())[:3]:
            shutil.copy(file, some)
        self.works(self.script("upload", some, CHANNELS="half-way"))
        # The job ended there, and all of it is done once more.
        for _ in range(2):
            again = self.works(self.plan("2.0.1", "half-way", "20", **planned))
            self.works(self.sign(packages, again))
            self.works(self.script("upload", packages, CHANNELS="half-way"))
            self.publish(again)
            time.sleep(1.1)
        self.assertEqual(self.served("half-way/manifest")[0], 200)
        # Another run published something meanwhile: nobody agreed to that.
        self.release("2.0.2", "half-way")
        self.refused(self.plan("2.0.1", "half-way", "20", **planned), "2.0.2 is out on half-way")
        self.refused(self.plan("2.0.3", "half-way", "30", **planned), "something else was published")
        not_built = {**planned, "PLANNED_BUILD": "false"}
        self.refused(self.plan("2.0.3", "half-way", "20", **not_built), "something else was published")

    def test_a_version_that_is_out_is_not_replaced(self):
        self.release("2.0.1", "taken")
        before = self.served("taken/manifest")
        other = self.here / "other"
        other.mkdir()
        (other / "Parties-2.0.1-macos-arm64.dmg").write_bytes(b"another build")
        self.refused(self.script("upload", other, CHANNELS="taken"), "answered 409", "never replaced")
        self.assertEqual(self.served("taken/manifest"), before)
        self.refused(self.plan("2.0.0", "taken"), "type a version that is higher")

    def test_what_was_typed_is_refused_before_anything_else(self):
        for version, channel, rollout, words in (
            ("2.0", "beta", "", "the version is not one"),
            ("2.0.1`id`", "beta", "", "the version is not one"),
            ("2.0.1\nbuild=false", "beta", "", "the version is not one"),
            ("--help", "beta", "", "the version is not one"),
            ("", "beta", "", "the version is not one"),
            ("2.0.1", "<b>beta</b>", "", "the channel is not one"),
            ("2.0.1", "../stable", "", "the channel is not one"),
            ("2.0.1", "", "", "the channel is not one"),
            ("2.0.1", "beta", "$(id)", "the rollout is not one"),
            ("2.0.1", "beta", "101", "the rollout is not one"),
            ("2.0.1-rc.1", "stable", "", "test version"),
            ("1.9.0", "beta", "", "begin with 2"),
        ):
            result = self.plan(version, channel, rollout)
            said = self.refused(result, words)
            self.assertEqual(result[1], {}, version)
            self.assertEqual(len(said.strip().splitlines()), 1, said)

    def test_a_feature_does_not_go_out_as_a_stable_build(self):
        packages = self.packages("2.0.1", "video")
        for channels in ("stable beta", "beta", "other"):
            (self.here / "plan/feed").mkdir(parents=True)
            is_good, _, said = self.sign(packages, {"channels": channels, "rollout": "100"})
            self.assertFalse(is_good, said)
            self.assertIn("video", said)
            self.assertEqual(list((self.here / "plan/feed").rglob("manifest")), [])
            shutil.rmtree(self.here / "plan")

    def test_a_wrong_key_publishes_nothing_and_is_not_shown(self):
        plan = self.works(self.plan("2.0.1", "keys"))
        packages = self.packages("2.0.1", "keys")
        # As it was typed into a page or came from a file.
        for ends in ("", "\n", "\r\n", "\n\n"):
            self.works(self.sign(packages, plan, key=self.key.strip() + ends))
            shutil.rmtree(self.here / "plan/feed")
            (self.here / "plan/feed").mkdir()
        other = "PARTIES-RELEASE-KEY 1\n" + "5a" * 32
        for key in ("", "not a key", other):
            is_good, _, said = self.sign(packages, plan, key=key)
            self.assertFalse(is_good, said)
            self.assertFalse("5a5a" in said or "not a key" in said, said)
            shutil.rmtree(self.here / "plan/feed")
            (self.here / "plan/feed").mkdir()

    def test_reading_back_waits_for_the_cache_and_not_for_ever(self):
        self.release("2.0.1", "cached")
        old = self.served("cached/manifest")
        plan = self.works(self.plan("2.0.2", "cached"))
        packages = self.packages("2.0.2", "cached")
        self.works(self.sign(packages, plan))
        self.works(self.script("upload", packages, CHANNELS="cached"))
        self.works(self.script("publish", self.here / "plan/feed", CHANNELS="cached"))
        path = "/client/cached/manifest"
        self.front.kept = {path: [old] * 3}
        is_good, _, said = self.script("read-back", self.here / "plan/feed", CHANNELS="cached")
        self.assertTrue(is_good, said)
        self.assertEqual(said.count("the cache still has the manifest from before"), 3)
        shutil.rmtree(self.here / "plan/feed-served")
        for answer in (old, (404, b"not found")):
            self.front.kept = {path: [answer] * 1000}
            result = self.script("read-back", self.here / "plan/feed", CHANNELS="cached", LONGEST_WAIT="1")
            self.refused(result, "clients still do not get it")
            shutil.rmtree(self.here / "plan/feed-served")

    def test_other_bytes_behind_the_manifest_are_seen(self):
        plan = self.works(self.plan("2.0.1", "bytes"))
        packages = self.packages("2.0.1", "bytes")
        self.works(self.sign(packages, plan))
        self.works(self.script("upload", packages, CHANNELS="bytes"))
        self.works(self.script("publish", self.here / "plan/feed", CHANNELS="bytes"))
        name = "Parties-2.0.1-macos-arm64.dmg"
        good = self.served(f"bytes/{name}")[1]
        self.front.kept = {f"/client/bytes/{name}": [(200, b"x" + good[1:])]}
        self.refused(self.script("read-back", self.here / "plan/feed", CHANNELS="bytes"), name)
        # The same for what another run fetches to publish it once more.
        self.front.kept = {f"/client/bytes/{name}": [(200, b"x" + good[1:])]}
        plan = self.works(self.plan("2.0.1", "bytes"))
        more = {"VERSION": "2.0.1", "CHANNELS": "bytes", "FILES": plan["files"]}
        self.refused(self.script("fetch", self.here / "fetched", **more), name)


if __name__ == "__main__":
    unittest.main()
