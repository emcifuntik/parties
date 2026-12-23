"""Brings a release of the client into Depot (docs/rust-rewrite/17-depot.md).

    depot.py plan <folder>       Says what the run comes to. It fetches the
                                 manifests that are out into <folder>/now, asks
                                 the release command, and leaves the ones that
                                 will be replaced in <folder>/feed. What it says
                                 is an output of the step, line by line.
    depot.py say-taken-back <folder>
                                 Writes on the page of the run what a taking
                                 back comes to, from the folder of `plan`.
    depot.py look-again <folder> <packages>
                                 Plans once more, right before the key is used.
                                 It ends the run when somebody published, took
                                 back or deleted something in between. It has
                                 the outputs of `plan` too, SEEN for `publish`
                                 among them, and `left`: `true` when what this
                                 run built is out with another share, and there
                                 is nothing to sign.
    depot.py fetch <folder>      Fetches the files of a version that is out, and
                                 checks them by its manifest.
    depot.py upload <folder>     Brings the packages and bills of materials.
    depot.py publish <feed>      Brings the signed manifests.
    depot.py read-back <feed>    Waits until clients get what was published, and
                                 checks it the way a client does.
    depot.py offered             For the page "Releases": the outputs `offered`,
                                 `false` when the version was taken back, and
                                 `newest`, `false` when a higher one is offered.
                                 It needs VERSION and CHANNEL alone.

It needs PARTIES_UPDATE_FEED, PARTIES_UPDATE_KEY and RELEASE_COMMAND, the
program `parties-release`. `plan` takes what was typed: VERSION, CHANNEL and
ROLLOUT. The others take what `plan` said: VERSION, CHANNELS, ROLLOUT, FILES,
BUILD and, as SEEN, what was out then.
"""

import dataclasses
import hashlib
import os
import re
import shutil
import subprocess
import sys
import time
import urllib.parse

from services import TRIES, Refused, ask, numbers, output, page, pause, run, setting

# As long as Depot lets the cache in front of it keep a manifest, and a little
# more: then nobody gets the old one any more.
LONGEST_WAIT = 17 * 60
MANIFEST = "manifest"
# What Depot answers when there is no manifest, and the word for it in SEEN: a
# feature that was deleted is not one that never was, or a run that is tried
# again would bring it back.
NO_MANIFEST = {404: "none", 410: "deleted"}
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


@dataclasses.dataclass
class Out:
    """What a manifest offers. Whether it is signed is not for this script."""

    signed: str
    version: str
    rollout: int
    packages: dict

    def __str__(self):
        share = f"offered to {self.rollout} % of the users" if self.rollout else "and was taken back"
        return f"{self.version} is out there, {share}"


def read(sealed):
    """Reads the bytes of a manifest. Empty ones mean that there is none."""
    if not sealed:
        return None
    text = sealed.decode("ascii", "replace")

    def field(name, form):
        found = re.search(rf"(?m)^{name} ({form})$", text)
        if not found:
            raise Refused("Depot answers with something that is no manifest")
        return found[1]

    packages = re.findall(r"(?m)^package \S+ \d+ ([0-9a-f]{64}) (\S+)$", text)
    return Out(
        signed=field("signed", r"[0-9TZ:-]{20}"),
        version=field("version", r"[0-9A-Za-z.-]+"),
        rollout=int(field("rollout", r"\d{1,3}")),
        packages={name: digest for digest, name in packages},
    )


def bytes_in(folder, channel):
    """The manifest of a channel in a folder. Empty when there is none."""
    path = folder / channel / MANIFEST
    return path.read_bytes() if path.exists() else b""


def file_digest(path):
    with path.open("rb") as opened:
        return hashlib.file_digest(opened, "sha256").hexdigest()


def plan(folder):
    channel = os.environ.get("CHANNEL", "")
    now, replaced = folder / "now", folder / "feed"
    now.mkdir(parents=True)
    replaced.mkdir()
    seen = {}
    for name in sorted({"stable", "beta", channel}):
        # What is not a name is for the release command to refuse.
        if re.fullmatch(r"[a-z0-9-]{1,32}", name):
            seen[name] = fetch_manifest(name, now)
    arguments = ["plan", "--key", setting("PARTIES_UPDATE_KEY")]
    arguments += ["--version", os.environ.get("VERSION", ""), "--channel", channel]
    if rollout := os.environ.get("ROLLOUT", ""):
        arguments += ["--rollout", rollout]
    said = release_command(*arguments, now)
    answer = dict(line.split("=", 1) for line in said.splitlines())
    channels = answer["channels"].split()
    answer["seen"] = " ".join(f"{name}:{seen[name]}" for name in channels)
    for name in channels:
        if (now / name).exists():
            shutil.copytree(now / name, replaced / name)
    for name, value in answer.items():
        print(f"{name}: {value}")
        output(name, value)
    return channels, seen


