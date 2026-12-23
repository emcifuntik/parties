"""Puts a release on the page "Releases" of the repository: the client and the
server of one version, under one tag. The page is there for whoever finds the
project: no client looks for updates there, they come from Depot
(docs/architecture/11-quality-and-release.md, section 5.7).

    github_release.py look               Before anything is built: whether the
                                         tag is on this commit, or this run may
                                         make it. And once more before anything
                                         goes out, which may be days later.
    github_release.py check <folder>...  Before anybody agrees: whether the
                                         folders have every package.
    github_release.py publish <folder>...
                                         Makes the release with the files of the
                                         folders. A second try finishes what the
                                         first one began, and what is published
                                         is never changed.

`stable` is a release, and becomes the latest one unless a higher one is there;
`beta` is a pre-release, which never does. A feature has none.

All need VERSION and CHANNEL. `look` needs COMMIT, GITHUB_REF and
DEFAULT_BRANCH too; `publish` needs COMMIT, GITHUB_REPOSITORY, GITHUB_API_URL,
GITHUB_TOKEN and what `depot.py offered` said, NEWEST.
"""

import hashlib
import json
import pathlib
import re
import subprocess
import sys
import tempfile
import urllib.parse

from services import TRIES, Refused, ask, numbers, pause, run, setting

KINDS = ("stable", "beta")
# As many releases as are looked through: a hundred for each page.
MAX_PAGES = 10
SUMS = "SHA256SUMS"
# The packages that have to be there, and for whom each is.
CLIENT = {
    "Parties-{version}-windows-x86_64-setup.exe": "Windows, on a PC with a 64-bit processor of Intel or AMD",
    "Parties-{version}-macos-arm64.dmg": "Mac with Apple silicon (M1 and later), macOS 13 or later",
    "Parties-{version}-macos-x86_64.dmg": "Mac with an Intel processor, macOS 13 or later",
}
SERVER = {
    "parties-server-{version}-windows-x86_64.zip":
        "Windows 10, Windows Server 2019 or later, with a 64-bit processor of Intel or AMD",
    "parties-server-{version}-linux-x86_64.deb":
        "Debian 12, Ubuntu 24.04 or later, with a 64-bit processor of Intel or AMD",
    "parties-server-{version}-linux-arm64.deb": "Debian 12, Ubuntu 24.04 or later, with a 64-bit processor of ARM",
    "parties-server-{version}-linux-x86_64.rpm": "Fedora, with a 64-bit processor of Intel or AMD",
    "parties-server-{version}-linux-arm64.rpm": "Fedora, with a 64-bit processor of ARM",
}
NOTES = """\
{what}

## The application

| Your computer | File |
|---|---|
{client}

It updates itself from then on. **Version 1 and older does not update to version 2 by itself:** whoever has it
downloads version 2 here and installs it by hand. Nothing is taken over from it.

## The server

For whoever hosts one, with `partiesctl`, which manages it from a terminal. A server of version 1 is not updated
to it: this one starts anew.

| Your computer | File |
|---|---|
{server}

With Docker, on a processor of Intel, AMD or ARM:

```sh
docker pull ghcr.io/{owner}/parties-server:{version}
```

[How to host a server](https://github.com/{repository}/blob/{tag}/docs/self-hosting.md) says how to start it, which
port to open, and how the first person joins.

## To check what you got

`{sums}` has the checksum of every file, and the `.cdx.json` files list what each program is made of.
"""


def tag():
    if setting("CHANNEL") not in KINDS:
        raise Refused("a feature is in Depot alone and has no release here")
    return f"v{setting('VERSION')}"


def check_tag(commit):
    """`commit` is the one the tag is on now, or `None`."""
    if commit not in (None, setting("COMMIT")):
        raise Refused(f"the tag {tag()} is on another commit already: type a higher version")


def tag_by_hand():
    return (
        f"Make the tag yourself:\n    git tag {tag()} {setting('COMMIT')}\n    git push origin {tag()}\n"
        'and then press "Re-run failed jobs" on the page of this run'
    )


