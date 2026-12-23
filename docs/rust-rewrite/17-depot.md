# 17 — Depot, the service the updates come from

Depot is `depot.parties.app`: a Worker of Cloudflare in front of R2 and KV
that holds the packages of the client, one folder for each channel. A run of
the release workflow uploads a package, whoever has the release key publishes
it, and every client looks here for updates and nowhere else. The program is
`apps/parties-depot`; decision [D-41](12-decisions.md).

> **State 2026-12-23:** written, and tried on one computer in Cloudflare's
> local runtime (`workerd`, with its stand-ins for R2 and KV). **It was never
> deployed.** What that leaves open is section 9. The workflow that uploads
> ([11](11-quality-and-release.md) section 5.7) was never run either.

To set it up, go to section 7. To take a release back, section 8.

## 1. What it answers

| Request | Answer | Kept |
|---|---|---|
| `GET /` | One line that says what this is | 15 minutes |
| `GET /client/features` | The features there are to choose from ([11](11-quality-and-release.md) section 6). Without any, the first line alone | 15 minutes |
| `GET /client/<channel>/manifest` | The signed manifest | 15 minutes |
| `GET /client/<channel>/releases.json` | The last 30 releases, for a page or a script | 15 minutes |
| `GET /client/<channel>/latest/<platform>` | 302 to the newest package for that system that is offered | 15 minutes |
| `GET /client/<channel>/<file>` | A file | A published package: a day. Any other file: not kept, because the next build may replace it |
| `PUT /client/<channel>/<file>` | A run of the workflow brings a file | |
| `PUT /client/<channel>/manifest` | Whoever has the release key publishes | |
| `GET /admin` | The page for managing channels | never |
| `DELETE /admin/channels/<name>` | Deletes a feature | never |

- **404** is for what is not there, and is kept for a minute. **410** is for
  everything in the folder of a deleted feature, and for nothing else: it takes
  clients out of the feature. A failure of Depot's own, a missing setting
  included, is always 5xx.
- An address with a query (`?x=1`) is 404 without anything being read. Each would
  be a copy of its own in the cache.
- Reading never takes an `Authorization`, nor an `Upgrade: websocket`. Cloudflare hands both
  to the Worker without a look into the cache, so they are refused (400) before anything is
  read. `/admin` is never in the cache and takes them.
- `/server` is kept free for the packages of the server.

`releases.json` has the form 1. A page that finds another number should not
read on:

```json
{"form": 1, "channel": "stable", "releases": [
  {"version": "2.0.1", "signed": "2026-12-22T10:20:30Z", "rollout": 100, "commit": "0123…",
   "packages": [{"platform": "windows-x86_64", "name": "Parties-2.0.1-windows-x86_64-setup.exe",
                 "size": 48211968, "sha256": "…", "path": "/client/stable/Parties-2.0.1-windows-x86_64-setup.exe"}]}]}
```

The newest comes first. The packages of older releases stay where they are.

## 2. Whom it trusts

**Clients do not have to trust Depot.** A client installs what the release key
signed, for its channel and with the digest in the manifest. The key never comes
here, and there is no secret here at all: every setting may be read by anybody.
Whoever takes Depot over can keep updates away, hide a feature or end one. They
cannot give anybody a program.

| Who | What they may do | How it is known |
|---|---|---|
| Anybody | Read | |
| A run of the release workflow | Upload a file under a name that is not published yet | The token GitHub gives a run (OIDC, RS256): issuer, this Depot as the audience, the repository by name and number, the file of the workflow on the same branch, one of the allowed branches, a start by hand, the environment `release`, and the time |
| Whoever has the release key | Publish a manifest | The signature on the manifest. Nothing else is asked |
| A person of the Access application | See `/admin`, delete a feature | The token of Cloudflare Access. The Worker checks it **itself**, so a rule in front that is wrong or gone opens nothing. A deletion has to come from the page of this very address too (`Origin`, `Sec-Fetch-Site`) |

- Before a publication Depot looks whether each package is there with the size
  and digest the manifest names, and whether the manifest is newer than the last
  one. A manifest that was signed earlier is refused, also for a name that was deleted since.
