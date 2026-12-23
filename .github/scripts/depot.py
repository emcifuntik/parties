"""Brings a release of the client into Depot (docs/rust-rewrite/17-depot.md).

    depot.py plan <folder>       Says what the run comes to. It fetches the
                                 manifests that are out into <folder>/now, asks
                                 the release command, and leaves the ones that
                                 will be replaced in <folder>/feed. What it says
                                 is an output of the step, line by line.
    depot.py fetch <folder>      Fetches the files of a version that is out, and
                                 checks them by its manifest.
    depot.py upload <folder>     Brings the packages and bills of materials.
    depot.py publish <feed>      Brings the signed manifests.
    depot.py read-back <feed>    Waits until clients get what was published, and
                                 checks it the way a client does.

It needs PARTIES_UPDATE_FEED, PARTIES_UPDATE_KEY and RELEASE_COMMAND, the
program `parties-release`. `plan` takes what was typed: VERSION, CHANNEL and
ROLLOUT. The others take what `plan` said: VERSION, CHANNELS and FILES.
"""

import hashlib
import os
import re
import shutil
import subprocess
import sys
import time
import urllib.parse

from services import TRIES, Refused, ask, output, pause, run, setting

# As long as Depot lets the cache in front of it keep a manifest, and a little
# more: then nobody gets the old one any more.
LONGEST_WAIT = 17 * 60
MANIFEST = "manifest"
PACKAGES = (".exe", ".dmg")


def feed():
    return setting("PARTIES_UPDATE_FEED").rstrip("/")


def release_command(*arguments):
    """Asks `parties-release`, and returns what it says."""
    command = [setting("RELEASE_COMMAND"), *map(str, arguments)]
    done = subprocess.run(command, capture_output=True, encoding="utf-8", check=False)
    if done.returncode != 0:
        # A command line that is wrong is answered with the whole help.
        said = done.stderr.strip().split("\n\n")[0]
        raise Refused(said.removeprefix("parties-release: "))
    return done.stdout.strip()


def expect_ok(what, answer):
    if answer.status not in (200, 201):
        raise Refused(f"{what}: Depot answered {answer.status}: {answer.text()[:500]}")


# ---------------------------------------------------------------------------
# What is out
# ---------------------------------------------------------------------------


def plan(folder):
    channel = os.environ.get("CHANNEL", "")
    now, replaced = folder / "now", folder / "feed"
    now.mkdir(parents=True)
    replaced.mkdir()
    for name in sorted({"stable", "beta", channel}):
        # What is not a name is for the release command to refuse.
        if re.fullmatch(r"[a-z0-9-]{1,32}", name):
            fetch_manifest(name, now)
    arguments = ["plan", "--key", setting("PARTIES_UPDATE_KEY")]
    arguments += ["--version", os.environ.get("VERSION", ""), "--channel", channel]
    if rollout := os.environ.get("ROLLOUT", ""):
        arguments += ["--rollout", rollout]
    said = release_command(*arguments, now)
    answer = dict(line.split("=", 1) for line in said.splitlines())
    agree_with_the_first(answer)
    for name in answer["channels"].split():
        if (now / name).exists():
            shutil.copytree(now / name, replaced / name)
    for name, value in answer.items():
        print(f"{name}: {value}")
        output(name, value)


def fetch_manifest(channel, folder):
    """Puts the manifest of a channel into its folder, if there is one."""
    address = f"{feed()}/{channel}/{MANIFEST}"
    answer = ask("GET", address)
    # 410: a feature that was deleted. Its name may be used again.
    if answer.status in (404, 410):
        return
    expect_ok(address, answer)
    (folder / channel).mkdir(parents=True, exist_ok=True)
    (folder / channel / MANIFEST).write_bytes(answer.body)


def agree_with_the_first(answer):
    """The plan is made once more right before the key is used. In between
    somebody read what the first one said and agreed to that."""
    if "PLANNED_BUILD" not in os.environ:
        return
    is_the_same = all(
        answer[name] == os.environ[f"PLANNED_{name.upper()}"] for name in ("channels", "rollout")
    )
    # A run whose last steps are tried again finds its own version out.
    is_ours = os.environ["PLANNED_BUILD"] == "true" or answer["build"] == "false"
    if not (is_the_same and is_ours):
        raise Refused("something else was published since this run began: start a new one")


def fetch(folder):
    channel, version = setting("CHANNELS").split()[0], setting("VERSION")
    signed = folder.with_name(f"{folder.name}-signed")
    folder.mkdir(parents=True)
    fetch_manifest(channel, signed)
    for name in setting("FILES").split():
        fetch_file(channel, name, folder / name)
        # The manifest was signed for these bytes, or they are not taken.
        if name.endswith(PACKAGES):
            shutil.copy(folder / name, signed / channel)
    print(release_command("verify", "--key", setting("PARTIES_UPDATE_KEY"), signed))
    output("commit", commit_of(channel, version))


