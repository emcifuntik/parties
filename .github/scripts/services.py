"""What the scripts that publish a release have in common: asking a server, and
telling the run what came of it. Python's standard library is all they need."""

import http.client
import json
import os
import pathlib
import re
import time
import urllib.error
import urllib.request

# The largest answer that is read into memory.
LARGEST_ANSWER = 8 * 1024 * 1024
TRIES = 4


class Refused(Exception):
    """Why it goes no further, in words for whoever started the run."""


class Answer:
    def __init__(self, status, body, headers):
        self.status, self.body, self.headers = status, body, headers

    def text(self):
        return self.body.decode("utf-8", "replace").strip()

    def json(self):
        return json.loads(self.body)


class _NoRedirects(urllib.request.HTTPRedirectHandler):
    """A redirect would take what proves who asks to somebody else."""

    def redirect_request(self, *_):
        return None


_OPENER = urllib.request.build_opener(_NoRedirects)


def pause(turn=1):
    """Waits before something is tried again. The tests make it short."""
    time.sleep(float(os.environ.get("PAUSE", "5")) * turn)


def ask(method, address, headers=None, body=None, into=None, tries=TRIES):
    """Asks, and returns the answer whatever its status is.

    `body` is bytes or the path of a file; `into` is the path the body of a
    good answer is written to. When nobody answers, or the server fails, it
    asks again. `tries` is 1 for what must not be done twice.
    """
    for turn in range(1, tries + 1):
        try:
            answer = _once(method, address, headers or {}, body, into)
        except (OSError, http.client.HTTPException) as error:
            reason = getattr(error, "reason", None) or type(error).__name__
            if turn == tries:
                raise Refused(f"{method} {address}: no answer ({reason})") from None
        else:
            if answer.status < 500 or turn == tries:
                return answer
        pause(turn)
    raise AssertionError("it is asked at least once")


def _once(method, address, headers, body, into):
    headers = {"User-Agent": "parties-release", **headers}
    source = body
    if isinstance(body, pathlib.Path):
        headers["Content-Length"] = str(body.stat().st_size)
        source = body.open("rb")
    try:
        request = urllib.request.Request(address, source, headers, method=method)
        try:
            reply = _OPENER.open(request, timeout=300)
        except urllib.error.HTTPError as error:
            reply = error
        with reply:
            if into is None or reply.status != 200:
                return Answer(reply.status, reply.read(LARGEST_ANSWER), reply.headers)
            with into.open("wb") as file:
                while piece := reply.read(1 << 20):
                    file.write(piece)
            return Answer(reply.status, b"", reply.headers)
    finally:
        if source is not body:
            source.close()


def numbers(version):
    """The three numbers of a version, to compare what is on `stable`. Whether
    it is a test version does not count."""
    return tuple(map(int, re.match(r"(\d+)\.(\d+)\.(\d+)", version).groups()))


def setting(name):
    """A variable of the environment that has to be there."""
    value = os.environ.get(name, "")
    if not value:
        raise Refused(f"{name} is not set")
    return value


def output(name, value):
    """Gives the step an output, on one line."""
    if any(mark in value for mark in "\r\n"):
        raise Refused(f"the output {name} has more than one line")
    with open(setting("GITHUB_OUTPUT"), "a", encoding="utf-8", newline="\n") as file:
        file.write(f"{name}={value}\n")


def page(text):
    """Writes on the page of the run."""
    with open(setting("GITHUB_STEP_SUMMARY"), "a", encoding="utf-8", newline="\n") as file:
        file.write(text)


def run(commands, arguments):
    """Runs the command the arguments name, and ends the program badly when it
    is refused."""
    if not arguments or arguments[0] not in commands:
        raise SystemExit(f"name one of: {', '.join(commands)}")
    try:
        commands[arguments[0]](*map(pathlib.Path, arguments[1:]))
    except Refused as refused:
        # The way GitHub takes a text of more than one line.
        text = str(refused).replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")
        print(f"::error::{text}")
        raise SystemExit(1) from None
