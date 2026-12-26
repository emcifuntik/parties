# 02 — Target architecture

> Status: Draft — 2026-11-10.

## 1. Goals and constraints

| # | Requirement | Source |
|---|---|---|
| G1 | Server and client are written in Rust | Request |
| G2 | Client runs on Windows, macOS and iOS | Request |
| G3 | Server runs on Windows and Linux | Request |
| G4 | Transport stays QUIC | Request |
| G5 | Roles and permissions as flexible as Discord's | Request |
| G6 | All server management is possible from the client | Request |
| G7 | Fit for a public launch: secure by default, operable by strangers | Request |
| G8 | No regression in voice and video quality under bad networks | Derived from the video pipeline of 1.4 and the impairment tests |

Non-goals for the first Rust release: Android, a Linux desktop client, a web
client, federation between servers. The design keeps the door open for each
(see [09-feature-parity.md](09-feature-parity.md)).
The Android client was asked for on 2026-12-23 and is planned in [20](20-android-client.md) (D-45).

## 2. Design principles

1. **One implementation of every rule.** Wire types, permission resolution and
   limits live in shared crates used by the server, the client and the admin
   CLI. The client never re-implements a server rule in a second language.
2. **Single writer for state.** Server state and client session state are each
   owned by one task. Other tasks send commands and receive snapshots or
   events. There is no shared mutable state guarded by ad-hoc mutexes.
3. **The media path never waits on the control path.** Forwarding reads an
   immutable routing snapshot; it takes no lock that an admin operation or a
   database write can hold.
4. **Pure logic is separated from I/O.** Jitter buffers, congestion logic,
   permission checks and parsers are plain functions over plain data, so they
   can be unit-tested, property-tested and fuzzed without devices or sockets.
5. **`unsafe` is confined.** Protocol, permission, identity, server, client
   core and UI crates forbid `unsafe`. Only the platform crates (audio,
   video, the codec wrappers, OS shells) may use it, behind safe APIs with
   written invariants.
6. **The UI is a thin layer.** Everything the UI shows comes from the client
   core's state; everything the user does is a command to the core. The core
   runs headless, which is how bots and tests drive it.
7. **Limits are explicit.** Every queue, buffer, stream count and message size
   has a named bound in `parties-proto`.

## 3. Workspace layout

The Cargo workspace lives at the repository root (decision D-13).

```
Cargo.toml                 workspace, shared lints, dependency versions
crates/
  parties-proto/           wire schema, media headers, limits, versions
  parties-perm/            permission bits, resolution, hierarchy rules
  parties-identity/        seed phrases, key derivation, signatures, pins, proof of work
  parties-transport/       QUIC endpoint setup, typed streams, framing, datagram policy
  parties-media/           jitter buffer, reorder, send controller, backlog gates, playout
  parties-audio/           devices, DSP chain, Opus, mixer
  parties-amf/             Rust wrapper for AMD AMF (bindings + safe API)
  parties-nvcodec/         Rust wrapper for NVIDIA NVENC and NVDEC (bindings + safe API)
  parties-encdec/          port of encdec: codec traits, backend selection, rate control
  parties-video/           capture, GPU frame types, send and receive pipelines
  parties-store/           client database and OS keystore
  parties-core/            client engine: sessions, state store, commands
  parties-ui/              views and view models
  parties-shell/           what the shells of all clients share: cues and notifications, links from outside, names of files
  parties-phone/           what the clients for phones share: engine, database and window's feed put together, and what follows them
  parties-l10n/            the texts at run time: the language in use, the formatting
  parties-l10n-build/      for build scripts: checks the Fluent files, makes a function per message
  parties-resources-build/ for build scripts: version and icon of a Windows executable
  parties-crash/           crash reports: what is caught, what a report holds, sending it
  parties-update/          signed releases: manifest, channels, download, installer package
  parties-server/          server library: admission, world state, SFU, storage, audit
  parties-testkit/         headless bot client, impairment socket, fixtures
  parties-fuzz/            harnesses for everything that parses foreign input
apps/
  parties-desktop/         Windows and macOS executable
  parties-setup/           Windows installer and uninstaller of the client
  parties-release/         release command: installer build, release key, update manifests, licence notices
  parties-ios/             the iOS executable, and the script that makes the bundle around it; no Xcode project
  parties-android/         library for Android plus the Gradle host project; a workspace of its own (document 20, section 4)
  parties-serverd/         server executable (`parties-server`)
  partiesctl/              admin command-line client
  parties-load/            load test of the server; not shipped
fuzz/                      the harnesses for cargo-fuzz, outside the workspace
xtask/                     packaging of the other products, iOS archive, schema checks
```

