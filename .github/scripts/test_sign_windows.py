"""Tries sign-windows.ps1 against a stand-in for the signing service.

`python test_sign_windows.py`, on Windows with PowerShell 7: the stand-in
listens on this machine only, and no secret is needed. What it returns as
signed is pwsh.exe, which carries the signature of its publisher.
"""

import http.server
import os
import pathlib
import shutil
import subprocess
import tempfile
import threading
import time
import unittest

HERE = pathlib.Path(__file__).resolve().parent
SIGNER = HERE / "../../apps/parties-release/res/signer.ps1"
SCRIPT = HERE / "sign-windows.ps1"
SENT = b"MZ not signed\r\n\x00\xff" * 1000
# With what a configuration file of curl gives a meaning to.
SECRETS = {
    "HOME_CODE_SIGN_TOKEN": 'token-"quoted\\"',
    "HOME_CF_ACCESS_CLIENT_ID": "client-id # x",
    "HOME_CF_ACCESS_CLIENT_SECRET": "client-secret\\n",
}
# Longer than the script waits in a test.
SILENCE = 6


def pwsh(*arguments, **more):
    command = ["pwsh", "-NoProfile", "-NonInteractive", *map(str, arguments)]
    return subprocess.run(command, capture_output=True, text=True, timeout=120, **more)


class Service(http.server.BaseHTTPRequestHandler):
    """Gives the answers of the test one by one, the last one for ever."""

    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        self.server.asked.append((dict(self.headers), body))
        answers = self.server.answers
        status, content = answers.pop(0) if len(answers) > 1 else answers[0]
        if status is None:
            time.sleep(SILENCE)
            return
        self.send_response(status)
        if status == 302:
            self.send_header("Location", "/sign-in")
        self.send_header("Content-Length", str(len(content)))
        self.end_headers()
        self.wfile.write(content)

    def do_GET(self):
        self.server.asked.append(("GET", self.path))
        self.send_error(500)

    def log_message(self, *_):
        pass


class Signing(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        program = pathlib.Path(shutil.which("pwsh"))
        cls.signed = program.read_bytes()
        said = pwsh("-File", SIGNER, env={**os.environ, "PARTIES_SIGNED": str(program)})
        cls.publisher = said.stdout.strip()
        assert said.returncode == 0 and cls.publisher, said.stderr

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        # A folder as somebody may name one.
        self.folder = pathlib.Path(folder.name) / "a [folder] 'of' one"
        (self.folder / "from").mkdir(parents=True)
        (self.folder / "from/parties.exe").write_bytes(SENT)
        (self.folder / "from/notices.txt").write_text("not for the service")

    def sign(self, *answers, publisher=None, address=None, limit=30, **secrets):
        """Runs the script; returns how it ended and the requests it made."""
        with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Service) as server:
            server.answers, server.asked = list(answers), []
            threading.Thread(target=server.serve_forever, daemon=True).start()
            address = address or f"http://127.0.0.1:{server.server_port}/sign?key=hidden"
            environment = {**os.environ, **SECRETS, "HOME_CODE_SIGN_URL": address, **secrets}
            ended = pwsh(
                *("-File", SCRIPT, "-From", self.folder / "from", "-To", self.folder / "to"),
                *("-Publisher", publisher or self.publisher),
                *("-Tries", 3, "-Pause", 0, "-TimeLimit", limit),
                env=environment,
            )
            server.shutdown()
        said = ended.stdout + ended.stderr
        for hidden in [*SECRETS.values(), "127.0.0.1", "hidden", "client-secret", "token-"]:
            self.assertNotIn(hidden, said)
        # Nothing half done is left, and what was sent is as it was.
        self.assertFalse((self.folder / "to.part").exists())
        self.assertEqual((self.folder / "from/parties.exe").read_bytes(), SENT)
        return ended, server.asked

    def refused(self, *answers, why, times, **more):
        ended, asked = self.sign(*answers, **more)
        self.assertNotEqual(ended.returncode, 0)
        self.assertIn(why, ended.stdout + ended.stderr)
        self.assertEqual(len(asked), times)
        to = self.folder / "to"
        self.assertEqual(list(to.iterdir()) if to.exists() else [], [])

    def test_a_good_answer(self):
        ended, asked = self.sign((200, self.signed))
        self.assertEqual(ended.returncode, 0, ended.stderr)
        self.assertEqual([file.name for file in (self.folder / "to").iterdir()], ["parties.exe"])
        self.assertEqual((self.folder / "to/parties.exe").read_bytes(), self.signed)
        [(headers, body)] = asked
        self.assertEqual(body, SENT)
        self.assertEqual(headers["X-Sign-Token"], SECRETS["HOME_CODE_SIGN_TOKEN"])
        self.assertEqual(headers["CF-Access-Client-Id"], SECRETS["HOME_CF_ACCESS_CLIENT_ID"])
        self.assertEqual(headers["CF-Access-Client-Secret"], SECRETS["HOME_CF_ACCESS_CLIENT_SECRET"])

    def test_a_service_that_comes_back(self):
        ended, asked = self.sign((503, b"busy"), (200, b""), (200, self.signed))
        self.assertEqual((ended.returncode, len(asked)), (0, 3), ended.stderr)
        self.assertEqual((self.folder / "to/parties.exe").read_bytes(), self.signed)

    def test_an_error(self):
        self.refused((500, self.signed), why="status 500", times=3)

    def test_a_request_that_is_refused_is_made_once(self):
        self.refused((403, b"no"), why="status 403", times=1)

    def test_a_page_to_sign_in_is_not_followed(self):
        self.refused((302, b""), why="status 302", times=1)

    def test_an_empty_answer(self):
        self.refused((200, b""), why="empty answer", times=3)

    def test_a_page_of_text(self):
        self.refused((200, b"<html>signed</html>"), why="no valid signature", times=3)

    def test_the_executable_as_it_was(self):
        self.refused((200, SENT), why="no valid signature", times=3)

    def test_an_answer_that_was_cut_off(self):
        self.refused((200, self.signed[:-100]), why="no valid signature", times=3)

    def test_the_signature_of_somebody_else(self):
        self.refused((200, self.signed), why="another name", times=1, publisher="Parties")

    def test_no_answer(self):
        self.refused((None, b""), why="no answer", times=3, limit=1)

    def test_nobody_there(self):
        self.refused((200, b""), why="no answer", times=0, address="http://127.0.0.1:1/sign")

    def test_an_address_without_a_scheme_is_one_of_https(self):
        # The stand-in speaks no TLS: that it was asked for it is what curl
        # says (35), and nothing was sent to it.
        with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Service) as server:
            threading.Thread(target=server.serve_forever, daemon=True).start()
            address = f"127.0.0.1:{server.server_port}/sign?key=hidden"
            self.refused((200, b""), why="curl ended with 35", times=0, address=address)
            server.shutdown()

    def test_an_address_without_tls(self):
        self.refused((200, b""), why="not https", times=0, address="http://sign.example.org/")

    def test_a_secret_that_is_missing(self):
        self.refused(
            (200, b""), why="HOME_CODE_SIGN_TOKEN is not set", times=0, HOME_CODE_SIGN_TOKEN=""
        )


if __name__ == "__main__":
    unittest.main()
