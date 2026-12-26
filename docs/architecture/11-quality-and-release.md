# 11 — Quality, supply chain and release

> Status: Draft — 2026-11-10.

Going public changes who runs the software: strangers will operate servers
exposed to the internet and install clients from a download page. This
document sets the bar for that.

## 1. Gates on every change

| Gate | Tool | Fails the build when |
|---|---|---|
| Limits | `scripts/check-limits.ps1` | A source file over 600 lines or a line over 150 characters; a file that was longer when the limits came grew (`scripts/limits-baseline.txt`) |
| Formatting | `cargo fmt --check` | Any diff |
| Lints | `cargo clippy`, workspace lint table | Any warning; `unsafe` outside the allowed crates; `unwrap`/`expect` on network-derived data in server and protocol crates |
| Dependencies | `cargo deny` | A licence outside the allow-list, a known advisory, a duplicate or banned crate, a non-registry source |
| Tests | `cargo nextest` on Windows, macOS, Linux | Any failure |
| Schema | Breaking-change check on the `.proto` files | A field number is reused or a type changes |
| UI rules | `xtask check-ui` | A component sets font properties directly, or a string is not in a resource file |
| iOS | Build check for device and simulator targets | Does not compile |
| Android | The job `android` of `rust.yml`: clippy for a phone, the release build of the library and of the package, `apps/parties-android/check_apk.py` | A warning; it does not build; the library names a folder of the computer it was built on, a call that logs what is typed is left, or a name that native code looks up is gone. Its tests that need no phone have a job of their own on Windows, `android-tests`. Written 2026-12-25, **not run on GitHub yet** ([20](20-android-client.md), section 6) |
| Docs | Link check on `docs/` | Broken link |

CI runs the whole suite on every platform it can.

On the machine of a developer or an agent the gate is
`scripts/gate.ps1`: limits, formatting and lints of the packages a change
touches, and of the tests only those it adds or alters. The whole suite is
CI's: it takes ten minutes and more, and runs locally only when somebody
wants it to.

### 1.1 Builds that do not start from nothing

- **Locally: sccache.** `cargo install sccache --locked --no-default-features`,
  and in `.cargo/config.toml` of the checkout, which git ignores:

  ```toml
  [build]
  rustc-wrapper = "sccache"

  [target.x86_64-pc-windows-msvc]
  rustflags = ["-Clink-arg=/Brepro"]

  [env]
  SCCACHE_DIR = "<a folder>"
  SCCACHE_CACHE_SIZE = "30G"
  SCCACHE_BASEDIRS = "<home>/.cargo/registry"
  ```

  Every worktree below the checkout finds that file too, so a new build
  directory takes what another one has compiled. The last two parts are
  what makes it work on Windows. Without `/Brepro` each build of a
  procedural macro carries the time it was linked at, and all that uses
  one, lurq among them, misses. With a base directory named, whichever it
  is, sccache leaves the build directory out of the comparison. Measured
  on 2026-12-22, lurq and what it needs in a new directory: 123 to 160 s
  with an empty cache, 28 s from a full one; in a directory of the same path 8 s. `cargo
  clippy` is not cached. Crates that are compiled
  incrementally, which are the members of the workspace in a `dev` build,
  are not cached; `CARGO_INCREMENTAL=0` caches them as well. `sccache
  --show-stats` says what it did.
- **On GitHub: a package.** The compiled dependencies are an artifact of the
  container registry, `ghcr.io/<owner>/parties-rust-deps`, one tag for each
  system and state of `Cargo.lock` and `vendor/` (`.github/scripts/deps-cache.sh`). The
  cache of the actions holds 10 GB for a repository, which the four systems
  outgrow. Only builds of this repository write it; a
  pull request from a fork reads it. The packages of the client are built
  without it (section 5.7): a pull request can write to it.

## 2. Test strategy

| Layer | Scope | Where |
|---|---|---|
| Unit | Pure logic: parsers, permission resolution, jitter and reorder buffers, send controller, rate limiters | In each crate |
| Property | Invariants: permission monotonicity and no-escalation, parser round trips, wrap-safe sequence arithmetic | `proptest` |
| Golden vectors | Wire encodings, signatures, key derivation, permission cases | Checked-in files, reusable by non-Rust clients |
| Fuzz | Everything that parses what a peer, a file or a link says: section 2.1 | `parties-fuzz`: seconds of it in every test run, longer on demand, and under `cargo-fuzz` |
| Integration | In-process server with bot clients: handshake, authorization matrix, visibility, moderation, chat, files | `parties-testkit` |
| Impairment acceptance | Loss, burst loss, delay, jitter, bandwidth caps; voice stays live, video recovers | Ports of `voice_congestion_test` and `video_network_test` |
| Load | Connection counts, large rooms, fan-out throughput, admission under flood: section 9.1 | `parties-load`, on demand |
| Platform | Capture, codecs, GPU interop, device loss, audio devices | Runners with the relevant hardware; tagged so they do not block ordinary changes |
| UI | Screenshot tests from recorded state fixtures; accessibility tree checks | Per platform |
| Release | Manual checklist per platform for what cannot be automated: installers, permissions prompts, update from the previous version | Before each release |

Concurrency-sensitive code (lock-free audio rings, snapshot swaps) gets
model-checked tests where practical, and the few `unsafe` modules run under
Miri or a sanitizer in CI.

### 2.1 What parses foreign input, and what covers it

`crates/parties-fuzz` has a harness per parser: a function over bytes that
panics when a property does not hold. Beyond "no panic" the properties are:
what was accepted survives being encoded and parsed again; a format with one
encoding gives its input back; memory is bounded by the length of the input
(measured by a counting allocator); two readers of one format agree.

| Input | From | Harness |
|---|---|---|
| Variable-length integers, frame lengths | Peer | `varint`, `frame` |
| Requests of a client, and the login | Client, the login unauthenticated | `client_frame`, `client_handshake` |
| Responses, events, the snapshot in frames, pages and pictures in parts | Server | `server_frame`, `server_handshake`, `bulk_answer` |
| Headers and replies of file and picture streams | Peer | `transfer_header` |
| Voice datagrams and keyframe requests | Peer | `datagram` |
| Header of a video frame stream, and the stream as a viewer reads it | Peer | `video_header`, `video_stream` |
| Server query, both ways | Anyone, unauthenticated | `server_query` |
| Names, topics, messages, file names, media types | Peer | `text_rules`, `chat_message`, `download_name` |
| Join codes and `parties://` links | Link, clipboard | `join_link`, `join_code`, `join_code_fields` |
| Keys, fingerprints, password parameters, recovery phrases | Peer, user | `key_texts`, `recovery_phrase` |
| Statements that a server changed its key | Server | `server_statements` |
| Opus packets; the jitter buffer under any order of packets | Peer | `opus_packet`, `voice_stream` |
| Header of an uploaded picture, media type of a file (server and client must agree) | Peer | `picture_header` |
| Pictures the client draws | Peer | `drawn_picture` |
| H.264 and H.265 start codes and filler, AV1 units (our readers) | Peer | `annexb`, `av1_obu` |
| Software decoders: OpenH264 and rav1d behind our wrappers | Peer | `h264_decoder`, `av1_decoder` |
| Sounds from a file | File | `wav` |
| Sealed picture cache, keystore entries | File | `client_files` |
| What a second start hands to the first, command lines from links | Local program | `handover` |
| Addresses in the text of a message, and what the browser may be given | Peer | `message_links` |
| Words of a search: every text a member can send is one, and none takes seconds in a small database | Peer | `chat_search` |
| The manifest of an update, unsigned and behind a good signature; the list of features; the package an installer carries, and the channel that a client, an installer and a disk image say they were made for | Download, and what the release command signs | `update_manifest`, `update_features`, `update_package` |
| `server.toml` with the environment, files and values of `partiesctl`, metrics requests | Operator | `server_config`, `operator_files`, `operator_values`, `metrics_request` |

Not covered, and why:

| Input | Reason |
|---|---|
| Texts on their way to the screen: directions, graphemes, line breaks, fonts | It takes the interface and the fonts of the machine. Random texts go through it in the tests of the interface instead (`crates/parties-ui/tests/hostile_texts.rs`), and pages of the slowest kinds are timed (`hostile_pages.rs`). What joins and parts characters for it is tried with all of them (`composing.rs`) |
| Hardware decoders (NVDEC, AMF, Media Foundation, VideoToolbox) | Code of the driver; a crash there can take the display of the machine with it. For a test machine with nothing else to do |
| QUIC, TLS, certificates | `quinn`, `rustls` and `ring`, which are fuzzed by their projects. `parties-load beyond` sends noise at the port |
| The databases | SQLite, files of our own directory; who can write there can do more |
| Answers of the system: resolver, security keys, clipboard formats | Parsed by the operating system |
| The records of `parties-crash` in the folder `crash-reports` | Written by the client or the server itself into its own folder; who can write there can do more. At most 64 KiB of lines of words and numbers, read into arrays of fixed length. The tests of the parser cut a record at every length and change every byte in four ways |

`av1_decoder` found that `rav1d` 1.1.0 ends the program at a tile it cannot
decode (`crates/parties-fuzz/corpus/av1_decoder/found-tile-error`). Its
authors had repaired that without a release, so `Cargo.toml` takes the
decoder from their repository at a pinned commit until there is one.

```sh
cargo test -p parties-fuzz                    # part of every test run
# a minute for each target; one target with another seed
PARTIES_FUZZ_SECONDS=60 cargo test --release -p parties-fuzz --test seeded -- --nocapture
PARTIES_FUZZ_SECONDS=600 PARTIES_FUZZ_SEED=7 PARTIES_FUZZ_TARGET=join_link cargo test ...
# with coverage feedback: needs a nightly toolchain and cargo-fuzz
cargo +nightly fuzz run client_frame fuzz/corpus/client_frame crates/parties-fuzz/corpus/client_frame
cargo +nightly fuzz run --features client av1_obu fuzz/corpus/av1_obu crates/parties-fuzz/corpus/av1_obu
```

An input that breaks a harness is written to the temporary directory. It goes
into `crates/parties-fuzz/corpus/<target>/found-<what>` together with the fix
and runs in every test run from then on.

## 3. `unsafe` policy

- Forbidden in `parties-proto`, `parties-perm`, `parties-identity`,
  `parties-transport`, `parties-media`, `parties-store`, `parties-core` and
  `parties-server`.
- Allowed in `parties-audio`, `parties-video`, `parties-encdec`, the two
  codec wrappers and the platform shells, only to call operating-system or
  vendor interfaces.
- Allowed in two crates that are not shipped, for one purpose each: the
  counting allocator of `parties-fuzz`, and in `parties-load` the calls that
  ask Windows for the processor time and the memory of the server.
