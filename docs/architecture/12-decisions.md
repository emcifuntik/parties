# 12 — Decision log and open questions

> Status: Draft — 2026-11-10. Decisions are **proposed** unless marked
> **Decided by the owner**. Decisions marked "gated" are settled by a Phase 0
> spike.

## 1. Decisions

### D-01 — Migration strategy
**Proposed:** build the Rust system in parallel, freeze the C++ line, cut over
once. Protocol 2.0 is not wire-compatible with 1.4.
**Alternatives:** incremental replacement inside the C++ app; a Rust server
that first speaks 1.4.
**Why:** the authentication flaw (F1) and the role model cannot be fixed
compatibly, so any path through 1.4 ports work that is then discarded.
See [10](10-migration-plan.md) section 1.

### D-02 — QUIC stack (gated: transport spike)
**Proposed:** `quinn` with `rustls`, hidden behind `parties-transport`.
**Alternatives:** the official MsQuic Rust bindings (keeps today's tuning and
patches, keeps a C dependency and the patch maintenance); `quiche`;
`s2n-quic`.
**Why:** pure Rust on every target including iOS; a bounded drop-oldest
datagram buffer that the 1.3 work had to hand-build on MsQuic; a custom
socket hook that replaces patch 0001; a pluggable congestion controller; a
TLS exporter for channel binding.
**Risk:** congestion behaviour must be re-validated (R-01). MsQuic stays the
fallback.
**First evidence (2026-11-13):** `crates/parties-transport` implements the
transport profile, key pinning and the handshake of
[03](03-protocol-v2.md) on quinn 0.11.12 and rustls 0.23 with the `ring`
provider, and tests them over loopback. What the proposal assumed holds: the
datagram send buffer is bounded and drops the oldest; the TLS exporter is
available on both sides; stream limits and the connection's receive window
can be raised after authentication; a connection attempt can be refused,
ignored or sent a Retry before any state exists. Streams have priorities;
they are set, and their effect is not measured yet.
What had to be worked around: datagrams cannot be switched off before
authentication, so they are read and dropped; there is one stream receive
window for every kind of stream; a failed certificate check surfaces only as
a TLS alert, so the verifier records its own verdict; a dropped stream is
finished or stopped with code 0, so the crate resets it with a code of the
protocol; a close discards unsent data, so a final `AuthResult` is
acknowledged before the close. Not answered yet: behaviour under congestion
and loss, which is what the decision is gated on.
**Measured (2026-11-14):** `crates/parties-testkit` ports the impairment
relay and runs the scenarios of `tests/video_network_test.cpp` and
`tests/voice_congestion_test.cpp` against quinn 0.11.12, with the network
conditions and the thresholds of the C++ tests unchanged. Everything ran
at least three times, on loopback, on one Windows machine, in a release
build, every peer on a thread and a runtime of its own. Up to three
measurements ran at a time on the machine's 32 cores; the BBR scenarios
were then run three more times alone. The decision is not changed by this
entry: it records what was measured.

Each cell is how many runs met every threshold of the C++ test (of three
for CUBIC and NewReno, of six for BBR), and, where runs missed, viewer V's
frame rate against the least the test accepts, or what else was missed:

| Scenario | CUBIC, the default: `parties-transport` as it is | NewReno | BBR |
|---|---|---|---|
| `clean` | 3 of 3 | 3 of 3 | 6 of 6 |
| `steady-rtt-50ms` | 3 | 3 | 6 |
| `viewer-loss-10pct` | 0: 0.2–0.3 fps, needs 52 | 0: 0.0–0.2 | 6 |
| `loss-2pct` | 0: 33–44 fps, needs 55 | 0: 29–41 | 6 |
| `loss-10pct` | 0: 13–21 fps, needs 52 | 0: 3–5 | 5: one freeze of 417 ms, 400 allowed |
| `loss-25pct` | 0: 2.1–2.5 fps, needs 30 | 0: 0.1–0.3 | 6 |
| `burst-loss` | 0: 25–32 fps, needs 55 | 0: 29–39 | 6 |
| `rtt-300ms-3pct` | 0: 0.5–1.1 fps, needs 42 | 0: 0.1 | 5: one run had 18 clumped windows (16 allowed) and a 1.3 s freeze (1.2 s) |
| `viewer-collapse` | 3 | 3 | 2: 5, 5, 9 and 9 forced keyframes, 4 allowed |
| `sharer-collapse` | 3 | 3 | 6 |

- **No controller the library ships passes all ten.** CUBIC and NewReno
  take every loss for congestion, as CUBIC did on MsQuic: a viewer with
  10 % loss on its own link gets a frame every few seconds. Giving the
  send controller the connection's loss statistics, which
  `parties-transport` does not expose, changes none of CUBIC's results.
- **BBR passes the scenarios with loss without controlling anything.** On
  a stream that is limited by the application it never leaves start-up,
  where its window grows by every byte acknowledged (5 to 13 MB at the end
  of 27 of the first 30 runs) and, by its source, it does not probe for the
  round-trip time. Where a link carries less than is offered
  (`viewer-collapse`, 2 Mbit/s for a 4 Mbit/s track) it overdrives the
  link: the relay's queue dropped a third to two thirds of the packets in
  the runs that missed, and the viewer forced 5 to 9 keyframes on
  everyone. Nine more runs of that scenario with BBR under other settings
  (below) passed twice; in one the viewer saw nothing for 10 s.
- **Reordering is expensive.** The relay's jitter reorders packets, and the
  library declares a packet lost once three later ones are acknowledged:
  on the link that loses 2 % it counted 17–18 % lost and sent them again.
  It has no count of spurious losses, so the loss the flow control is fed
  is that 17 %, and "all acknowledged" comes a round trip late
  ([06](06-server-design.md) section 6.3). A threshold of 16 packets
  brought the count to 2.5 %; it did not change which scenarios pass.
- **`rtt-300ms-3pct` stays marginal with BBR**, and no setting moved it:
  5 of 6 runs passed with the stock settings, 4 of 6 with the reordering
  threshold at 16, 4 of 6 with that and 1,024 frame streams, 1 of 3 with
  1,024 streams alone. The runs that missed had 7 to 9 forced keyframes
  (5 allowed), 39–40 fps (42), a freeze of 1.3–2.1 s (1.2 s) or 17–21
  clumped windows (16).
- **Voice under congestion** (8 KB/s link, voice at twice that): with the
  ported 1.3 gate both directions pass, 0.86–1.01 s at the 95th percentile
  against 1.5 s allowed; the library's 32 KiB send buffer alone misses with
  2.33–2.35 s. The control stream kept flowing in every variant. Details in
  [06](06-server-design.md) section 6.3.
- **Voice next to video**: with BBR a listener lost what the path lost
  (12–13 % under burst loss, at 42 ms). With CUBIC the same path cost
  28–43 % of the voice, because video and voice share a window that loss
  keeps shut.
- **After a 2 s outage** (not a C++ scenario) video was back 1.6–1.7 s and
  voice 1.0–1.2 s after the path with CUBIC and NewReno; with BBR voice was
  back with the next datagram, and video after 41–81 ms in five runs and
  2.1 s in the sixth.
- **Timers.** On Windows the runtime's timer, which the library uses for
  pacing, loss detection and delayed acknowledgements, fired 15.3 ms late
  as the system gives it. The runs above woke the runtimes every 0.5 ms
  instead (about 2 ms measured). Repeating the BBR scenarios, and the three
  CUBIC ones that pass without loss, with the timer left alone gave results
  inside the same spread.
- **What `parties-transport` lacks for this**: the choice of congestion
  controller, the connection's statistics (packets sent and lost, the
  smallest round-trip time, the window), and the loss-detection settings.
  The columns other than the first were measured on endpoints the test kit
  builds on quinn directly, with the same transport profile and without
  the handshake of the protocol.

Not shown by this: anything on a real network; the C++ line on the same
machine (its thresholds are taken from its test sources, the C++ tests were
not run here); a custom congestion controller, which was not built; macOS,
Linux or iOS.

**A controller for media (2026-11-14):** `parties-transport` now chooses
its congestion controller and its loss detection (`TransportProfile`) and
reports the connection's statistics (`Connection::stats`), and it brings a
controller of its own, `CongestionControl::Media`, in the module
`congestion`. It is a model of the path in the BBR family, written as pure
logic with a simulated path for its tests: delivery-rate samples
(draft-cheng-iccrg-delivery-rate-estimation), a windowed maximum of the
bandwidth over 10 rounds that application-limited samples may raise but
not lower, a windowed minimum of the round-trip time over 10 s, start-up
with BBR's gain and its window capped at the target, a window of two
bandwidth-delay products after it, loss ignored unless it is persistent
congestion (as the C++ line's MsQuic patch 0003), ProbeRTT at one BDP (as
patch 0004) and only for a flow that has not been quiet for 5 s. Three
parts are not in BBR: a queue guard that cuts the estimate when the
round-trip time stays longer than the window explains for two rounds (a
path whose rate collapsed); a window that does not fall below the initial
window; and one packet beyond a stalled window every 50 ms, because the
library's timeout probes back off exponentially. The module documents
each part, what it follows and why it departs. The test kit selects it
with `PARTIES_TESTKIT_STACK=wrapped-media` (the profile
`TransportProfile::media`: this controller and a packet threshold of 6)
and now feeds the send controller the wrapped stack's loss statistics, as
it did on the raw stack. Measured as the entry above, at most two
measurements at a time; runs that passed / runs, and what the runs that
missed missed:

| Scenario | CUBIC (above) | BBR (above) | Media, `TransportProfile::media` | Media, packet threshold 3 |
|---|---|---|---|---|
| `clean` | 3 of 3 | 6 of 6 | 6 of 6 | 6 of 6 |
| `steady-rtt-50ms` | 3 | 6 | 6 | 5: one freeze of 114 ms, 100 allowed |
| `viewer-loss-10pct` | 0 | 6 | 6 | 5: viewer D's latency 311 ms at the 95th percentile, 300 allowed |
| `loss-2pct` | 0 | 6 | 6 | 6 |
| `loss-10pct` | 0 | 5 | 6 | 6 |
| `loss-25pct` | 0 | 6 | 6 | 6 |
| `burst-loss` | 0 | 6 | 6 | 6 |
| `rtt-300ms-3pct` | 0 | 5; 7 of 8 in later runs | 11 of 15 (3 of 6, 5 of 6 and 3 of 3 in three sets): 40.8 and 34.5 fps (42), freezes of 1.8 to 2.7 s (1.2 s), 20 clumped windows (16) | 4: 6 forced keyframes (5); 41.1 fps and a freeze of 1.7 s |
| `viewer-collapse` | 3 | 2 | 6, with 3 forced keyframes (4 allowed) and no packet dropped by the relay's queue | 6 |
| `sharer-collapse` | 3 | 6 | 6 | 6 |

- **Nine scenarios pass in every run; `rtt-300ms-3pct` does not reach five
  of six.** It is marginal for every controller here. What was tried, six
  runs each unless stated: a window of three BDPs for a flow that is quiet
  (4 of 6), eight BDPs (1 of 6), going back to start-up when a flow that
  left it application-limited wants more (1 of 6; it then drained to one
  BDP each time), packet thresholds of 3 (4 of 6), 6 (11 of 15 over three
  sets), 8 (3 of 6) and 16 (2 of 6), a time threshold of 1.5 (1 of 3). In
  the runs that miss, the publisher stays at 4 Mbit/s and the server's
  backlog gate drops frames toward viewer V; in the runs that pass, the
  publisher's send controller has gone down to 2 Mbit/s. quinn's BBR passes
  more often because its window is never the limit. The default therefore
  stays CUBIC, as the acceptance bar of this work asked; the media profile
  is offered next to it.
- **Reordering and loss detection.** The relay's jitter reorders packets
  and the library credits no packet it declared lost. On the link that
  loses 2 %, the share declared lost was 16.9–17.6 % with a packet
  threshold of 3, 3.5–4.4 % with 6, 2.4–2.8 % with 8, 2.4–3.0 % with 16,
  and 2.7–2.9 % with a time threshold of 1.5 instead; on the link that
  loses 10 %, 23.7–25.9 % with 3 and 11.3–11.8 % with 6. Larger thresholds
  find a real loss later: with 16 the 300 ms path had more clumped windows
  (17 to 20, 16 allowed). The media profile takes 6; the library's default
  of 3 stays in the default profile.
- **Datagrams beside a saturating stream** (the 2 Mbit/s uplink of
  [06](06-server-design.md) section 6.3): with the media profile the
  voice median was 71–77 ms and the control round trip 85–94 ms, with the
  bulk stream at 2.1 Mbit/s and no packet dropped by the relay's queue;
  with the default, measured again, 192–198 ms and 207–217 ms, with 68–70
  packets dropped.
- **Voice under congestion** (8 KB/s link, the ported gate): 0.47 s at the
  95th percentile in both directions, three runs each, against 0.86–1.01 s
  above and 1.5 s allowed.
- **After a 2 s outage**: voice back 19–60 ms after the path, video 47–87 ms
  in about one run of three and about 1.6 s in the others. Without the probe beyond a stalled
  window voice took 1.1–1.2 s, as with CUBIC: a full window holds
  datagrams too. Why video still waits 1.6 s in most runs was not found.
- **Not measured on the media profile**: `rtt-300ms-3pct` beyond the 15
  runs above, anything on a real network, and the media controller as the
  sender of a file transfer next to video.

### D-03 — Control-plane encoding
**Proposed:** Protocol Buffers with `prost`; fixed binary headers for media.
**Alternatives:** keep hand-written serialization; `postcard` or `bincode`
(compact but Rust-only, which shuts out third-party clients and bots);
FlatBuffers or Cap'n Proto.
**Why:** schema evolution rules that tooling can check, and a format other
languages can read.