### Crate responsibilities

| Crate | Depends on | `unsafe` | Notes |
|---|---|---|---|
| `parties-proto` | prost, bytes, thiserror, unicode-normalization | Forbidden | Generated control messages, hand-written media headers, all constants. No I/O |
| `parties-perm` | `parties-proto` | Forbidden | Pure functions; property-tested. See [05](05-permissions-and-roles.md) |
| `parties-identity` | ed25519-dalek, sha2, hkdf, hmac, pbkdf2, argon2, zeroize | Forbidden | Secrets are `Zeroize` types that do not implement `Debug`. Holds the handshake labels and proofs; depends on no workspace crate |
| `parties-transport` | quinn, rustls, rcgen, tokio, `parties-proto`, `parties-identity` | Forbidden | The only crate of the product that names the QUIC library |
| `parties-media` | `parties-proto` | Forbidden | Ports of `common/src/video_*`, `datagram_backlog.h` |
| `parties-audio` | cpal, on Android ndk and on iOS objc2 instead, opus, DSP crates, `parties-proto` | Allowed where no dependency wraps the system (`system_capture/windows.rs`: WASAPI process loopback; `system_capture/macos.rs`: ScreenCaptureKit; on macOS and iOS real time for the worker and the permission for the microphone; on iOS the voice-processing unit and the audio session, `device/ios/unit.rs`, `lanes.rs`, `av_session.rs`; on Android the buffer AAudio gives a callback, `device/aaudio_backend.rs`); denied elsewhere | Real-time rules in section 6. Holds the port of the voice mixer and of its jitter buffers, next to the decoders they drive, and the capture of the system's sound for a share |
| `parties-amf`, `parties-nvcodec` | Vendor headers, loaded at run time | Allowed | Thin, complete, reusable outside Parties; each owns its handles through RAII types. Decision D-12 |
| `parties-encdec` | `parties-proto`, the two wrappers, windows, objc2-*, on Android ndk, software decoders | Allowed | Port of `encdec/`: same factory order, fallbacks and rate control |
| `parties-video` | `parties-encdec`, wgpu, windows, objc2-* | Allowed | Capture and pipelines; see [08](08-client-design.md) |
| `parties-store` | rusqlite, keyring | Forbidden | |
| `parties-core` | all client crates except UI | Forbidden | Headless-capable |
| `parties-ui` | `parties-core`, lurq; beside the core, what the core's own interface names: `parties-store`, `parties-identity`, `parties-proto`, `parties-perm`, `parties-transport` (the reasons of a refusal only), tokio, `image` (the codecs lurq draws pictures with, to cut and encode the user's own picture) | Forbidden | Decision D-04. Everything but lurq and `parties-perm` is behind the feature `live`: without it the crate is the window on fixture data |
| `parties-shell` | `parties-ui` (`live`, without its window), `parties-core`; `parties-audio`, `parties-store`, `parties-identity`, `parties-proto`, `parties-l10n`, tokio | Forbidden | The rules every shell needs and no system: which cue and which notification a change in a party is, the check of a link from outside and its wait for the end of the first run, the name a file is saved under. Calls into a system stay in the applications. `parties-desktop` and `parties-phone` use it |
| `parties-phone` | `parties-ui` (`live`, without its window), `parties-shell`, `parties-core`; `parties-store`, `parties-transport` (what the client says of itself in the handshake), `parties-l10n`, tokio | Forbidden | The start and the end of a client on a phone, and the tasks that follow it: the call and its notification, the other notifications, the screen, a secret on it, links, the clipboard, the time zone; and what both phones do with files: the question that is open, the names files get, the place of one that is saved. It knows no system: the application hands in the displays, the files, its version and how long the client may take to stop. `parties-android` and `parties-ios` use it. [18](18-ios-client.md) section 2 |
| `parties-l10n` | fluent-bundle, unic-langid | Forbidden | Shared by the window, the shells and the installer. Decision D-40 |
| `parties-l10n-build` | fluent-syntax | Forbidden | A build dependency only; reads `l10n/` |
| `parties-resources-build` | None | Forbidden | A build dependency; a test of each program reads the executable back with it. [11](11-quality-and-release.md) section 5.5 |
| `parties-update` | ed25519-dalek, sha2, flate2, semver; `ureq` behind the feature `https` | Forbidden | What a release is, shared by the client, its installer, the release command and Depot, the service the updates come from, which has a repository of its own ([17](17-depot.md)). Depends on no workspace crate. Decision D-17 |
| `parties-crash` | crash-handler, ureq, rustls, serde_json, windows-sys, libc, mach2 | Allowed (the handler of a crash, the walk over the stack, what the system says of its modules) | What went wrong and what of it is sent. Used by `parties-video`, `parties-ui`, `parties-desktop` and `parties-serverd`; depends on no workspace crate and knows no window. Decision D-48, [11](11-quality-and-release.md) section 8 |
| `parties-server` | transport, proto, perm, identity, media, rusqlite | Forbidden | |
| `parties-testkit` | core, server, transport, media; quinn and rustls for the transport spike | Forbidden | Names the QUIC library next to `parties-transport` to choose the congestion controller and read the connection's statistics, until that crate exposes both (decision D-02) |
| `parties-android` | core, audio, encdec, video, store, l10n, ui, phone; jni; lurq | Denied; allowed for the name `android_main`, by which the activity finds the library, and for the activity's reference, which comes as a pointer (`java.rs`) | Outside the workspace, with a lock file of its own: [20](20-android-client.md) section 4 |
| `parties-ios` | `parties-ui`, `parties-phone`; on iOS core, audio, encdec, store, l10n too, and objc2 with Foundation and UserNotifications | Denied; allowed in the modules of `src/ios/` that call the system: the main thread and the windows (`uikit.rs`), what iOS tells the process (`notifications.rs`), the notifications of a party (`notice_center.rs`), the clipboard (`pasteboard.rs`), the directories (`directory.rs`), the screen (`screen.rs`), the cover of a secret (`curtain.rs`), the pickers of files (`pickers.rs`), photos through ImageIO (`image_io.rs`) | Its rules build and are tested on every system; the program there only says that it is for iOS. UIKit is asked through the runtime of Objective-C, because the bindings among our dependencies are winit's, for an older `objc2`. [18](18-ios-client.md) section 2 |
| `parties-fuzz`, `parties-load` | what they test | Allowed, used in one module each (an allocator that counts; processor time and memory of a process) | Not shipped. [11](11-quality-and-release.md) sections 2.1 and 9.1 |