def look():
    where = [f"refs/tags/{tag()}", f"refs/tags/{tag()}^{{}}"]
    command = ["git", "ls-remote", "origin", *where]
    done = subprocess.run(command, capture_output=True, encoding="utf-8", check=False)
    if done.returncode != 0:
        raise Refused("the tags of the repository could not be read")
    # An annotated tag has a second line, with the commit it is on.
    commits = [line.split()[0] for line in sorted(done.stdout.splitlines(), key=lambda line: line.split()[1])]
    check_tag(commits[-1] if commits else None)
    if commits:
        print(f"{tag()} is on this commit")
    elif setting("GITHUB_REF") == f"refs/heads/{setting('DEFAULT_BRANCH')}":
        print(f"{tag()} is free, and this run will make it")
    else:
        # Without this it would be refused after everything is built and the updates are out.
        raise Refused(
            f"there is no tag {tag()}, and GitHub does not let a run on another branch than "
            f"{setting('DEFAULT_BRANCH')} make one. {tag_by_hand()}"
        )


# ---------------------------------------------------------------------------
# GitHub
# ---------------------------------------------------------------------------


def github(method, path, value=None, tries=TRIES):
    """Asks the API of GitHub. `path` is one below the repository."""
    address = f"{setting('GITHUB_API_URL')}/repos/{setting('GITHUB_REPOSITORY')}/{path}"
    body = None if value is None else json.dumps(value).encode()
    return ask(method, address, headers("application/json"), body, tries=tries)


def headers(kind):
    return {
        "Accept": "application/vnd.github+json",
        "Authorization": f"Bearer {setting('GITHUB_TOKEN')}",
        "Content-Type": kind,
        "X-GitHub-Api-Version": "2022-11-28",
    }


def expect(what, answer, *good):
    if answer.status not in good:
        raise Refused(f"{what}: GitHub answered {answer.status}: {answer.text()[:300]}")
    return answer


def commit_of_tag():
    """The commit the tag is on, `None` when there is no tag."""
    answer = github("GET", f"git/ref/tags/{tag()}")
    if answer.status == 404:
        return None
    target = expect("the tag", answer, 200).json()["object"]
    while target["type"] == "tag":
        path = f"git/tags/{target['sha']}"
        target = expect("the tag", github("GET", path), 200).json()["object"]
    return target["sha"]


def releases():
    """The releases of the repository, the newest first, drafts too."""
    for page in range(1, MAX_PAGES + 1):
        answer = expect("the releases", github("GET", f"releases?per_page=100&page={page}"), 200)
        some = answer.json()
        yield from some
        if len(some) < 100:
            break


def find():
    """The release of this version, a draft too. `None` when there is none."""
    return next((release for release in releases() if release["tag_name"] == tag()), None)


def is_latest():
    """Whether this one is what the page "Releases" shows first. The run that
    makes it may be tried again when a higher version is out."""
    if setting("CHANNEL") != "stable" or setting("NEWEST") != "true":
        return False
    return not any(
        re.fullmatch(r"v\d+\.\d+\.\d+", release["tag_name"])
        and not (release["draft"] or release["prerelease"])
        and numbers(release["tag_name"].removeprefix("v")) > numbers(setting("VERSION"))
        for release in releases()
    )


def expect_allowed(what, answer, *good):
    """GitHub makes no tag for a run when the files of its workflows are not the
    ones of the default branch, and says 403 or 404 without a reason."""
    if answer.status in (403, 404):
        raise Refused(
            f"{what}: GitHub does not let this run make the tag (it answered {answer.status}). That is so while the "
            f"workflows of this commit are not the ones of the default branch. The version is out in Depot, and only the "
            f"page is missing. {tag_by_hand()}"
        )
    return expect(what, answer, *good)


# ---------------------------------------------------------------------------
# The release
# ---------------------------------------------------------------------------


class File:
    def __init__(self, path):
        self.path, self.name, self.size = path, path.name, path.stat().st_size
        with path.open("rb") as opened:
            self.digest = hashlib.file_digest(opened, "sha256").hexdigest()

    def is_there(self, asset):
        # GitHub names no digest of what is uploaded long ago.
        is_same = asset.get("digest") in (None, f"sha256:{self.digest}")
        return is_same and asset["size"] == self.size and asset["state"] == "uploaded"


def named(packages):
    """The names of the packages of this version, and for whom each is."""
    return {name.format(version=setting("VERSION")): whom for name, whom in packages.items()}