- A manifest is public, so anybody can bring the one that is published. That costs one
  read and changes nothing, also while something of the publication is still to be done
  (section 4). Only a run of the workflow, with the token of an upload, has that part done again.
- **What Depot does not check:** which channel a package was made for. That is
  inside of the package, and reading it takes more processor time than a request has. The release
  command checks it before it signs ([11](11-quality-and-release.md) section 5.2).
- Keys of an issuer are kept for an hour. For a token with an unknown key they
  are asked for again, at most once a minute, and by one request at a time. This counts for
  one running copy of the Worker; Cloudflare may run several.
- No log says who came: no address, no name, no token.

## 3. What is kept where

R2 is the truth, and every answer is made from it. KV stands by for when R2 fails.

| In R2 (`parties-depot`) | |
|---|---|
| `channels/<name>` | The record of a channel: live, being deleted or deleted; how often it was deleted; the manifest; the last 30 releases; what still has to follow the last change |
| `files/<name>/<n>/names/<file>` | What a file is: digest, size, commit, run |
| `files/<name>/<n>/bytes/…` | The bytes, under a name that is never used twice |

`<n>` is how often the channel was deleted before. A deletion that is still
running when somebody publishes under the old name again therefore cannot
reach the new files.

| In KV (`COPIES`) | |
|---|---|
| `manifest/<name>` | The last manifest of a channel. It goes with a deleted feature |
| `features` | The last list of features |

A copy is written after a publication or a deletion, never by a reader, and has no
end. It is read only when R2 gives an error, and that answer is kept for a minute: KV may
show the copy before the last one for a minute or more. Without a copy the answer is 503.

**What is published is said by the record of the channel.** A publication that ended half
way froze nothing: its files can be replaced by another build. When a release leaves
the last 30, its files say themselves that they were published.

**Two requests at the same time.** R2 writes a record only if it is still the
one that was read; whoever loses reads again and is judged again. A publication writes into each
file that it claims it, and then writes the channel. An upload that meets a claimed file changes
the channel first, so that the publication has to look again. Either the upload comes
first and the publication is refused, or it is the other way round
(`apps/parties-depot/src/upload.rs`).

**A deleted feature leaves its name behind,** as the mark for 410. The first *publication* under the
name ends it, and an upload does not. There is room for 500 marks; then a further deletion
is refused (409) until the operator removes old ones:

```sh
npx wrangler r2 object delete parties-depot/channels/<name> --remote
```

After that the name answers 404, and a client that was away all that time stays
on the feature until its user chooses another channel.

**What the list of features leaves out:** a feature whose newest release has a
rollout of 0. There is nothing to offer to whoever chooses it. Who follows it stays
on it. There may be 200 features.

## 4. How soon something is seen

**Usually at once, and after 15 minutes at the latest.** The cache in front of the Worker
keeps an answer for up to 15 minutes. After a publication or a deletion, Depot writes the copies
and takes everything of the channel out of the cache.

The 15 minutes, and the day for a package, hold also when Depot fails. Without a word against it, Cloudflare goes on with an
old answer for as long as a Worker gives errors. Every answer that is kept therefore says
`must-revalidate`, and by Cloudflare's documentation whoever asks then gets the error. A client
that gets an error keeps what it has and asks again later.

- An answer that is on its way at that moment can get into the cache behind it, and stays
  for its 15 minutes. This is accepted.
- When the cache could not be emptied or a copy not written, the answer says so. The next try of
  the workflow does what is missing and nothing else, and so does deleting the feature again. Whoever
  publishes by hand signs the release once more and publishes that. Cloudflare allows about five a minute.
- One case takes longer: a copy that could not be written, and R2 failing before somebody has mended
  that. Then the manifest before the last one is served for as long as R2 fails. A client does not go
  back to a manifest that was signed before one it has seen.
- A package may be kept for a day. When the name of a deleted feature is used again, everything under
  it is taken out with the first publication. One accepted gap: a download of the old package that began
  before the deletion and ends after that publication could be kept under the same version. A client
  then refuses the package by its digest, for a day at the most. A new version number has no such past.
- What follows a write goes on when whoever asked goes away, for up to half a minute (`waitUntil`).

## 5. The page