```mermaid
graph TD
    proto[parties-proto] --> perm[parties-perm]
    proto --> transport[parties-transport]
    proto --> media[parties-media]
    proto --> audio[parties-audio]
    identity[parties-identity] --> transport
    perm --> server[parties-server]
    transport --> server
    media --> server
    identity --> server
    transport --> core[parties-core]
    media --> core
    perm --> core
    identity --> core
    audio[parties-audio] --> core
    video[parties-video] --> core
    store[parties-store] --> core
    core --> ui[parties-ui]
    ui --> shell[parties-shell]
    shell --> desktop[parties-desktop]
    shell --> phone[parties-phone]
    phone --> android[parties-android]
    ui --> desktop
    ui --> ios[parties-ios]
    phone --> ios
    ui --> android
    server --> serverd[parties-serverd]
    core --> ctl[partiesctl]
    core --> testkit[parties-testkit]
    server --> testkit
```

## 4. Technology mapping

Crate names below are candidates. Each is checked for maintenance, licence and
platform support when its phase starts, and `cargo-deny` enforces the licence
policy (see [11](11-quality-and-release.md)).

| Concern | Version 0.1 (C++) | Now (Rust) | Notes |
|---|---|---|---|
| QUIC | MsQuic + 4 patches | `quinn` + `rustls` | D-02. Verified against quinn 0.11.12 docs: datagrams with a bounded drop-oldest send buffer, per-stream priority, TLS exporter, pluggable congestion controller, custom UDP socket, `Incoming::retry/refuse/ignore` |
| Server query | MsQuic patch 0001 | Socket wrapper in `parties-transport` | Intercepts query datagrams before the QUIC library sees them; no fork of the QUIC stack |
| Congestion control | MsQuic BBR + patches 0003/0004 | Custom `Controller` behind quinn's factory | Quinn's built-in BBR is marked experimental; see risk R-01 in [10](10-migration-plan.md) |
| Async runtime | Hand-rolled loops | `tokio` | D-05 |
| Control encoding | Hand-written LE writer/reader | Protocol Buffers via `prost` | D-03 |
| Signatures, hashing | OpenSSL | `ed25519-dalek`, `sha2`, `hkdf`, `argon2` | No OpenSSL in the tree |
| TLS certificates | OpenSSL RSA-4096 | `rcgen`, Ed25519 | |
| Database | SQLite C API | `rusqlite` (bundled SQLite, FTS5) | D-06 |
| Config | toml11 | `serde` + `toml`, env overrides | |
| Logging | spdlog | `tracing` + `tracing-subscriber` | Structured fields, per-module levels |
| Crash reports | sentry-native, sentry-cocoa | `parties-crash`: `crash-handler` for what is not a panic, `ureq` on the workspace's rustls to send | D-48. Not the `sentry` crate, whose reports are put together in many places, and no minidump, which holds the stack |
| Profiling | Tracy | `tracing-tracy` (opt-in feature) | |
| Audio devices | miniaudio | `cpal`; custom VoiceProcessingIO backend on iOS; custom AAudio backend on Android | D-16, [18](18-ios-client.md), [20](20-android-client.md) |
| Opus | libopus | libopus through `opus` | The one C dependency that stays for certain. The crate builds libopus 1.5 from bundled sources with CMake and a C compiler. Built with `cl.exe` on Windows, that build was found to fall back to a scratch buffer shared by all threads; with `clang-cl` (`CC=clang-cl`) it does not. `parties-audio` holds a process-wide lock around libopus so that it is right either way: see its `codec` module |
| Noise suppression | RNNoise | DeepFilterNet3 (`parties_audio::deep_filter`): its model in the repository, run by `tract`, a network runtime in Rust; the signal part is ours | Decision D-47. `nnnoiseless`, the Rust port of RNNoise, stays for one thing: its opinion on whether a block is speech |
| Echo cancellation | speexdsp | WebRTC audio processing on desktop, VoiceProcessingIO on Apple | D-16; D-32 proposes the port of it to Rust, `sonora`, which `parties-audio` uses |
| Screen capture | WGC / ScreenCaptureKit | `windows` crate / `objc2-screen-capture-kit` | |
| Camera | Media Foundation | `windows` crate / `objc2-av-foundation` | |
| Video encode/decode | The C++ `encdec` library: NVENC, NVDEC, AMF, MFT, VideoToolbox, dav1d, libhevc, OpenH264 | `parties-encdec` on top of two new wrappers, `parties-amf` and `parties-nvcodec`, plus MFT, VideoToolbox and a software AV1 decoder | D-12: a full port, no C++ bridge |
| GPU and video display | DX12, Metal, custom converters | lurq's renderer (`wgpu`) showing textures the decoders produced | On Windows lurq draws the textures the hardware decoders share (since 2026-12-22; [08](08-client-design.md) section 6.4). Pictures in memory go through lurq's NV12 streaming image |
| UI | RmlUi (RML/RCSS) | lurq | D-04 |
| Tray, menus, hotkeys | Win32, AppKit | `tray-icon` with `muda`; shortcuts by polling the state of the keys | A registered hotkey (`global-hotkey`) gives neither a bare key nor its release; see [08](08-client-design.md) section 7 |
| File dialogs | `GetOpenFileNameA` | `rfd` | Fixes the Apple attachment gap |
| Secret storage | Plain SQLite | `keyring` (DPAPI / Keychain) | |
| Updates | Custom WinHTTP, Sparkle | `parties-update` with `ureq` on rustls on Windows; the same is proposed for macOS and built. See [11](11-quality-and-release.md) | D-17 |
| Tests | Hand-rolled programs | `cargo nextest`, `proptest`, `cargo-fuzz`, `insta` | |

