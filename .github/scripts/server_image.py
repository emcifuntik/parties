"""Puts the container image of the server into the registry of GitHub, for both
kinds of processor under one name (docs/architecture/11-quality-and-release.md,
section 5.3).

    server_image.py publish <folder>     Brings the images of the folder, gives
                                         them the tag of their version, and then
                                         the ones that move. A second try
                                         finishes what the first one began.

| Tag | What it is |
|---|---|
| the version | What was built, for ever: with another content it is refused |
| `beta` | The highest version of all |
| `latest` | The highest version that was released on `stable` |

An older version never takes a tag that moves. Two of these commands may not run
at the same time: the job that runs it has a concurrency group for that.

It needs VERSION, CHANNEL, COMMIT, GITHUB_REPOSITORY, GITHUB_ACTOR and
GITHUB_TOKEN. The folder has the files of `docker buildx build --output
type=docker`, and what is in them goes into the registry byte for byte: it is
what was tried.
"""

import base64
import hashlib
import json
import os
import pathlib
import re
import sys
import tarfile
import tempfile
import urllib.parse

from services import TRIES, Refused, ask, page, pause, run, setting

# The name in the file, and what the image says about its processor.
PROCESSORS = {"x86_64": "amd64", "arm64": "arm64"}
INDEX = "application/vnd.oci.image.index.v1+json"
MANIFEST = "application/vnd.oci.image.manifest.v1+json"
LABEL = "org.opencontainers.image"
# Which channel a version was released on. `2.1.0` may have been on `beta` alone.
CHANNEL = "app.parties.channel"
VERSION = re.compile(r"\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?", re.ASCII)
MAX_PAGES = 20
NOT_PUBLIC = """\
{image} is published, and nobody else can fetch it: GitHub keeps a new package private. Make it public once: on the \
page of the organisation (or of your account) open Packages, then parties-server, then Package settings, then Change \
visibility, Public. When Public cannot be chosen, allow it first in the settings of the organisation, under Packages, \
Package Creation. Then press "Re-run failed jobs" on the page of this run\
"""
NOT_ALLOWED = """\
{what}: the registry does not let this run write to {name} (it answered {status}). A package of this name is there \
that does not belong to this repository: open its Package settings, and under Manage Actions access add this \
repository with the role Write. Then press "Re-run failed jobs" on the page of this run\
"""


def sha256(data):
    return f"sha256:{hashlib.sha256(data).hexdigest()}"


def precedence(version):
    """A key that sorts versions as https://semver.org does: a test version is
    lower than the version it is for, and beta.2 is lower than beta.10."""
    three, _, test = version.partition("-")
    words = [(0, int(word), "") if word.isdecimal() else (1, 0, word) for word in test.split(".") if test]
    return tuple(map(int, three.split("."))), not test, words


# ---------------------------------------------------------------------------
# What was built
# ---------------------------------------------------------------------------


class Image:
    """An image for one processor, out of its file."""

    def __init__(self, archive, processor, folder):
        self.name, self.folder = archive.name, folder
        folder.mkdir()
        with tarfile.open(archive) as opened:
            for member in opened:
                # Nothing else is of use, and no other name reaches the disk.
                found = re.fullmatch(r"(?:blobs/sha256/)?([0-9a-f]{64}|index\.json)", member.name)
                if found and member.isfile():
                    with opened.extractfile(member) as source, (folder / found[1]).open("wb") as file:
                        while piece := source.read(1 << 20):
                            file.write(piece)
        index = folder / "index.json"
        listed = json.loads(index.read_bytes())["manifests"] if index.exists() else []
        if len(listed) != 1:
            raise Refused(f"{self.name} is not one image")
        self.digest, kind = listed[0]["digest"], listed[0]["mediaType"]
        if kind != MANIFEST:
            raise Refused(f"{self.name} has a manifest of another kind: {kind}")
        self.manifest = self.blob(self.digest).read_bytes()
        said = json.loads(self.manifest)
        self.blobs = [said["config"]["digest"], *(layer["digest"] for layer in said["layers"])]
        for digest in self.blobs:
            self.blob(digest)
        config = json.loads(self.blob(self.blobs[0]).read_bytes())
        self.platform = {name: config[name] for name in ("architecture", "os", "variant") if config.get(name)}
        version = (config["config"].get("Labels") or {}).get(f"{LABEL}.version")
        if (config["architecture"], config["os"], version) != (processor, "linux", setting("VERSION")):
            raise Refused(f"{self.name} is another image: {version} for {config['os']} on {config['architecture']}")

    def blob(self, digest):
        """The file with that content, which is looked at each time."""
        path = self.folder / digest.removeprefix("sha256:")
        if re.fullmatch(r"sha256:[0-9a-f]{64}", digest) and path.is_file():
            with path.open("rb") as opened:
                if hashlib.file_digest(opened, "sha256").hexdigest() == path.name:
                    return path
        raise Refused(f"{self.name} is not whole: {digest} is missing or is something else")