- Each `unsafe` block has a comment stating why it is sound. Each module that
  contains one exposes a safe interface and has a test that exercises it
  under a sanitizer where the platform allows.

## 4. Supply chain

| Control | Detail |
|---|---|
| Pinned toolchain and lockfile | `rust-toolchain.toml` and `Cargo.lock` are committed; updates are deliberate changes |
| Licence allow-list | MIT, Apache-2.0, BSD, ISC, Zlib, Unicode; MPL-2.0 case by case. Copyleft and proprietary licences need an explicit, recorded exception (see D-18) |
| Advisories | `cargo deny` on every change of the dependencies and once a day (`deny.toml`, `.github/workflows/supply-chain.yml`). Written 2026-12-22 and **not run yet**. GitHub runs a daily job for the default branch only, so it begins with the cutover. The lock file of the Android client is checked too, by the same `deny.toml` (since 2026-12-25, not run yet); a schedule against the lockfile of the last release is still to be added when there is one. A crate in `vendor/` is, as far as we know, compared with no advisory: look at those by hand while the copy is here |
| Dependency review | New direct dependencies are justified in the change that adds them; prefer widely used crates; avoid build scripts that download |
| Build provenance | A release of the client and its server is built by a run that is started by hand on a named branch, and goes out after an approval (section 5.7). Still to do: actions are pinned by commit; artifacts carry checksums, a software bill of materials and provenance attestations |
| Licence notices and bill of materials | Made from the crates that are linked, for every package and program: section 5.4. A crate without its licence text fails the tests of `parties-release` |
| Embedded dependency list | Release binaries embed their dependency versions so an installed binary can be audited |
| Reproducibility | The server binary and container image aim to be reproducible from the tag |

## 5. Release artifacts

| Product | Platform | Artifact | Signing |
|---|---|---|---|
| Client | Windows | Per-user installer with auto-start option; today's zip is not enough for a public product | Authenticode, plus the release-key signature on the update manifest |
| Client | macOS | Notarised DMG | Developer ID, hardened runtime, notarisation, update feed signature |
| Client | iOS | App Store / TestFlight build | Apple distribution |
| Server | Linux | `.deb`, `.rpm`, container image, each for x86-64 and arm64 | Checksums. Signatures of the packages and the image are still to do |
| Server | Windows | Zip with the executable, which installs itself as a service | Authenticode |
| `partiesctl` | All server platforms | Shipped with the server | Same |

There is one feed of updates for all systems (section 6; for macOS that is
proposed, decision D-17).

### 5.1 The Windows client

One file, `Parties-<version>-windows-x86_64-setup.exe`
(`apps/parties-setup`): the installer with the client packed inside.

| Property | How |
|---|---|
| Where | `%LOCALAPPDATA%\Programs\Parties`, for one user, without elevation |
| What it registers | A start menu shortcut, the `parties://` scheme, an entry in "Installed apps". Starting with the system is the client's own setting: the installer passes the choice on |
| What is installed | The client, `uninstall.exe`, the icon, `LICENSE.txt` and `THIRD-PARTY-NOTICES.txt` |
| While the client runs | It asks the client to close through the single-instance pipe and waits. It never ends a process; a client in a call refuses, and the installer says so |
| Interrupted | Every new file is first written next to its place and checked. Then each takes its place in one step of the file system, the client itself last, so that at any moment either the old or the new client is there whole. Running the installer again finishes what was interrupted |
| Removal | `uninstall.exe`, from "Installed apps". It removes what was installed. The user's data (identity, parties, settings) stays unless the user says otherwise |
| Without a window | `--silent`; `--update` starts the client again as well; `--log <file>`; `--allow-older` puts an older version in the place of a newer one, which is refused otherwise: a client passes it whose user goes into a feature or out of one (section 6). The exit code says what happened: 0 done, 1 failed, 2 wrong command line, 3 the client still runs, 4 a newer version is installed, 5 cancelled |

### 5.2 Making a release

**A release is started by hand on GitHub** and does the rest by itself, but for one click: section 5.7 has
what it does, and what has to be set up once. It is **one release for the client and the server**: one version, one
tag `v<version>`, one page, one approval.

1. **Press the button.** On the page of the repository: Actions → "Release" → "Run workflow". Leave the branch at `main`
   and type:

   | Field | What to type |
   |---|---|
   | Version | One that is higher than the last on that channel: `2.1.0`, or a test version, `2.1.0-beta.1`. No number above 65535: Windows takes none. Android has a number up to `20.99.99`, and for a test version that is `alpha`, `beta`, `rc` or the name of a feature, and behind a dot a count from 1 to 999, which only the first three may go without; another version is released for the other systems as always, and only its package for Android cannot be built ([20](20-android-client.md), section 6). Nothing is changed in the repository for it |
   | Channel | `beta` is filled in. `stable` has to be typed. Any other name is a feature |
   | Percent | Empty for everybody, or a number such as `10` |

2. **Approve.** When everything is built, the client for each system, the packages of the server and both of its
   images, the run asks for approval (`publish`), and its page shows what it will do, with the digests. The packages
   are its artifacts `handover-packages` and `handover-server-packages`: try them, and approve. If anything could
   not be built, the server included, it does not ask, and nothing goes out.

   Then all of it goes out: the packages of the client and the manifests into Depot, and right after that, beside each
   other, the page "Releases" with every file, and the image into the registry. A feature goes into Depot alone: it has
   no server and no page. The run makes the tag `v<version>` itself, with the page, on the commit it was started on.
3. **Once, the first time: make the image public.** GitHub keeps a new image private, and the job `server-image` ends
   red with what to do. Section 5.3 has the clicks. Everything else is out by then.

| To | Do |
|---|---|
| Offer it to more users | The same again, with the same version and channel and a larger percentage. Nothing is built |
| Take it back | The same with `0`. Clients that have it already keep it: a mistake is corrected with a higher version. The page "Releases" and the image are not touched: delete them by hand if nobody is to find them |
| Go on after a failure | "Re-run failed jobs" on the page of the run. A new run with the same version and channel does as well as long as nothing is out. When the client is in Depot already, only "Re-run failed jobs" still brings the page and the image: a new run and "Re-run all jobs" do not. That works too when the percentage was changed by a new run meanwhile, and the new percentage stays. It does not once the version was taken back, or a higher one is out on one of its channels: finish the red run before you release the next version. What is out is never replaced, and what another run published or took back meanwhile is not undone: the run ends and says what is out now |
| Correct what could not be built | As long as nothing of the version is out: a new run on the corrected `main`, with the same version. Otherwise the next number |

A version goes to one place first. What is out on `beta` cannot be typed for `stable` later: that is another
build, with a number of its own.

**Which channels.** A release for everybody goes to `stable` and `beta`, a test
version (`2.1.0-beta.1`) to `beta` alone: `stable` takes none. Any other name is a
**feature**: a build of something new for whoever wants to try it, in a channel of its
own. A name of a feature has 1 to 32 of the letters `a` to `z`, digits and hyphens,
begins and ends with a letter or a digit, and is not one of the words the feed needs
itself (`crates/parties-update/src/channel.rs`). A client is **made** for a channel,
`stable` if none is named: it is what a user follows who never chose. So the client of a
feature is built for that feature and goes there alone. `stable` and `beta` are one
client, and a build for either goes to both.

**A package says what its client was made for.** The client has it in its executable as it is
compiled, and whoever packs it reads it there and writes it on the package: into the list of files
inside the Windows installer, and into the identifier in the signature of the disk image
(`org.parties.client.image.<channel>`), because what is in an image can be read on a Mac alone. The
workflow builds for the channel that was typed. `manifest` and `verify` read it on every system, and
refuse a package on a channel it was not made for. Without that, a build whose channel was forgotten
would be offered to everybody on the feature again after every restart, and the build of a feature
on `beta` would take whoever never chose into the feature. A client without an updater is refused
everywhere (`crates/parties-update/src/made_for.rs`).

**What the workflow does, by hand.** For a feed on another server, or to try it. The command is
`apps/parties-release`; `--help` lists everything. Depot itself takes packages from the workflow alone.

1. Put the version into the workspace, on every machine that builds:
   `python .github/scripts/set_version.py 2.0.1`. It changes the `version` in `Cargo.toml` and the ones of
   our crates in `Cargo.lock`, the same two of the Android client, and the version and its number in the `build.gradle` of that
   client. It is not committed.
2. On the Windows build machine, which never sees the release key:

   ```powershell
   cargo run --release -p parties-release -- windows --out dist --feed https://<host>/<folder> --key <public key>
   ```

   A client of `beta` or of a feature gets `--channel <name>` as well.
   It puts the installer into `dist`, and beside it the bills of materials
   of the client and of the installer (`*.cdx.json`), to publish with it.
   Without `--sign-with` nothing is signed (see "Authenticode" below).

3. On a Mac of each kind there is a client for, which never sees the release
   key either: build the client with the settings of its updater, and make the
   disk image (section 5.6).

   ```sh
   PARTIES_UPDATE_FEED=https://<host>/<folder> PARTIES_UPDATE_KEY=<public key> \
     MACOSX_DEPLOYMENT_TARGET=13.0 cargo build --release --locked -p parties-desktop
   cargo run --release -p parties-release -- macos-image --binary target/release/parties --out dist
   ```

   `MACOSX_DEPLOYMENT_TARGET` is the oldest macOS the `Info.plist` names;
   without it the C code in the client is compiled for the macOS of the build
   machine. The feed and the key are the ones of step 2, and so is the channel,
   which is `PARTIES_UPDATE_CHANNEL` here. `PARTIES_UPDATE_PUBLISHER`,
   the identifier of the developer team (`AB12CD34EF`), goes with them once
   the image is signed with `--sign-with`: a client built with it takes no
   update without that signature, on the image and on the bundle in it.

   The four are read when the client is **built**, and `macos-image` cannot add
   them. The build fails when one of them is wrong, or when the feed or the key
   is missing (`apps/parties-desktop/build.rs`). Without any of them it makes a client
   without an updater, whose interface does not say so. Before it signs
   anything, `macos-image` prints which channel the client was made for, or a
   warning that it has no updater: it makes that image too, and `manifest`
   refuses it. It also asks the client for its version
   (`--version`) and refuses one of another version than the workspace, which
   users would be offered again and again. A client for the other kind of Mac
   may not run there; the command then says that it did not check.

4. Where the release key is, sign the manifests. The program and the
   installer are all this needs, not the sources. `--data` is the number the
   client of the release prints with `parties --data-version`: the version of
   the user's data it can open. The packages of all systems are signed
   **together**: a manifest replaces the one before it, and a system that is
   not named in it gets no update. They have to be of one version, and each
   has the name its command gave it.

   ```powershell
   parties-release manifest --secret E:\parties-release.key --channel stable --channel beta --data 1 --rollout 10 --out feed dist\Parties-2.0.1-windows-x86_64-setup.exe dist\Parties-2.0.1-macos-arm64.dmg
   ```