## 5. Server runtime model

```mermaid
graph LR
    subgraph Edge
        SOCK[UDP socket wrapper] -->|query datagrams| QUERY[Query responder]
        SOCK -->|everything else| QUIC[quinn endpoint]
        QUIC --> ADM[Admission control]
    end
    ADM --> CONN[Connection task, one per client]
    CONN -->|commands| WORLD[World task: single writer]
    WORLD -->|events| CONN
    WORLD -->|routing snapshot| RT[(ArcSwap RoutingTable)]
    WORLD --> DB[Storage thread: SQLite]
    WORLD --> AUD[Audit log]
    CONN -->|datagrams, frame streams| MEDIA[Media forwarders]
    RT --> MEDIA
```

- **Admission control** decides per incoming connection: accept, require
  address validation (Retry), refuse or ignore. It applies the per-address
  authentication delay and per-address and global limits before any state
  is allocated. Bans name members, not addresses (D-37).
- **Connection task** runs the handshake state machine with a hard deadline,
  parses control frames, applies per-class rate limits, and forwards valid
  commands to the world. It owns a bounded outbox; a client that does not
  drain it is disconnected.
- **World task** owns members, roles, channels, voice states, tracks and
  subscriptions. It applies one command at a time, checks authorization
  through `parties-perm`, persists through the storage thread and emits
  events. After any change that affects routing it publishes a new immutable
  `RoutingTable`.
