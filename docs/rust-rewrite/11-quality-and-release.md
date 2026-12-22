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
| Docs | Link check on `docs/` | Broken link |

Today CI builds the C++ tree and runs one test. The Rust CI runs the whole
suite on every platform it can.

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
  system and state of `Cargo.lock` (`.github/scripts/deps-cache.sh`). The
  cache of the actions holds 10 GB for a repository, which the four systems
  and the C++ build outgrow. Only builds of this repository write it; a
  pull request from a fork reads it.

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
| Words of a search: every text a member can send is one, and none takes seconds in a small database | Peer | `chat_search` |
| The manifest of an update, unsigned and behind a good signature; the package an installer carries | Download | `update_manifest`, `update_package` |
| `server.toml` with the environment, files and values of `partiesctl`, metrics requests | Operator | `server_config`, `operator_files`, `operator_values`, `metrics_request` |

Not covered, and why:

| Input | Reason |
|---|---|
| Hardware decoders (NVDEC, AMF, Media Foundation, VideoToolbox) | Code of the driver; a crash there can take the display of the machine with it. For a test machine with nothing else to do |
| QUIC, TLS, certificates | `quinn`, `rustls` and `ring`, which are fuzzed by their projects. `parties-load beyond` sends noise at the port |
| The databases | SQLite, files of our own directory; who can write there can do more |
| Answers of the system: resolver, security keys, clipboard formats | Parsed by the operating system |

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
| Advisories | `cargo deny` on every change of the dependencies and once a day (`deny.toml`, `.github/workflows/supply-chain.yml`). Written 2026-12-22 and **not run yet**. GitHub runs a daily job for the default branch only, so it begins with the cutover; a schedule against the lockfile of the last release is still to be added when there is one |
| Dependency review | New direct dependencies are justified in the change that adds them; prefer widely used crates; avoid build scripts that download |
| Build provenance | Release builds run only from protected tags in an isolated job; actions are pinned by commit; artifacts carry checksums, a software bill of materials and provenance attestations |
| Licence notices and bill of materials | Made from the crates that are linked, for every package and program: section 5.4. A crate without its licence text fails the tests of `parties-release` |
| Embedded dependency list | Release binaries embed their dependency versions so an installed binary can be audited |
| Reproducibility | The server binary and container image aim to be reproducible from the tag |

## 5. Release artifacts

| Product | Platform | Artifact | Signing |
|---|---|---|---|
| Client | Windows | Per-user installer with auto-start option; today's zip is not enough for a public product | Authenticode, plus the release-key signature on the update manifest |
| Client | macOS | Notarised DMG | Developer ID, hardened runtime, notarisation, update feed signature |
| Client | iOS | App Store / TestFlight build | Apple distribution |
| Server | Linux | `.deb`, `.rpm`, container image, each for x86-64 and arm64 | Checksums and signatures; signed image |
| Server | Windows | Signed executable with service install | Authenticode |
| `partiesctl` | All server platforms | Shipped with the server | Same |

The pipeline of 1.x already handles macOS notarisation, symbol upload and
the container image; those steps are carried over, not redesigned. Its
Sparkle signature and appcast are not: 2.0 has one feed for all systems
(section 6; for macOS that is proposed, decision D-17).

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
| Without a window | `--silent`; `--update` starts the client again as well; `--log <file>`. The exit code says what happened: 0 done, 1 failed, 2 wrong command line, 3 the client still runs, 4 a newer version is installed, 5 cancelled |

### 5.2 Making a release

The command is `apps/parties-release`; `--help` lists everything.

**Once:** make the release key on an offline machine or medium, and keep a
second copy. The key is never printed, and a file inside a Git work tree is
refused.

```powershell
cargo run --release -p parties-release -- keygen E:\parties-release.key
```

It prints the public half, which is not a secret: every build is given it.

**For every release:**

1. Set `version` in the `Cargo.toml` of the workspace, run
   `cargo update --workspace` so that `Cargo.lock` follows, commit, tag.
