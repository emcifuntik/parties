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
GPU device between the UI and the video pipeline. Tray, global hotkeys and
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
product must state plainly that the server operator can access media, and the
README claim is corrected now.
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
of this repository next to the CMake tree until cutover. It was created that
day (`Cargo.toml`, `crates/`, `rust-toolchain.toml`, `.github/workflows/rust.yml`).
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

### D-17 — Update mechanism
**Proposed:** a manifest signed by a dedicated Ed25519 release key that is
compiled into the client, in addition to platform code signing. Sparkle stays
on macOS. The Windows installer and updater tooling is chosen in Phase 2.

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
ships with the wrapper (`crates/parties-nvcodec/LICENSE-NVIDIA`). Still to
confirm before `parties-nvcodec` is published: the parts of the newer SDK
that were added to `cuviddec.h` by hand, and the CUDA driver subset, which
restates names and layouts of a header under NVIDIA's CUDA licence.
Software H.264 (`parties-encdec`, feature `software-h264`) is Cisco's
OpenH264 (BSD-2-Clause) compiled from source by `openh264-sys2`, as the C++
client links it from vcpkg: Cisco's offer to pay the H.264 patent royalties
covers only the binary Cisco distributes, so it does not apply to either
build. That is a patent question, not a copyright one, and is recorded here
to be cleared with the rest.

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
server remembers their identity fingerprint and lets them in from then on.
This is the concrete form of the "invites" in the earlier drafts. Design in
[13](13-profiles-access-and-hardware-keys.md) section 5.

### D-26 — Optional hardware-backed identity (YubiKey)
**Decided by the owner (2026-11-10):** a user may authenticate with a key
held on a YubiKey instead of a key held in software.
**Proposed mechanism:** FIDO2 first, because it works with every current
YubiKey and with other security keys, with an account able to hold several
keys so that losing one is not losing the account. Design and open points in
[13](13-profiles-access-and-hardware-keys.md) section 6.

### D-27 — Ownership and removal are host operations
**Decided by the owner (2026-11-11):** servers are self-hosted, so deleting a
server and changing its owner are not possible outside the server's
configuration. The client has no "danger zone" and the protocol has no
`TransferOwnership` or delete-server request.
**How it is done instead:** the owner is set by `[owner] key` in `server.toml`
(or by `parties-server owner reset` on the host); a server is removed by
stopping it and deleting its data directory. See
[07](07-server-management.md) sections 2 and 8.
**Open:** whether the first-run claim link stays as the way the first owner is
set, or the config file becomes the only way. Until that is answered the
schema has `ClaimOwnership` as [07](07-server-management.md) section 2
describes it (2026-11-14): it works only on a server that has no owner. The
claim token also admits its bearer once, as the owner (Q22): implemented as
proposed, still awaits the owner's word.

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
**Open:** the relying-party domain (Q9); a Phase 0 spike must show that the
derived key is identical across devices.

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

## 2. Questions for the project owner

