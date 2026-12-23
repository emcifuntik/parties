"""Puts a release on the page "Releases" of the repository. The client is there
for whoever finds the project: no client looks for updates there, they come from
Depot. The server is there and in the registry of images alone
(docs/rust-rewrite/11-quality-and-release.md, sections 5.3 and 5.7).

    github_release.py look               Before anything is built: whether the
                                         tag is free, or is on this commit.
    github_release.py publish <folder>   Makes the release with the files of the
                                         folder. A second try finishes what the
                                         first one began, and what is published
                                         is never changed.

`stable` is a release, and the one of the client becomes the latest one, unless
a higher one is there; `beta` is a pre-release, which never does, and neither
does the server. A feature has none. Both commands need PRODUCT, `client` or
`server`, VERSION, CHANNEL and COMMIT; `publish` needs GITHUB_REPOSITORY,
GITHUB_API_URL, GITHUB_TOKEN and for the client what `depot.py offered` said,
NEWEST, as well.
"""

import dataclasses
import hashlib
import json
import re
import subprocess
import sys
import urllib.parse

from services import TRIES, Refused, ask, numbers, pause, run, setting

KINDS = ("stable", "beta")
# As many releases as are looked through: a hundred for each page.
MAX_PAGES = 10
SUMS = "SHA256SUMS"
CLIENT_NOTES = """\
{what}

| Your computer | File |
|---|---|
{files}

The client updates itself from then on. The other files are for whoever wants to check: `{sums}` has the
checksum of every file, and the `.cdx.json` files list what each program is made of.

**Version 1 and older does not update to version 2 by itself.** Whoever has it downloads version 2 here and
installs it by hand. Nothing is taken over from it.
"""
SERVER_NOTES = """\
{what}

| Your computer | File |
|---|---|
{files}

With Docker, on a processor of Intel, AMD or ARM:

```sh
docker run -d --name parties --restart unless-stopped -p 7800:7800/udp -v parties-data:/data \\
  -e PARTIES_PUBLIC_ADDRESS=voice.example.org ghcr.io/{owner}/parties-server:{version}
docker logs parties
```

[How to host a server](https://github.com/{repository}/blob/{tag}/docs/self-hosting.md) says what comes before and
after that: the port to open, the first join code, backups, updates.

The other files are for whoever wants to check: `{sums}` has the checksum of every file, and the `.cdx.json` files
list what each program is made of.

**Nothing is taken over from version 1.** Its server is another program, and a server of version 2 starts anew: with
its own data, its own key and new join codes.
"""


@dataclasses.dataclass(frozen=True)
class Product:
    tag: str
    title: str
    package: str
    # The end of the name of each package that has to be there, and for whom it is.
    packages: dict
    notes: str
    # What the notes say first of a release.
    what: str
    # Whether it is what the page shows first. The clients of version 1 ask for that one.
    may_be_latest: bool
    # What is there already when only the page is missing.
    elsewhere: str


PRODUCTS = {
    "client": Product(
        tag="client-v",
        title="Parties",
        package="Parties",
        packages={
            "windows-x86_64-setup.exe": "Windows, on a PC with a 64-bit processor of Intel or AMD",
            "macos-arm64.dmg": "Mac with Apple silicon (M1 and later), macOS 13 or later",
            "macos-x86_64.dmg": "Mac with an Intel processor, macOS 13 or later",
        },
        notes=CLIENT_NOTES,
        what="The client of Parties.",
        may_be_latest=True,
        elsewhere="The version is out in Depot, and only the page is missing.",
    ),
    "server": Product(
        tag="server-v",
        title="Parties server",
        package="parties-server",
        packages={
            "windows-x86_64.zip": "Windows 10, Windows Server 2019 or later, with a 64-bit processor of Intel or AMD",
            "linux-x86_64.deb": "Debian 12, Ubuntu 24.04 or later, with a 64-bit processor of Intel or AMD",
            "linux-arm64.deb": "Debian 12, Ubuntu 24.04 or later, with a 64-bit processor of ARM",
            "linux-x86_64.rpm": "Fedora, with a 64-bit processor of Intel or AMD",
            "linux-arm64.rpm": "Fedora, with a 64-bit processor of ARM",
        },
        notes=SERVER_NOTES,
        what="The server of Parties, for whoever hosts one, with `partiesctl`, which manages it from a terminal.",
        may_be_latest=False,
        elsewhere="The client of this version is out, and the page with the packages of the server is missing.",
    ),
}