def files_of(folders):
    files = {}
    for path in sorted(path for folder in folders for path in folder.iterdir()):
        if path.name in files:
            raise Refused(f"{path.name} is there twice")
        files[path.name] = File(path)
    for name in named(CLIENT | SERVER):
        if name not in files:
            raise Refused(f"{name} is missing")
    return files


def check(*folders):
    print(f"{tag()} has every package: {', '.join(files_of(folders))}")


def with_sums(files, folder):
    """The files, and one more in `folder` with the checksums of them all."""
    sums = folder / SUMS
    lines = [f"{file.digest}  {name}\n" for name, file in sorted(files.items())]
    sums.write_text("".join(lines), encoding="ascii", newline="\n")
    return {**files, SUMS: File(sums)}


def notes():
    def table(packages):
        return "\n".join(f"| {whom} | `{name}` |" for name, whom in named(packages).items())

    repository = setting("GITHUB_REPOSITORY")
    what = "Voice, chat and screen sharing: the application, and the server for whoever hosts one."
    if setting("CHANNEL") == "beta":
        what = "A test version, for whoever wants to try early what comes next."
    return NOTES.format(
        what=what,
        client=table(CLIENT),
        server=table(SERVER),
        sums=SUMS,
        version=setting("VERSION"),
        tag=tag(),
        repository=repository,
        owner=repository.split("/")[0].lower(),
    )


def value_of(is_draft, is_tagged):
    value = {
        "tag_name": tag(),
        "name": f"Parties {setting('VERSION')}",
        "body": notes(),
        "draft": is_draft,
        "prerelease": setting("CHANNEL") != "stable",
        "make_latest": "true" if not is_draft and is_latest() else "false",
    }
    # Where the tag is made when the release is published.
    return value if is_tagged else {**value, "target_commitish": setting("COMMIT")}


def differs(release, files):
    """The names whose files are not in the release as they are here, and the
    ones it has too much."""
    assets = {asset["name"]: asset for asset in release["assets"]}
    wrong = [name for name, file in files.items() if name not in assets or not file.is_there(assets[name])]
    return wrong + [name for name in assets if name not in files]


def publish(*folders):
    files = files_of(folders)
    with tempfile.TemporaryDirectory() as work:
        bring_release(with_sums(files, pathlib.Path(work)))


def bring_release(files):
    on = commit_of_tag()
    check_tag(on)
    release = find()
    if release is None:
        made = github("POST", "releases", value_of(True, on is not None), tries=1)
        release = expect_allowed("the draft", made, 201).json()
    elif not release["draft"]:
        if wrong := differs(release, files):
            raise Refused(f"{tag()} is published with other files, and those stay: {', '.join(wrong)}")
        print(f"It is published already: {release['html_url']}")
        return
    release = fill(release["id"], files)
    done = github("PATCH", f"releases/{release['id']}", value_of(False, on is not None))
    release = expect_allowed("the release", done, 200).json()
    check_tag(commit_of_tag())
    print(f"It is published: {release['html_url']}")


def fill(number, files):
    """Brings the files into a draft, and returns it."""
    for turn in range(1, TRIES + 1):
        release = expect("the draft", github("GET", f"releases/{number}"), 200).json()
        wrong = differs(release, files)
        if not wrong:
            return release
        if turn > 1:
            pause(turn)
        # What an upload that broke off left behind is in the way of the next.
        for asset in release["assets"]:
            if asset["name"] in wrong:
                expect(asset["name"], github("DELETE", f"releases/assets/{asset['id']}"), 204, 404)
        for name in wrong:
            if name in files:
                bring(release, files[name])
    release = expect("the draft", github("GET", f"releases/{number}"), 200).json()
    if wrong := differs(release, files):
        raise Refused(f"the draft did not take all files, {', '.join(wrong)} is missing: try again")
    return release


def bring(release, file):
    address = release["upload_url"].split("{")[0] + "?" + urllib.parse.urlencode({"name": file.name})
    try:
        answer = ask("POST", address, headers("application/octet-stream"), file.path, tries=1)
        print(f"{file.name}: {answer.status}")
    except Refused as refused:
        # What is there counts, and that is looked at next.
        print(f"{file.name}: {refused}")


if __name__ == "__main__":
    run({"look": look, "check": check, "publish": publish}, sys.argv[1:])
