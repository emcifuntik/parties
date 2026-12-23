"""Puts a release of the client on the page "Releases" of the repository, for
whoever finds the project there. No client looks for updates there: they come
from Depot (docs/rust-rewrite/11-quality-and-release.md, section 5.7).

    github_release.py look               Before anything is built: whether the
                                         tag is free, or is on this commit.
    github_release.py publish <folder>   Makes the release with the files of the
                                         folder. A second try finishes what the
                                         first one began, and what is published
                                         is never changed.

`stable` is a release and becomes the latest one, unless a higher one is there;
`beta` is a pre-release, which never does. A feature has none. Both commands
need VERSION, CHANNEL and COMMIT; `publish` needs GITHUB_REPOSITORY,
GITHUB_API_URL, GITHUB_TOKEN and what `depot.py offered` said, NEWEST, as well.
"""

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
FOR_WHOM = {
    "windows-x86_64-setup.exe": "Windows, on a PC with a 64-bit processor of Intel or AMD",
    "macos-arm64.dmg": "Mac with Apple silicon (M1 and later), macOS 13 or later",
    "macos-x86_64.dmg": "Mac with an Intel processor, macOS 13 or later",
}
NOTES = """\
{what}

| Your computer | File |
|---|---|
{files}

The client updates itself from then on. The other files are for whoever wants to check: `{sums}` has the
checksum of every file, and the `.cdx.json` files list what each program is made of.

**Version 1 and older does not update to version 2 by itself.** Whoever has it downloads version 2 here and
installs it by hand. Nothing is taken over from it.
"""


def tag():
    if setting("CHANNEL") not in KINDS:
        raise Refused("a feature is in Depot alone and has no release here")
    return f"client-v{setting('VERSION')}"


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
    if setting("CHANNEL") != "stable" or setting("NEWEST") != "true":
        return False
    return not any(
        re.fullmatch(r"client-v\d+\.\d+\.\d+", release["tag_name"])
        and not (release["draft"] or release["prerelease"])
        and numbers(release["tag_name"].removeprefix("client-v")) > numbers(setting("VERSION"))
        for release in releases()
    )


def expect_allowed(what, answer, *good):
    """GitHub makes no tag for a run when the files of its workflows are not the
    ones of the default branch, and says 403 or 404 without a reason."""
    if answer.status in (403, 404):
        commit = setting("COMMIT")
        raise Refused(
            f"{what}: GitHub does not let this run make the tag (it answered {answer.status}). That is so while the "
            "workflows of this commit are not the ones of the default branch. The version is out in Depot, and only "
            f"the page is missing. Make the tag yourself:\n    git tag {tag()} {commit}\n    git push origin {tag()}\n"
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
    for end in FOR_WHOM:
        if package(end) not in files:
            raise Refused(f"{package(end)} is missing")
    sums = folder / SUMS
    lines = [f"{file.digest}  {file.name}\n" for file in files.values()]
    sums.write_text("".join(lines), encoding="ascii", newline="\n")
    files[SUMS] = File(sums)
    return files


def package(end):
    return f"Parties-{setting('VERSION')}-{end}"


def notes():
    is_beta = setting("CHANNEL") == "beta"
    what = "A test version, for whoever wants to try early what comes next." if is_beta else "The client of Parties."
    rows = [f"| {whom} | `{package(end)}` |" for end, whom in FOR_WHOM.items()]
    return NOTES.format(what=what, files="\n".join(rows), sums=SUMS)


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