5. Check the folder, then put it on the server: the packages first, the
   manifests last.

   ```powershell
   parties-release verify --key <public key> feed
   ```

   Besides what a client checks, it looks whether each package was made for the
   channel it is on.

6. Offer it to more users by signing again with a larger `--rollout`.
   `--rollout 0` stops offering it, and so does `parties-release take-back`, which
   needs the manifests alone and no packages. Whatever got out can be stopped,
   also a package that was not made for the channel it is on: with 0 the command
   does not look at that, and says so. `verify` still refuses such a feed.

A manifest carries the time it was signed, from the clock of the machine
that signs, and a client refuses one that is older than another it has seen.
So the clock has to be right: a manifest dated in the future makes clients
refuse every later one until that date. Sign into the folder of the last
release (`--out`): the command then refuses to go back in time. `verify`
prints the dates.

**Where the feed is.** `https://depot.parties.app/client`, served by Depot
([17](17-depot.md), decision D-41); deployed on 2026-12-23, with `2.0.0-beta.1` in it since that day. That is the value of
`PARTIES_UPDATE_FEED` and `--feed`. For a client it is a folder of plain files on an HTTPS server
that answers without redirects, so any such server can hold one. A channel is a folder in it, with its manifest and its packages:

```text
<feed>/features
<feed>/stable/manifest
<feed>/stable/Parties-2.0.1-windows-x86_64-setup.exe
<feed>/stable/Parties-2.0.1-macos-arm64.dmg
<feed>/beta/manifest
<feed>/beta/...
<feed>/video/manifest
<feed>/video/Parties-2.1.0-video.3-windows-x86_64-setup.exe
```

`features` lists what the dialog "Features" of the client offers (section 6).
`parties-release` does not write it: Depot makes it from the manifests, and another
server would have to. A feed without features has a list with its first line alone; when the
file is not there, the dialog says that the features could not be loaded.

A feature is ended by answering **410** for its manifest. 404 does not end one. Depot
does that for a feature that was deleted on its page.

Serve the manifests with a short cache lifetime. Keep a package for as long
as a manifest names it, and never replace one under the same name.

**Authenticode.** Windows warns whoever starts a downloaded installer
without a signature. The certificate exists: the releases of 1.x are signed
with it, by a service that takes an executable over HTTPS and returns it
signed. The workflow of section 5.7 has the client and the server of 2.0 signed by the same service. By
hand, `--sign-with <program>` names a script that signs the file it is
called with, for the client, the uninstaller and the installer.
`--publisher <name>` makes the client expect that name of
every later update: a client built with it cannot be updated by an installer
without a signature, or with a certificate in another name. After every
signature, by hand and in the workflow, Windows has to find it valid, with a
time stamp and in that name; both ask through
`apps/parties-release/res/signer.ps1`.

**In two stages.** `windows-programs` builds the client and the uninstaller
into a folder, `windows-installer` packs what lies there, signed by then, into
the installer. `windows` is the two with the signatures in between, on one
machine. They are apart for the workflow, where whatever compiles may not see
the credentials of the signing service.

**Not done yet:** the client has no "About" page, so the notices are reached
in its folder only.

### 5.3 Server packages

The server is a part of the release (section 5.2). When `client-packages.yml` (section 5.7) builds a version for
`stable` or `beta`, it calls `.github/workflows/server-packages.yml`, which makes and tries everything below and
publishes nothing. The release waits for all of it: a server that cannot be built stops the client too, before
anybody is asked to approve. A feature has no server. Offering a version to more users and taking one back do not
touch the server: one that is bad is followed by a higher version, or deleted by hand.

A push to `main` that changes how the packages are made runs the same file
as a trial: with the made-up version 0.0.0-beta.1, without a secret, without a signature. A tag starts
nothing.

A pull request does not build the image. The image is built from the folders that
`packaging/server/Dockerfile.dockerignore` lets in, and a test of the ordinary suite
(`apps/parties-release/tests/server_image.rs`) fails when cargo needs one that is left out: a crate of the workspace,
of `vendor/`, or of any `path` in their manifests.

**State 2026-12-23: ran whole on GitHub, as a trial** (run 51328702043, green): the packages for Linux on both
processors, the `.deb` under systemd, the `.rpm` in Fedora, both images, and the zip for Windows without a signature.
Not seen yet: the signing of its programs, writing into the registry of images, and the call by a release.

| Job of `server-packages.yml` | What it does |
|---|---|
| `version` | Tries the scripts that publish. The tag was looked at by the release before |
| `linux` | On x86-64 and arm64, in a Debian 12 container (the oldest glibc the packages are for): tests, builds, the licence notices and bills of materials (section 5.4), `cargo-deb` and `cargo-generate-rpm` (pinned; their metadata is in `apps/parties-serverd/Cargo.toml`) |
| `debian-package` | Installs the `.deb` on a machine with systemd, looks that a test version sorts below its version, runs the server under its unit, manages it with `partiesctl --local`, runs the offline commands as `root`, installs again, removes, purges |
| `fedora-package` | The same look at the version, then installs and removes the `.rpm` for x86-64 in a Fedora container, without systemd. The one for arm64 is not tried |
| `container` | On x86-64 and arm64: builds the image into a file, loads that file, runs it read-only and without capabilities until its health check passes, stops it, and hands over the same file |
| `windows-programs` | Tests and builds with the C runtime linked in (no Visual C++ redistributable is needed) |
| `windows-programs-signed` | For a release: has both programs signed (`sign-windows.ps1`), as the client's are. The one job with a secret that opens anything; it compiles nothing and starts nothing |
| `windows` | Makes the zip, looks at the signatures of the two programs in it, starts them |
| `packages` | Compares all with the digests of the jobs that made it, and puts it into one artifact |

Two jobs of `client-packages.yml` bring it out, right after `publish` and beside each other: `github` puts the
packages, the bills of materials and one `SHA256SUMS` for all files onto the page "Releases", together with those of the
client, and `server-image` puts the image into the registry, `ghcr.io/parties-app/parties-server`
(`server_image.py`). They are not in the environment `release` and have nothing of the release key. They are in the
file of the caller because a called workflow gets no permission that its caller does not give to all of it.

The server is not in Depot, because it does not update itself; the path `/server` there stays reserved.

**The version in the packages.** The files are named `parties-server-<version>-linux-x86_64.deb` and so on, because
GitHub changes the name of a file with a `~` in it. Inside, the hyphen of a test version is a `~`, which both package
managers sort below the end: `2.0.0~beta.1` is older than `2.0.0`. The workflow writes that itself.
`cargo-deb` does it only when the test version has a letter and a digit, so `2.0.0-rc` would count as
newer than `2.0.0`, and `cargo-generate-rpm` refuses the hyphen and makes no package.

**The tags of the image.**

| Tag | What it is |
|---|---|
| `<version>` | What was built, for both processors. With another content it is refused |
| `beta` | The highest version of all, `stable` ones too |
| `latest` | The highest version that was typed for `stable`. Before the first one there is none |

A version for `beta` that is no test version never becomes `latest`: the image says in an annotation
which channel it was for. An older version whose job is tried again takes neither tag from a newer
one. The job has a concurrency group of its own for that, with a queue, so that two releases do not
look at the same moment and neither is thrown out. What is pushed is the file that was tried, byte for byte.

**The first push.** GitHub makes the package by itself and keeps it **private**, also when the repository is public.
The job then has published everything, looks whether somebody without an account gets it, and ends red with what to do.
Once, by the owner:

1. On the page of the organisation: Packages → `parties-server` → Package settings → Danger Zone →
   Change visibility → Public. This cannot be taken back. If Public cannot be chosen: Settings of
   the organisation → Packages → Package Creation → Public, and again.
2. On the page of the run: "Re-run failed jobs". Nothing is pushed again, and it ends green.

If the job says instead that it may not write, a package of that name belongs to something else: Package
settings → Manage Actions access → Add repository, with the role Write.

**Trying again.** "Re-run failed jobs" finishes what was begun, for as long as the artifacts are there, 30 days. What
is published is not changed. When the client is in Depot, a **new run** of the same version does not build and so has
no server: it brings neither the page nor the image, and does not take the way to them from the run that built the
version (section 5.7). A new run that offers a version to more users waits until the run
that made it is over, its image included. Taking back does not wait. The image needs no tag of the repository.

Every package carries `LICENSE` (the `.deb` as its `copyright` file) and
`THIRD-PARTY-NOTICES.txt`; the bills of materials are among the results, in
the checksums too. The container image has one library of Debian beside the
programs where `partiesctl` is linked to it, which is so on arm64 and not on x86-64: `libasound`, under the
LGPL 2.1. Its notice, the licence and the address of its source package are in `/usr/share/doc/libasound2`.

Still missing from the table above: a signature of the packages for Linux and of the image. The actions are named
by version as in the other workflows, not pinned by commit as section 4 asks.

| Tried on 2026-12-23 | With what |
|---|---|
| `server_image.py`: the first beta, a stable version over a beta, an older one after a newer one, the same again, a version that is there with other content, uploads that fail, a token that ran out, a private package, a package of somebody else, a file that is another image or is not whole | On Windows, with a stand-in for the registry and made-up images (`test_server_image.py`) |
| The requests that read (a token for anybody, tags over several pages, a manifest, whether a layer is there) | Once, with the registry of GitHub itself and a public image of somebody else |
| The version and the name in both packages, for `2.0.0-beta.1`, `2.0.0-rc` and `2.0.0` | On Windows, once, with the pinned versions of both tools, our metadata and stand-ins for the programs. That `dpkg` and `rpm` sort them so was looked at by the two jobs above, for the version of the trial |
| All jobs of `server-packages.yml` but `windows-programs-signed`, which a trial leaves out | On GitHub, once, as a trial |
| Not tried | The call of one workflow by the other, the signing service for these programs, writing into the registry, the queue |

### 5.4 Licence notices and bills of materials

```sh
cargo run -p parties-release -- licences <client|server|android> --out <folder> [--target <triple>]
```

writes `THIRD-PARTY-NOTICES.txt` for the package and
`<program>-<version>-<target>.cdx.json` for each program in it, a software
bill of materials in the form of CycloneDX 1.6. The command `windows` does it
by itself, before it builds; the workflow and the `Dockerfile` of the server
call it. It needs cargo, the sources cargo has, and nothing else; for Android
also the NDK and what Gradle wrote.