| # | Question | Why it matters |
|---|---|---|
| Q1 | Are there deployments today that must be migrated, or may 2.0 simply replace 1.x? | Decides how much effort the importer and the transition release deserve |
| Q2 | How many people will work on this, and with how much Rust experience? | Turns phase sizes into dates and decides which phases run in parallel |
| Q3 | Answered 2026-11-10: the UI is built with lurq (D-04). Open in its place: who adds zero-copy texture import, the iOS shell and accessibility to lurq, and when? | These sit on the critical path of video, iOS and a public launch |
| Q4 | Are optional project-run services acceptable (push relay, server directory, join-link landing page)? | Without a relay there is no mobile push |
| Q5 | Are Android, a Linux desktop client and a web client on the roadmap? | They change how much weight portability gets in D-04 and in the capture and audio abstractions |
| Q6 | Is end-to-end media encryption required at launch? | D-11; a large scope change |
| Q7 | Should the launch client stay connected to several servers at once? | D-14; affects the main navigation design |
| Q8 | Should the interim hardening of the 1.4 server be done now? | Answered 2026-11-10: yes for the two critical findings (F1, F2), done as protocol 1.5. The rest of [04](04-connection-security.md) section 13 is still open |
| Q9 | What is the final product name and domain? | Deep-link scheme, landing page, bundle identifiers, and the relying-party id of hardware keys and passkeys (D-26, D-28). On Apple platforms passkeys also need a file served from that domain |
| Q10 | Hardware keys: is FIDO2 acceptable as the mechanism, or must the YubiKey's PIV applet be used? Which platforms must support it at launch? | D-26; the two need different code on every platform |
| Q11 | Should a hardware key replace the software key, or be required in addition to it? | D-26; decides the recovery story |
| Q12 | Passkeys: is deriving the key from the passkey acceptable (the key is in the client's memory while unlocked), or must every sign-in be signed inside the passkey, with a system prompt per connection? | Answered 2026-11-11: deriving the key is acceptable (D-28) |
| Q13 | Passkeys: unlock once per device (the key is then also kept in the OS keystore) or at every start of the client? | Answered 2026-11-11: once per device. The passkey is there so the key is not lost, not for security (D-28) |
| Q14 | Join password: is it acceptable that what the server stores is enough to join (the stored Argon2id output makes valid proofs), or should the server store only something it can verify with? | Found while writing `parties-identity` (2026-11-13). As specified in [03](03-protocol-v2.md) section 4.2, a stolen server database lets the thief join without cracking the password. Deriving a signing key from the Argon2id output and storing only its public half closes that, at the price of a different proof formula |
| Q15 | Are six words (66 bits) enough for a person to confirm a server that has no pin yet, or should the client show more? | Found the same day. The words are the only check on a first contact without a join link ([04](04-connection-security.md) section 4); 66 bits is out of reach for most attackers and not for all |
| Q16 | Linking a second key to an account: is the proposed proof acceptable? | [13](13-profiles-access-and-hardware-keys.md) section 6.4 now gives its bytes, marked proposed; the documents had none |
| Q17 | A party presents another key than the pinned one: may the dialog offer "Trust the new key"? | The Glass frame draws that link; [04](04-connection-security.md) section 4 says the connect path offers no "accept anyway" and re-pinning is a deliberate act on the party's entry. The window was built without the link (2026-11-13). One of the two has to give |
| Q18 | Which defaults does a new installation get where 1.x and the Glass frames differ: echo cancellation, automatic gain, the input sensitivity, the bitrate of a screen share, start with the system? | Found while writing `parties-store` (2026-11-14). The store follows 1.x where 1.x has the setting (echo cancellation and automatic gain off, sensitivity at -54 dB, 2 Mbit/s for a share) and leaves start-with-system off; the fixture of the window shows other values |
| Q19 | Does the microphone open on level, as 1.x does, or on the speech probability of the noise suppressor, as [08](08-client-design.md) section 4 proposes? | Found while writing `parties-audio` (2026-11-14). The capture chain gates on level and reports the probability next to it; switching is a change of one condition, but it changes what users are used to |
| Q20 | Windows builds of libopus: require `clang-cl`? | Found the same day. Built with `cl.exe`, the bundled libopus falls back to one scratch buffer for the whole process and is not thread-safe; `parties-audio` therefore takes a process-wide lock around every libopus call, which costs nothing while one worker uses it. With `CC=clang-cl` the library is built thread-safe and the lock is only a precaution |
| Q21 | May the tree hold a CC0-1.0 crate? | Found while writing `parties-encdec` (2026-11-14). `rav1d`, the BSD-2-Clause Rust port of dav1d that decodes AV1 in software, depends on `to_method`, which is CC0-1.0; the allow-list of [11](11-quality-and-operations.md) section 4 does not name that licence. The other candidates were worse: the C binding of dav1d does not build with cargo alone, and `rav1d-safe` is AGPL or commercial |
| Q22 | How does the first owner of a new server get in? | Found while writing the second pass of `parties-server` (2026-11-14). `ClaimOwnership` makes a member the owner, but a new server admits only with a join code, and nobody exists yet to create one: the claimer cannot become a member first. It works today with `[owner] key` in the configuration, with the open or password policy, or for someone who is a member already. Proposal: the claim token the server prints at its first start also admits its bearer once (as a join code would), so "start the server, paste the token" is the whole first run. It needs a credential for it in `Authenticate`. Related: decision D-27. Implemented as proposed (2026-11-14), still awaits the owner's word: `owner_claim_token` in `Authenticate`; a wrong, spent or expired token is refused like a wrong join code and counts toward the same lockout |

## 3. How to change a decision

Edit the entry, state what changed and why, and update the documents that
depend on it in the same change. Decisions that a spike settles get the
spike's result linked from their entry.