### D-04 — UI toolkit
**Decided by the owner (2026-11-10):** [lurq](https://github.com/ivanzaida/lurq),
a Rust toolkit with typed component builders, reactive signals and
`wgpu`/DX12 renderers (MIT).
**Supersedes:** the earlier proposal of Slint with egui as fallback.
**Consequences:** the application needs four things lurq's guide does not
document today; they are work items, listed in
[08](08-client-design.md) section 6.1: importing GPU textures the app already
owns (zero-copy video), a shell for iOS, an accessibility tree, and a shared
GPU device between the UI and the video pipeline. (The first and the last are
answered on Windows since 2026-12-22 by lurq's `CardFrames`; section 6.4 there. lurq 0.85 has the
first on Metal as well, which the client uses since the same day, and a shell for iOS.) Tray, global hotkeys and
native menus on Windows stay outside the toolkit.
**First evidence (2026-11-12):** the chat window of the Glass design was built
on lurq 0.60 in `crates/parties-ui`. It matches the design picture closely
(panel edges on the same pixels, sampled colours within 2/255), costs 1.5 ms
of work per frame and draws nothing while idle. Backdrop blur, the one thing
the design needed and 0.60 lacked, was added to lurq's master the same day
and released in 0.61.0 on 2026-11-13, which the window builds against (from
crates.io, with no local patch). Gradient borders
and Windows snap layouts are still missing; details in
[08](08-client-design.md) section 6.1. The owner asked
how lurq compares with GPUI; the comparison was described but not run.

### D-05 — Async runtime
**Proposed:** `tokio`.

### D-06 — Server storage
**Proposed:** SQLite through `rusqlite`, one writer thread, a small reader
pool, embedded forward-only migrations.
**Alternatives:** PostgreSQL (operational burden for self-hosters);
`sqlx` (async and compile-time-checked queries, heavier build).

### D-07 — User identity
**Proposed:** Ed25519 identity from a recovery phrase with a versioned
derivation: v1 kept for import, standard BIP-39 for new identities. The root
key lives in the OS keystore. Device keys and per-server identities are
reserved in the protocol and built after launch.
**Overturned in part by D-37 (2026-12-16):** there is no v1 derivation and
no import; BIP-39 is the only derivation.

### D-08 — Server trust
**Proposed:** a long-term server identity key, pinned by clients. Join
links carry the key. CA-issued certificates are optional. A new key is never
trusted silently, and a changed key is a hard failure unless a rotation
statement is presented. See [04](04-connection-security.md) section 4.

### D-09 — Joining a server
**Proposed:** join policies (open, password, join code, approval) decide
how an identity becomes a member; after that the key is enough. The
per-connection shared password goes away.

### D-10 — Permission model
**Proposed:** Discord's resolution algorithm, a strict role hierarchy with a
no-escalation rule, and numeric role limits. See
[05](05-permissions-and-roles.md).

### D-11 — End-to-end media encryption
**Proposed:** not in 2.0. The packet layout reserves what it needs. The
product must state plainly that the server operator can access media; the
README claim was corrected on 2026-12-22.
**Alternative:** make it a 2.0 requirement, at the cost of a later launch
(key agreement for groups is a project of its own).
**Needs from the owner:** priority (question Q6).

### D-12 — Video codecs: Rust wrappers, no bridge
**Decided by the owner (2026-11-10):** write Rust wrappers for AMD AMF and
for NVIDIA's Video Codec SDK (NVENC and NVDEC), and port the `encdec`
library to Rust on top of them. No C++ from this repository ships in a Rust
build.
**Supersedes:** the earlier proposal to link the existing `encdec` library
temporarily behind a feature flag.
**Consequences:** the vendor backends are on the critical path of the video
phase instead of being deferred. Structure and order are in
[08](08-client-design.md) section 5.4.

### D-13 — Repository layout
**Decided by the owner (2026-11-12):** the Cargo workspace lives at the root
of this repository, until 2026-12-23 next to the C++ version, which then left
the branch and is kept in the branch `legacy`. It was created that day (`Cargo.toml`, `crates/`, `rust-toolchain.toml`, `.github/workflows/rust.yml`).
**Alternative:** a new repository (clean history, but the port loses direct
access to the code, tests and documents it is porting).

### D-14 — Sessions
**Proposed:** the protocol and core support several sessions per identity and
several server connections per client. The launch UI may expose one
connection at a time.

### D-15 — Identifiers
**Proposed:** 64-bit time-sortable ids on the control plane; 32-bit track ids
on the media plane.

### D-16 — Audio processing (gated: listening test in Phase 0–2)
**Proposed:** libopus; a Rust RNNoise port for suppression; WebRTC audio
processing for echo cancellation and gain on Windows and macOS; the system
voice-processing unit on iOS.
**Alternative:** keep speexdsp (simplest port, weakest canceller).
**First evidence (2026-11-16):** D-32 compares the candidates on a
simulated room and records what was built. The listening test is still to
be done.
**Since 2026-12-24** the suppressor is DeepFilterNet3, not RNNoise: D-47.

### D-17 — Update mechanism
**Decided by the owner (confirmed 2026-12-22), for Windows:** our own small
installer and updater in Rust.
**Proposed, for macOS:** our own updater too. It is built. The owner was told
on 2026-12-22 and has not decided. The proposal before it was Sparkle.

- **Tooling.** `crates/parties-update` (what a release is and how it is
  verified) is shared by the client, the installer (`apps/parties-setup`)
  and the release command (`apps/parties-release`). No NSIS, Inno Setup or
  WiX: verification, replacing the files and the restart have to be ours
  either way, and what those tools add to that is a second language and a
  tool on the build machine.
- **Why not Sparkle on macOS.** `parties-update` already verifies the
  manifest, refuses replays and does the staged rollout, with one key and one
  feed for all systems. Sparkle would add a second feed, a second signature, a
  framework with helper programs inside the bundle, and a window of its own
  beside the card in the settings.
- **On a Mac there is no installer.** The package is the disk image people
  download. The client takes the bundle out of it, checks it, and lets it
  change places with its own in one step
  ([11](11-quality-and-release.md) section 6.1). It updates itself only where
  its user may write, and never asks for a password.
- **Per user, on Windows.** `%LOCALAPPDATA%\Programs\Parties`, without elevation. An
  update needs no administrator, and nothing of the updater ever runs with
  more rights than the client has.
- **Trust.** The manifest is signed with an Ed25519 release key that is
  separate from code signing; its public half is compiled into the client.
  Every rule of [11](11-quality-and-release.md) section 6 holds.
- **Where the key is (decided by the owner, 2026-12-23).** It is a secret on GitHub, so that a
  release that is started by hand signs and publishes itself. The rule before was that it never
  leaves an offline medium; now a copy of it is there. **What that costs:** whoever takes over the
  owner's account on GitHub, or gets something into the release command, can sign an update for
  every client, and no second thing stands against it. With an offline key they could not. **What is
  left against it:** the key is in the environment `release`, which gives it out only after the
  owner approved that run and only to the branches named there; one step of one job has it, and that
  job compiles nothing. Whoever has the key alone still needs the signature of the publisher, which
  a client asks for on both systems; but those secrets are on GitHub too. If the key was stolen,
  users have to install by hand a client with another one.
- **Authenticode and the Developer ID are those of 1.x.** The workflow
  `client-packages.yml` signs with the same certificates and secrets on both
  systems, and never in a job that compiles
  ([11](11-quality-and-release.md) section 5.7). It did so for the first
  time on 2026-12-23, for `2.0.0-beta.1`. A client checks
  the publisher only when its build names the one it expects: the name in the
  certificate, or on a Mac the developer team.
- **Settings of a build.** The address of the feed and the public release
  key are given to the build. A build without them has no updater, and its
  window says nothing about updates.
- **Channels (decided by the owner, 2026-12-23).** `stable` and `beta` as before, and
  beside them features: test builds with a name of their own, which a user finds in
  the settings with Ctrl held (Command on a Mac), not by chance. **What follows from
  that, built and not put to the owner one by one:** a client follows at most one
  feature, before its `stable` or `beta`; to go in and out may lead to an older
  version, never to one that cannot open the user's data; a feature that is removed
  from the feed (the answer 410, and no other) sends its users back to the channel
  they had set; a package says which channel its client was made for, and the release
  command signs it for no other.
  Rules: [11](11-quality-and-release.md) section 6.
- **The user chooses the moment.** The client downloads in the background
  and shows that an update is ready. It never restarts by itself, and asks
  a second time during a call. A user who joins a call after they asked for
  the restart, while the update is being installed, is not cut off: the
  installation stops, and the update stays ready.

**Known limits.** A manifest does not expire: whoever controls the feed can
hold clients on the version they have by serving the newest manifest those
clients know. On a channel a client has asked before, they cannot give it an older one
(it is dated since 2026-12-22, and a client refuses one from before the newest it has
seen). **Clients on a feature are less protected:** whoever controls the feed can say
that the feature is gone, and offer them an old release that was signed for `stable` or
`beta`, of a lower version too, when they have not seen a newer one there. The user still
has to press "Restart to update", and it is never one that cannot open their data. The
other way would be to leave people on a build nobody maintains any more; a test
pins what is possible (`crates/parties-update/src/check/tests.rs`). The list of
features is not signed: whoever controls the feed can hide one or name one that does not
exist, and cannot have anything installed by it. The key is replaced by a release that is
signed with the old key and carries the new one; if the old key is lost,
users have to install by hand.

### D-18 — Licensing
**Proposed:** the project stays MIT. Dependencies must be permissively
licensed unless an exception is recorded here. lurq is MIT. Known items to
clear: the WebRTC audio library, the redistribution terms of the AMF and
NVIDIA SDK headers the wrappers are generated from, and H.265, which is used
only through operating-system and hardware encoders and decoders. The AMF
headers carry an MIT notice, which `parties-amf` reproduces next to the
declarations it derives from them; the same notice says that AMD grants no
licence to the codec standards themselves. The three
NVIDIA headers each carry the MIT licence, limited to that header; the notice
ships with the wrapper (`crates/parties-nvcodec/LICENSE-NVIDIA`, and
`crates/parties-amf/LICENSE-AMD` for the other). Still to
confirm before `parties-nvcodec` is published: the parts of the newer SDK
that were added to `cuviddec.h` by hand, and the CUDA driver subset, which
restates names and layouts of a header under NVIDIA's CUDA licence.
Software H.264 (`parties-encdec`, feature `software-h264`) is Cisco's
OpenH264 (BSD-2-Clause) compiled from source by `openh264-sys2`, as the C++
client links it from vcpkg: Cisco's offer to pay the H.264 patent royalties
covers only the binary Cisco distributes, so it does not apply to either
build. That is a patent question, not a copyright one, and is recorded here
to be cleared with the rest.

Recorded exceptions to the allow-list of
[11](11-quality-and-release.md) section 4, found on 2026-12-22 in the
licence fields of the locked dependencies; `deny.toml` names the same ones
and nothing else. The first three rows are permissive, as this decision
asks; the last is **for the owner to confirm**:

| Crate | Licence | Where |
|---|---|---|
| `clipboard-win`, `error-code` | BSL-1.0 | The clipboard of the Windows client |
| `to_method` | CC0-1.0 | `rav1d`, the AV1 decoder of the client |
| `target-lexicon` | Apache-2.0 WITH LLVM-exception | Only while building the client on Linux, which is not shipped |
| `option-ext` | MPL-2.0 (weak copyleft, for changes of its own files) | `tray-icon` on Linux only: a client that is not shipped |

Every package carries the licence texts of what is in it, and each program
has a bill of materials: [11](11-quality-and-release.md) section 5.4. What
that work found on 2026-12-22, **for the owner to confirm**:

- **Sounds.** Three of the thirteen files are exactly what the synthesiser of
  `sounds/generate.py` makes (the third, of a mention, since 2026-12-26). The other ten were made another way; the script
  names the Fluid (R3) SoundFont (MIT) as its default instruments, so the
  notices name it. Which one was used is written nowhere.
- **AV1.** The patent licence of the Alliance for Open Media asks to be given
  with every implementation, and is in the notices with the decoder.
- **`libasound` in the container image** is under the LGPL 2.1. The image
  names the source package at Debian; whether that is enough, or the project
  must offer the source itself, is open. It goes away when `partiesctl` is
  built without the audio devices, which it does not use.
- **The network of the noise suppression** (2026-12-24). DeepFilterNet3 is
  given under the MIT licence or the Apache licence 2.0, at our choice; the MIT
  text is in the repository beside the model and in the notices. `tract` and
  what it brings, about 35 crates, are under licences of the allow-list by what they
  declare; `cargo deny` has not been run on them locally.
- **Fonts.** Three are built into the client: Inter and Geist Mono, both
  under the SIL Open Font License 1.1 (D-46), whose texts are in the notices,
  and the icon font of lurq, which its author draws and gives under the MIT
  licence with the toolkit.

### D-19 — Codec negotiation
**Proposed:** participants advertise what they can decode; the publisher
picks a codec everyone in the room supports, with H.264 as the floor. The
bundled software H.265 decoder is dropped.

### D-20 — No 0-RTT, no resumption in 2.0
**Proposed:** both off. Authentication never depends on TLS session state.

### D-21 — Performance is a requirement, not a goal
**Decided by the owner (2026-11-10):** the rewrite aims for "perfect
performance": zero-copy wherever possible, no leaks, minimal memory use.
**How it is made checkable:** copy counts per media path, memory ceilings per
scenario and leak gates in CI. See [02](02-target-architecture.md) section 10
and [11](11-quality-and-release.md) section 9.

### D-22 — Members are shown online and offline
**Decided by the owner (2026-11-10).** The client shows every member of a
server with their presence, not only the people currently in voice. Design in
[13](13-profiles-access-and-hardware-keys.md) section 2.

### D-23 — Profile pictures are synchronised by hash
**Decided by the owner (2026-11-10).** The picture is stored on the client.
On connect the client sends its SHA-512; the server asks for the bytes only
when the hash differs from what it holds. Design in
[13](13-profiles-access-and-hardware-keys.md) section 3.

### D-24 — Rename yourself by double-clicking your own name
**Decided by the owner (2026-11-10).** Design in
[13](13-profiles-access-and-hardware-keys.md) section 4.

### D-25 — Join codes
**Decided by the owner (2026-11-10).** Members with the right permission
create single-use codes. A new user who presents one becomes a member; the
server remembers their identity key and lets them in from then on.
This is the concrete form of the "invites" in the earlier drafts. Design in
[13](13-profiles-access-and-hardware-keys.md) section 5. Since 2026-12-16 a
code also carries the address and the key of its server (D-34).

### D-26 — Optional hardware-backed identity (YubiKey)
**Decided by the owner (2026-11-10):** a user may authenticate with a key
held on a YubiKey instead of a key held in software.
**Proposed mechanism:** FIDO2 first, because it works with every current
YubiKey and with other security keys, with an account able to hold several
keys so that losing one is not losing the account. Design and open points in
[13](13-profiles-access-and-hardware-keys.md) section 6.
**As built (2026-12-20, to be confirmed by the owner):** the mechanism of
section 6.2 (the security key signs every sign-in) is not built: the server
and the transport refuse its algorithms. So that the control in the client
works, the 2.0 client derives the identity key from the security key
(`hmac-secret`, as D-28 does from a passkey), asks the key once per start,
and holds what it gives in memory only: never in the keystore, never on
disk, and with no recovery phrase. This is weaker than the decision reads
(the key is in the client's memory while it runs) and is said so in
[13](13-profiles-access-and-hardware-keys.md) section 6.7. Q10 and Q11
stay open for the mechanism of 6.2.

### D-27 — Ownership and removal are host operations
**Decided by the owner (2026-11-11):** servers are self-hosted, so deleting a
server and changing its owner are not possible outside the server's
configuration. The client has no "danger zone" and the protocol has no
`TransferOwnership` or delete-server request.
**How it is done instead:** the owner is set by `[owner] key` in `server.toml`
(or by `parties-server owner reset` on the host); a server is removed by
stopping it and deleting its data directory. See
[07](07-server-management.md) sections 2 and 8.
**Answered 2026-12-16 (D-34):** the first owner is whoever joins with the
join code the server prints at its first start; `[owner] key` stays for
unattended deployments. The claim link, its token and `ClaimOwnership` are
gone.

### D-28 — The identity key can be kept in a passkey
**Decided by the owner (2026-11-11):** passkeys are supported, and the passkey
is where the key is kept ("we save our key in a passkey"). Optional, next to
"on this device" and "on a hardware key".
**Purpose, in the owner's words:** not security; it is there so the key does
not get lost.
**Mechanism (accepted by the owner, Q12):** the key is derived from the
passkey through the PRF extension, so the same passkey gives the same identity
on every device it is synchronised to, and the server and the protocol do not
change. An existing identity gets a passkey as a second, linked key.
**Unlocking (decided, Q13):** once per device; after that the key is also in
the OS keystore, like a software key. Design, platform support and risks in
[13](13-profiles-access-and-hardware-keys.md) section 7.
**Open:** a Phase 0 spike must show that the derived key is identical across
devices.
**As built (2026-12-20):** on Windows through `webauthn.dll`, with the
relying-party id `parties.app` (D-50). The recovery phrase of such an
identity is shown like any other. The spike has not been run: the code was
written against the header and has not met a real authenticator
([13](13-profiles-access-and-hardware-keys.md) section 7.5, "Windows, as
built").

### D-29 — The user interface calls a server a "party"
**Decided by the owner (2026-11-11):** everywhere in the client a server is a
"party" (plural "parties"), not a "space". The protocol, the server and these
documents keep the word "server".

### D-30 — What the first version leaves out
**Decided by the owner (2026-11-12):** not everything that was drawn or
specified is built in the first version. Left out, and removed from the Glass
frames so that the design shows what is built:

| Left out | Meaning |
|---|---|
| Signed-in devices | No list of the user's sessions in the client and no remote sign-out |
| The "Global shortcuts" settings | The two toggles are gone. Shortcuts and push-to-talk keep working while the client is in the background, as in 1.x, without a setting (this reading is the assistant's; the owner named the card) |
| Direct messages | No "Message" action on a member. [09](09-feature-parity.md) moves it from "Soon" to "Later" |
| Status text, "Invisible", automatic idle | Presence is Online, Idle or Do not disturb, set by hand; Offline comes from the server |

Kept, although they were offered for removal: the audit log and the
statistics in the party settings, and hardware keys.

### D-31 — Order of work
**Decided by the owner (2026-11-12):** implementation starts on two tracks at
once: the foundations of [10](10-migration-plan.md) Phase 0 (workspace, lints,
CI, `parties-perm`) and the window shell of the Glass design in lurq on
fixture data, which also tests lurq against the design (backdrop blur, frame
time).

### D-32 — Echo canceller and gain control (narrows D-16; listening test still to be done)
**Decided by the owner (2026-12-16)**, as proposed on 2026-11-16: the
dependency on `sonora` is accepted. Echo cancellation is AEC3, the
canceller of the WebRTC audio processing module, through `sonora` 0.3, a
port of that module to Rust (BSD-3-Clause, no C or C++ to build). Gain
control is the stage `parties-audio` has of its own (`gain`). Both sit
behind the two switches of the page "Voice and audio" and are off by
default, as in 1.x (Q18). The canceller is behind the feature `aec3` of
`parties-audio`: without it the crate builds with no canceller and the
switch changes nothing, so the dependency can be taken out again in one
line.
**What 1.x had:** the C++ client cancels echo with the MDF canceller of
speexdsp (two reference channels, 200 ms of filter, no residual
suppression: `client/src/echo_canceller.cpp`). It has no gain control on
the microphone; its "normalise" levels what is received.

**The options**, for a pipeline of 48 kHz in 10 ms blocks that may not
allocate per block, with a reference taken where the mix is handed to the
playback device and a delay to the microphone that is unknown and drifts
(two devices, two clocks). "Built here" is Windows 11, the pinned Rust
1.97.1 for `x86_64-pc-windows-msvc`, Visual Studio 2026 and LLVM, in a
scratch crate that is not in the tree.

| Option | Licence | Needs at build time | Built here | Finds the delay, follows a drifting clock | In the pipeline |
|---|---|---|---|---|---|
| `sonora` 0.3.0: the WebRTC module (AEC3, AGC2, noise suppression, high-pass) ported to Rust from M145 with fixes up to M156 | BSD-3-Clause | Rust only | Yes | Finds it itself (64 ms reported for 70) and finds it again after a jump. No correction for drift: see below | 10 ms blocks of `f32` at 48 kHz, mono or stereo reference. No allocation per block (its own test and ours). 9 ms of delay. 37 µs a block here, 42 to 56 with a stereo reference |
| `aec3` 0.4.0: another port of AEC3 to Rust, with noise suppression and AGC2, behind a graph of nodes | MIT or BSD-3-Clause | Rust only | Yes | As above: the same algorithm, the same numbers within 1 dB | Its API says of itself that it is still moving; every block passes through a packet queue. 89 µs a block |
| `webrtc-audio-processing` 2.1.0: bindings to the C++ module as the PulseAudio project packages it | BSD-3-Clause | meson, ninja, a C++ compiler, `cp`, `nm`, `objcopy`, libclang; or the library installed and found through pkg-config | **No.** With `bundled`, meson took MinGW's gcc from the path and built a GNU `.a`; then the crate's own C++ shim failed under `cl.exe` (`D8021: invalid numeric argument '/Wno-unused-parameter'`). Its build script assumes Unix tools and library names throughout | As AEC3 (not measured: it did not build) | Would fit, as the ports do |
| speexdsp (MDF canceller, optional preprocessor) through `aec-rs` 1.0.0 | MIT (wrapper), BSD (speexdsp) | CMake, a C compiler, libclang | With the Ninja generator only; the default Visual Studio generator failed on the length of the paths in the build directory. `speexdsp-sys` 0.1.2, the other wrapper, wants the library through pkg-config and was not tried further | Does neither. The caller must hand it a reference that is already aligned to within its filter (200 ms). No drift tolerance to speak of | 16-bit blocks; `aec-rs` gives it one reference channel. No delay added. 182 µs a block, 240 with the preprocessor |
| What the system has: on Windows the communications processing mode of a WASAPI capture stream (the vendor's effects, or Windows 11's "Voice Clarity" where the vendor has none; `IAcousticEchoCancellationControl` chooses the reference endpoint from build 22621 on), or the older Voice Capture DSP; on Apple systems the voice-processing I/O unit | Part of the system | Nothing to build, but `cpal` 0.18 reaches none of them: a device backend of our own on each system, with `unsafe` | Not tried: it cannot be tested without devices | The system does both, with the device's own timestamps: the one option that sees the real delay. Its reference is everything the output device plays, from every program | Changes more than the canceller: the capture format and its bandwidth are the system's (the Voice Capture DSP gives 8 to 22.05 kHz, mono, 16 bit), and what it does differs from machine to machine and cannot be tested here. Already planned for iOS (section 4 of [08](08-client-design.md)) |
| Writing one: a partitioned-block frequency-domain adaptive filter, a double-talk detector, a residual suppressor | Ours | Nothing | Not written | Only what we write | A minimal honest one is speexdsp's MDF again: two to three weeks to reach its numbers below, and no delay estimator yet. Reaching AEC3 is the work of a team for years. No reason for it while two ports of AEC3 exist |

**Measured** in a simulated room (`crates/parties-audio/tests/common/room.rs`:
a far end like speech at -20 dB, two loudspeakers 10 dB down at the
microphone, 96 reflections over 120 ms, noise at -66 dB, 70 ms between
handing the reference over and the echo). Computed signals, the same on
every run; not a listening test, and one room. "Down" is the echo return
loss enhancement: how far below the echo at the microphone the output is.

| | AEC3 (`sonora`) | AEC3 (`aec3`) | speexdsp | speexdsp with preprocessor | Nothing |
|---|---|---|---|---|---|
| Far end alone, seconds 10 to 20 | 44.7 dB down | 44.9 | 24.6 | 29.2 | 0 |
| 20 dB down from second | 0 | 0 | 8 | 4 | never |
| Two loudspeakers that differ, seconds 10 to 20 | 27.2 dB | 25.0 | 19.5 (one reference channel) | 24.0 | 0 |
| Double talk, talker 1 dB below the echo: gain of the talker against the talker alone | 0.50 (output 3.3 dB lower) | 0.51 | 1.00 | 0.95 | 1.00 |
| The same: talker against everything else in the output | 0.5 dB | 0.8 dB | 18.9 dB | 16.4 dB | -1.0 dB |
| Microphone clock 100 ppm fast, seconds 10 to 60 | 17.1 dB; 12 of 50 seconds under 20 dB, the worst at 4 | 16.1 | 6.3 | 11.0 | 0 |
| Delay jumps from 70 to 110 ms, the room changes: 20 dB again after | 3 s | 1 s | 14 s | 6 s | never |

The times per block in the first table are one run each on this machine:
the two ports in a release build, speexdsp's C as its own CMake builds it.

What that says:

- **AEC3 removes far more echo, at once, and finds a delay nobody told
  it.** speexdsp needs seconds, leaves the echo 25 dB down where it is
  still heard as echo, and depends on the caller for the alignment.
- **AEC3 pays for it in double talk.** While both ends speak it takes the
  talker in the room down with the echo: half the amplitude when the echo
  is as loud as the talker, about an eighth less when the echo is 18 dB
  quieter. speexdsp does not touch the talker. Which is worse to listen to
  is what the listening test of D-16 is for.
- **Neither handles two clocks.** With 100 ppm between microphone and
  loudspeakers (a USB microphone beside the sound card of the main
  board), AEC3 lets echo through in about one second in four, mostly
  hisses; speexdsp barely cancels at all. The remedy is known (measure the
  difference of the clocks from the two streams, resample the reference)
  and is not built.

**Gain control.** `parties_audio::gain` against the AGC2 that comes with
`sonora`: AGC2 runs a second neural voice detector beside the suppressor and
moves at 6 dB a second; ours takes the suppressor's verdict (D-47), which the
chain already has, rises at 10 dB a second and falls at 60, and has a limiter
that keeps every sample below -1 dB. Tested on level steps
(`gain.rs`): a talker 22 dB too quiet is at the target after 2.2 s and
never above it; one 17 dB too loud after 0.3 s without a clipped sample;
noise and silence are not raised; the gain does not move between words.
Without noise suppression it judges by level, which is cruder. AGC2 is
one line away should ours fall short.

**For the owner to decide:**

- Whether `sonora` may be depended on. It is young (0.3.0), lives in the
  repository of one author, and its README says the port was made with
  the help of an AI; against that, the same README says the 2,400 tests
  of the C++ module run against it in its CI and that the CI builds and
  tests on Windows, macOS, iOS, Android and Linux (here it was built and
  run on Windows only), and a second, independent port gives the same
  numbers on our room. Licence: BSD-3-Clause as the C++. Patents: Google's
  grant is written for its own code package; whether it reaches a port is
  the item D-18 already lists as "the WebRTC audio library".
- The listening test of D-16, now with something to listen to: AEC3 as
  built, on real loudspeakers, with two people talking over each other.
- Whether a new installation has echo cancellation on (Q18). On
  headphones it is not needed, costs 9 ms and passes the microphone
  through a filter bank.
- Whether to build the correction for two clocks, or to go to the
  system's processing on Windows as an option, which needs a WASAPI
  backend of our own.

### D-33 — The window's renderer on Windows
**Over since 2026-12-23: wgpu draws the window everywhere.** The author of
lurq is going to remove the toolkit's own Direct3D 12 renderer, as the owner
reported, and the option `--renderer` went with it. The large blocks that were
the reason for it are gone: since 0.85 lurq asks wgpu for memory sparingly.
What the change costs is in [08](08-client-design.md) section 9.1.

**What was decided before, by the owner (2026-12-16), as a trial:** on Windows the window was
drawn by lurq's own Direct3D 12 renderer; `--renderer wgpu` selects the
wgpu renderer, which stays the one everywhere else. The reason is memory:
the same client holds about 150 MB less on the graphics card and 30 MB
less of working set ([08](08-client-design.md) section 9.1), most of it
blocks that wgpu reserves and a user interface never fills
([lurq issue 131](https://github.com/ivanzaida/lurq/issues/131)).
**What it leaves open:** the captures of the room, a share, a watched
stream and the menus looked the same on both, but resizing, minimising
and the settings pages were not looked at on this renderer. (A decoder's
textures are drawn by it since 2026-12-22, [08](08-client-design.md)
section 6.4.)
A fault that shows only on this renderer is a reason to go back.

### D-34 — Join codes carry the address; the first code makes the owner; access is bound to the public key
**Decided by the owner (2026-12-16),** four decisions taken together. What
was made of each is in the documents named; what the owner left open and was
decided while building is marked "chosen" and can be changed like any other
decision.

1. **A join code carries the address of its server.** One code holds the
   public address the host configured, the port, the secret and the
   server's key. Form, lengths and examples:
   [13](13-profiles-access-and-hardware-keys.md) section 5.5. Decided by
   the owner (2026-12-16, after he saw the first form, which carried the
   whole 256-bit key in Base32 and was about eighty symbols): the code is
   written in base64url, and in place of the key it carries a 128-bit hash
   of the server's key. The handshake accepts exactly a server whose key
   has that hash and then pins the whole key; a second key with the same
   hash costs about 2^128 work. A 16-bit checksum of the key and
   compression were considered by him and dropped. A code is 44 characters
   for an IPv4 address and 55 for a host name of fifteen characters.
   Chosen: the hash is a labelled SHA-256 of its own and not the
   fingerprint cut short; the check over the whole code is a CRC-24, since
   the BCH code of the first form was one over 32 symbols; the link carries
   the same hash (`#h=`) and nothing else (the link with the whole key,
   `#k=`, went with D-37); the codes of the first form are not accepted, as
   nothing was released with them. Chosen: a server without a public address makes no codes and
   says which setting is missing, and does not fall back to an address it
   guessed ([07](07-server-management.md) section 2). Chosen: the
   ten-symbol codes of before are not accepted; nothing was released with
   them. The `parties://` link stays as a second spelling of the same data,
   for QR codes.
2. **"Add by address" goes.** The window adds a party with a join code and
   in no other way: one field, which says what the code holds before
   anything is sent, and then the party's name once the server answered
   ([08](08-client-design.md) section 6.4, "The server query: the join
   dialog"). Chosen (C-7 and the join-dialog finding of
   [14](14-conflicts-review.md)): the answer to the server query names the
   key it is signed with, so the name is shown for any code whose hash
   that key has, and no longer only for a party that is saved already.
   The first contact by address, with six words to compare (Q15), is
   therefore no longer reachable from the join dialog. Chosen: a party that
   needs no code is added with a code without a secret, which is not
   single-use because it is no credential
   ([13](13-profiles-access-and-hardware-keys.md) section 5.2).
3. **The first start prints an invite.** A server without an owner prints a
   join code, and whoever joins with it becomes the owner
   ([07](07-server-management.md) section 2). Chosen: this replaces the
   claim token instead of standing beside it (one way to do a thing):
   `owner_claim_token`, `ClaimOwnership` and `partiesctl owner claim` are
   removed. `[owner] key` stays. Chosen: the first code does not expire; it
   is printed at every start until it is used, and kept between starts in a
   file only the server's account can read.
4. **Root access is bound to the public key, never to a fingerprint.**
   Every place that grants or refuses was checked. One decided by something
   other than the key and was changed: the 1.x importer matched
   `root_fingerprints` against the fingerprint text stored in the 1.x
   database, which is whatever that file says; it was made to compute the
   fingerprint from the user's public key, and was then removed with the
   rest of the import (D-37). Everything else
   already decided by the whole key: members, bans, the configured owner,
   role grants (by member id, which stands for a key), the client's pins
   and the trust dialogs, whose words and fingerprints are shown for people
   and never compared by the program.

### D-35 — Plugins: sandboxed WebAssembly (planned, not started)
**Decided by the owner (2026-12-16) as a plan; no work on it has begun,**
and none is to begin before the owner says so. This reverses the "No" the
feature table had for a plugin SDK ([09](09-feature-parity.md)).

What the owner decided:

- **Runtime.** Plugins are WebAssembly run by `wasmtime`, against the
  WASI 0.3 standard.
- **Sandbox.** A plugin is confined. It reads and writes files only in a
  folder made for it, which is the root of every path it can name; nothing
  outside that folder exists for it.
- **Network.** A plugin may make HTTPS requests to web sites. WASI has an
  interface for outgoing HTTP that the host carries out (`wasi:http`), so
  the plugin gets requests and never a socket.
- **The first plugin: a chronicler.** Turned on for a channel, it writes
  down continuously what is said there, as text, one record per day, so
  that what was discussed in a meeting is not forgotten.

What the owner added the same day, when asked where plugins run:

- **A plugin runs on the host**, that is in the server, not in a client.
- **The host decodes the voices** of the channel for a plugin that needs
  them and hands them to it as a stream. This is a deliberate exception to
  "the server forwards and never decodes": it holds only for a channel a
  plugin was turned on for, and only for the plugin host. The chronicler
  streams that sound to the API of a speech-to-text service over HTTPS.
- **The members must see it in the interface.** Two ways were named and
  neither chosen: plugins get a part in the client as well, or a plugin can
  set a status on a channel, which the client shows (a small microphone,
  for the chronicler). The design of this is left to whoever builds it; the
  second way needs no plugin code in the client and is the one to start
  from.

What is still open and has to be settled before it is built:

- **What a plugin is given beyond files and HTTPS**: the interface through
  which it receives the sound or the text of a channel, sets a channel's
  status, posts messages and is configured. This is the plugin API proper
  and does not exist.
- **Which speech-to-text service**, who chooses it and who holds its key.
  What is said in the channel goes to that third party; the indicator and
  the text that explains it must say so.
- **Who may install and turn on a plugin**, which web sites it may reach
  (any, or a list the plugin declares and the host approves), and the
  limits on its memory, processor time and disk.
- **What decoding costs the server**: Opus decoding of every speaker of a
  channel, for as long as the plugin is on.
- **The state of WASI 0.3 in `wasmtime`** at the time the work starts, to
  be looked up then.
- **The gate.** A chronicler is a recording that leaves the server, and
  recording is "Later" in the feature table because it needs the consent
  of who is recorded ([09](09-feature-parity.md)). Proposed, for the owner to confirm before the
  work starts: a plugin that hears a channel is turned on for that channel
  by the owner of the party only, the channel shows it to everybody who
  can see the channel and says it again to everybody who joins it, and it
  cannot be turned on in a channel with end-to-end encryption
  ([03](03-protocol-v2.md) section 6.5).

### D-36 — Pictures kept on disk are sealed with a key the party gives at sign-in
**Decided by the owner (2026-12-16), built the same day.** A client keeps
the profile pictures and chat images it has seen so that they show at once
the next time. They were kept as plain files. They are now encrypted
(AES-256-GCM) under keys derived from a *cache key* that each server makes
once, keeps in its database and gives to a session only when that session
is signed in ([03](03-protocol-v2.md) section 5.3,
[06](06-server-design.md) section 7.1, [08](08-client-design.md)
section 2). The client holds the key in memory only.

- **What it is for.** A member who is kicked or banned, or who leaves,
  cannot open what the party showed them any more, and neither can
  whoever takes the disk: the client removes the party's folder on a
  refusal, and without the server the files cannot be read anyway.
- **The key is not changed after a ban** (the owner: there is no point).
  A removed member who kept a copy of the key and of the files can still
  read those files; nothing new reaches them. There is no command that
  rotates the key.
- **What it costs.** Pictures appear after sign-in, not before it and not
  without a connection; a picture two parties share is kept once per
  party on disk (once in memory). Both were promises of the earlier
  design and are withdrawn.
- **Known limits.** The server keeps the key in plain form in its
  database, so a backup of the database holds it. In the client the copy
  the engine holds is wiped when dropped; the transport's receive buffer
  and the working state of the cipher are not.

### D-37 — No migration from 1.x, no old forms, no bans by address
**Decided by the owner (2026-12-16),** two decisions taken together.

1. **2.0 is a major update without migration.** Nothing of the rewrite was
   released, and the first release carries no dead code ("remove all
   crutches"). There is no import of 1.x servers and no reading of 1.x
   client data, settings, saved servers or recovery phrases; a 2.0 server
   is started new, and its members join it again with join codes
   ([10](10-migration-plan.md) section 5). Nor is any form handled that
   existed only during development: join codes of earlier forms, the link
   with the whole key (`#k=`), the unsealed layout of the picture cache,
   earlier forms of any file, and the reserved numbers of fields that
   development removed. Nor is what only an import or an earlier build
   could leave behind: a stored `min_identity_level` above 0 (C-20), or a
   video frame without a capture time (1.4). An input of an old form is
   invalid input and gets the error any invalid input gets; it is not
   recognised by name.

   **No client updates itself from 1.x (or 0.1) to 2.0 either** (the owner again, 2026-12-23):
   nothing is built, named or published so that an old client would find 2.0. Whoever has the old
   one installs 2.0 by hand, and the text of every release on GitHub says so. Old clients look at
   the latest release there. A `beta` of 2.0 is a pre-release and never the latest, so it changes
   nothing for them. **The first `stable` 2.0 becomes the latest, and with it they get no updates
   any more, of 1.x neither. That release is the cutover.**
2. **No bans by address.** A ban names a member, by the key of their
   account, and nothing else: no single address, no range, no subnet. The
   address fields of a ban are gone from the protocol, the server's checks
   and its storage, and with them the range rules of C-16 and the offline
   `parties-server ban list` and `ban remove`, which existed only as a way
   out of a lockout by a range ban (the owner cannot be banned and can lift
   any ban). The delay after failed authentications per address
   ([04](04-connection-security.md) section 6.1) stays: it is a defence
   against guessing, not a ban. A banned member can come back with a new
   key; that is the known limit of bans by key.

**Overturns:** the v1 derivation of D-07, the `#k=` link of D-34, the
importer and the transition release of [10](10-migration-plan.md), and the
address bans of [04](04-connection-security.md) section 6.3. Answers Q1.

### D-38 — The server's key lives in its database
**Decided by the owner (2026-12-16).** The server's identity key lives in
its database, so that no backup, move or restore can separate them; the
database is as secret as the key. It is a row of `server_settings`, made
once in the transaction that creates the database and read from there at
every start ([06](06-server-design.md) section 7.1). There is no
`identity.key` file. A backup is the database and nothing else, and it
carries the key ([07](07-server-management.md) section 11). The database
files and `backups/` get the protection the key file had: owner-only, set
before the first byte is written. A data directory without a database is
a new server; the offline commands never make a key.
**Overturns:** the server's half of C-7 in
[14](14-conflicts-review.md) (the refusal to start with a database and no
key file, `--new-identity`, and the `.key` copy beside each backup).

### D-39 — Video limits: 2160 lines for everyone
**Accepted by the owner (2026-12-21).** A new server gives `@everyone`
12 Mbit/s and 1440 lines (it was 8 Mbit/s and 1080), and starts with a
fourth role, Streamer, with 40 Mbit/s and 2160 lines and no permission of
its own ([05](05-permissions-and-roles.md) sections 6 and 9). The client
sends at most 50 Mbit/s per video track; it was 20, as in 1.x. The numbers
come from the owner's own share: 20 Mbit/s asked, held at 8 by the role.
An existing server keeps its roles as they are; its owner changes them in
the party's settings or with `partiesctl role update`. The server forwards
what a publisher sends to every viewer, so a stream of 40 Mbit/s costs its
host that much upload per viewer: that is why it took a role.
**Changed by the owner (2026-12-24):** a new server gives `@everyone` 40 Mbit/s
and 2160 lines too, because the website promises 4K at 60 frames to everybody.
Who hosts on a small line lowers it ([self-hosting](../self-hosting.md),
"What streams cost"); the members with Streamer then keep the 2160 lines.
A share still starts at 8 Mbit/s until its user asks for more.

### D-40 — The client's texts are Fluent messages, checked when it is built
**Decided and built (2026-12-22),** as
[08](08-client-design.md) had it from the start. Every text a
person reads in the client and in its installer is a message in `l10n/`,
in Fluent (`fluent-bundle` 0.16, Apache-2.0 OR MIT), and in the program:
nothing is read from the disk. English is the only language; how another
one is added, what checks it and what is not translated is
[16](16-translation.md).

A build script makes a function of each message, with the arguments that
the comment above the message names. A wrong id, a missing argument or one
of the wrong kind therefore does not compile, and a message nobody shows is
a warning of the compiler, which the checks refuse. Loose ids with a test
that compares them were the alternative: a test finds only what it runs. A
macro that reads the files (`i18n-embed-fl`) checks the ids too, but looks
each one up at every use, and knows nothing of the kind of an argument.

A language follows the system until the user chooses one, and changes
while the program runs; the setting is drawn once there are two. A test
draws every screen in a made-up language and finds what came through no
message and what has no room for a longer text.
**Costs:** the program grows by the reader of Fluent, and the installer by
about 0.3 MB ([08](08-client-design.md) section 6.3).

### D-41 — Updates come from Depot, a service of our own on Cloudflare
**Decided by the owner (2026-12-23):** the client no longer looks for updates on GitHub. They come
from `depot.parties.app`, built on Workers, KV and R2 alone, with manifests kept in the cache for 15
minutes and never longer. A run on GitHub uploads into it, started by hand with a version and a
channel: `beta` is filled in, `stable` has to be typed. Releases go to the releases page of GitHub
as well, for whoever finds the repository, the server with them (D-42), but no client looks there. Channels are managed on a page
behind Zero Trust, where a feature is deleted with all its files. Nothing brings a client of 1.x
over.

**Decided by the owner (2026-12-23), later that day:** Depot and all of its sources live in a repository
of their own, [Parties-App/depot](https://github.com/Parties-App/depot), and are deployed from there by a
workflow that is started by hand. `parties-update`, the rules that Depot shares with the client, stays
here and has no copy there: Depot has this repository as a submodule. The scripts of the release stay
here too, and are tried against one commit of Depot.

**Proposed, built and deployed (2026-12-23); `2.0.0-beta.1` was the first release in it:**

- A run shows who it is with the token GitHub signs for it (OIDC), so there is
  no password for uploading that could leak or has to be changed.
- A run waits for the owner's approval before anything goes out. The same workflow offers a version
  that is out to more users or takes it back, without building ([11](11-quality-and-release.md)
  section 5.7).
- A feature has no release on GitHub: it is in Depot alone.
- To publish is to bring a manifest signed with the release key, and nothing else
  is asked. Depot never has that key, and holds no other secret: whoever takes it over can
  keep updates away and cannot make one.
- The Worker is written in Rust, so that names, channels and manifests are judged by the very
  code the client judges them with (`parties-update`). JavaScript would have been
  smaller and closer to Cloudflare's examples, with a second copy of these rules.
- After those 15 minutes nobody gets the old answer, also when Depot fails: it is an error then, and
  a client keeps what it has. The other way is what Cloudflare does by itself.
- R2 is the truth, and every answer comes from it. KV may show an old value for a minute, and two
  writes of one key can overtake each other there, so it only stands by for when R2 fails.

What this repository relies on, and where the rest is written: [17](17-depot.md).
**Costs:** we depend on one provider. The feed is a folder of plain files, so another server can
take its place, but clients that are out keep the address they were built with.

### D-42 — Client and server are one release
**Decided by the owner (2026-12-23):** the server is released too, for Windows and for Linux, and as a Docker image.
Later that day: the releases of the server and the client are in one workflow and happen at the same time, with one
version. ([11](11-quality-and-release.md) sections 5.2, 5.3 and 5.7.)

- One tag `v<version>`, one release "Parties <version>" on GitHub with every file of both, one approval.
- Nothing goes out before everything is built, the packages and both images of the server included. A server that
  cannot be built stops the release of the client.
- After the approval the client goes into Depot, and right after that, beside each other, the page on GitHub and the
  image.
- The run makes the tag itself, as the owner asked on 2026-12-23. GitHub allows that on `main` alone, so nothing is
  released from another branch.
- A feature has no server and no page. Offering a version to more users or taking it back builds nothing and leaves the
  server alone.

**What was before, for some hours:** the server went out after the client, under a tag and on a page of its own, and
could fail alone. The first release, `2.0.0-beta.1`, is from before: the client alone, with the tag
`client-v2.0.0-beta.1`. Its page stays as it is.

**Proposed with it, and not put to the owner one by one:**

- The server is not in Depot, because it does not update itself.
- The image is `ghcr.io/parties-app/parties-server`, for x86-64 and arm64: a tag for each version, which
  never changes, `beta` for the highest version, and `latest` for the highest that was released as `stable`.
  It is in the registry of GitHub alone and not on Docker Hub.
- The programs for Windows are signed with the certificate of the client. The packages for Linux and
  the image are not signed yet.

**State:** the packages and the image of the server were built and tried on GitHub on 2026-12-23. A release of both
together has not run yet.

**Costs:** a release takes the machines of the server too, and waits for the slowest of all. A mistake in either is
corrected with a new version of both.

### D-43 — The phone has four tabs
**Decided by the owner (2026-12-23):** the phone client is arranged as tabs at the bottom: Parties, Room, Chat, You.
They chose it from three drawn directions; the others were one party with voice as a sheet over it, and room and chat
on one screen. The screens are drawn in Mazok, in `design/parties-phone.mazok`.

**Proposed with it, and not put to the owner one by one:**

- The layout is one for iPhone and Android, and knows of neither.
- While you are in a voice room, a strip above the tabs shows it on every page, with the microphone and the way out.
  On the page of the room its place is taken by the four controls.
- A stream fills the phone when it is turned sideways.

The other questions of [18](18-ios-client.md) section 6 are open.

### D-45 — An Android client
**Decided by the owner (2026-12-23):** there will be a client for Android, beside the ones for iOS and Linux. This changes the
non-goals of [02](02-target-architecture.md) section 1.

**Decided by the owner (2026-12-23):** the window stays lurq's, and the support of Android that it lacks goes to lurq as pull requests.

**Decided by the owner (2026-12-23):** until lurq has that support, the Android client is built on our fork of lurq, pinned to a
commit. The other clients stay on the lurq of crates.io, so `apps/parties-android` is a workspace of its own.
lurq 0.88.0 (2026-12-25) has all of it, and the client is built on that; the fork is not used any more.

**Proposed, and not agreed yet:** voice, chat and watching streams in version one; Android 10 and later; an APK in the release before
Google Play. Steps, reasons and questions are in [20](20-android-client.md).

**State:** the engine builds for Android, and the window runs in an emulator on a patched lurq and winit
([spike 003](../spikes/003-lurq-on-android.md)). It takes text from a software keyboard there; no phone was tried.
`apps/parties-android` puts the engine, the keystore and the window together: in the emulator it joins a party and chats
([spike 010](../spikes/010-android-connection.md)). It has the phone layout of D-43, some pages of which are still empty
([spike 014](../spikes/014-android-phone-layout.md)). Voice works there both ways
([spike 011](../spikes/011-android-voice.md)); the echo and headsets need a phone. A call goes on in the background there
([spike 012](../spikes/012-android-voice-in-the-background.md)). Streams are watched there through MediaCodec
([spike 015](../spikes/015-android-hardware-decoding.md)); speed and heat need a phone.
**Costs:** lurq did not support Android, so its shell there was ours to write; lurq has taken it, as experimental.

### D-46 — One font in every client, built in
**Decided by the owner (2026-12-23):** Inter for titles and text in all clients, built into the program. Asked about
the codes, the owner decided the same day that Geist Mono stays for codes and fingerprints and is built in too.

- **Why built in.** Each client was drawn in the font of its system: Segoe UI on Windows, and what the system calls
  its sans-serif elsewhere. The same text had another width on each, so what fits on one may not fit on
  another. With one font a layout holds everywhere, and a test of a layout says the same on every machine.
- **Why a second one for codes.** A join code holds both `I` and `l`, and fingerprints are compared by eye: every sign
  has one width and a shape of its own.
- **What was looked at.** Inter, Geist and Onest. Of the fonts the first design named, Bricolage Grotesque has no
  Cyrillic, and Hanken Grotesk has only the extended block of it, not the letters of Russian.
- The files are whole variable fonts, not cut down to some letters: Inter 877 KB, Geist Mono 172 KB. Both are under the
  SIL Open Font License 1.1 (D-18).
- The families in the files are renamed to "Parties Inter" and "Parties Geist Mono", because a computer with a font of
  the original name installed would draw the interface in that one. The licence allows it: neither font reserves its
  name, and the changed files stay under it. `fonts/rename.py` changes the names and nothing else.
- Chinese, Japanese, Korean and emoji are drawn in the fonts of the system, as before.

**Where:** `crates/parties-ui/fonts/`, `theme::typography`, [08](08-client-design.md) section 6.2.
**Costs:** 1.05 MB in every client.

### D-47 — Noise suppression by DeepFilterNet3, and a microphone that opens on speech
**Decided by the owner (2026-12-24):** RNNoise is replaced by DeepFilterNet3, after "noise cancellation does not work at
all, I hear the guys typing". One suppressor, one switch, no choice of strength. The download of the model was allowed.
**Proposed with it**, and the answer to Q19: with suppression on, the gate opens on level **and** speech.

- **Why RNNoise was not enough.** It knows steady noise. Of computed typing it left all but 8 to 11 dB between the words;
  what was left opened a gate that looked at the level only. DeepFilterNet3 takes 25 to 38 dB away, and does less harm to
  clean speech. A steady fan RNNoise removes better between the words. Numbers and what they do not show:
  [spike 007](../spikes/007-deep-filter-net.md).
- **How it is built.** The model of the project (`crates/parties-audio/model/deepfilternet3`) is compiled into the
  client. `tract` runs it; the signal part around it is written here (`parties_audio::deep_filter`), because the project's
  own crate for it is not on crates.io and `deny.toml` allows no dependency on a repository. Two things differ from the
  original: the network is told that everything is 10 dB louder than it is, or it takes a quiet microphone for noise;
  and digital silence teaches it nothing.
- **Who says what is speech.** Shutting out somebody who speaks is worse than letting a key through that is 25 dB quieter
  already. So what lasts is let in: a key falls from the moment it is struck, a voice stays near its loudest for a
  tenth of a second. And because waiting for that makes a word late, what the network and RNNoise both take for a voice is let
  in after 40 ms; that is all RNNoise is still for (`parties_audio::denoise::judge`). What was held back goes ahead,
  up to 140 ms. Automatic gain goes by the same verdict.
  At the threshold of a new client, -54 dB, computed typing opened the gate in none of 1536 bouts after quiet, in 9 of
  1152 runs a second after speech, all of them in an echoing room, and in 6 of 768 bouts beside a loud fan.
- **Whom it still shuts out.** Whispering in a quiet room: the network takes it for noise, and a fifth to a third is not
  sent, more at a threshold above that of a new client. Music that is plucked or struck. For both there is the switch, or push-to-talk ([08](08-client-design.md) section 4).
- **A computer that is too slow.** The network is tried on a thread of its own before it is heard, and taken off after two
  blocks that take longer than they last. Three more tries, after 30 s, 2 min and 8 min; then none until the
  user turns the switch.
- **Only the clients carry it.** The network is the feature `denoise` of `parties-audio` and `parties-core`. `parties-desktop` turns it
  on, and the clients for phones have to; `partiesctl`, which ships with the server, does not.
- **With suppression off** the level decides alone, as before. With push-to-talk there is no gate.

**Costs:** 30 ms of delay instead of 10; about 8 % of one core of a desktop processor while the microphone is open; the
allocations `tract` makes for every block ([08](08-client-design.md) section 9); 12 MB of memory; about 35 more crates to
build; and **36 MB in every client** (`parties.exe` 54.9 MB before, 90.9 MB now), 27 of them `tract`. The owner accepted that size on 2026-12-24.
**Not known yet:** real typing in a real room, how it sounds to people, and slower computers.

### D-48 — Crash reports are on in the client, off in the server
**Decided by the owner (2026-12-23):** the client sends crash reports from its first start, with a switch in the
settings and no question at the first run. The server sends none until whoever runs it turns them on. No usage analytics.
Before, both documents had the client ask once.

**Proposed, and built that way:**

- **A crate of our own, `parties-crash`, with `crash-handler`** (MIT OR Apache-2.0) for what is not a panic.
  - Not the `sentry` crate: it collects by itself (the name of the computer, threads, breadcrumbs), and what is sent is
    put together in several integrations, where one function was asked for that a test can hold to a list. Its usual
    transport brings a second TLS library, too.
  - Not minidumps (`sentry-rust-minidump`): the smallest one holds the stacks of all threads, and a stack can hold a key
    (F28). A minidump cannot be checked field by field before it leaves.
- **A report holds addresses, no memory.** The names of the functions are found at Sentry in the debug files, which each
  release uploads. For a crash whose cause lies in the values of variables this says less than a dump would.
- **Only a release with an address sends**, and it gets the address from the environment of its build.

**Where:** `crates/parties-crash`, [11](11-quality-and-release.md) sections 5.8 and 8, [04](04-connection-security.md)
section 12.
**Costs:** measured 2026-12-24 on Windows, release builds with and without: 0.37 MB in the client (55.47 to 55.85 MB) and
1.31 MB in the server (9.36 to 10.67 MB), which had no HTTPS client before.

### D-49 — The last name of somebody who is gone stays
**Decided by the owner (2026-12-24):** when a member is kicked, all their messages and mentions became "Unknown member".
The last nickname is kept, for history and for the audit. People who were gone before this change get no name back.
**Proposed with it:** the rest of this entry.

- **For whom.** Everybody whose membership ends: a kick, a ban, and leaving. What a reader needs is the same in all three.
- **What is kept.** The id, the name the party last saw (the nickname, or the display name without one), and when the
  membership ended. No key, no picture, no roles. A ban still keeps the keys it refuses, until it ends.
- **Who learns it.** Whoever reads something that names the person, with that page or event
  ([03](03-protocol-v2.md) section 5.6). There is no list of former members, and a page names nobody it does not refer to.
- **The id stays in the message.** Until now the server sent a message of somebody who was gone without an author, so a
  client could not have known whose name belongs there. Now 0 is for what the server wrote only. A client from before
  this change shows "Unknown member" there instead of "Former member".
- **Bans and the audit log** record the nickname too, where they recorded the display name: the name people knew.
- **Bounds.** A server keeps 100,000 names and a session of a client 4,096. The server drops the name of whoever has
  been gone the longest, the client the one it was not given for the longest time.
- **No names are brought back.** The audit log and the bans of a server hold some names of people who were gone before.
  The owner decided against reading them out; there it stays "Former member".
- **When nothing names the person any more** the name stays with the server until the bound drops it, and is sent to
  nobody ([06](06-server-design.md) section 7.1).

**Open:** deleting a name on request. Somebody who leaves may want their name gone as well. That needs a request or a
command of `partiesctl`, a rule for who may use it, and an answer for the names that audit entries and bans hold.
**Where:** `former_members` in the database, `parties_proto::names`, `World::former_in_messages` and its neighbours,
`SessionState::former`.

### D-50 — Passkeys and hardware keys belong to `parties.app`
**Decided by the owner (2026-12-23), for good:** the relying-party id of every passkey and of every credential on a
hardware key is `parties.app`. This answers Q9 for the keys.

- **What it means.** An authenticator keeps a credential under this id and uses it for no other. The identity comes from
  the credential, so another id would be another identity: a change would lock out everybody who has a key made under it.
- **No fallback.** Credentials made under the placeholder of earlier builds are not asked for and not carried over
  (D-37). An identity that was made in one is made anew, or comes back from its recovery phrase.
- **What it asks of the domain.** Nothing for hardware keys, and nothing on Windows. Passkeys through Apple need a file
  that `parties.app` serves and that names the app ([13](13-profiles-access-and-hardware-keys.md) section 7.5).

**Decided with it, for a Mac:** hardware keys first, asked over USB by dialogs of the client's own, the PIN of a key that has
none included; passkeys through Apple later.
**Where:** `parties_identity::passkey::RELYING_PARTY_ID`, the only place the id is written.

## 2. Questions for the project owner

| # | Question | Why it matters |
|---|---|---|
| Q1 | Are there deployments today that must be migrated, or may 2.0 simply replace 1.x? | Answered 2026-12-16 (D-37): 2.0 simply replaces 1.x; nothing is migrated, so there is no importer and no transition release |
| Q2 | How many people will work on this, and with how much Rust experience? | Turns phase sizes into dates and decides which phases run in parallel |
| Q3 | Answered 2026-11-10: the UI is built with lurq (D-04). Texture import on Metal and an iOS shell are in lurq 0.85. Open in its place: who adds accessibility to lurq, and when? | These sit on the critical path of video, iOS and a public launch |
| Q4 | Are optional project-run services acceptable (push relay, server directory, join-link landing page)? | Without a relay there is no mobile push |
| Q5 | Are Android, a Linux desktop client and a web client on the roadmap? Answered for Android 2026-12-23: yes (D-45) | They change how much weight portability gets in D-04 and in the capture and audio abstractions |
| Q6 | Is end-to-end media encryption required at launch? | D-11; a large scope change |
| Q7 | Should the launch client stay connected to several servers at once? | D-14; affects the main navigation design |
| Q8 | Should the interim hardening of the 1.4 server be done now? | Answered 2026-11-10: yes for the two critical findings (F1, F2), done as protocol 1.5. The rest of [04](04-connection-security.md) section 13 is still open |
| Q9 | What is the final product name and domain? | Answered 2026-12-23 for hardware keys and passkeys: their relying-party id is `parties.app`, for good (D-50). On Apple platforms passkeys also need a file served from that domain. Not settled here: deep-link scheme, landing page and bundle identifiers |
| Q10 | Hardware keys: is FIDO2 acceptable as the mechanism, or must the YubiKey's PIV applet be used? Which platforms must support it at launch? | D-26; the two need different code on every platform |
| Q11 | Should a hardware key replace the software key, or be required in addition to it? | D-26; decides the recovery story |
| Q12 | Passkeys: is deriving the key from the passkey acceptable (the key is in the client's memory while unlocked), or must every sign-in be signed inside the passkey, with a system prompt per connection? | Answered 2026-11-11: deriving the key is acceptable (D-28) |
| Q13 | Passkeys: unlock once per device (the key is then also kept in the OS keystore) or at every start of the client? | Answered 2026-11-11: once per device. The passkey is there so the key is not lost, not for security (D-28) |
| Q14 | Join password: is it acceptable that what the server stores is enough to join (the stored Argon2id output makes valid proofs), or should the server store only something it can verify with? | Found while writing `parties-identity` (2026-11-13). As specified in [03](03-protocol-v2.md) section 4.2, a stolen server database lets the thief join without cracking the password. Deriving a signing key from the Argon2id output and storing only its public half closes that, at the price of a different proof formula |
| Q15 | Are six words (66 bits) enough for a person to confirm a server that has no pin yet, or should the client show more? | Mostly overtaken 2026-12-16 (D-34): the window joins with a join code only, which names the key by a 128-bit hash of it, so the words are a check only in `partiesctl --server host:port` and for a saved party without a pin. Found the same day. The words are the only check on a first contact without a join link ([04](04-connection-security.md) section 4); 66 bits is out of reach for most attackers and not for all |
| Q16 | Linking a second key to an account: is the proposed proof acceptable? | [13](13-profiles-access-and-hardware-keys.md) section 6.4 now gives its bytes, marked proposed; the documents had none |
| Q17 | A party presents another key than the pinned one: may the dialog offer "Trust the new key"? | The Glass frame draws that link; [04](04-connection-security.md) section 4 says the connect path offers no "accept anyway" and re-pinning is a deliberate act on the party's entry. The window was built without the link (2026-11-13). One of the two has to give |
| Q18 | Which defaults does a new installation get where 1.x and the Glass frames differ: echo cancellation, automatic gain, the input sensitivity, the bitrate of a screen share, start with the system? | Found while writing `parties-store` (2026-11-14). The store follows 1.x where 1.x has the setting (echo cancellation and automatic gain off, sensitivity at -54 dB) and leaves start-with-system off; the fixture of the window shows other values. Decided by the owner on 2026-12-22: a share starts at 8 Mbit/s, where 1.x has 2. Measured that day with `parties-testkit` on a line of 4 Mbit/s: as the uplink of the sharer, the bitrate came down by itself, with 50 frames a second in the first five seconds, 55 later, and pictures 0.2 to 0.5 s old; as the line of one viewer, that viewer saw 3 to 9 frames a second with stops of seconds, and went on so, while the others saw all 60. At 2 Mbit/s all of them saw 60. The owner leaves it so: a share does not go down for a viewer who cannot keep up. The rest is open |
| Q19 | Does the microphone open on level, as 1.x does, or on the speech probability of the noise suppressor, as [08](08-client-design.md) section 4 proposes? | Answered 2026-12-24 (D-47): on both together while noise suppression is on, so that typing does not open it; on level alone while it is off |
| Q20 | Windows builds of libopus: require `clang-cl`? | Found the same day. Built with `cl.exe`, the bundled libopus falls back to one scratch buffer for the whole process and is not thread-safe; `parties-audio` therefore takes a process-wide lock around every libopus call, which costs nothing while one worker uses it. With `CC=clang-cl` the library is built thread-safe and the lock is only a precaution |
| Q21 | May the tree hold a CC0-1.0 crate? | Found while writing `parties-encdec` (2026-11-14). `rav1d`, the BSD-2-Clause Rust port of dav1d that decodes AV1 in software, depends on `to_method`, which is CC0-1.0; the allow-list of [11](11-quality-and-release.md) section 4 does not name that licence. The other candidates were worse: the C binding of dav1d does not build with cargo alone, and `rav1d-safe` is AGPL or commercial |
| Q22 | How does the first owner of a new server get in? | Answered 2026-12-16 (D-34): with the join code the server prints at its first start; the claim token below is gone. Found while writing the second pass of `parties-server` (2026-11-14). `ClaimOwnership` makes a member the owner, but a new server admits only with a join code, and nobody exists yet to create one: the claimer cannot become a member first. It works today with `[owner] key` in the configuration, with the open or password policy, or for someone who is a member already. Proposal: the claim token the server prints at its first start also admits its bearer once (as a join code would), so "start the server, paste the token" is the whole first run. It needs a credential for it in `Authenticate`. Related: decision D-27. Implemented as proposed (2026-11-14), still awaits the owner's word: `owner_claim_token` in `Authenticate`; a wrong, spent or expired token is refused like a wrong join code and counts toward the same lockout |
| Q23 | Answered 2026-12-16 for its first half: `sonora` is accepted (D-32). Open: is AEC3's behaviour in double talk acceptable? | D-32 (2026-11-16). It is what makes the switch "Echo cancellation" do anything; the alternative that keeps the talker untouched (speexdsp) leaves audible echo and needs a C build. Only listening settles it |
| Q24 | Should the client correct for a microphone and loudspeakers on different clocks? | D-32. Measured on a simulated room: with 100 ppm between them the canceller lets echo through in about one second in four. Not built |

## 3. How to change a decision

Edit the entry, state what changed and why, and update the documents that
depend on it in the same change. Decisions that a spike settles get the
spike's result linked from their entry.