- **Media forwarders** run on the connection tasks. A voice datagram is
  validated against the routing snapshot (track ownership, speak permission,
  mute state) and fanned out as the same reference-counted buffer to every
  recipient. Video frames go through per-track forwarders that hold the
  per-viewer gates.
- **Storage thread** is the only SQLite writer. Read-heavy requests (history,
  search, audit log) use a small read-only connection pool so they never
  block the world.

Details: [06-server-design.md](06-server-design.md).

## 6. Client runtime model

| Thread or task | Owns | Rules |
|---|---|---|
| UI thread | Windows, UI toolkit state | Never blocks on I/O; receives state snapshots, sends commands |
| Tokio runtime (2–4 workers) | Connections, session state machines, timers | One `Session` task per server connection is the single writer for that session's state |
| Audio device callbacks | Device buffers | No allocation, no locks, no syscalls; exchange samples through lock-free ring buffers only |
| Audio worker | AEC, noise suppression, VAD, Opus encode/decode, mixing | Real-time priority; moved out of the device callback (today DSP runs inside it) |
| Capture threads | Screen, window, camera | Deliver GPU frames to the encoder through a bounded "latest frame wins" slot |
| Encoder thread per published track | Encoder session | Consults the send controller before encoding |
| Decoder thread per subscribed track | Decoder session | Fed by the receive router; outputs GPU textures |
| Server browser task | Query socket | Tokio task, replaces `query_thread_` |