def fetch_manifest(channel, folder):
    """Puts the manifest of a channel into its folder, if there is one. Returns
    what SEEN has for it."""
    seen, sealed = served(channel)
    if sealed:
        (folder / channel).mkdir(parents=True, exist_ok=True)
        (folder / channel / MANIFEST).write_bytes(sealed)
    return seen


def served(channel):
    """The manifest of a channel as clients get it: what SEEN has for it, and
    its bytes, which are empty when there is none."""
    address = f"{feed()}/{channel}/{MANIFEST}"
    answer = ask("GET", address)
    if answer.status in NO_MANIFEST:
        return NO_MANIFEST[answer.status], b""
    expect_ok(address, answer)
    return hashlib.sha256(answer.body).hexdigest(), answer.body


def seen_before():
    """What the look before this one found on each channel."""
    return dict(one.split(":") for one in setting("SEEN").split())


def look_again(folder, packages):
    """Somebody read what the first plan said and agreed to that, perhaps days
    ago. So each channel has to be as it was then, or as this very run left it
    in a try that ended half way. Anything else was done by another run, a
    taking back or a deletion above all, and is not undone by this one.

    Another share of the very release this run built is left as it is, and is no
    reason to end: the page "Releases" and the image come from this run alone."""
    channels, now = plan(folder)
    first = seen_before()
    files = packages.iterdir() if packages.exists() else ()
    brought = {file.name: file_digest(file) for file in files if file.name.endswith(PACKAGES)}
    sealed = {channel: bytes_in(folder / "now", channel) for channel in setting("CHANNELS").split()}
    outs = {channel: read(manifest) for channel, manifest in sealed.items()}
    left = has_another_share(outs.values(), brought)
    for channel, out in outs.items():
        if now[channel] != first[channel] and not left and not is_of_this_run(out, brought):
            raise changed(channel, now[channel], sealed[channel])
    # A channel this run was to leave alone may have changed as well.
    if channels != setting("CHANNELS").split():
        raise Refused(
            f"this run was to change {setting('CHANNELS')}, and by what is out now it would be "
            f"{' '.join(channels)}: start a new one"
        )
    output("left", "true" if left else "false")
    if left:
        say_left(outs)


def has_another_share(outs, brought):
    """Whether every channel offers what this run built, and one of them to
    another share of the users than this run was to. A run that built nothing was
    started for its share, so for that one it is a change like any other."""
    if setting("BUILD") != "true":
        return False
    is_there = all(out and out.version == setting("VERSION") and out.rollout and out.packages == brought for out in outs)
    return is_there and any(str(out.rollout) != setting("ROLLOUT") for out in outs)


def say_left(outs):
    print("::notice::Another run changed the share of this release since. That stays, and nothing is changed in Depot")
    lines = [f"## Parties {setting('VERSION')} is out already", ""]
    lines += [f"- {channel}: {out}" for channel, out in outs.items()]
    lines += ["", "Another run changed the share since this one began. That stays: this run changed nothing in Depot.", ""]
    page("\n".join(lines))


def is_of_this_run(out, brought):
    """`brought` is the packages of this run. A taking back needs none."""
    if out is None or (out.version, str(out.rollout)) != (setting("VERSION"), setting("ROLLOUT")):
        return False
    return out.rollout == 0 or out.packages == brought


def changed(channel, seen, sealed):
    now = read(sealed) or ("it was deleted" if seen == NO_MANIFEST[410] else "nothing is out there")
    return Refused(
        f"{channel} was changed since this run began: {now}. This run does not undo that. "
        "If you want something else, start a new one"
    )


def say_taken_back(folder):
    channels, version = setting("CHANNELS").split(), setting("VERSION")
    lines = [f"## Parties {version} will be taken back", ""]
    for channel in channels:
        lines.append(f"- {channel}: {read(bytes_in(folder / 'now', channel))}. Nobody will be offered it any more")
    # A feature has nothing to do with the two others.
    others = {"stable", "beta"}
    for channel in sorted(others - set(channels) if others & set(channels) else ()):
        if out := read(bytes_in(folder / "now", channel)):
            lines.append(f"- {channel} is left as it is: {out}")
    lines += ["", "Nothing is built. Agree to the job `publish`, and it is done.", ""]
    page("\n".join(lines))


