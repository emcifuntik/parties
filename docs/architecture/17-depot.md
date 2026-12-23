# 17 — Depot, the service the updates come from

Depot is `depot.parties.app`: a Worker of Cloudflare that holds the packages of the client and their signed
manifests, one folder for each channel. Every client looks there for updates and nowhere else. Decision
[D-41](12-decisions.md).

**It lives in a repository of its own,** [Parties-App/depot](https://github.com/Parties-App/depot).
[Its document](https://github.com/Parties-App/depot/blob/main/docs/depot.md) says what it answers and why, whom it
trusts, how it is set up and deployed, what it costs, how a release is taken back, and what was never tried. This
page has only what this repository relies on.

> **State 2026-12-23:** deployed, and `2.0.0-beta.1` is in it on `beta`: uploaded, published and read back by
> the scripts of the release. Taking back, a changed share and deleting were tried in the local runtime of Cloudflare only.

## 1. What the client relies on

The feed is `https://depot.parties.app/client`, laid out as in [11](11-quality-and-release.md) section 5.2 ("Where
the feed is"). The client asks for `features`, `<channel>/manifest` and the packages that a manifest names.

| Answer | What it means to a client |
|---|---|
| 200 | The file. It is judged by the signature and the digest, not by where it came from |
| 404 | There is nothing there. The client keeps its channel |
| 410 for a manifest | The feature is over, and the client leaves it |
| 5xx, or none | It keeps what it has and asks again later |

What is published or deleted is seen after 15 minutes at the latest.

## 2. What the release relies on

`depot.py`, for the workflow `client-packages.yml` ([11](11-quality-and-release.md) section 5.7):

| Request | What it relies on |
|---|---|
| `GET /client/<channel>/manifest` | 200, 404 or 410 as above |
| `GET /client/<channel>/releases.json` | The last 30 releases, the newest first, each with `version`, `rollout` and `commit` |
| `PUT /client/<channel>/<file>` | With the token GitHub gives the run and the digest in `Parties-Sha256`: 200 or 201. The same bytes are taken a second time |
| `PUT /client/<channel>/manifest` | With a signed manifest: 200 or 201. The same one a second time does what was left undone. One that was signed earlier than the last is refused |
| Any `PUT` | A refusal whose text ends with "try again" is one that another request caused |

## 3. What has to change in both places

| When this changes here | Then in Depot |
|---|---|
| The rules for names, channels and manifests (`parties-update`) | Depot is built with the same crate, out of this repository at one commit: a submodule. Raise it and deploy, before the first release that needs the new rules |
| The file of the workflow, the environment `release`, the name of the repository | Depot believes the token of exactly that run: `GITHUB_*` in its `wrangler.toml`, and `src/rules.rs`. So the file stays `client-packages.yml`, though it releases the server as well. The `name:` in it, "Release", does not matter to Depot |
| The branches a release may be made from, `branches` in `.github/scripts/client-release.sh` | `GITHUB_BRANCHES` in its `wrangler.toml`. `test_depot.py` compares the two (section 4 says with which Depot) |
| The release key | `RELEASE_KEY` in its `wrangler.toml` |

## 4. Trying the scripts against it

`.github/scripts/test_depot.py` runs the scripts of the release against Depot itself, in the local runtime of
Cloudflare. It takes Depot from a checkout with its submodule, with the tools its README names:

```sh
PARTIES_DEPOT=<folder of the checkout> python3 .github/scripts/test_depot.py
```

The job `depot` of `.github/workflows/rust.yml` does the same with one commit of Depot, `DEPOT_COMMIT` there. **Raise it
with every deployment of Depot:** the job knows that commit alone. With an old one it stays green while the branches,
or anything else, differ from what is deployed. The job also compiles today's `parties-update` for WebAssembly, because
Depot brings the one of its own submodule.