def product():
    name = setting("PRODUCT")
    if name not in PRODUCTS:
        raise Refused(f"PRODUCT is one of: {', '.join(PRODUCTS)}")
    return PRODUCTS[name]


def tag():
    if setting("CHANNEL") not in KINDS:
        raise Refused("a feature is in Depot alone and has no release here")
    return f"{product().tag}{setting('VERSION')}"


def check_tag(commit):
    """`commit` is the one the tag is on now, or `None`."""
    if commit not in (None, setting("COMMIT")):
        raise Refused(f"the tag {tag()} is on another commit already: type a higher version")


def look():
    where = [f"refs/tags/{tag()}", f"refs/tags/{tag()}^{{}}"]
    command = ["git", "ls-remote", "origin", *where]
    done = subprocess.run(command, capture_output=True, encoding="utf-8", check=False)
    if done.returncode != 0:
        raise Refused("the tags of the repository could not be read")
    # An annotated tag has a second line, with the commit it is on.
    commits = [line.split()[0] for line in sorted(done.stdout.splitlines(), key=lambda line: line.split()[1])]
    check_tag(commits[-1] if commits else None)
    print(f"{tag()} is free" if not commits else f"{tag()} is on this commit")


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
    kind = product()
    if not kind.may_be_latest or setting("CHANNEL") != "stable" or setting("NEWEST") != "true":
        return False
    return not any(
        re.fullmatch(rf"{kind.tag}\d+\.\d+\.\d+", release["tag_name"])
        and not (release["draft"] or release["prerelease"])
        and numbers(release["tag_name"].removeprefix(kind.tag)) > numbers(setting("VERSION"))
        for release in releases()
    )


def expect_allowed(what, answer, *good):
    """GitHub makes no tag for a run when the files of its workflows are not the
    ones of the default branch, and says 403 or 404 without a reason."""
    if answer.status in (403, 404):
        commit = setting("COMMIT")
        raise Refused(
            f"{what}: GitHub does not let this run make the tag (it answered {answer.status}). That is so while the "
            f"workflows of this commit are not the ones of the default branch. {product().elsewhere} "
            f"Make the tag yourself:\n    git tag {tag()} {commit}\n    git push origin {tag()}\n"
            'and then press "Re-run failed jobs" on the page of this run'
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


def files_of(folder):
    paths = [path for path in folder.iterdir() if path.name != SUMS]
    files = {path.name: File(path) for path in sorted(paths)}
    for end in product().packages:
        if package(end) not in files:
            raise Refused(f"{package(end)} is missing")
    sums = folder / SUMS
    lines = [f"{file.digest}  {file.name}\n" for file in files.values()]
    sums.write_text("".join(lines), encoding="ascii", newline="\n")
    files[SUMS] = File(sums)
    return files


def package(end):
    return f"{product().package}-{setting('VERSION')}-{end}"


def notes():
    is_beta, repository = setting("CHANNEL") == "beta", setting("GITHUB_REPOSITORY")
    what = "A test version, for whoever wants to try early what comes next." if is_beta else product().what
    rows = [f"| {whom} | `{package(end)}` |" for end, whom in product().packages.items()]
    return product().notes.format(
        what=what,
        files="\n".join(rows),
        sums=SUMS,
        version=setting("VERSION"),
        tag=tag(),
        repository=repository,
        owner=repository.split("/")[0].lower(),
    )


def value_of(is_draft, is_tagged):
    value = {
        "tag_name": tag(),
        "name": f"{product().title} {setting('VERSION')}",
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


def publish(folder):
    files = files_of(folder)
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
    run({"look": look, "publish": publish}, sys.argv[1:])
