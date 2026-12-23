"""Tries depot.py and sign-release.sh against Depot itself, in the local
runtime of Cloudflare: `PARTIES_DEPOT=<checkout> python3 test_depot.py`
(local_depot.py says of what).

The stand-in for the run of the workflow gives tokens that this Depot believes;
the one for the cache in front of Depot keeps old answers, and lets requests
fail (local_depot.py).
"""

import http.client
import http.server
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import tomllib
import unittest
import urllib.parse

from local_depot import COMMIT, ROOT, Depot, Front, checkout

HERE = pathlib.Path(__file__).resolve().parent
TYPED = ("VERSION", "CHANNEL", "CHANNELS", "ROLLOUT", "BUILD", "SEEN")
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


class Branches(unittest.TestCase):
    def test_a_run_is_refused_early_from_the_branches_depot_refuses(self):
        script = (HERE / "client-release.sh").read_text(encoding="utf-8")
        ours = re.findall(r'(?m)^branches="(.*)"$', script)
        settings = tomllib.loads((checkout() / "wrangler.toml").read_text(encoding="utf-8"))
        self.assertEqual(ours, [settings["vars"]["GITHUB_BRANCHES"]])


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
        self.front.depot = self.depot
        self.seen, self.published = "", 0

    def new_depot(self):
        """A Depot with nothing in it, for a test that uses `stable` and `beta`."""
        self.front.depot = Depot(self.here / "storage", self.public)
        self.addCleanup(self.front.depot.stop)

    # What the steps of the workflow do.

    def step(self, *command, **more):
        """Runs a step, and returns its outputs and what it said."""
        out = self.here / "outputs"
        out.write_text("", encoding="utf-8")
        is_publishing = command[1].endswith("depot.py") and command[2] == "publish"
        environment = {
            **{name: value for name, value in os.environ.items() if name not in TYPED},
            "PARTIES_UPDATE_FEED": f"{self.origin}/client/",
            "PARTIES_UPDATE_KEY": self.public,
            "RELEASE_COMMAND": self.command,
            "ACTIONS_ID_TOKEN_REQUEST_URL": f"{self.origin}/token?api-version=2.0",
            "ACTIONS_ID_TOKEN_REQUEST_TOKEN": "of the run",
            "GITHUB_OUTPUT": str(out),
            "GITHUB_STEP_SUMMARY": str(self.here / "page"),
            "PAUSE": "0.05",
            **more,
        }
        if is_publishing:
            # What the step before it said.
            environment["SEEN"] = self.seen
        done = subprocess.run(
            command, env=environment, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, encoding="utf-8", check=False
        )
        said = dict(line.split("=", 1) for line in out.read_text(encoding="utf-8").splitlines())
        self.seen = said.get("seen", self.seen)
        if is_publishing:
            self.published = int(time.time())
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

    def look_again(self, first, channel, packages):
        """The second look of the run whose first one said `first`."""
        shutil.rmtree(self.here / "plan", ignore_errors=True)
        names = ("version", "channels", "rollout", "build", "seen")
        more = {name.upper(): first[name] for name in names}
        return self.step(
            sys.executable, str(HERE / "depot.py"), "look-again", str(self.here / "plan"), str(packages),
            CHANNEL=channel, **more,
        )

    def take_back(self, version, channel):
        """All of that run."""
        first = self.works(self.plan(version, channel, "0"))
        nothing = self.here / "nothing"
        self.works(self.look_again(first, channel, nothing))
        self.works(self.sign(nothing, first))
        self.publish(first)
        return first

    def shares(self):
        """What each channel offers to how many."""
        manifests = {name: self.served(f"{name}/manifest")[1].decode() for name in ("stable", "beta")}
        return {
            name: (text.split("\nversion ")[1].split("\n")[0], text.split("\nrollout ")[1].split("\n")[0])
            for name, text in manifests.items()
        }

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
        # A manifest says the second it was signed in, and Depot takes one of
        # the two that were signed in the same. People are never that quick.
        while int(time.time()) <= self.published:
            time.sleep(0.05)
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
        connection = http.client.HTTPConnection(urllib.parse.urlsplit(self.front.depot.address).netloc, timeout=60)
        connection.request("GET", f"/client/{path}")
        answer = connection.getresponse()
        said = answer.status, answer.read()
        connection.close()
        return said

    # The tests.

    def test_a_stable_release_from_its_plan_to_its_end(self):
        self.new_depot()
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
        self.works(self.sign(fetched, plan, data=plan["data"]))
        self.works(self.script("upload", fetched, CHANNELS=plan["channels"]))
        self.publish(plan)
        self.assertIn(b"\nrollout 50\n", self.served("beta/manifest")[1])

        # And takes it back, without any package.
        plan = self.works(self.plan("2.0.1", "stable", "0"))
        self.works(self.sign(self.here / "nothing", plan))
        self.publish(plan)
        for channel in ("stable", "beta"):
            self.assertIn(b"\nrollout 0\n", self.served(f"{channel}/manifest")[1])

    def test_a_try_that_ended_half_way_is_finished(self):
        first = self.works(self.plan("2.0.1", "half-way", "20"))
        self.assertEqual(first["seen"], "half-way:none")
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
            self.works(self.look_again(first, "half-way", packages))
            self.works(self.sign(packages, first))
            self.works(self.script("upload", packages, CHANNELS="half-way"))
            self.publish(first)
        self.assertEqual(self.served("half-way/manifest")[0], 200)
        # The same version and share with other packages is not of this run.
        other = self.here / "other"
        shutil.copytree(packages, other)
        with (other / "Parties-2.0.1-macos-arm64.dmg").open("ab") as file:
            file.write(b"x")
        self.refused(self.look_again(first, "half-way", other), "2.0.1 is out there, offered to 20 %")
        # Another run published something meanwhile: nobody agreed to that.
        self.release("2.0.2", "half-way")
        self.refused(self.look_again(first, "half-way", packages), "2.0.2 is out on half-way")
        next_one = {**first, "version": "2.0.3"}
        self.refused(self.look_again(next_one, "half-way", packages), "2.0.2 is out there, offered to 100 %")

    def test_what_was_taken_back_stays_so_whoever_tries_again(self):
        self.new_depot()
        first = self.works(self.plan("2.0.1", "stable"))
        self.assertEqual(first["channels"], "stable beta")
        packages = self.packages("2.0.1", "stable")
        # It ends between the two channels, and is finished.
        self.works(self.look_again(first, "stable", packages))
        self.works(self.sign(packages, first))
        self.works(self.script("upload", packages, CHANNELS="stable beta"))
        self.works(self.script("publish", self.here / "plan/feed", CHANNELS="stable"))
        self.assertEqual(self.served("beta/manifest")[0], 404)
        self.works(self.look_again(first, "stable", packages))
        self.works(self.sign(packages, first))
        self.publish(first)
        self.assertEqual(self.shares(), {"stable": ("2.0.1", "100"), "beta": ("2.0.1", "100")})
        # Its look back failed, somebody took the release back, and the run
        # that is still red is tried again.
        self.take_back("2.0.1", "stable")
        said = self.refused(self.look_again(first, "stable", packages), "stable was changed since this run began")
        self.assertIn("2.0.1 is out there, and was taken back", said)
        self.assertEqual({share for _, share in self.shares().values()}, {"0"})

        # A run for `stable` waits, and `beta` is taken back.
        self.release("2.0.2", "beta")
        waits = self.works(self.plan("2.0.3", "stable"))
        self.assertEqual(waits["channels"], "stable beta")
        self.take_back("2.0.2", "beta")
        packages = self.packages("2.0.3", "stable", "packages-waits")
        self.refused(self.look_again(waits, "stable", packages), "beta was changed", "2.0.2 is out there")
        self.assertEqual(self.shares(), {"stable": ("2.0.1", "0"), "beta": ("2.0.2", "0")})
        # A new run, which has seen it, may go on.
        self.works(self.look_again(self.works(self.plan("2.0.3", "stable")), "stable", packages))

    def test_a_share_that_was_changed_since_stays_and_the_run_goes_on(self):
        self.new_depot()
        first = self.works(self.plan("2.0.1", "stable", "10"))
        packages = self.packages("2.0.1", "stable")
        self.works(self.look_again(first, "stable", packages))
        self.works(self.sign(packages, first))
        self.works(self.script("upload", packages, CHANNELS="stable beta"))
        self.publish(first)
        # Its look back failed, and a new run offers it to everybody. That one
        # ends between the two channels.
        more = self.works(self.plan("2.0.1", "stable", "100"))
        self.works(self.look_again(more, "stable", packages))
        self.works(self.sign(packages, more, data=more["data"]))
        self.works(self.script("publish", self.here / "plan/feed", CHANNELS="stable"))
        self.assertEqual(self.shares(), {"stable": ("2.0.1", "100"), "beta": ("2.0.1", "10")})
        self.assertEqual(self.works(self.look_again(more, "stable", packages))["left"], "false")
        self.works(self.sign(packages, more, data=more["data"]))
        self.publish(more)
        # The first one is tried again, for its page and its image. It brings
        # its packages once more, and Depot has them.
        before = {name: self.served(f"{name}/manifest") for name in ("stable", "beta")}
        self.works(self.script("upload", packages, CHANNELS="stable beta"))
        self.assertEqual(self.works(self.look_again(first, "stable", packages))["left"], "true")
        self.assertEqual({name: self.served(f"{name}/manifest") for name in before}, before)
        # The one that was started for its share says that it is another now.
        less = {**more, "rollout": "50"}
        self.refused(self.look_again(less, "stable", packages), "offered to 100 %")
        self.take_back("2.0.1", "stable")
        self.refused(self.look_again(first, "stable", packages), "and was taken back")

    def test_a_feature_that_was_deleted_does_not_come_back(self):
        # The run that published it ends badly after that, somebody deletes the
        # feature, and the run is tried again.
        first = self.works(self.plan("2.0.1", "mixer"))
        self.assertEqual(first["seen"], "mixer:none")
        packages = self.packages("2.0.1", "mixer")
        self.works(self.look_again(first, "mixer", packages))
        self.works(self.sign(packages, first))
        self.works(self.script("upload", packages, CHANNELS="mixer"))
        self.publish(first)
        self.front.depot.delete("mixer")
        self.refused(self.look_again(first, "mixer", packages), "mixer was changed", "it was deleted")
        self.assertEqual(self.served("mixer/manifest")[0], 410)

        # The name can be used again, by a run that has seen that.
        second = self.works(self.plan("2.0.1", "mixer"))
        self.assertEqual(second["seen"], "mixer:deleted")
        self.works(self.look_again(second, "mixer", packages))
        self.works(self.sign(packages, second))
        self.works(self.script("upload", packages, CHANNELS="mixer"))
        self.publish(second)
        self.assertEqual(self.served("mixer/manifest")[0], 200)

        # The same between the second look and the manifest.
        third = self.works(self.plan("2.0.1", "mixer", "50"))
        self.works(self.look_again(third, "mixer", packages))
        self.works(self.sign(packages, third))
        self.front.depot.delete("mixer")
        self.refused(self.script("publish", self.here / "plan/feed", CHANNELS="mixer"), "it was deleted")
        self.assertEqual(self.served("mixer/manifest")[0], 410)

    def test_a_channel_that_was_to_be_left_alone_may_change_too(self):
        self.new_depot()
        # Somebody looks between the two channels of another run.
        release = self.works(self.plan("2.0.1", "stable"))
        packages = self.packages("2.0.1", "stable")
        self.works(self.sign(packages, release))
        self.works(self.script("upload", packages, CHANNELS="stable beta"))
        self.works(self.script("publish", self.here / "plan/feed", CHANNELS="stable"))
        shutil.move(self.here / "plan", self.here / "kept")
        back = self.works(self.plan("2.0.1", "stable", "0"))
        self.assertEqual(back["channels"], "stable")
        self.seen = "beta:none"
        self.works(self.script("publish", self.here / "kept/feed", CHANNELS="beta"))
        result = self.look_again(back, "stable", self.here / "nothing")
        self.refused(result, "this run was to change stable,", "it would be stable beta: start a new one")
        self.assertEqual(self.shares(), {"stable": ("2.0.1", "100"), "beta": ("2.0.1", "100")})
        self.take_back("2.0.1", "stable")
        self.assertEqual({share for _, share in self.shares().values()}, {"0"})

    def test_what_was_taken_back_gets_no_page(self):
        self.new_depot()
        page = self.here / "page"

        def offered(version, channel):
            said = self.works(self.step(sys.executable, str(HERE / "depot.py"), "offered", VERSION=version, CHANNEL=channel))
            return said["offered"], said["newest"]

        self.release("2.0.9", "stable", "10")
        self.assertEqual(offered("2.0.9", "stable"), ("true", "true"))
        self.release("2.0.10", "stable")
        self.assertEqual(offered("2.0.9", "stable"), ("true", "false"))
        self.assertEqual(offered("2.0.10", "beta"), ("true", "true"))
        self.assertFalse(page.exists())
        self.take_back("2.0.10", "stable")
        self.assertEqual(offered("2.0.10", "stable"), ("false", "true"))
        self.assertIn("Parties 2.0.10 was taken back from stable", page.read_text(encoding="utf-8"))
        # What is taken back is in nobody's way.
        self.assertEqual(offered("2.0.9", "stable"), ("true", "true"))
        # It stays taken back when a higher one is out.
        self.release("2.0.11", "stable")
        self.assertEqual(offered("2.0.10", "stable"), ("false", "false"))

    def test_another_run_that_is_quicker_by_seconds_is_not_replaced(self):
        first = self.works(self.plan("2.0.1", "quicker"))
        packages = self.packages("2.0.1", "quicker")
        self.works(self.look_again(first, "quicker", packages))
        self.works(self.script("upload", packages, CHANNELS="quicker"))
        seen = self.seen
        shutil.move(self.here / "plan", self.here / "kept")
        # It has signed nothing yet when the other one publishes.
        self.release("2.0.2", "quicker")
        higher = self.served("quicker/manifest")
        shutil.rmtree(self.here / "plan")
        shutil.move(self.here / "kept", self.here / "plan")
        self.works(self.sign(packages, first))
        feed = self.here / "plan/feed"
        self.front.brought.clear()
        self.seen = seen
        self.refused(self.script("publish", feed, CHANNELS="quicker"), "2.0.2 is out there, offered to 100 %")
        self.assertEqual(self.front.brought, [])
        self.assertEqual(self.served("quicker/manifest"), higher)

    def test_a_look_back_that_is_overtaken_says_so(self):
        plan = self.works(self.plan("2.0.1", "overtaken"))
        packages = self.packages("2.0.1", "overtaken")
        self.works(self.sign(packages, plan))
        self.works(self.script("upload", packages, CHANNELS="overtaken"))
        self.works(self.script("publish", self.here / "plan/feed", CHANNELS="overtaken"))
        shutil.move(self.here / "plan", self.here / "kept")
        self.take_back("2.0.1", "overtaken")
        result = self.script("read-back", self.here / "kept/feed", CHANNELS="overtaken", LONGEST_WAIT="5")
        self.refused(result, "another run has published since: 2.0.1 is out there, and was taken back")

    def test_the_page_says_what_a_taking_back_comes_to(self):
        now = self.here / "now"
        for channel, version, rollout in (("stable", "2.0.1", 25), ("beta", "2.1.0-beta.1", 100)):
            (now / channel).mkdir(parents=True)
            text = f"PARTIES-UPDATE 1\n00\nsigned 2026-12-22T10:20:30Z\nversion {version}\nrollout {rollout}\n"
            (now / channel / "manifest").write_text(text, encoding="ascii", newline="\n")
        self.works(self.script("say-taken-back", self.here, VERSION="2.0.1", CHANNELS="stable"))
        page = (self.here / "page").read_text(encoding="utf-8")
        for line in (
            "## Parties 2.0.1 will be taken back",
            "- stable: 2.0.1 is out there, offered to 25 % of the users. Nobody will be offered it any more",
            "- beta is left as it is: 2.1.0-beta.1 is out there, offered to 100 % of the users",
        ):
            self.assertIn(f"{line}\n", page)

    def test_the_commit_is_the_one_it_was_built_from(self):
        self.new_depot()
        # A later run finished what an earlier one began: Depot has its commit
        # for `beta`.
        later = "ab" * 20
        first = self.works(self.plan("2.0.9", "stable"))
        packages = self.packages("2.0.9", "stable")
        self.works(self.sign(packages, first))
        self.works(self.script("upload", packages, CHANNELS="stable beta"))
        self.works(self.script("publish", self.here / "plan/feed", CHANNELS="stable"))
        self.front.depot.commit = later
        again = self.works(self.plan("2.0.9", "stable"))
        self.works(self.sign(packages, again))
        self.works(self.script("upload", packages, CHANNELS="stable beta"))
        self.publish(again)
        commits = {
            name: json.loads(self.served(f"{name}/releases.json")[1])["releases"][0]["commit"]
            for name in ("stable", "beta")
        }
        self.assertEqual(commits, {"stable": COMMIT, "beta": later})
        for number, channels in enumerate(("stable beta", "beta")):
            more = {"VERSION": "2.0.9", "CHANNELS": channels, "FILES": again["files"]}
            said = self.works(self.script("fetch", self.here / f"fetched-{number}", **more))
            self.assertEqual(said["commit"], COMMIT)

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
            self.assertRegex(said, "(?m)^::error::.*video")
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
        digits = self.key.split()[-1]
        for key, words in (("", "has no secret"), ("not a key", "both lines"), (digits, "both lines"), (other, "public half")):
            said = self.refused(self.sign(packages, plan, key=key), words)
            self.assertNotIn(digits, said)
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
    # Before minutes of building.
    checkout()
    unittest.main()