| Question | Answer |
|---|---|
| Which crates | What `cargo tree` says is linked into the programs of the package, for the target, with the features of that build. Not what only a test, a build script or a macro needs. `cargo metadata` alone would name more, because it puts the features of the whole workspace together |
| Which texts | Every licence, copyright, notice and patent file in the sources of the crate, those of C code it compiles in included; without its tests and examples, and without the GPL where a permissive licence is offered beside it. A text that several share stands once |
| When a text is missing | The text is recognised, not the name of its file. When the texts of a crate do not cover the licence it declares, the command fails and names the crate |
| What helps then | The table `WITHOUT_TEXT` in `apps/parties-release/src/licences/known.rs`: the standard text of one of the declared licences, with the copyright line of the project's repository, or its authors where it has none. An entry that is no longer needed fails too |
| What no crate declares | The table `WORKS` beside it: SQLite, OpenH264, Opus, BoringSSL, the code that was translated to Rust, the vendor headers, the fonts, the icons, the word list, the sounds. **Whoever adds a crate or a file that brings in something of others adds a line there**: nothing finds it out |
| A crate with a correction of ours (`vendor/`) | The bill gives it a name of ours, `parties:swash@0.2.10`, and names the package of the registry it was made from as its ancestor (`pedigree`): it is not that package, but what is known of that one may hold for it |
| The standard library of Rust | From the statement that comes with the toolchain (`COPYRIGHT-library.html`), which covers it on every system |
| The same twice | No time, no serial number, everything sorted: the same lockfile and toolchain give the same bytes |

**The package for Android** has more in it than crates (since 2026-12-26):

| Question | Answer |
|---|---|
| Its crates | From the workspace `apps/parties-android` and its own lock file. Our own crates are the ones below `crates/` and `apps/`; any other folder of the repository is a corrected copy and must have its text |
| Its Java libraries | The task `:app:javaLibraries` of Gradle (`host/app/licences.gradle`) writes what Gradle itself resolved for the release, with the licence of each POM or of its parent, and every licence file inside the archive. A table kept by hand would have to be compared with that on every build all the same. A library whose POM names no licence, or one that is not in `licences/java.rs`, fails with its name. The POMs come from the network once, as the libraries do |
| What is inside of them | The table `READ` in `licences/java.rs`: what somebody read in the repository of a library and no archive says. For Kotlin's standard library three works its code was made from (GWT, Guava, Boost), and the notices of Kotlin and of its coroutines. Each entry names the version it was read in, and fails with any other, so a newer Kotlin makes somebody look again |
| What is of the NDK | libc++, libc++abi, libunwind and compiler-rt, and the start-up code and headers of the C library: the `NOTICE` of the compiler and the one of its sysroot, both whole. Neither says which of its texts belongs to which file. The second is mostly about the C library that is on the phone and not in the package: 472 KB, a third of the notices |
| Who makes them | The release build itself: Gradle calls the command and puts `THIRD-PARTY-NOTICES.txt`, `licences.json` and our `LICENSE.txt` into the assets. Without them there is no release package; a debug package has none. The bill of materials stays in `app/build/licences` |
| `licences.json` | For a page of the client, in the products for phones alone: `own` (our licence), `parts` (`name`, `version`, `part_of`, `licence`, `authors`, `source`, `texts`) and `texts`, each once. The numbers in `texts` of a part are places in that list, from 0; in the text file they begin with 1. The rest is the same, from the same data |

The tests of `parties-release` make the files of every package and check
them, the structure of the bills of materials included, so a change of the
dependencies that lacks a text fails there and not in a release. For Android they
check the crates like that, with a Java library and an NDK that are made up: the
computers they run on have neither.

### 5.5 What Windows shows about an executable

`parties.exe`, `parties-setup.exe` (also as `uninstall.exe`),
`parties-server.exe` and `partiesctl.exe` have a version resource: product,
description, version of the workspace, the copyright line of `LICENSE`,
original file name. The client and its installer have the icon
`apps/parties-setup/res/parties.ico`. The build scripts put them in through
`crates/parties-resources-build`, which writes the compiled resource file
itself, so no resource compiler is needed. The test `resources` of each
program reads the built executable back.

This icon and `apps/parties-release/res/AppIcon.icns` of macOS are the mark
of the title bar: `confetti` of Phosphor Icons (MIT, named in the notices of
section 5.4) on the accent of the light Night. `packaging/icons/make.py`
makes both files from the drawings next to it, and the pictures of the tray
(`apps/parties-desktop/res/tray`). Up to 20 pixels it takes the simplified
one; the tray has drawings of its own for 20 and 24 pixels. For Android it
writes the path of the mark and the accent, of which the phone makes the icon.

### 5.6 The macOS client

Before a build on a Mac, run `sh packaging/macos/patch-lurq.sh` once. In lurq
0.85.0 a window that another one covers (or that is closed to the menu bar)
used a whole core: the frame nobody could see was asked for again without
end. The same lines are in 0.88.0, which the script now mends; it was not
measured again there. Measured on an Apple
M5 on 2026-12-22 with the window behind another: 98 % of a core before, 0 to
5 % after. A stream in a window of its own took a whole core as well, and
takes 14 % now. The script says what it changes; it goes with the lurq that has
all of it by itself.

`parties-release macos-app --binary <FILE> --out <DIR>` puts a built client
into `Parties.app` with its `Info.plist` and icon
(`apps/parties-release/res`) and signs it with the hardened runtime and two
entitlements, the microphone and the camera. The identifier is the one of
the 1.x client, `org.parties.client`. The licence and the notices for the
kind of Mac the executable is for are in its resources. Without
`--sign-with <IDENTITY>` the signature is an ad hoc one, for the machine it is
made on: enough to try the client, and no release.

`parties-release macos-image` takes the same and makes the disk image people
download, `Parties-<version>-macos-<arm64|x86_64>.dmg`, with the bundle beside
a link to the Applications folder, and the bill of materials next to it. The
same file is the package of the update feed, so that one signature and one
notarisation serve both. When something of the system holds the new image
(`hdiutil` ends with "Resource busy", as it did at GitHub on 2026-12-24), it is
tried again up to five times within a minute. The image of the
client was 19 MB (2026-12-22). With an identity it is signed as well, and with
`--notarise-with <PROFILE>` Apple looks at it and its ticket is stapled to it.
The profile is made once with `xcrun notarytool store-credentials`, so no
password is on a command line. `--keychain <FILE>` names the keychain with the
profile when it is not the usual one, and `--do-not-start` leaves out the
question for the version, for a machine where the client must not run beside the
key (section 5.7). The certificate, a Developer ID, and the
credentials for the notarisation exist as secrets of the repository: the
releases of 1.x are signed and notarised with them, and the workflow of section
5.7 uses the same ones. `2.0.0-beta.1` was signed and notarised with them on 2026-12-23. Without
an identity the image has an ad hoc signature, for the sake of the channel in it. How
such a client updates itself is in section 6.1.

### 5.7 The release workflow

`.github/workflows/client-packages.yml`, with the name "Release", makes a release of the client and the server:
section 5.2 says how it is used. It is started by hand and in no other way. The packages of the client go into Depot,
from where every client updates itself; every file of both goes onto the page "Releases" of the repository, for people
who find the project there, and the image of the server into the registry (section 5.3). No client looks at the page,
and nothing an updater reads is there: decision D-41.

**The file keeps this name,** though it releases more than the client. Depot takes a release from the workflow in this
file alone (`GITHUB_WORKFLOW` in its `wrangler.toml`), and the button hangs on the file of the same name on `main`.

**State 2026-12-23: run once, and `2.0.0-beta.1` came out of it on `beta`,** the client alone, under the tag
`client-v2.0.0-beta.1` that a release had then; its page stays as it is. It was made with the real certificates, the
signing service, Apple, Depot and the page "Releases". What was fetched from Depot afterwards was good for
`parties-release verify`, and Windows took the signature of the installer. It needed four tries:

1. GitHub found no Mac with Apple silicon for one job in 15 minutes and cancelled it.
2. The secret `PARTIES_RELEASE_KEY` did not have the whole file of the key. The packages were in Depot by then, and
   no manifest offered them. The log said so and the page of the run did not; since then `sign-release.sh` says it there.
3. GitHub refused the tag, as expected (below). It was pushed by hand.
4. The page "Releases" was made.

Not seen yet: a release on `stable` or for a feature, another share of the users, a taking back, a client that updates
itself from Depot, and the server and the client as one release, which is newer than that run. What was tried before
is below.

| Job | What it does | Compiles | Secrets and permissions |
|---|---|---|---|
| `version` | Refuses wrong variables and another branch (`client-release.sh`). Builds the release command, which judges what was typed by the manifests that are out and says whether to build (`depot.py plan`). For a version that is built for `stable` or `beta` it looks at the tag (`github_release.py look`). Tries the scripts of the later jobs | the release command | none |
| `windows-programs` | Builds the client and the uninstaller (`parties-release windows-programs`) and asks the client for its version and its data | yes | none |
| `windows-programs-signed` | Has both signed (`sign-windows.ps1`) | no | the signing service |
| `windows-installer` | Looks at both signatures again and builds the installer around them; `parties-release windows-installer` | yes | none |
| `windows` | Has the installer signed, adds the checksums | no | the signing service |
| `macos-client` | On a Mac of each kind: builds the client and asks it the same | yes | none |
| `symbols` | Beside everything else: uploads the debug files for the crash reports (section 5.8). Nothing waits for it, and it fails nothing | no | the token for Sentry |
| `macos-release-command` | On a Mac of each kind: builds `parties-release` and nothing else | yes | none |
| `macos` | `parties-release macos-image --do-not-start`: packs, signs, has Apple look at it; then asks whether the signature, the notarisation and the ticket are good (`check-mac-image.sh`) | no | the certificate, then the credentials for Apple |
| `server` | Beside the client: calls `server-packages.yml` for a version that is built for `stable` or `beta` (section 5.3) | yes, but not in the job that signs | the signing service, in one job |
| `packages` | Compares the packages with the digests of the jobs that made them, and the versions of the data (`gather-packages.sh`). For a version that is out it fetches them from Depot instead (`depot.py fetch`). For `stable` and `beta` it waits for the server too, compares its packages and both images, and looks whether every package of both is there (`github_release.py check`). Writes on the page of the run what there is to agree to | no | none |
| `publish` | **Waits for the approval**, which nobody is asked for before `packages` is done. A second look at the tag, packages of the client to Depot, a second look at what is out (`depot.py look-again`), the signature, the manifests, reading back | no | `id-token: write`, and the release key in the one step that signs (`sign-release.sh`) |
| `github` | After `publish`: the release on GitHub, with every file of client and server (`github_release.py`) | no | `contents: write` |
| `server-image` | After `publish`, beside `github`: the image into the registry (`server_image.py`) | no | `packages: write` |

The scripts are in `.github/scripts`. What a run does depends on what was typed:

| | `server` | `packages` | `publish` | `github`, `server-image` |
|---|---|---|---|---|
| A new version for `stable` or `beta` | yes | once client and server are built | after the approval | yes |
| A new version of a feature | left out | once the client is built | after the approval | left out |
| A version that is out | left out | fetches the client from Depot | after the approval | left out |
| One that is out, and 0 | left out | left out: `version` writes what there is to agree to | after the approval | left out |

When a job of the first three columns fails or is cancelled, everything to its right is left out, and "Re-run failed
jobs" goes on from there.

**The version** is in no commit. The repository says 0.0.0, and each job that builds puts the typed
one into `Cargo.toml` and `Cargo.lock` after its checkout (`set_version.py`), and into those and the
`build.gradle` of the Android client, which no job of a release builds yet. Everything else stays
as the commit has it: `--locked` goes on to refuse a lock file that does not fit.

**The channel** is compiled into the client, from what was typed and after it was judged. A package
that was made for another channel than the one it is signed for is refused by the release command,
so a feature cannot go out as `stable` build.

**Signing and publishing are one job.** Two were considered, so that the key and the token for Depot
are never in one place. But whoever has the key can publish anything without a token, and the token
without the key publishes nothing: to part them protects nobody, needs a second approval, and leaves
a signed manifest among the artifacts, which anybody with an account may download and bring to Depot before
its time. What can write into the repository is in a job of its own, which has neither. The key goes to
the command through a pipe: it is on no command line and in no file.

**Between the first look and the publication** days may pass, and other runs. So `version` hands
over the digest of the manifest that is out on each channel, or that there is none, or that the
feature was deleted, and `publish` looks again right before it signs. A channel has to be as it was,
or to offer exactly what this run was to publish: this version, this share, these packages. That is
what a try leaves that ended between two channels, and it is finished. The channels have to be the
same as well: a taking back that was planned for `stable` alone ends when the version has reached
`beta` since. Anything else ends the run, which says what is out now, but for one case (below). So a red run that is tried
again does not bring back what was taken back since, nor a feature that was deleted: Depot answers
410 for that one and 404 for one that never was, and the run keeps the two apart. A taking back does
not wait for a run of the same version that nobody has agreed to: it has a concurrency group of its
own. A run that is stopped by this look has brought its packages already. They stay in Depot and are
offered to nobody; a later build of the same version takes their place.

**Another share, meanwhile.** A run is red after its manifests are out, because the look back took too long, and the
owner offers the version to more users with a new run. That one builds nothing, so the page "Releases" and the image
can come from the red run alone. When that is tried again and finds this version with the packages it built on every one of
its channels, and on one at least offered to another share than its own, it signs nothing, leaves the shares as they
are, says so, and goes on to the page and the image. If the version is still missing on one of the two channels, the red
run ends as with any other change: finish the new one first. A version that was taken back, a higher one on one of the channels, or other packages end
it for good, and then the version stays without a page and an image. A run that was started for its share alone, and so built
nothing, ends too when the share is another one now.

**What is left of that.** Right before each manifest is brought, the job looks once more. Between
that look and the arrival of the manifest lies about a second (estimated, not measured). What
another run publishes in it is lost only if that one signed before this one did: Depot refuses a
manifest that is older than the one it has. Looking goes through the cache like everything else. If
Depot could not empty it after a publication, which it says, the look may show the state before for
up to 15 minutes, and a run that is tried again just then could undo a taking back, a deletion or a changed share.
And a run that began when the name of its feature was a deleted one already cannot tell a second
deletion from the first: when it is tried again after that, the feature comes back.

**Reading back.** Depot empties its cache after a publication, and says so when it could not; then
an old manifest may stay for 15 minutes. So the step asks until the manifest that is served is the
signed one, byte for byte, and for 17 minutes at the most. Then it downloads every package and
checks all of it as a client does (`parties-release verify`). If the old manifest is still there
after that time, the job fails and says so: it is published then, but nobody has seen that clients
get it. If another run has published since, it ends at once and says what is out now.

**Which commit.** The page is made by the run that built the version, so the tag is on the commit of that run. For a
version that is out, the page of the run names the commit Depot has for it. When a run from a later commit finishes a
`stable` release that ended half way, Depot names the later commit for `beta`, on `/admin` and in `releases.json`. The
one of `stable` is right, because a version goes there first, and it is the one that is taken.

**The release on GitHub.** `stable` makes a release that becomes the latest one, `beta` a
pre-release, which never does. The job may be tried again long after its version went out, so it
asks Depot first (`depot.py offered`). A version that was taken back gets no page, and the run says
so; Depot knows that of the last 30 releases of a channel. One that is not the highest any more, in Depot or on the page, gets its page and does not become
the latest. The tag is `v<version>` on the commit that was built, and the name "Parties <version>". It has the packages
of the client and the server, the bills of materials, one `SHA256SUMS`, and a text that says which file is for which
computer, how the image is fetched, and that version 1 does not update to version 2 by itself. When a package of either
is missing, nothing is written. It is a draft until every file is there, and
what is published is never changed. **The first `stable` release ends the updates of 1.x**, because
these clients ask GitHub for the latest release and find nothing for them in it: they look for a file whose name
begins with `parties-client-windows`. (Decision D-37.)

**The run makes the tag, and GitHub lets it do so on `main` alone.** By its documentation the token of a run may
not make a tag or a release on a commit whose files under `.github/workflows` are not the ones of
the default branch, and it answers 403 or 404 without a reason; the first release, from another branch, got 403. Depot
takes releases from `main` only. The first job looks at the tag:

| The tag `v<version>` | The run is on `main` | On another branch |
|---|---|---|
| is not there | The run makes it, with the page | Refused, with the two commands that make and push it |
| is on this commit | It is used | It is used |
| is on another commit | Refused: type a higher version | The same |

`publish` looks once more, before anything goes to Depot, because days may pass until the approval: were the tag moved
meanwhile, the client and the image would go out and the page would be refused. That look reads the tags as anybody
may, with no permission and before the step that has the key. A tag that is moved in the minutes after it still leads
there.

GitHub may still refuse it later to a run on `main`, when the workflows there changed since the run began. Then the job
`github` fails with the same two commands, the version is out in Depot, and "Re-run failed jobs" does the rest.

#### Setting it up

Once, by hand, by the owner of the repository, in this order. What is done at Cloudflare is written
out in the [document of Depot][depot] section 7, in the repository of Depot.

1. **The release key.** On your own computer, onto a medium that is kept offline:

   ```powershell
   cargo run --release -p parties-release -- keygen E:\parties-release.key
   ```

   It prints the public half, 64 digits, which is no secret. Make a second copy of the file. If both
   are lost, and the secret of step 4 with them, no client can be updated any more.

2. **Depot, before it is deployed:** the bucket, the namespace, the door to `/admin`, the settings,
   `RELEASE_KEY` with the 64 digits among them, and the token its workflow deploys with. The
   [document of Depot][depot] section 7, steps 1 to 4.

3. **Depot is deployed,** by the button "Run workflow" of its own workflow, and answers as it should.
   The same section, steps 5 and 6.

4. **The environment.** Settings → Environments → New environment: `release`, with exactly this
   name. Make it before the first run: GitHub makes one that is missing by itself, and that one lets
   everybody through.

   | Setting | Value |
   |---|---|
   | Required reviewers | You. Leave "Prevent self-review" off: you approve what you started yourself |
   | Allow administrators to bypass configured protection rules | Off |
   | Deployment branches and tags | "Selected branches and tags": `main` |
   | Environment secrets | `PARTIES_RELEASE_KEY`: the whole text of the file of step 1, both lines |

   The secret belongs to the environment and not to the repository: only there it waits for the
   approval. The repository has to stay public for that: on every plan below GitHub Enterprise,
   required reviewers are only there for public repositories.

5. **The variables.** Settings → Secrets and variables → Actions → Variables → New repository variable:

   | Variable | Value |
   |---|---|
   | `PARTIES_UPDATE_FEED` | `https://depot.parties.app/client` |
   | `PARTIES_UPDATE_KEY` | The 64 digits of step 1. The same as `RELEASE_KEY` of Depot |
   | `PARTIES_WINDOWS_PUBLISHER` | The name in the certificate for Windows, as Windows shows it and not the whole subject |
   | `PARTIES_MAC_PUBLISHER` | The identifier of the developer team, ten capital letters and digits. The same as the secret `MACOS_TEAM_ID` |

   All four are needed: without one, or with one that has another form, nothing is built.

6. **The secrets for signing** are the ones of 1.x and are there: `HOME_CODE_SIGN_URL`,
   `HOME_CODE_SIGN_TOKEN`, `HOME_CF_ACCESS_CLIENT_ID`, `HOME_CF_ACCESS_CLIENT_SECRET`,
   `MACOS_CERTIFICATE_P12`, `MACOS_CERTIFICATE_PASSWORD`, `MACOS_APPLE_ID`, `MACOS_APP_PASSWORD`,
   `MACOS_TEAM_ID`. The ones for crash reports are in section 5.8. A release goes out without them too.

7. **The button.** GitHub shows "Run workflow" only for a workflow whose file is on the default branch. It is there
   with version 2, and there is nothing to do.

8. **The first release:** section 5.2, with a version such as
   `2.0.0-beta.2` and the channel `beta`. What you see:

   - The run stops at the job `publish` and waits for you: press "Review deployments", choose
     `release`, and approve. What you agree to is on the page of the run.
   - When `publish` is green, the updates are out, and `https://depot.parties.app/admin` shows the
     release.
   - Then `github` ends green, and the version is on the page "Releases".
   - `server-image` probably ends red the first time, because GitHub keeps a new image
     private. Section 5.3 says what to click.

**The file of the workflow keeps its name**, `client-packages.yml`. To give it another one, `GITHUB_WORKFLOW` in the
`wrangler.toml` of Depot has to be changed and deployed in the same moment: until both are done Depot refuses every
release. The same goes for the branch: `GITHUB_BRANCHES` there and `branches` in `.github/scripts/client-release.sh`.

[depot]: https://github.com/Parties-App/depot/blob/main/docs/depot.md

#### Who could do what

A compiler runs the build scripts and macros of hundreds of crates, so no job that compiles has a
secret in its environment, but for the address for crash reports, which is in the program for anybody to read; and a
secret is named in the one step that needs it. The jobs hand over
what they made as artifacts `handover-*` that are gone after a day; the packages and the release
command stay for 30, as long as a run may wait for its approval. So do all of the server's, for whoever tries
its jobs again. They are unpacked outside the
checkout, whose scripts get the secrets, and on the Mac only when the two steps with secrets are
done. All of it is built from nothing.

No job that signs starts the client. What does run beside the open keychain, next
to the programs of the system and of the Rust toolchain, is the release command.
It is built in a job of its own, where the client's 370 or so crates are not
compiled, only the 58 it is made of (60 on Intel, our own six among them).