def index_of(images):
    """The manifest that stands for all of them. It has no time in it, so a
    second try makes the same one."""
    source = f"https://github.com/{setting('GITHUB_REPOSITORY')}"
    index = {
        "schemaVersion": 2,
        "mediaType": INDEX,
        "manifests": [
            {
                "mediaType": MANIFEST,
                "digest": image.digest,
                "size": len(image.manifest),
                "platform": image.platform,
            }
            for image in images
        ],
        "annotations": {
            f"{LABEL}.title": "Parties server",
            f"{LABEL}.description": "The server of Parties: voice, video, screen sharing and chat",
            f"{LABEL}.version": setting("VERSION"),
            f"{LABEL}.revision": setting("COMMIT"),
            f"{LABEL}.source": source,
            f"{LABEL}.documentation": f"{source}/blob/{setting('COMMIT')}/docs/self-hosting.md",
            f"{LABEL}.licenses": "MIT",
            CHANNEL: setting("CHANNEL"),
        },
    }
    return json.dumps(index, indent=2).encode()


# ---------------------------------------------------------------------------
# The registry
# ---------------------------------------------------------------------------


class Registry:
    """The API of a registry of images, https://github.com/opencontainers/distribution-spec,
    for the one name the server has. Without `password` it asks as anybody may."""

    def __init__(self, password=None):
        self.address = os.environ.get("REGISTRY", "https://ghcr.io")
        self.host = urllib.parse.urlsplit(self.address).netloc
        owner = setting("GITHUB_REPOSITORY").split("/")[0]
        self.name = f"{owner.lower()}/parties-server"
        self.image = f"{self.host}/{self.name}"
        self.password, self.token = password, None

    def sign_in(self):
        """Whether the registry gave a token. It is good for some minutes."""
        rights = "pull,push" if self.password else "pull"
        query = urllib.parse.urlencode({"service": self.host, "scope": f"repository:{self.name}:{rights}"})
        headers = {}
        if self.password:
            who = base64.b64encode(f"{setting('GITHUB_ACTOR')}:{self.password}".encode()).decode()
            headers["Authorization"] = f"Basic {who}"
        answer = ask("GET", f"{self.address}/token?{query}", headers)
        if answer.status == 200:
            self.token = answer.json()["token"]
        elif self.password:
            raise self.refusal("signing in", answer)
        return answer.status == 200

    def ask(self, method, path, body=None, tries=TRIES, **headers):
        """Asks for a path below the name, or for an address the registry gave."""
        address = urllib.parse.urljoin(f"{self.address}/v2/{self.name}/", path)
        if not address.startswith(f"{self.address}/"):
            raise Refused("the registry sends this run somewhere else")
        if self.token is None:
            self.sign_in()
        for _ in range(2):
            headers["Authorization"] = f"Bearer {self.token}"
            answer = ask(method, address, headers, body, tries=tries)
            if answer.status != 401:
                break
            self.sign_in()
        return answer

    def refusal(self, what, answer):
        if answer.status in (401, 403):
            return Refused(NOT_ALLOWED.format(what=what, name=self.image, status=answer.status))
        return Refused(f"{what}: the registry answered {answer.status}: {answer.text()[:300]}")

    def expect(self, what, answer, *good):
        if answer.status not in good:
            raise self.refusal(what, answer)
        return answer

    def manifest(self, tag):
        """The bytes a tag stands for, `None` when there is no such tag."""
        answer = self.ask("GET", f"manifests/{tag}", Accept=INDEX)
        return None if answer.status == 404 else self.expect(tag, answer, 200).body

    def put_manifest(self, tag, body, kind):
        answer = self.ask("PUT", f"manifests/{tag}", body, **{"Content-Type": kind})
        self.expect(tag, answer, 201)

    def versions(self):
        """Every version that is there."""
        path, found = "tags/list?n=1000", []
        for _ in range(MAX_PAGES):
            answer = self.expect("the tags", self.ask("GET", path), 200)
            found += filter(VERSION.fullmatch, answer.json()["tags"] or ())
            following = re.match(r'<([^>]+)>;\s*rel="?next"?', answer.headers.get("Link") or "")
            if not following:
                return found
            path = following[1]
        raise Refused("the registry has more tags than are looked through")

    def bring(self, digest, file):
        """Brings a layer or a configuration, unless it is there."""
        for turn in range(1, TRIES + 1):
            answer = self.ask("HEAD", f"blobs/{digest}")
            if answer.status == 200:
                return
            self.expect(digest, answer, 404)
            place = self.expect(digest, self.ask("POST", "blobs/uploads/", b""), 202).headers["Location"]
            place += ("&" if "?" in place else "?") + urllib.parse.urlencode({"digest": digest})
            try:
                kind = {"Content-Type": "application/octet-stream"}
                answer = self.ask("PUT", place, file, tries=1, **kind)
                print(f"{digest}: {answer.status}")
            except Refused as refused:
                # What is there counts, and that is looked at next.
                print(f"{digest}: {refused}")
            pause(turn)
        self.expect(digest, self.ask("HEAD", f"blobs/{digest}"), 200)