2. On the Windows build machine, which never sees the release key:

   ```powershell
   cargo run --release -p parties-release -- windows --out dist --feed https://<host>/<folder> --key <public key>
   ```

   It puts the installer into `dist`, and beside it the bills of materials
   of the client and of the installer (`*.cdx.json`), to publish with it.

3. On a Mac of each kind there is a client for, which never sees the release
   key either: build the client with the settings of its updater, and make the
   disk image (section 5.6).

   ```sh
   PARTIES_UPDATE_FEED=https://<host>/<folder> PARTIES_UPDATE_KEY=<public key> \
     cargo build --release --locked -p parties-desktop
   cargo run --release -p parties-release -- macos-image --binary target/release/parties --out dist
   ```

   The feed and the key are the ones of step 2. `PARTIES_UPDATE_PUBLISHER`,
   the identifier of the developer team (`AB12CD34EF`), goes with them once
   the image is signed with `--sign-with`: a client built with it takes no
   update without that signature, on the image and on the bundle in it. The
   three are read when the client is **built**; `macos-image` cannot add them,
   and a client built without them has no updater and says nothing about it.
   What it can check it does: it asks the client for its version
   (`--version`) and refuses one of another version than the workspace, which
   users would be offered again and again. A client for the other kind of Mac
   may not run there; the command then says that it did not check.

4. Where the release key is, sign the manifests. The program and the
   installer are all this needs, not the sources. A release for everybody
   goes to both channels; a test version (`2.1.0-beta.1`) goes to `beta`
   alone, and `stable` refuses it. The packages of all systems are signed
   **together**: a manifest replaces the one before it, and a system that is
   not named in it gets no update. They have to be of one version, and each
   has the name its command gave it.

   ```powershell
   parties-release manifest --secret E:\parties-release.key --channel stable --channel beta --rollout 10 --out feed dist\Parties-2.0.1-windows-x86_64-setup.exe dist\Parties-2.0.1-macos-arm64.dmg
   ```

5. Check the folder, then put it on the server: the packages first, the
   manifests last.

   ```powershell
   parties-release verify --key <public key> feed
   ```

6. Offer it to more users by signing again with a larger `--rollout`.
   `--rollout 0` stops offering it. Clients that have it already keep it: a
   mistake is corrected with a higher version.

A manifest carries the time it was signed, from the clock of the machine
that signs, and a client refuses one that is older than another it has seen.
So the clock has to be right: a manifest dated in the future makes clients
refuse every later one until that date. Sign into the folder of the last
release (`--out`): the command then refuses to go back in time. `verify`
prints the dates.

The feed is a folder of plain files on an HTTPS server that answers without
redirects:

```text
<feed>/stable.manifest
<feed>/beta.manifest
<feed>/Parties-2.0.1-windows-x86_64-setup.exe
<feed>/Parties-2.0.1-macos-arm64.dmg
```

Serve the manifests with a short cache lifetime. Keep a package for as long
as a manifest names it, and never replace one under the same name.

**Authenticode.** Windows warns whoever starts a downloaded installer
without a signature. The certificate exists: the releases of 1.x are signed
with it, by a service that takes an executable over HTTPS and returns it
signed (`.github/workflows/release.yml`, with secrets of the repository). The
releases of 2.0 are not connected to it yet, because the workflow that makes
the packages of the client is still to come, and signing a client of 2.0 was
not tried. `--sign-with <program>` names a script that signs the file it is
called with; the function `authenticode` of `apps/parties-release/src/windows.rs`
is the one place that calls it, for the client, the uninstaller and the
installer. `--publisher <name>` then makes the client expect that name of
every later update: a client built with it cannot be updated by an installer
without a signature, or with a certificate in another name.

**Not done yet:** the client has no "About" page, so the notices are reached
in its folder only.

### 5.3 Server packages

`.github/workflows/server-packages.yml` builds them on a tag `server-v*` (or
by hand) and publishes nothing: the results are artifacts of the run. State
2026-12-22: written, and **never run**.