`https://depot.parties.app/admin` shows each channel with its release, day,
rollout, commit, files and size, and links to the packages. A feature can be deleted:
the page asks for its name first and says how much goes. `stable` and `beta` have no
such button, and the Worker refuses them too.

A deletion goes in pieces of at most 1000 objects for a request, and the page
asks until nothing is left. One that was interrupted, or after which the cache
could not be emptied, is shown as "half deleted", first in the list, with "Finish". The feature is
gone from the first piece on.

The page is one document. Its style and script are in it, nothing comes from
elsewhere (`Content-Security-Policy`), and no other page can frame it. The numbers
are counted from the list of R2 each time, up to 40,000 objects; beyond that it says that they are too small.

## 6. What it costs

Prices and limits as Cloudflare's documentation had them on 2026-12-22.

| | Free plan | What Depot needs |
|---|---|---|
| Requests | 100,000 a day | A client asks about 6 times a day, and an answer from the cache counts as well |
| Processor time of a request | 10 ms | See below |
| Length of an upload | 100 MB | Depot takes 95 MB |
| KV | 100,000 reads and 1000 writes a day | One or two writes for a change; reads only when R2 fails |
| R2 storage | 10 GB for a month | About 150 MB for a release of three systems, so some 60 releases; then $0.0185 for a GB and month |
| R2 operations | 1 million writes and lists, 10 million reads a month | Some twenty for a release. For reading, one or two for each answer that is not in the cache; the list of features is one of the first kind |
| Emptying the cache | About 5 a minute, 25 at once | One for a publication, two for a deletion |
| Traffic | Free | |

If a limit is ever met, Workers Paid is $5 a month.

**Measured on 2026-12-23** in the local runtime on a Ryzen 9 7950X, a release
build. These are **not Cloudflare's numbers**: they are the processor time of the whole
`workerd`, its imitation of R2 and KV and the proxy of the tools included, so
more than what Cloudflare would count.

| Request | Processor time |
|---|---|
| `/` | 2.3 ms |
| A manifest | 3.0 ms |
| `releases.json` with 30 releases | 2.8 ms |
| A package from R2 | 4.5 ms |
| An upload of 1 kB; of 40 MB | 14.6 ms; 742 ms |
| A publication with three packages | 41 ms |
| A deletion of about 220 objects (once) | 94 ms |

Another run on the same day, while other programs ran, took up to twice as much.

The two answers that grow with what is there were measured on that day as well, while other programs
ran. The last column is what the profiler of the runtime counts for the program
alone, which is nearer to what Cloudflare counts, with the profiler's own cost in it.

| Request | What is there | `workerd` | The program |
|---|---|---|---|
| `/client/features` | Nothing | 6.3 ms | 3.8 ms |
| | 5 features | 5.3 ms | 3.5 ms |
| | 50 features | 8.0 ms | 2.2 ms |
| | 200 features, as many as there may be | 11.5 ms | 2.8 ms |
| | 200 features and 200 marks of deleted ones | 15.2 ms | 3.7 ms |
| `/admin` | 5 features, 15 files | 6.8 ms | 3.9 ms |
| | 100 features, 300 files | 18.8 ms | 4.8 ms |
| | 200 features, 600 files | 31.5 ms | 9.6 ms |
| | 200 features, 2,100 files | not measured | 15.9 ms |
| | 200 features, 5,100 files | 188 ms | not measured |

So the list of features has room at every size there may be. **`/admin` gets tight at about 600 files**,
which is some 60 releases with their bills of materials, all channels together, or 200 small features:
from there on it may need more than the 10 ms of the free plan, and Cloudflare may then end the request
with error 1102. Nothing else depends on the page: clients, uploads and publications go on. The operator
deletes features that are done, or takes the paid plan and deploys once more: a version keeps the limit of
the plan it was deployed under.

Of the publication, the code of Depot takes little: opening a manifest and
checking its signature 0.08 ms (0.83 ms the first time), reading and writing the largest record
0.04 ms (0.69 ms). The bytes of an upload go past the program, from the request
into R2, which computes the digest. That suggests that all of it fits into 10 ms,
and does not prove it: look at "CPU time" in the dashboard after the first release.