def fetch(folder):
    channel = setting("CHANNELS").split()[0]
    signed = folder.with_name(f"{folder.name}-signed")
    folder.mkdir(parents=True)
    fetch_manifest(channel, signed)
    for name in setting("FILES").split():
        fetch_file(channel, name, folder / name)
        # The manifest was signed for these bytes, or they are not taken.
        if name.endswith(PACKAGES):
            shutil.copy(folder / name, signed / channel)
    print(release_command("verify", "--key", setting("PARTIES_UPDATE_KEY"), signed))
    output("commit", commit_of(channel, setting("VERSION")))


def fetch_file(channel, name, into):
    address = f"{feed()}/{channel}/{name}"
    expect_ok(address, ask("GET", address, into=into))
    print(f"{channel}/{name}: fetched")


def commit_of(channel, version):
    """What a version that is out was built from. It is not the commit of this
    run.

    When a run from a later commit finished what an earlier one began, Depot
    names the later commit for the channel that was still missing. A version
    that is on `stable` went there first, so that channel has the right one.
    """
    for name in ("stable", channel) if channel == "beta" else (channel,):
        for release in releases_of(name):
            if release["version"] == version and re.fullmatch(r"[0-9a-f]{40}", release["commit"]):
                return release["commit"]
    raise Refused(f"Depot does not say which commit {version} was built from")


def releases_of(channel):
    """The last releases of a channel, as Depot lists them."""
    address = f"{feed()}/{channel}/releases.json"
    answer = ask("GET", address)
    if answer.status == 404:
        return []
    expect_ok(address, answer)
    return answer.json()["releases"]


def offered():
    """The job that makes the page "Releases" may be tried again long after the
    version went out. One that is not in the list any more is an old one, and
    was not taken back as far as anybody knows."""
    version, channel = setting("VERSION"), setting("CHANNEL")
    rollouts = {release["version"]: release["rollout"] for release in releases_of(channel)}
    is_offered = rollouts.get(version) != 0
    higher = [one for one, rollout in rollouts.items() if rollout and numbers(one) > numbers(version)]
    output("offered", "true" if is_offered else "false")
    output("newest", "false" if higher else "true")
    if not is_offered:
        said = f"Parties {version} was taken back from {channel}, so it gets no page under Releases"
        print(f"::notice::{said}")
        page(f"{said}.\n")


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


def bring(path, body, look=lambda: None, **headers):
    """Puts something into Depot. Whatever failed on the way can be brought
    again: Depot takes the same bytes a second time. `look` is asked before
    every try, and may end it."""
    address = f"{feed()}/{path}"
    for turn in range(1, TRIES + 1):
        headers["Authorization"] = f"Bearer {token()}"
        look()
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
            bring(f"{channel}/{file.name}", file, **{"Parties-Sha256": file_digest(file)})


def publish(signed):
    """The signature is what publishes. The token beside it lets Depot do what
    was left of an earlier try: the copies and the cache."""
    before = seen_before()
    for channel in setting("CHANNELS").split():
        sealed = bytes_in(signed, channel)

        def look():
            seen, out = served(channel)
            if seen != before[channel] and out != sealed:
                raise changed(channel, seen, out)

        bring(f"{channel}/{MANIFEST}", sealed, look)
        # When nothing was left, Depot only looks.
        pause()
        bring(f"{channel}/{MANIFEST}", sealed, look)


def read_back(signed):
    until = time.monotonic() + float(os.environ.get("LONGEST_WAIT", LONGEST_WAIT))
    fetched = signed.with_name(f"{signed.name}-served")
    fetched.mkdir()
    for channel in setting("CHANNELS").split():
        wait_for(channel, bytes_in(signed, channel), until)
        names = [file.name for file in (signed / channel).iterdir() if file.name != MANIFEST]
        if not names:
            # It was taken back: that needs its manifest alone.
            continue
        fetch_manifest(channel, fetched)
        for name in names:
            fetch_file(channel, name, fetched / channel / name)
    if any(fetched.iterdir()):
        print(release_command("verify", "--key", setting("PARTIES_UPDATE_KEY"), fetched))


def wait_for(channel, sealed, until):
    ours = read(sealed)
    while True:
        _, out = served(channel)
        if out == sealed:
            print(f"{channel}: clients get the new manifest")
            return
        now = read(out)
        if now and now.signed > ours.signed:
            raise Refused(f"{channel}: this was published, and another run has published since: {now}")
        if time.monotonic() > until:
            raise Refused(
                f"{channel}: the new manifest was published, and clients still do not get it: "
                f"{now or 'nothing is out there'}"
            )
        print(f"{channel}: the cache still has the manifest from before", flush=True)
        pause(4)


COMMANDS = {
    "plan": plan,
    "say-taken-back": say_taken_back,
    "look-again": look_again,
    "fetch": fetch,
    "upload": upload,
    "publish": publish,
    "read-back": read_back,
    "offered": offered,
}

if __name__ == "__main__":
    run(COMMANDS, sys.argv[1:])