**Who could have replaced a hand-over since.** Every job of the run: an artifact belongs to the run
and not to the job that made it, and another one can be put in its place under the same name. So a
job gives the digest of its files as an output, which is its own, and whoever takes them compares
first and stops when they differ, when one is missing or too many, or when there is no digest
(`.github/scripts/handover.sh`). That goes for each hand-over: the Windows programs, the signed
ones, the installer, the client for the Mac, both release commands, and the packages on their way to
Depot and to GitHub. Without it the build of a client could have put a release command of its own
beside a key. The files `SHA256SUMS-*` in the artifacts count for nothing: whoever replaces a
package there replaces them with it.

**What stays open.**

- A job can put anything into what it makes itself. What the building jobs compile
  becomes the client, the uninstaller, the installer and the release command, and
  is signed, and so are the two programs of the server: a signature says who made a package, not that it is good.
- Whatever gets into the release command through its own crates runs beside the
  keychain, and can have `codesign` sign other things and use the profile of
  `notarytool`. `codesign` alone is on the list of programs that may use the key,
  and the keychain is deleted in every outcome. The list is what protects the key.
  It is imported with `-x`, as one that is not to be exported, but on macOS 26.7.3
  that changed nothing: the key was still marked as extractable, and a program on
  the list could export it.
- The release command runs beside the release key, and it is made of 58 crates. Whatever got into
  one of them could take the key with it. The approval comes before that, and nobody sees such a
  thing in it.
- Whoever takes over the account of the owner, or may change this workflow and approve a run, can
  sign an update for every client. That is the price of a key on GitHub (decision D-17).
- Every job may write a part of the page of the run, so a building job could show digests of its own
  there. The right ones are under the name `packages`, and what is published is compared again
  without that page.
- To replace the release key by another one is not something the workflow can do: it checks what is
  out with the same key it checks the new manifest with. That needs steps by hand, which are not
  written.
- That another job can replace an artifact and cannot write an output is taken from
  the documentation of GitHub. Neither was tried.
- GitHub keeps the outputs of one leg of a matrix, a kind of Mac or of processor, when "Re-run failed jobs" runs only
  the other one again. That is not in its documentation; it was so in the first release. If it changes, a digest is
  missing, and the comparison ends the run. The job `packages` compares everything a matrix made, the images of the server
  too, so that happens before the approval, with nothing out, and a new run builds it all again.
- The actions are named by their version and not by their commit, as in the other
  workflows.

`spctl` is asked only where `spctl --status` says that assessments are on, which
is not known of the machines of GitHub; the log says when it was not asked. The
proof does not hang on it: `codesign` has to find the image and the client
notarised, and `stapler` the ticket in the image.

A variable that is missing or has another form stops the run before anything is built, and so do 64
digits that are no key.

A signature by anybody else than the two publishers fails the run, and a client takes updates from
them alone.

| Tried on 2026-12-23 | With what |
|---|---|
| `sign-windows.ps1`: a good answer, one after two bad ones, an error, a refusal, a redirect, an empty answer, text, the executable as it was, one cut off, another signer, no answer, nobody there, an address without a scheme | With the `curl` of Git for Windows, which the releases of 1.x use, on Windows against a stand-in for the service on the same machine (`.github/scripts/test_sign_windows.py`, which the workflow runs too) |
| `client-release.sh` | Variables that are missing or are not what they should be, and branches Depot does not take (`test-client-release.sh`, which the workflow runs too) |
| What is typed: wrong versions and channels, with markup and the characters of a shell, numbers Windows does not take, a lower version, one that is out elsewhere, 0 for one that is not out | The release command and `depot.py` (`apps/parties-release/src/plan/tests.rs`, `test_depot.py`) |
| `set_version.py`: only the versions of our own crates change, with either end of lines; `cargo --locked` takes the result, and refuses it without the change of the lock file; the number for Android rises with the version, a version that has none is written with 0, and the next good one replaces that | On Windows, with the files of the repository and with a small workspace beside one like the Android client's (`test_set_version.py`, which the workflow runs too) |
| `depot.py`, `sign-release.sh`: a release from its plan to the look back; more users, taking back, fetching; a job that ends half way, a server that fails now and then, a second try; one that ended between two channels; a red run that is tried again after the release was taken back, and a run for `stable` that waits while `beta` is taken back; a feature that was deleted since, and its name used again; a taking back that was planned between the two channels of another run; whether a version is still offered; another run that was quicker, by days or by seconds; a wrong key; a cache with the old manifest, also for ever; other bytes behind the manifest | On Windows, with Depot itself in the local runtime of Cloudflare, tokens that were made for the test and stand-ins for the packages (`test_depot.py`, which the job `depot` of `rust.yml` runs too) |
| `depot.py look-again`: a share that another run changed since, on both channels and on one; a version that was taken back, a higher one, other packages; a run that was started for its share | On Windows, with stand-ins for the feed and the release command (`test_look_again.py`, which the workflow and `rust.yml` run too). The same is written for Depot itself in `test_depot.py` and was not run yet |
| `github_release.py`: each kind of release with the files of client and server, the text of the page, each package missing in turn, uploads that fail, a second and a third try, files of another build, a tag by hand, a refused tag, an older release after a higher one, and the look at the tag on `main` and on another branch | On Windows, with a stand-in for the API made after its documentation (`test_github_release.py`, which the workflow and `rust.yml` run too) |
| `gather-packages.sh`, `client-says.sh`: the right packages, a changed one, one more, one less, clients that differ in their data | On Windows, with made-up files (`test-gather-packages.sh`, which the workflow runs too) |
| `handover.sh`: the right files, a changed one, one more, one less, another name, an empty folder, nothing there, no digest, a part of one | On Windows and on the MacBook (`.github/scripts/test-handover.sh`, which the workflow runs too, on Linux) |
| The two stages of the installer | On a Windows PC, once, with a made-up version, feed and publisher and without a signature: the second refuses the programs while a publisher is named, packs them without one, and `parties-release manifest` and `verify` take the result. The installer was not started |
| `signing-keychain.sh`: making the keychain, a wrong password, putting credentials into it that Apple was not asked about, deleting it; and that a key imported with `-x` still signs, for a small program on its list | On a MacBook, with a certificate made for the trial. Not tried: the step that puts it on the list of the user, and `codesign` with a key in it, because that certificate is one no Mac trusts |
| `check-mac-image.sh` | On the MacBook: it refuses an image without a signature and with an ad hoc one, and its checks of a bundle accept an application of somebody else that is notarised and refuse it for another team. With stand-ins for the programs of the system: the way with and without `spctl`. Not tried: an image that is notarised |
| The two jobs of the Mac, without a certificate | On the MacBook, by hand: the client is built for macOS 13.0 with its C code, and packed by a release command that was built before. That `--do-not-start` starts nothing is a test. Not tried: a Mac with an Intel processor |

### 5.8 Debug files

The programs of a release are compiled with line tables (`CARGO_PROFILE_RELEASE_DEBUG=line-tables-only`), which changes
nothing of the code. The tables are kept apart and never shipped: whoever reads a crash report needs them, nobody else.

| Program | Where the tables are | What ties them to the program |
|---|---|---|
| Windows | `parties.pdb`, `parties_server.pdb`: the linker writes them beside the program | The GUID in both |
| macOS | `parties.dSYM` (`split-debuginfo=packed`); the client is stripped of them (`strip=debuginfo`) | The UUID in both |
| Linux, packages and image | Taken out of the program by `packaging/server/linux/debug-files.sh`, which ends the build when the program still has any. That there are none to keep is a warning | The build ID, asked of the linker with `--build-id=sha1` |

The jobs that build hand them over as artifacts `handover-symbols-*`, apart from everything that is packed. The job
`symbols` of `client-packages.yml` compares them with the digests of those jobs and uploads them with `sentry-cli`, a
pinned version whose SHA-256 is in `upload-symbols.sh`. No job waits for it, and it cannot fail a release: a secret that
is missing, and an upload that Sentry does not take, are warnings on the page of the run. A debug file that a build did
not make fails nothing either: the steps that hand them over go on without.

| Secret of the repository | What it is | Without it |
|---|---|---|
| `SENTRY_DSN_WINDOWS`, `SENTRY_DSN_MACOS`, `SENTRY_DSN_SERVER` | The addresses (DSN) of the three projects. They get into the programs as `PARTIES_SENTRY_DSN` at build time, so they are no secret of the kind that signs: they open the way in for reports and nothing else | That program sends no crash reports and has no switch |
| `SENTRY_ORG`, `SENTRY_PROJECT_WINDOWS`, `SENTRY_PROJECT_MACOS`, `SENTRY_PROJECT_SERVER` | The names of the organisation and the projects | No upload, or none for that project |
| `SENTRY_AUTH_TOKEN` | A token of the organisation that may upload debug files. Only the step that uploads has it | No upload |

For a release by hand set the same `PARTIES_SENTRY_DSN` and `CARGO_PROFILE_RELEASE_DEBUG` for `parties-release windows`,
and keep the `.pdb` out of `target/x86_64-pc-windows-msvc/release`.

**State 2026-12-24: written, never run.** The script that uploads is tried against a stand-in in every run
(`test-upload-symbols.sh`).

## 6. Update channel

The feed is Depot, at `https://depot.parties.app/client` ([17](17-depot.md)).

```mermaid
sequenceDiagram
    participant C as Client
    participant F as Update feed (HTTPS, allow-listed host)

    C->>F: fetch manifest for channel and platform
    Note over C: Verify Ed25519 signature with the release key compiled into the client
    Note over C: Refuse if signed before the newest manifest seen on this channel
    Note over C: Refuse if version is not newer, except on the way into a feature or out of it
    Note over C: Refuse if it cannot open the data that is here
    C->>F: download package
    Note over C: Verify size and SHA-256 from the manifest
    Note over C: Verify platform signature and expected publisher, if the build names one
    Note over C: Install exactly the verified bytes
```

| Rule | Reason |
|---|---|
| The release key is separate from the code-signing certificates. It is a secret of the environment `release` on GitHub, behind an approval, with a copy that is kept offline | A stolen or mis-issued code-signing certificate alone cannot push an update (finding F17) |
| The manifest lists every package with size and hash | The check covers the whole package, not one executable |
| Verification and installation use the same file handle or a verified copy in a private directory | Closes the verify-then-copy gap |
| Stable and beta channels, and features for whoever chooses one; staged rollout by percentage | A bad release reaches few users first |
| The server does not update itself | Operators decide when. The client tells members with `ManageServer` when their server is behind |

Tooling is decision D-17: our own updater around the signed manifest. The
owner decided that for Windows. For macOS it is proposed, and built the same
way, with one feed and one key:

- **Manifest.** At most 16 KiB of text with one way to write it: channel,
  time of the signature (UTC), version, version of the data, percentage, and
  for each platform the size, the SHA-256 and the
  file name of the package. The signature covers a context string and the
  exact bytes. The channel is inside, so the manifest of one channel is not
  accepted for another, a feature's neither.
- **What a client follows.** `stable` or `beta`, as the user set it, and beside
  that at most one feature, which goes first. To choose `stable` or `beta` leaves
  the feature. Whoever never chose follows the channel the build was made for.
- **The list of features.** `<feed>/features`: at most 128 KiB and 200 features,
  with one way to write it: name, version, time of the signature, and the
  platforms there is a package for. It is **not signed**: it says what there is to
  choose from, and what is installed is decided by the signed manifest of the
  chosen channel alone. Whoever holds the feed can hide a feature or name one that
  is not there. The client shows the ones with a build for its system, and asks for
  the list only when the user opens the dialog.
- **A feature that is gone.** When the feed answers 410 for the manifest of
  the followed feature, the client follows `stable` or `beta` again, as it was set,
  and the App page says so once. Any other failure changes nothing of what is
  followed, 404 neither: a wrong route on the server would otherwise take everybody
  out of their feature for good. Nothing of the feature is removed from the computer:
  the build that runs stays until the user restarts into the version `stable` or `beta`
  has for it, which may be a lower one.
- **What a feed that lies can do with that.** It can end a feature that is not gone, and
  offer its users an old release that was signed for `stable` or `beta` and that this
  installation has never seen replaced. The user still has to restart into it, and
  the rule about the data holds. This is an accepted limit (D-17).
- **Rollout.** Every installation has a random number of its own that never
  leaves it. With the version it gives a place from 0 to 99, and a release
  is offered to the places below its percentage. The feed learns nothing
  from a request.
- **Version.** Within a channel, and between `stable` and `beta`, the same or an
  older one is never offered, whatever is signed. The way into a feature and out of
  it is a change of build and not an update: when the running client was made for
  another channel than the one it follows, and one of the two is a feature, the
  version that is there is offered whatever its number is, also the very one that
  runs: two builds may have one version
  (`crates/parties-update/src/choice.rs`). It ends when a build of that channel runs,
  which is why a package has to be made for the channel it is on (section 5.2). The
  installer still refuses an older version unless the client asks for exactly that
  (`--allow-older`); a double click never does.
- **Data.** The manifest names the version of the user's data its client can open
  (`parties_store::SCHEMA_VERSION`). A client whose data is newer, because a feature
  changed it, is not offered that release, whatever the channel: the card says so,
  and the next release that can open it is offered.
- **Replay.** The client remembers for each channel when the newest manifest it took was signed
  (`updates/newest-<channel>`), features too, and refuses an older one, so that whoever holds the
  feed cannot bring back a release that was taken back. A manifest that is merely old is no error,
  because nothing is signed without a release: from 90 days on the log says so. Whoever holds the
  feed can still keep serving the newest manifest a client knows.
- **Download.** HTTPS only, checked against the certificates the system
  trusts, no redirects, no more bytes than the manifest names. The list and a manifest
  have to be there whole within 20 seconds, a package within 75 minutes. It goes into
  `updates` in the client's data directory, and gets its name when its size
  and digest are right.
- **When.** Shortly after the start, then every four hours, on request, and
  when the user follows another channel. What the channel before had ready is not
  offered from that moment on. It installs when the user says so.
- **Settings of a build.** `PARTIES_UPDATE_FEED`, `PARTIES_UPDATE_KEY` and,
  optionally, `PARTIES_UPDATE_CHANNEL` (`stable` without it) and
  `PARTIES_UPDATE_PUBLISHER`: the release command sets them for
  Windows, and whoever builds for a Mac gives them to `cargo build` (section
  5.2). Wrong or incomplete ones end the build. A build without them has no
  updater, and neither has a client that
  runs on a data directory of its own, or that is not where an update can
  replace it: on Windows one that no installer put in its place, on a Mac
  one outside of a bundle, on the disk image it came in or another volume
  that is read only, or started where the download put it (the system then
  runs a copy of it from elsewhere).

### 6.1 How a Mac installs one

There is no installer on a Mac: the client puts the new `Parties.app` in the
place of its own and ends (`apps/parties-desktop/src/os/macos/installer.rs`).

| Step | How |
|---|---|
| The image | Size and SHA-256 are checked again right before it is opened, in the folder `updates` that only the user can enter (mode 0700). It is opened read only, at a folder in there, not shown in the Finder, and closed afterwards. When opening it is given up after two minutes, the system may still finish: the client looks for 30 more seconds and closes what came |
| The copy | `Parties.app` is copied out of it into a new folder beside the client, `.parties-update-<number of the user>`, mode 0700 |
| The check | On the copy, with `codesign`: whole and signed, the identifier `org.parties.client`, the version of the manifest, the developer team if the build names one, and that the macOS that runs is not older than the one it needs (`LSMinimumSystemVersion`): a client that does not start could not update itself any more |
| The change | The two bundles change places in one step of the file system (`renameatx_np` with `RENAME_SWAP`), after the new one was written through to the disk. At every moment the path holds a whole client. The app keeps its place and the name its user gave it, so the start at sign-in and the links need no change. A volume that has no such step (HFS+, exFAT) keeps the old client: anything else would have a moment without one. All of this takes seconds, so right before this step the client looks whether the user joined a voice room since they asked for the restart: then it goes on, says so, and the update stays ready |
| The restart | A shell of the system with a fixed script waits for the old client to end, for 60 seconds at most, and then opens the app. It learns of the end from a pipe the system closes with the process. Nothing is ever made to end |
| What is left | The old bundle, or that of an attempt that was interrupted, stays in the folder beside the client until the next start of a client with an updater, or the next attempt, removes it. An image that was left open is closed then as well. Nothing under another name is touched |

Every program of the system has a time limit; one that takes longer is
stopped, and the attempt has failed with the old client in its place. A
user who may not change the folder of the app reads that, and what to do
about it; the client asks for no password. When the restart cannot be
arranged after all, the two bundles change places again.

**Expected of a client without a Developer ID, and not worked around.** The
system ties a permission such as the microphone to the signature. An ad hoc
signature is another one with every build, so a client that is signed that
way loses the permission with every update and has to be given it again.

**Tried** on 2026-12-22 on one MacBook with Apple's own processor and macOS
26.7.3, with stand-ins for the client (small programs signed ad hoc): the
tests of `src/os/macos`, which use real images, `hdiutil`, `ditto`, `codesign`
and `open`; and by hand an old client started by the system as an app and one
started by `launchd`, which were both followed by the new one; the change of
places on APFS, which does it, and on HFS+ and exFAT, which refuse; and images
that were given up while they opened. The report is
[spike 001](../spikes/001-macos-updates.md). The
requirement for a developer team was held against one application that is
signed by a team: it was met with the identifier of that team and refused with
another. **Not tried:** the real client from a real feed, an update signed
with a Developer ID or notarised, and whether macOS lets a client with a
team replace itself without asking the user ("App Management" in the privacy
settings); a client in Downloads, on the Desktop or in Documents, folders
macOS may ask about before the client changes anything beside itself; a Mac
with Intel's processor; a power cut.

## 7. Versioning and compatibility

- Application versions follow semantic versioning. The protocol has its own
  major (the ALPN token) and minor.
- A server accepts clients whose protocol minor is at most two releases
  older, and tells older ones to update with a typed refusal.
- A client connects to older servers of the same major and hides features
  the server does not advertise.
- Database migrations are forward-only; each release notes whether it
  contains one.

## 8. Crash reports and telemetry

There are no usage analytics. There are crash reports (decision D-48): **on in the client from its first start**, with
the switch "Send crash reports" on the App page and no question at the first run; **off in the server** until whoever
runs it writes `send = true` under `[crash_reports]`. The code is `parties-crash`. It goes to Sentry, to the project
whose address the build was made with. A build without an address, which is every build from source by anybody else and
every debug build, has no switch and runs nothing of this.

**What makes a report:**

| | How it is found | When it is sent |
|---|---|---|
| A panic of Rust | The panic hook | At once, by a thread of its own; at the next start if the program ends first |
| A crash outside Rust: a graphics driver, a codec library, a stack that overflowed | `crash-handler` takes the exception of Windows, the signal of Linux, the Mach exception of macOS. The dying program writes the addresses of the calls into a file that is open already, without taking memory from the heap | At the next start |
| A frame of the graphics card that failed, a decoder or an encoder that worked and was given up, while the program goes on. Not a codec the computer has no encoder or decoder for | `parties_crash::caught` and `given_up` at the three places that do so | At once |

**What a report contains.** One function decides it, `build` in `crates/parties-crash/src/report.rs`, and the test
`a_report_has_these_fields_and_no_others` holds it to this list. It runs when the report is sent: what waits in the
folder is only what `build` is given, in a form of its own (`record`). Under a name of a report, a file that is not of
this form, a link or a file with a second name is deleted and not sent.

| Field | What is in it |
|---|---|
| `event_id`, `timestamp` | A random number, new for each report; the time |
| `release`, `environment` | `parties-client` or `parties-server` with its version; the channel |
| `contexts.os`, `contexts.device.arch` | The system and its version, as numbers; the kind of processor |
| `contexts.gpu` (client) | The name of the graphics card and the version of its driver. A name that does not begin like that of a known maker is "another graphics card" |
| `exception` type and value | For a panic: the text if it stands in the source as it is, or the beginning of a known message of Rust, never a text that was put together while the program ran; then the file, below the repository or the crate, and the line. For a crash: the name and the numbers of the exception, if the system has such ones; a program can raise any other. For a part that gave up: which one, and the names of the backend and the codec |
| `exception` mechanism and stack trace | Whether it was survived; the calls, at most 64, as addresses in our program or in a module of the system. A call in any other module is "other", and an address in no module "outside every module": a broken pointer or a stack that was written over makes such an "address" of a piece of memory. The number itself does not even get into the file |
| `debug_meta.images` | Of our program and of each module of the system a call lies in (graphics drivers are in its folders too): the name without the folder, the identity (build number), the address and the size. Of other modules nothing: the identity alone would say what else is installed |
| `tags.caught_by`, `fingerprint`, `level` | The part that caught it; what tells this problem from others; "fatal" or "error" |
| `platform`, `sdk` | Constants; `infer_ip` is "never", which asks Sentry not to write the address of the sender into the report |

Not in it: any memory (no dump and no minidump, so no key that lies on the stack either), log lines, the arguments of the
program, names of threads, of the computer and of the account, folders, an identifier of the user or of the
installation, the address that was accessed. The connection itself shows Sentry the address it comes from, like every
connection does. What the addresses of the calls are called is found at Sentry, in the debug files of the release
(section 5.8).

