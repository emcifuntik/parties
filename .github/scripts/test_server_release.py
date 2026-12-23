"""Tries github_release.py for the server, against a stand-in for the API of
GitHub (local_github.py): `python3 test_server_release.py`. What is the same for
both products is in test_github_release.py.
"""

import unittest

import local_github
from local_github import COMMIT, OTHER


class Server(local_github.Page):
    PRODUCT = "server"
    NAMES = (
        "parties-server-{0}-windows-x86_64.zip",
        "parties-server-{0}-linux-x86_64.deb",
        "parties-server-{0}-linux-arm64.deb",
        "parties-server-{0}-linux-x86_64.rpm",
        "parties-server-{0}-linux-arm64.rpm",
        "parties-server-{0}-x86_64-unknown-linux-gnu.cdx.json",
    )

    def setUp(self):
        super().setUp()
        # Depot is not asked about a server, so there is no answer of it.
        self.newest = ""

    def test_a_beta_and_then_a_stable_one_beside_the_client(self):
        self.there.latest = "client-v2.1.0"
        beta = self.files("2.1.0-beta.1")
        self.works(self.publish("2.1.0-beta.1", "beta", beta))
        release = self.only()
        self.assertTrue(release["prerelease"])
        self.assertEqual(release["name"], "Parties server 2.1.0-beta.1")
        self.assertIn("A test version", release["body"])
        self.assertEqual(self.there.tags, {"server-v2.1.0-beta.1": ("commit", COMMIT)})
        self.is_whole(release, beta)
        stable = self.files("2.1.0")
        self.works(self.publish("2.1.0", "stable", stable, OTHER))
        release = self.there.releases[max(self.there.releases)]
        self.assertFalse(release["prerelease"])
        self.assertEqual(self.there.tags["server-v2.1.0"], ("commit", OTHER))
        self.is_whole(release, stable)
        self.assertEqual(self.there.latest, "client-v2.1.0")

    def test_the_page_says_what_to_install_on_what(self):
        self.works(self.publish("2.1.0", "stable", self.files("2.1.0")))
        body = self.only()["body"]
        for text in (
            "| Windows 10, Windows Server 2019 or later, with a 64-bit processor of Intel or AMD "
            "| `parties-server-2.1.0-windows-x86_64.zip` |",
            "| Debian 12, Ubuntu 24.04 or later, with a 64-bit processor of ARM | `parties-server-2.1.0-linux-arm64.deb` |",
            "| Fedora, with a 64-bit processor of Intel or AMD | `parties-server-2.1.0-linux-x86_64.rpm` |",
            "ghcr.io/octo/parties-server:2.1.0\n",
            "-v parties-data:/data \\\n",
            "(https://github.com/Octo/parties/blob/server-v2.1.0/docs/self-hosting.md)",
            "Nothing is taken over from version 1.",
        ):
            self.assertIn(text, body)
        self.assertNotRegex(body, r"\{\w*\}|Depot|updates itself")

    def test_whoever_started_it_is_told_the_tag_of_the_server(self):
        self.there.may_tag = False
        self.there.tags["client-v2.1.0"] = "commit", COMMIT
        folder = self.files("2.1.0")
        result = self.publish("2.1.0", "stable", folder)
        self.refused(result, f"git tag server-v2.1.0 {COMMIT}", "git push origin server-v2.1.0", "Re-run failed jobs")
        self.assertNotIn("Depot", result[1])
        self.assertNotIn("client-v", result[1])
        self.there.tags["server-v2.1.0"] = "commit", COMMIT
        self.works(self.publish("2.1.0", "stable", folder))
        self.is_whole(self.only(), folder)
        self.refused(self.publish("2.1.0", "stable", self.files("2.1.0", "-other")), "published with other files")

    def test_a_package_that_is_missing_stops_it(self):
        folder = self.files("2.1.0")
        (folder / self.NAMES[2].format("2.1.0")).unlink()
        self.refused(self.publish("2.1.0", "stable", folder), "linux-arm64.deb is missing")
        self.assertEqual(self.there.asked, [])

    def test_a_feature_has_none_and_nor_has_another_product(self):
        folder = self.files("2.1.0")
        self.refused(self.publish("2.1.0", "video", folder), "in Depot alone")
        self.PRODUCT = "partiesctl"
        self.refused(self.publish("2.1.0", "stable", folder), "PRODUCT is one of: client, server")
        self.assertEqual(self.there.asked, [])


if __name__ == "__main__":
    unittest.main()