# ---------------------------------------------------------------------------
# The release
# ---------------------------------------------------------------------------


def moving_tags(registry):
    """The tags that move and belong to this version now."""
    version = setting("VERSION")
    higher = [one for one in registry.versions() if precedence(one) > precedence(version)]
    if not higher:
        yield "beta"
    if setting("CHANNEL") == "stable" and not any(is_stable(registry, one) for one in higher):
        yield "latest"


def is_stable(registry, version):
    # One that says nothing was not brought by this command. It counts, so that
    # nothing older takes its place.
    said = json.loads(registry.manifest(version) or b"{}")
    return (said.get("annotations") or {}).get(CHANNEL, "stable") == "stable"


def bring_all(registry, images, index):
    version = setting("VERSION")
    there = registry.manifest(version)
    if there is None:
        for image in images:
            for digest in image.blobs:
                registry.bring(digest, image.blob(digest))
            registry.put_manifest(image.digest, image.manifest, MANIFEST)
        registry.put_manifest(version, index, INDEX)
    elif there != index:
        raise Refused(
            f"{registry.image}:{version} is published with another content ({sha256(there)} and not {sha256(index)}), "
            "and that stays: type a higher version"
        )
    else:
        print(f"{registry.image}:{version} is published already")


def publish(folder):
    version, channel = setting("VERSION"), setting("CHANNEL")
    if channel not in ("stable", "beta") or not VERSION.fullmatch(version):
        raise Refused("only a version for stable or beta has an image")
    registry = Registry(setting("GITHUB_TOKEN"))
    with tempfile.TemporaryDirectory() as work:
        images = [
            Image(folder / f"parties-server-image-{name}.tar", processor, pathlib.Path(work) / name)
            for name, processor in PROCESSORS.items()
        ]
        index = index_of(images)
        bring_all(registry, images, index)
    tags = [version, *moving_tags(registry)]
    for tag in tags[1:]:
        registry.put_manifest(tag, index, INDEX)
    for tag in tags:
        if registry.manifest(tag) != index:
            raise Refused(f"{registry.image}:{tag} does not stand for this version after it was published: try again")
    names = [f"{registry.image}:{tag}" for tag in tags]
    print(f"{sha256(index)} is {', '.join(names)}")
    look_as_anybody(version, index)
    page("".join([f"## The image of the Parties server {version} is out\n\n", *(f"- `{name}`\n" for name in names)]))


def look_as_anybody(version, index):
    """Whether whoever has no account gets it. It is asked last: everything is
    in its place then, and only a click is missing."""
    registry = Registry()
    # Of a package that is private it gives not even a token.
    if not registry.sign_in() or registry.ask("GET", f"manifests/{version}", Accept=INDEX).body != index:
        raise Refused(NOT_PUBLIC.format(image=f"{registry.image}:{version}"))


if __name__ == "__main__":
    run({"publish": publish}, sys.argv[1:])