The Worker is 1.3 MB of WebAssembly (351 kB compressed) and 29 kB of JavaScript.

## 7. Setting it up

Once, by hand, by whoever owns the domain. **The order of everything, with the release key before this
and GitHub after it, is in [11](11-quality-and-release.md) section 5.7, "Setting it up":** steps 1 to 5
here are its step 2, and steps 6 and 7 its step 3. Every value goes into `[vars]` of
`apps/parties-depot/wrangler.toml` and is committed. None of them is a secret.

1. **The tools.** [Node](https://nodejs.org) 24, Rust, and:

   ```sh
   rustup target add wasm32-unknown-unknown
   cargo install worker-build --version 0.9.0 --locked
   cargo install wasm-bindgen-cli --version 0.2.130 --locked
   cd apps/parties-depot
   npm ci
   npx wrangler login
   ```

   `npx wrangler` finds its settings in that folder, so run everything below there.

2. **The bucket.**

   ```sh
   npx wrangler r2 bucket create parties-depot
   ```

   Leave its public access off: everything goes through the Worker.

3. **The namespace.**

   ```sh
   npx wrangler kv namespace create COPIES
   ```

   It prints an `id`. Put it under `binding = "COPIES"` in `wrangler.toml`.

4. **The door to `/admin`.** In the dashboard: Zero Trust → Access controls →
   Applications → Add → Self-hosted. Domain `depot.parties.app`, path `admin`. One rule:
   Allow, for your e-mail address. It covers everything below `/admin`.

5. **The settings.**

   | Variable | Value | Where to read it |
   |---|---|---|
   | `RELEASE_KEY` | 64 digits, the public half of the release key | `parties-release keygen` printed it. The same as `PARTIES_UPDATE_KEY` of the repository |
   | `ACCESS_TEAM` | `https://<team>.cloudflareaccess.com` | Zero Trust → Settings: the team name. It is also in the address of the sign-in page |
   | `ACCESS_AUDIENCE` | 64 digits | The application of step 4, "Additional settings": "Application Audience (AUD) Tag" |
   | `GITHUB_REPOSITORY_ID`, `GITHUB_WORKFLOW` | Filled in | They change only with another repository or file |
   | `GITHUB_BRANCHES` | Filled in: `main,feature/rust-rewrite` | The branches a release may be made from, with a comma and no space. The second one goes at the cutover, when version 2 is on `main` |

6. **Deploy.** The domain `depot.parties.app` and its certificate are made with it.
   `parties.app` has to be a zone of the same account, without a record of that name.

   ```sh
   npx wrangler deploy
   ```

7. **See that it works.**

   ```sh
   curl -i https://depot.parties.app/client/features         # 200 and one line
   curl -i https://depot.parties.app/client/stable/manifest  # 404 until the first release
   curl -i https://depot.parties.app/admin                   # 302 to the sign-in of Access
   ```

   The second time the first one has `cf-cache-status: HIT`. Without it there is no cache in
   front, and Depot then takes it that there is nothing to empty. Then open `/admin` in a
   browser: after the sign-in it shows Stable and Beta with nothing in them.

   | What you see | What is wrong |
   |---|---|
   | `/admin` answers 503 | `ACCESS_TEAM` or `ACCESS_AUDIENCE` is empty |
   | `/admin` answers 401 | Access is not in front of it: step 4 |
   | `/admin` answers 403 after the sign-in | `ACCESS_AUDIENCE` or `ACCESS_TEAM` is of something else |
   | An upload answers 403 | The answer names the first thing in the token that does not fit |

   `npx wrangler tail` shows the log while you try. A 503 says there which setting is missing.

After a change of the program or of a setting: `npx wrangler deploy` again. The cache begins
empty with every version of the Worker. `npx wrangler rollback` goes back to the one before, and
the answers of that version may then be served again until their time is over (section 9).

## 8. Taking a release back

Start the release workflow again with the same version and channel and the percentage `0`, and
approve it ([11](11-quality-and-release.md) section 5.2). A version on `stable` is taken back from
`beta` too. Clients that have it keep it: correct a mistake with a higher version. The page shows
"taken back".

**When GitHub does not work,** the offline copy of the release key does it. The signature is the
permission, so no other sign-in is needed. For each channel the version is on:

```sh
mkdir -p feed/stable
curl --fail-with-body -o feed/stable/manifest https://depot.parties.app/client/stable/manifest
parties-release take-back --secret <release key> feed
curl --fail-with-body -T feed/stable/manifest https://depot.parties.app/client/stable/manifest
```

The answer says whether the cache was emptied. If not, clients see it after 15 minutes at the
latest. To try again sooner, wait a minute and begin again: the same manifest a second time does nothing.

A **feature** can also be deleted on the page. Its clients then go back to Stable or
Beta by themselves. A release of `stable` or `beta` is never deleted, only taken back.

If the release key itself was stolen, Depot cannot help: a client trusts that key. Empty
`RELEASE_KEY` and deploy, so that nobody can publish here, and see [11](11-quality-and-release.md) section 6.

## 9. What was not tried

**On Cloudflare: nothing.** By the documentation only:

- the cache in front of the Worker, how long it keeps an answer, and that it is emptied. The local
  runtime has none. The order of writing and emptying is tested in memory, with a small cache and a KV
  that lags;
- that the work goes on when a client goes away: the local runtime finished it without being told to
  as well, so a test there proves nothing;
- which answers there are after `wrangler rollback`. The version of the Worker is a part of the key in the
  cache, and a rollback puts an earlier version back, so what it answered before can come again within
  its time: 15 minutes, a day for a package. Whether emptying the cache reaches the answers of other
  versions is not in the documentation. A manifest stays within its 15 minutes either way;
- a way past the cache that is known and left open. Some headers of a request are a part of the key in the
  cache (`Cloudflare-Workers-Version-Key`, `X-Forwarded-Host`, `Forwarded` and others, on Cloudflare's page
  "Cache keys"). Whoever sends another value each time gets the Worker each time: one list of R2 for the
  features, one or two reads for anything else. Some proxies add such headers, so they are not refused;
- one thing that is known and left as it is: when a run from a later commit finishes a `stable` release that
  ended half way, `beta` is listed with the later commit, though it is the same build. The commit of
  `stable` is the right one ([11](11-quality-and-release.md) section 5.7);
- tokens of the real GitHub and of the real Access. The tests make keys of their own and serve them;
- the limits of processor time and of writes, how long KV takes, the domain, an upload over a real line;
- every step of section 7.

The job `depot` in `.github/workflows/rust.yml` had not run when this was written.

**Tried** in the local runtime: a client finds, checks and downloads a release; a deleted feature
sends its clients back; wrong tokens, digests, sizes and manifests are refused; the page in a browser
without a window, at the width of a desktop and of a phone, with the keyboard alone. To run it:

```sh
npm ci --prefix apps/parties-depot
cargo test -p parties-depot --test local -- --ignored
```

It listens on 127.0.0.1 alone and asks nobody anything. Use this and not `wrangler dev`, which
sends out a question about where the computer is (`cf.json`) when it starts. If you need it,
set `CLOUDFLARE_CF_FETCH_ENABLED=false` first.

## 10. How it is built

`wrangler` calls `apps/parties-depot/build.mjs`. The tool `worker-build` 0.9.0 would
download three programs without comparing them with a checksum. It is not left to do that:

| Program | Where it comes from |
|---|---|
| `wasm-bindgen` 0.2.130 | `cargo install --locked`, whose sources have checksums. Its version has to be the one in `Cargo.lock` |
| `esbuild` | `package-lock.json`, with a checksum: `wrangler` needs it as well |
| `wasm-opt` | Left out (`--no-opt`). The Worker is 1.3 MB instead of 0.8 MB (351 kB instead of 274 kB compressed), of the 64 MB there may be |

The program is built with `--locked`: with what `Cargo.lock` says, or not at all.
Without one of these tools the build stops and says which command installs it. Whoever calls `worker-build` alone gets the
downloads. The packages of npm run no scripts when they are installed (`.npmrc`).

All of what Depot decides is in Rust without a word about Cloudflare, behind the traits of
`src/world.rs`, and is tested like any other crate. `src/cloudflare.rs` is the rest. The rules
of the feed are the ones the client has: names, channels, manifests and the list come from `parties-update`.