**How much.** A problem is reported once in a run, at most 5 reports in a run, at most 10 in a day over all starts, and 3
of these for the same problem (`limits.rs`). At most 10 reports wait, for at most 7 days, in the folder `crash-reports`
of the data directory. What Sentry refuses is deleted; when there is no way to it, the next try is after a quarter of an
hour. Nothing waits for a delivery, neither the start nor the end of the program.

**Switched off**, at once and without a restart: nothing is collected, nothing is sent, and what waits is deleted. What
cannot be called back is a report whose transmission is under way at that moment. A file that cannot be deleted keeps no
other one, and the next start tries again. A build without an address deletes what an earlier one left.

**Files that are not ours** are not read, sent or deleted. Ours are `counts` and `counts.part`, and 32 hexadecimal digits
with the ending `.report`, `.part` or `.run`. Any other name in the folder stays, which is no error; the folder goes with
the last file of ours if nothing else is in it. When the folder itself is a link, a junction or any other reparse point,
or no folder at all, nothing in it is touched: there are no crash reports in this run, neither is there a switch for them,
and the log says so in one line without the path. Only this last folder counts: a data directory that is itself reached
through a link is used like any other.

**A server that cannot deliver** says so in its log, once in a run: without the certificates of the system (the package
`ca-certificates`, which the packages recommend) no report ever arrives. In a client that is a line for `debug`.

**Inside a crash.** The handler takes no memory from the heap and no lock of ours. It is not free of locks:
`crash-handler` holds a mutex while it runs, and where the modules are and how a function is unwound is asked of the
loader of the system, which has its own. A crash inside the loader, or while another thread keeps such a lock, would hang
there for good; so on Windows and Linux a thread that waits since the start ends the program after 5 seconds. The report
then has the cause and no calls. On macOS only the kernel is asked, and the other threads stand still. For errors that are
survived the headers of a module are read through the kernel on Windows (`ReadProcessMemory`), so that a protected page
ends nothing.

**What it does not see:** on Windows a program that ends itself with `__fastfail` or `abort` without a panic of Rust before
it (the system passes it by every handler in the program); on iOS and Android a crash outside Rust, and the
clients for phones do not start the reports yet. A crash of a program
that is not started again is never reported. A crash on Windows whose stack or frame register was written over may never
reach the handler: the program ends with 0xC0000005 and without a report. On Linux the same trials were reported.

When several threads crash at the same moment, the second one may end the program while the first is still looked at. In
40 runs with 8 threads on Windows 26 records were whole, 12 had the cause and at most one call, and 2 were lost; none
hung, the longest run took 29 ms. (Of 20 runs before it 16 were whole, 2 without calls and 2 lost.)

On macOS a panic that cannot be unwound and ends in `abort` makes two reports, that of the panic and that of the signal:
the handler runs on a thread of its own there and cannot ask the one that crashed whether it was panicking.

**Tests.** `crates/parties-crash/tests/crashes.rs` starts child processes that panic and that access memory they do not
have, against a receiver on the loopback, and reads the bytes that arrive: with names, addresses, join codes, keys,
messages and home folders in the panic and in the environment; with a text where the stack or a pointer was broken, looked
for in every four bytes of what arrives; with a thread that keeps the lock of the loader (Linux); switched off, and off
while a report waits; with a folder that is a link to files of somebody else; without a network; with a receiver that
never answers. No test and no debug build knows the address of a real project.

**Not tried:** sending to Sentry itself, and whether it finds the lines in the debug files; anything on macOS, for which the
code was only compiled as far as the type check.

## 9. Performance, memory and leak gates

Decision D-21 makes these release criteria. The rules they check are in
[02](02-target-architecture.md) section 10 and the budgets in
[08](08-client-design.md) section 9.

| Gate | How it is checked | Runs |
|---|---|---|
| No allocation per frame | Audio and video hot paths run in tests under an allocator that fails on allocation after warm-up | Every change |
| Copy counts | Each media path has a debug counter of payload copies; tests assert the numbers in the copies table | Every change |
| No leaks on the client | Soak scenario: connect, join, talk, share, watch, stop, leave, disconnect, 500 times. Process memory, GPU memory and OS handle counts end within a small margin of where they started | Nightly |
| No leaks on the server | The same loop driven by bots, plus join and leave floods | Nightly |
| No leaks in the wrappers | `parties-amf` and `parties-nvcodec` create and destroy sessions in a loop on GPU runners; the SDKs' own object counters and GPU memory return to baseline | Nightly, on hardware runners |
| Memory ceilings | The budgets in [08](08-client-design.md) section 9, measured on reference machines | Before each release, and nightly on the build machine |
| Cache budgets | Avatars, images, glyphs and history never exceed their configured limits under a synthetic load | Every change |
| Hot-path speed | Benchmarks with thresholds for audio fan-out, permission resolution, parsers and routing snapshot rebuild | Nightly |
| Latency and recovery | The impairment scenarios record latency, freeze count and recovery time; a regression beyond a set margin fails | Nightly |

Unsafe code in the wrappers and platform crates additionally runs under
address and leak sanitizers where the platform has them.

### 9.1 The server under load

`apps/parties-load` runs real clients of `parties-transport` against a
`parties-server` process over the loopback interface: members sign in, speak
(50 packets a second), share, watch, chat, come and go.

```sh
cargo build --release -p parties-serverd -p parties-load
target/release/parties-load steady --size medium   # small, medium, large; --help for the rest
target/release/parties-load beyond                 # more than the server takes
target/release/parties-load held                   # viewers who read nothing of a share
```

**These numbers are not the capacity of a server on the internet.** The
clients and the server share the processors of one machine, and loopback has
no loss, no delay and no limit of bandwidth. They say what the server costs
and whether it copes. A server on the internet is limited by its upload long
before: the last column is more than a gigabit.

Measured 2026-12-22 on a Windows 11 desktop with 32 hardware threads, both
programs at below-normal priority, 60 s each, screens of 6 Mbit/s and 60 fps.
Other work ran on the machine; the report prints how many hardware threads
were idle in the worst second, and runs in which that came near none were
repeated. The table is of the server with the address admission and the
search thread of that day.

| | small | medium | one full room | large | large |
|---|---|---|---|---|---|
| Worker threads of the server | 4 | 4 | 4 | 4 | 8 |
| Members, voice channels | 50, 4 | 250, 10 | 101, 1 | 1,000, 20 | 1,000, 20 |
| Members who speak | 12 | 40 | 8 | 80 | 80 |
| Screens, viewers of each | 2, 5 | 8, 8 | none | 20, 8 | 20, 8 |
| Voice delay p50 / p95 / p99, ms | 0.6 / 1.2 / 1.6 | 1.6 / 5.8 / 9.6 | 0.8 / 1.7 / 2.1 | 203 / 266 / 291 | 4.8 / 18 / 60 |
| Voice packets lost | 0 of 408 thousand | 0 of 2.9 million | 0 of 2.4 million | 0.22 % | 0 of 11.8 million |
| Video frames that arrived | 100 % | 100 % | | 72 % | 99.96 % |
| Video delay p50 / p95 / p99, ms | 0.9 / 1.4 / 1.7 | 2.8 / 7.9 / 13 | | 926 / 1,983 / 2,720 | 8.6 / 33 / 112 |
| Everybody signs in at once, p50 / p99, ms | 7 / 12 | 29 / 48 | 16 / 19 | 59 / 162 | 40 / 122 |
| Sign-in while it runs, p50 / p99, ms | 3 / 5 | 12 / 27 | | 1,163 / 1,753 | 40 / 178 |
| Server sends, Mbit/s | 69 | 444 | 33 | 915 | 1,186 |
| Processors the server used | 0.2 | 1.4 | 0.3 | 3.9 | 5.5 |
| Memory of the server at most, MiB | 9 | 29 | 12 | 164 | 125 |

What limits it is the processor time of the worker threads, almost all of it
spent in sending: with 4 threads "large" is more than they can do, with 8 it
is not. Overloaded, the server stays up, no connection ends, and voice is
less than a second late while video drops whole frames. The world task is
not the limit: 0.4 to 1.1 ms a command, 10 ms the longest, its queue
empty. A member costs about 100 KiB of memory.

The socket's receive buffer was a limit before any of that. With the default
of Windows, 64 KiB, "medium" lost 0.9 to 1.4 % of the voice at a third of the
processor time, and a lost first packet made sign-ins take a second; with
4 MiB (`parties-transport/src/socket.rs`) nothing is lost. Linux caps the
buffer at 208 KiB until the operator raises it
([self-hosting guide](../self-hosting.md)).

A second defect showed only with a thousand members: one sign-in in about
8,000 got no answer for 10 s. The connection ids of quinn have 3 random
bytes, and the id in a Retry is not compared with those in use, so the
client was sent to somebody else's connection. The ids of a server are 8
random bytes now (`parties-transport/src/endpoint.rs`): 60,000 sign-ins, none lost.

Beyond the ceilings, with a group that speaks and shares all the while and
lost nothing (0 of 58,499 voice packets, all 7,521 video frames):

| What came | What the server did |
|---|---|
| 40 clients from one address | 32 admitted, 8 refused before the handshake |
| 450 clients, a ceiling of 300 | Filled up to the ceiling, `SERVER_FULL` for the 167 others |
| 300 connections from 50 addresses that say nothing | 200 closed at the deadline of 10 s, 100 refused. A member signs in meanwhile and takes the place of one of them. Before 2026-12-22 the member was kept out until the deadline |
| A member who sends 2,000 requests in a row | `RATE_LIMITED` 49 times, then the connection is closed |
| A member who speaks 1,000 packets a second | 120 a second pass |
| A share of 48 Mbit/s with a limit of 12 | Held to the limit, and the publisher is told |
| 20,000 datagrams of noise at the port, 5,000 from a member | Counted and dropped; at most 50 a second are answered with a stateless reset, shorter than what came |
| A viewer who reads nothing | Nobody else notices |
| 20 viewers who take a share of 36 Mbit/s in turns and read nothing | Nobody else notices. Before 2026-12-22 the frames that waited for them used up the 16 MiB of the publisher, and 2 to 18 % of the frames were dropped for everybody |

## 10. Documentation shipped with a release

| Document | Audience |
|---|---|
| [Self-hosting guide](../self-hosting.md): install, first run, backup, upgrade, what streams cost | Operators |
| Protocol reference, generated from the schema plus [03](03-protocol-v2.md) | Client and bot authors |
| Privacy statement: what the operator can see, what the project's services see | Everyone |
| `SECURITY.md`: how to report, response targets, supported versions | Researchers |
| Contributor guide and updated `AGENTS.md` | Contributors |