| Job | What it does |
|---|---|
| `version` | Fails when the tag names another version than the workspace's `Cargo.toml`, so that a package and `parties-server --version` agree |
| `linux` | On x86-64 and arm64, in a Debian 12 container (the oldest glibc the packages are for): tests, builds, the licence notices and bills of materials (section 5.4), `cargo-deb` and `cargo-generate-rpm` (pinned; their metadata is in `apps/parties-serverd/Cargo.toml`), checksums |
| `debian-package` | Installs the `.deb` on a machine with systemd, runs the server under its unit, manages it with `partiesctl --local`, runs the offline commands as `root`, installs again, removes, purges |
| `fedora-package` | Installs and removes the `.rpm` in a Fedora container, without systemd |
| `container` | Builds the image, runs it read-only and without capabilities until its health check passes, stops it, saves it as a file |
| `windows` | Tests and builds with the C runtime linked in (no Visual C++ redistributable is needed), and makes the zip with a checksum |

Every one of them carries `LICENSE` (the `.deb` as its `copyright` file) and
`THIRD-PARTY-NOTICES.txt`; the bills of materials are among the results, in
the checksums too. The container image has one library of Debian beside the
programs, `libasound`, under the LGPL 2.1: its notice, the licence and the
address of its source package are in `/usr/share/doc/libasound2`.

Still missing from the table above: signatures (Authenticode for the zip, a
key for packages and image) and a place to publish to. The actions are named
by version as in the other workflows, not pinned by commit as section 4
asks.

### 5.4 Licence notices and bills of materials

```sh
cargo run -p parties-release -- licences <client|server> --out <folder> [--target <triple>]
```

writes `THIRD-PARTY-NOTICES.txt` for the package and
`<program>-<version>-<target>.cdx.json` for each program in it, a software
bill of materials in the form of CycloneDX 1.6. The command `windows` does it
by itself, before it builds; the workflow and the `Dockerfile` of the server
call it. It needs cargo, the sources cargo has, and nothing else.

| Question | Answer |
|---|---|
| Which crates | What `cargo tree` says is linked into the programs of the package, for the target, with the features of that build. Not what only a test, a build script or a macro needs. `cargo metadata` alone would name more, because it puts the features of the whole workspace together |
| Which texts | Every licence, copyright, notice and patent file in the sources of the crate, those of C code it compiles in included; without its tests and examples, and without the GPL where a permissive licence is offered beside it. A text that several share stands once |
| When a text is missing | The text is recognised, not the name of its file. When the texts of a crate do not cover the licence it declares, the command fails and names the crate |
| What helps then | The table `WITHOUT_TEXT` in `apps/parties-release/src/licences/known.rs`: the standard text of one of the declared licences, with the copyright line of the project's repository, or its authors where it has none. An entry that is no longer needed fails too |
| What no crate declares | The table `WORKS` beside it: SQLite, OpenH264, Opus, BoringSSL, the code that was translated to Rust, the vendor headers, the icons, the word list, the sounds. **Whoever adds a crate or a file that brings in something of others adds a line there**: nothing finds it out |
| The standard library of Rust | From the statement that comes with the toolchain (`COPYRIGHT-library.html`), which covers it on every system |
| The same twice | No time, no serial number, everything sorted: the same lockfile and toolchain give the same bytes |

The tests of `parties-release` make the files of every package and check
them, the structure of the bills of materials included, so a change of the
dependencies that lacks a text fails there and not in a release.

### 5.5 What Windows shows about an executable

`parties.exe`, `parties-setup.exe` (also as `uninstall.exe`),
`parties-server.exe` and `partiesctl.exe` have a version resource: product,
description, version of the workspace, the copyright line of `LICENSE`,
original file name. The client and its installer have the icon
`apps/parties-setup/res/parties.ico`. The build scripts put them in through
`crates/parties-resources-build`, which writes the compiled resource file
itself, so no resource compiler is needed. The test `resources` of each
program reads the built executable back.

### 5.6 The macOS client

