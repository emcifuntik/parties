# 11 — Quality, supply chain and release

> Status: Draft — 2026-11-10.

Going public changes who runs the software: strangers will operate servers
exposed to the internet and install clients from a download page. This
document sets the bar for that.

## 1. Gates on every change

| Gate | Tool | Fails the build when |
|---|---|---|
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

## 2. Test strategy

| Layer | Scope | Where |
|---|---|---|
| Unit | Pure logic: parsers, permission resolution, jitter and reorder buffers, send controller, rate limiters | In each crate |
| Property | Invariants: permission monotonicity and no-escalation, parser round trips, wrap-safe sequence arithmetic | `proptest` |
| Golden vectors | Wire encodings, signatures, key derivation, permission cases | Checked-in files, reusable by non-Rust clients |
| Fuzz | Every byte parser reachable from the network | `cargo-fuzz`, run continuously, corpus checked in |
| Integration | In-process server with bot clients: handshake, authorization matrix, visibility, moderation, chat, files | `parties-testkit` |
| Impairment acceptance | Loss, burst loss, delay, jitter, bandwidth caps; voice stays live, video recovers | Ports of `voice_congestion_test` and `video_network_test` |
| Load | Connection counts, large rooms, fan-out throughput, admission under flood | Nightly |
| Platform | Capture, codecs, GPU interop, device loss, audio devices | Runners with the relevant hardware; tagged so they do not block ordinary changes |
| UI | Screenshot tests from recorded state fixtures; accessibility tree checks | Per platform |
| Release | Manual checklist per platform for what cannot be automated: installers, permissions prompts, update from the previous version | Before each release |

Concurrency-sensitive code (lock-free audio rings, snapshot swaps) gets
model-checked tests where practical, and the few `unsafe` modules run under
Miri or a sanitizer in CI.

## 3. `unsafe` policy

- Forbidden in `parties-proto`, `parties-perm`, `parties-identity`,
  `parties-transport`, `parties-media`, `parties-store`, `parties-core` and
  `parties-server`.
- Allowed in `parties-audio`, `parties-video`, `parties-encdec`, the two
  codec wrappers and the platform shells, only to call operating-system or
  vendor interfaces.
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

The existing pipeline already handles macOS notarisation, Sparkle signing
with appcast validation, symbol upload and the container image; those steps
are carried over, not redesigned.

### 5.1 The Windows client

One file, `Parties-<version>-windows-x86_64-setup.exe`
(`apps/parties-setup`): the installer with the client packed inside.

| Property | How |
|---|---|
| Where | `%LOCALAPPDATA%\Programs\Parties`, for one user, without elevation |
| What it registers | A start menu shortcut, the `parties://` scheme, an entry in "Installed apps". Starting with the system is the client's own setting: the installer passes the choice on |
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

3. Where the release key is, sign the manifests. The program and the
   installer are all this needs, not the sources. A release for everybody
   goes to both channels; a test version (`2.1.0-beta.1`) goes to `beta`
   alone, and `stable` refuses it.

   ```powershell
   parties-release manifest --secret E:\parties-release.key --channel stable --channel beta --rollout 10 --out feed dist\Parties-2.0.1-windows-x86_64-setup.exe
   ```

4. Check the folder, then put it on the server: the packages first, the
   manifests last.

   ```powershell
   parties-release verify --key <public key> feed
   ```

5. Offer it to more users by signing again with a larger `--rollout`.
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
```

Serve the manifests with a short cache lifetime. Keep a package for as long
as a manifest names it, and never replace one under the same name.

**Authenticode.** There is no certificate yet, and Windows warns whoever
starts a downloaded installer without one. When there is one,
`--sign-with <program>` names a script that signs the file it is called
with; the function `authenticode` of `apps/parties-release/src/windows.rs`
is the one place that calls it, for the client, the uninstaller and the
installer. `--publisher <name>` then makes the client expect that name of
every later update: a client built with it cannot be updated by an installer
without a signature, or with a certificate in another name.

**Not done yet:** the licence notices of the Rust dependencies are not put
into the package (section 10); only the project's own licence is.

### 5.3 Server packages

`.github/workflows/server-packages.yml` builds them on a tag `server-v*` (or
by hand) and publishes nothing: the results are artifacts of the run. State
2026-12-22: written, and **never run**.

| Job | What it does |
|---|---|
| `version` | Fails when the tag names another version than the workspace's `Cargo.toml`, so that a package and `parties-server --version` agree |
| `linux` | On x86-64 and arm64, in a Debian 12 container (the oldest glibc the packages are for): tests, builds, `cargo-deb` and `cargo-generate-rpm` (pinned; their metadata is in `apps/parties-serverd/Cargo.toml`), checksums |
| `debian-package` | Installs the `.deb` on a machine with systemd, runs the server under its unit, manages it with `partiesctl --local`, runs the offline commands as `root`, installs again, removes, purges |
| `fedora-package` | Installs and removes the `.rpm` in a Fedora container, without systemd |
| `container` | Builds the image, runs it read-only and without capabilities until its health check passes, stops it, saves it as a file |
| `windows` | Tests and builds with the C runtime linked in (no Visual C++ redistributable is needed), and makes the zip with a checksum |

Still missing from the table above: signatures (Authenticode for the zip, a
key for packages and image), a place to publish to, the software bill of
materials, and the licence notices of the dependencies in the packages. The
actions are named by version as in the other workflows, not pinned by
commit as section 4 asks.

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

Tooling is decision D-17: Sparkle on macOS, where it already satisfies these
rules; on Windows our own updater around the signed manifest:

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
  optionally, `PARTIES_UPDATE_PUBLISHER`, which the release command sets. A
  build without them has no updater, and neither has a client that no
  installer put in its place, or that runs on a data directory of its own.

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

## 10. Documentation shipped with a release

| Document | Audience |
|---|---|
| [Self-hosting guide](../self-hosting.md): install, first run, backup, upgrade, what streams cost | Operators |
| Protocol reference, generated from the schema plus [03](03-protocol-v2.md) | Client and bot authors |
| Privacy statement: what the operator can see, what the project's services see | Everyone |
| `SECURITY.md`: how to report, response targets, supported versions | Researchers |
| Contributor guide and updated `AGENTS.md` | Contributors |