def fetch_file(channel, name, into):
    address = f"{feed()}/{channel}/{name}"
    expect_ok(address, ask("GET", address, into=into))
    print(f"{channel}/{name}: fetched")


def commit_of(channel, version):
    """What a version that is out was built from. It is not the commit of this
    run."""
    address = f"{feed()}/{channel}/releases.json"
    answer = ask("GET", address)
    expect_ok(address, answer)
    for release in answer.json()["releases"]:
        if release["version"] == version and re.fullmatch(r"[0-9a-f]{40}", release["commit"]):
            return release["commit"]
    raise Refused(f"Depot does not say which commit {version} was built from")


# ---------------------------------------------------------------------------
# What this run brings
# ---------------------------------------------------------------------------


def token():
    """A token that says which run this is, signed by GitHub for this Depot. It
    is good for some minutes, so every request gets a new one."""
    where = urllib.parse.urlsplit(feed())
    audience = urllib.parse.quote(f"{where.scheme}://{where.netloc}", safe="")
    address = f"{setting('ACTIONS_ID_TOKEN_REQUEST_URL')}&audience={audience}"
    headers = {"Authorization": f"Bearer {setting('ACTIONS_ID_TOKEN_REQUEST_TOKEN')}"}
    answer = ask("GET", address, headers)
    if answer.status != 200:
        raise Refused(f"GitHub gave no token for Depot: it answered {answer.status}")
    return answer.json()["value"]


def bring(path, body, **headers):
    """Puts something into Depot. Whatever failed on the way can be brought
    again: Depot takes the same bytes a second time."""
    address = f"{feed()}/{path}"
    for turn in range(1, TRIES + 1):
        headers["Authorization"] = f"Bearer {token()}"
        try:
            answer = ask("PUT", address, headers, body, tries=1)
        except Refused:
            if turn == TRIES:
                raise
        else:
            # A refusal, but for the one that another request was quicker.
            is_final = answer.status < 500 and not answer.text().endswith("try again")
            if is_final or turn == TRIES:
                expect_ok(path, answer)
                print(f"{path}: {answer.text()}")
                return
        pause(turn)


def upload(folder):
    files = sorted(folder.iterdir())
    for channel in setting("CHANNELS").split():
        for file in files:
            with file.open("rb") as opened:
                digest = hashlib.file_digest(opened, "sha256").hexdigest()
            bring(f"{channel}/{file.name}", file, **{"Parties-Sha256": digest})


def publish(signed):
    """The signature is what publishes. The token beside it lets Depot do what
    was left of an earlier try: the copies and the cache."""
    for channel in setting("CHANNELS").split():
        sealed = (signed / channel / MANIFEST).read_bytes()
        bring(f"{channel}/{MANIFEST}", sealed)
        # When nothing was left, Depot only looks.
        pause()
        bring(f"{channel}/{MANIFEST}", sealed)


def read_back(signed):
    until = time.monotonic() + float(os.environ.get("LONGEST_WAIT", LONGEST_WAIT))
    served = signed.with_name(f"{signed.name}-served")
    served.mkdir()
    for channel in setting("CHANNELS").split():
        wait_for(channel, (signed / channel / MANIFEST).read_bytes(), until)
        names = [file.name for file in (signed / channel).iterdir() if file.name != MANIFEST]
        if not names:
            # It was taken back: that needs its manifest alone.
            continue
        fetch_manifest(channel, served)
        for name in names:
            fetch_file(channel, name, served / channel / name)
    if any(served.iterdir()):
        print(release_command("verify", "--key", setting("PARTIES_UPDATE_KEY"), served))


def wait_for(channel, sealed, until):
    address = f"{feed()}/{channel}/{MANIFEST}"
    while True:
        answer = ask("GET", address)
        if answer.status == 200 and answer.body == sealed:
            print(f"{channel}: clients get the new manifest")
            return
        if time.monotonic() > until:
            raise Refused(
                f"{address}: the new manifest was published, and clients still do not get it. "
                f"The last answer was {answer.status}"
            )
        print(f"{channel}: the cache still has the manifest from before", flush=True)
        pause(4)


COMMANDS = {
    "plan": plan,
    "fetch": fetch,
    "upload": upload,
    "publish": publish,
    "read-back": read_back,
}

if __name__ == "__main__":
    run(COMMANDS, sys.argv[1:])