Before a build on a Mac, run `sh packaging/macos/patch-lurq.sh` once. lurq
0.85.0 does not compile there with its `image` feature, and a window that
another one covers (or that is closed to the menu bar) used a whole core: the
frame nobody could see was asked for again without end. Measured on an Apple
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
notarisation serve both. The image of the
client was 19 MB (2026-12-22). With an identity it is signed as well, and with
`--notarise-with <PROFILE>` Apple looks at it and its ticket is stapled to it.
The profile is made once with `xcrun notarytool store-credentials`, so no
password is on a command line. The certificate, a Developer ID, and the
credentials for the notarisation exist as secrets of the repository, and the
releases of 1.x are signed and notarised with them. The releases of 2.0 are not
connected to them yet: the workflow that makes the image is still to come.
Signing and notarising a client of 2.0 was not tried. How such a client updates
itself is in section 6.1.

## 6. Update channel

```mermaid
sequenceDiagram
    participant C as Client
    participant F as Update feed (HTTPS, allow-listed host)

    C->>F: fetch manifest for channel and platform
    Note over C: Verify Ed25519 signature with the release key compiled into the client
    Note over C: Refuse if signed before the newest manifest seen on this channel
    Note over C: Refuse if version is not newer
    C->>F: download package
    Note over C: Verify size and SHA-256 from the manifest
    Note over C: Verify platform signature and expected publisher, if the build names one
    Note over C: Install exactly the verified bytes
```

| Rule | Reason |
|---|---|
| The release key is separate from the code-signing certificates and kept offline or in hardware | A stolen or mis-issued code-signing certificate alone cannot push an update (finding F17) |
| The manifest lists every package with size and hash | The check covers the whole package, not one executable |
| Verification and installation use the same file handle or a verified copy in a private directory | Closes the verify-then-copy gap |
| Stable and beta channels; staged rollout by percentage | A bad release reaches few users first |
| The server does not update itself | Operators decide when. The client tells members with `ManageServer` when their server is behind |

Tooling is decision D-17: our own updater around the signed manifest. The
owner decided that for Windows. For macOS it is proposed, and built the same
way, with one feed and one key:

- **Manifest.** At most 16 KiB of text with one way to write it: channel,
  time of the signature (UTC), version, percentage, and for each platform the size, the SHA-256 and the
  file name of the package. The signature covers a context string and the
  exact bytes. The channel is inside, so the manifest of one channel is not
  accepted for the other.
- **Rollout.** Every installation has a random number of its own that never
  leaves it. With the version it gives a place from 0 to 99, and a release
  is offered to the places below its percentage. The feed learns nothing
  from a request.
- **Version.** The same or an older one is never offered, whatever is
  signed.
- **Replay.** The client remembers for each channel when the newest manifest
  it took was signed (`updates/newest-<channel>`) and refuses an older one,
  so that whoever holds the feed cannot bring back a release that was taken
  back. A manifest that is merely old is no error, because the release key
  is offline and nothing is signed without a release: from 90 days on the
  log says so. Whoever holds the feed can still keep serving the newest
  manifest a client knows.
- **Download.** HTTPS only, checked against the certificates the system
  trusts, no redirects, no more bytes than the manifest names. It goes into
  `updates` in the client's data directory, and gets its name when its size
  and digest are right.
- **When.** Shortly after the start, then every four hours, on request, and
  when the user changes the channel. It installs when the user says so.
- **Settings of a build.** `PARTIES_UPDATE_FEED`, `PARTIES_UPDATE_KEY` and,
  optionally, `PARTIES_UPDATE_PUBLISHER`: the release command sets them for
  Windows, and whoever builds for a Mac gives them to `cargo build` (section
  5.2). A build without them has no updater, and neither has a client that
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
| The image | Size and SHA-256 are checked again right before it is opened, in the folder `updates` that only the user can enter (mode 0700). It is opened read only, at a folder in there, not shown in the Finder, and closed afterwards. When opening it is given up after two minutes, the system may still finish: the client looks for five more seconds and closes what came |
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

- No usage analytics.
- Crash reporting is opt-in in the client, asked once at first run, and off
  by default in the server.
- Reports are scrubbed of secrets and peer-supplied strings; attached logs
  are size-capped.
- The privacy statement lists exactly what a report contains.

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
