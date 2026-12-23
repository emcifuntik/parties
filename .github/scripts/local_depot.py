"""Depot in the local runtime of Cloudflare, with what stands in front of it, for
test_depot.py. It listens on this machine alone.

Depot lives in a repository of its own, https://github.com/Parties-App/depot.
PARTIES_DEPOT names the folder of a checkout with its submodule, and with the
tools its own local tests need (its README).
"""

import http.client
import http.server
import json
import os
import pathlib
import subprocess
import threading
import time
import urllib.parse

ROOT = pathlib.Path(__file__).resolve().parents[2]
COMMIT = "0123456789abcdef0123456789abcdef01234567"


def checkout():
    """The folder of Depot."""
    named = os.environ.get("PARTIES_DEPOT")
    if not named:
        raise SystemExit("PARTIES_DEPOT is not set: it names the folder of a checkout of https://github.com/Parties-App/depot")
    folder = pathlib.Path(named).resolve()
    for file in ("wrangler.toml", "parties/Cargo.toml"):
        if not (folder / file).is_file():
            raise SystemExit(f"PARTIES_DEPOT is no checkout of Depot with its submodule: {folder} has no {file}")
    return folder


class Depot:
    """Depot, and the issuer of tokens it believes."""

    def __init__(self, storage, release_key):
        self.lock, self.commit = threading.Lock(), COMMIT
        self.program = subprocess.Popen(
            ["node", "tests/local/service.mjs", storage],
            cwd=checkout(),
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
        """The one of a run of the workflow."""
        return self.signed("github", {
            "aud": self.address,
            "repository": "octo/parties", "repository_id": "74", "event_name": "workflow_dispatch",
            "environment": "release", "ref": "refs/heads/main", "sha": self.commit, "run_number": "12",
            "workflow_ref": "octo/parties/.github/workflows/release.yml@refs/heads/main",
        })

    def signed(self, key, claims):
        now = int(time.time())
        claims = {"iss": self.issuers, "exp": now + 300, "nbf": now - 10, **claims}
        line = {"key": key, "header": {"alg": "RS256", "kid": key}, "claims": claims}
        with self.lock:
            self.program.stdin.write(json.dumps(line) + "\n")
            self.program.stdin.flush()
            return json.loads(self.program.stdout.readline())["token"]

    def delete(self, channel):
        """What the button on `/admin` does."""
        headers = {
            "Origin": self.address, "Content-Length": "0",
            "Cf-Access-Jwt-Assertion": self.signed("access", {"aud": ["depot"]}),
        }
        there = http.client.HTTPConnection(urllib.parse.urlsplit(self.address).netloc, timeout=60)
        there.request("DELETE", f"/admin/channels/{channel}", headers=headers)
        answer = there.getresponse()
        said = answer.status, answer.read()
        there.close()
        assert said[0] == 200, said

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