Cross-thread hand-off uses four mechanisms only: bounded async channels for
commands and events, `watch`-style snapshots for state, lock-free ring
buffers on the audio path, and "latest frame wins" slots of one picture on
the video path. The slot the window's driver reads wakes it when a picture
comes. Details: [08-client-design.md](08-client-design.md).

## 7. Conventions

- **Errors:** library crates define typed errors (`thiserror`); binaries use
  `anyhow` at the top level. Protocol errors map to wire status codes in one
  place. Panics are bugs; `panic = "abort"` in release servers with a crash
  report.
- **Logging:** `tracing` with structured fields. Secrets, tokens, message
  bodies and raw peer strings are never logged; peer-supplied strings are
  logged escaped and truncated.
- **Configuration:** the server has a small bootstrap file (listen address,
  data directory, log level). Everything else is runtime settings stored in
  the database and editable from the client (see
  [07-server-management.md](07-server-management.md)).
- **Time:** monotonic clocks for all protocol logic; wall-clock time only for
  display and audit timestamps.
- **Feature flags:** `tracy`. No flag changes wire behaviour. Crash reports
  are no flag: they are in every build, and run only in a release that was
  built with an address for them (`PARTIES_SENTRY_DSN`).

## 8. Build targets

| Product | Targets |
|---|---|
| Client | `x86_64-pc-windows-msvc`, `aarch64-apple-darwin`, `aarch64-apple-ios`, `aarch64-apple-ios-sim` |
| Server | `x86_64-pc-windows-msvc`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu` (static musl builds for the container image) |
| Optional, cheap to add | `aarch64-pc-windows-msvc`, `x86_64-apple-darwin` |

The toolchain is pinned in `rust-toolchain.toml` and bumped deliberately. The
iOS client is a Rust executable like the others: lurq starts UIKit from its
`main` and owns the life cycle, and a script makes the bundle around it.
There is no Swift and no Xcode project ([18](18-ios-client.md) section 2).
See [08](08-client-design.md) section 7.

## 9. Foreign-code boundaries in the final state

| Boundary | Why it remains |
|---|---|
| libopus | Reference codec; no production-grade Rust encoder |
| SQLite | Bundled C library through `rusqlite` |
| OS frameworks | Win32/WinRT, AppKit/UIKit, AVFoundation, VideoToolbox, ScreenCaptureKit |
| GPU vendor SDKs | NVENC/NVDEC and AMF are C ABIs loaded at run time |
| AV1 decoder assembly | `rav1d` is Rust, but release builds turn on the hand-written assembly it inherits from dav1d, which makes it about three times faster |
| WebRTC audio processing (if chosen in D-16) | C++ library behind a Rust crate. Not a boundary as built: D-32 proposes a port of it to Rust, and the bindings to the C++ did not build on Windows |

Everything else, including all protocol, state, security and media-transport
logic, is Rust.

## 10. Performance rules

Decision D-21 makes performance a requirement: zero-copy wherever possible,
no leaks, minimal memory. These rules turn that into things a review or a
test can check. The numbers are in [08](08-client-design.md) section 9 and
the gates in [11](11-quality-and-release.md) section 9.

### Copies

| Path | Allowed copies of the payload |
|---|---|
| Captured frame to encoder | None. The capture texture, or a GPU-scaled version of it, is the encoder's input surface |
| Encoder output to the network | One, into the buffer the QUIC stream takes ownership of |
| Network to decoder | None beyond the receive buffer; the decoder reads the reassembled frame in place |
| Decoder output to the screen | None through system memory. One on the graphics card, from the decoder's surface into a texture the renderer samples (the first exception below); colour conversion happens in the shader |
| Voice datagram through the server | None. One reference-counted buffer is shared by all recipients |
| Video frame through the server | One receive buffer, shared by all viewers |
| Audio capture to encoder, decoder to playback | Fixed-size ring buffers; no allocation per frame |

A path that cannot meet its row documents why, next to the code, and has a
counter that tests can assert on.

One exception is recorded (risk R-04 in [10](10-migration-plan.md)): a
hardware decoder's own surfaces cannot be given away. NVDEC maps its picture
in CUDA memory for as long as a map is held; AMF and Media Foundation hand out
textures of a pool the decoder writes again. So each back end copies a
picture once, on the graphics card, into one of six textures it shares with
the renderer by handle (`parties_encdec::card`, `CARD_TEXTURES`), and the
renderer samples that texture where it is. The copies that remain, all on
Windows:

| Decoder | When the decoder is on the card that draws | Otherwise |
|---|---|---|
| NVDEC | One on the card: two plane copies by CUDA into an `R8` and an `R8G8` texture (`DecodeStats::gpu_copies`) | Off the card into page-locked memory, and from there into the decoder's NV12 pool |
| AMF | One on the card: `CopySubresourceRegion` into an NV12 texture | Off the card by the SDK, and from there into the decoder's NV12 pool |
| Media Foundation | The same as AMF, decoding on that card (DXVA) | It decodes on the processor, and its picture is copied into the decoder's NV12 pool |
| Software (`rav1d`, OpenH264) | The picture is made in memory | The same |

A picture that ends in memory is copied twice more on its way to the screen:
into the NV12 buffer the toolkit takes (`parties_ui::live::video`; counted in
`LiveCore::picture_counters`), and by the toolkit into its upload buffer. A
hardware decoder's pictures in memory are counted
(`ReceiveStats::host_copies`; NVDEC's `DecodeStats::host_copies`): zero says
that all of them stayed on the card. Memory is the way of software decoders,
of a hardware decoder on another card than the one that draws, and of a
stream whose textures could not be made or opened; nothing else uses it.

A second one is the user's own preview of a capture on the GPU (a screen or
a window): the capture's texture belongs to the capture and is shared with no
other device. It is not the stream: the capture's device
scales the frame into a box of 1280 x 720 and converts it to NV12 in a
shader, and the two planes are read back, at the frame rate of the share
and only while the user's own tile is on show, into a bounded pool
(`parties_video::preview`). The capture thread maps a ring of four staging
pairs without waiting for the GPU. The pictures read back, those skipped
and whether the preview was given up are counted (`PreviewStats`, in
`VideoDiagnostics::previews` of `parties-core`). It is 1.4 MB a picture at
most and stays: shared textures for it would need a pool and its leases in the
capture for one small tile.

### Memory

1. **Every buffer has an owner and a bound.** Queues are bounded; pools are
   sized at start; nothing grows with the length of a session.
2. **Per-frame work does not allocate.** Audio and video hot paths take
   buffers from pools. Tests run them under an allocator that fails the test
   on an allocation.
3. **Caches have budgets.** Avatars, images, glyphs and message history each
   have a byte limit and an eviction rule, set from one place.
4. **GPU memory is counted too.** Textures and encoder or decoder surfaces
   are created through one allocator per device that reports its total.
5. **Idle costs nothing.** A hidden window does not render; a muted
   microphone does not encode; an unwatched stream is not decoded.

### Leaks

1. **Ownership is in the type.** Every handle from an operating system or a
   vendor SDK lives in a type that releases it on drop. No handle is passed
   around as a raw pointer outside the wrapper crates.
2. **Reference cycles are designed out.** Long-lived objects refer to each
   other by id through the single-writer state, not by shared pointers.
3. **Soak tests measure it.** Connect, join, talk, share, stop, leave and
   disconnect in a loop; process memory, GPU memory and handle counts must
   return to their starting values.
