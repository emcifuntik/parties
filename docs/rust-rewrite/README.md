# Parties in Rust — design documents

> Status: first draft, 2026-11-10. Decisions are proposals unless
> [12-decisions.md](12-decisions.md) marks them as decided by the project
> owner. Implementation started on 2026-11-12; as of 2026-11-16 the Cargo
> workspace holds fifteen crates and the server's executable:
> `parties-perm` (the permission engine), `parties-identity` (keys, recovery
> phrases, handshake proofs, server trust), `parties-proto` (the wire schema:
> handshake, state, voice, chat, moderation, bulk pages, transfers, the
> server query; framing, media headers, limits, the text rules),
> `parties-transport` (a first pass of the QUIC layer: endpoints, key
> pinning, the handshake, typed streams and datagrams), `parties-media` (the
> video and datagram flow-control logic of the C++ client and server, ported
> with its tests), `parties-audio` (Opus, noise suppression, the voice gate,
> the jitter buffers and the mixer, the capture and playback chains, devices
> through cpal, and the worker that runs them), `parties-amf` and `parties-nvcodec`
> (wrappers for the video encoders and decoders of AMD and NVIDIA),
> `parties-encdec` (the video codec library: the traits, the choice of back
> end, rate control, bitstream helpers, software AV1 decoding, software
> H.264 in both directions through OpenH264, and the hardware back ends:
> Media Foundation, NVENC and NVDEC, and AMF in both directions; of these
> NVENC and NVDEC have run in the client and in their tests on a real
> graphics card, the H.264 decoders of Media Foundation and AMF in their
> tests, and the rest has never run; there is no software H.265 decoder),
> `parties-video` (the send and receive pipelines of a stream on top of
> the codec library and the ported flow control, verified end to end on
> the software codecs with a synthetic source and a lossy test link; the
> capture of a screen and of a window, the scaling of captured frames on
> the graphics card and the small copy read back for the own preview have
> run on a real machine; cameras have never run),
> `parties-testkit` (a link that loses, delays and throttles packets, a
> forwarding test server and synthetic peers, with the network scenarios of
> the C++ tests), `parties-core` (the client engine: sessions, the mirrored
> state of a server with row-level changes, typed requests, the trust
> decision on connect, reconnecting; voice: one room at a time, the
> microphone out and the others in through `parties-audio`, who is
> speaking, devices and levels; the chat of a channel as a bounded window
> with sending, editing, reactions, pins, read markers, typing and search;
> uploads and downloads streamed with their hash checked; profile
> pictures, which with the images of chats are kept on disk within a
> limit the user sets; video: sharing a screen and a camera through `parties-video`
> with the role limits applied, watching the streams the user chooses,
> the own preview, verified with synthetic sources and software codecs;
> real screens of 2160 lines and a window were shared through a hardware
> AV1 encoder, scaled under the role limit on the graphics card, and
> watched in a second client through a hardware decoder (what these runs
> found and what was done about it is section 5.2.1 of
> [08-client-design.md](08-client-design.md)); cameras never ran; the
> sound of a shared screen or window as a track of its own, sent as
> stereo Opus and played by whoever watches the stream, also while its
> pictures are off, verified with a synthetic capture and the virtual
> audio devices: the capture of a real machine's sound is a module of
> `parties-audio` that is not joined to it yet, and nobody has listened
> to it; a
> server's name is tried at every address it resolves to, and a session
> that leaves waits for the server to have ended it; the
> client's side of the server query: how the saved parties are while
> somebody looks at them, and what an address the user named answers,
> verified with the pinned key where there is one),
> `parties-server` (the server: storage and the world, which carries out
> every request of the schema, the network part around it (connections,
> voice and video forwarding with the role limits a forwarding server can
> hold, file transfers, the signed server query, the limits a hostile
> client meets); `apps/parties-serverd` is
> its executable with configuration, the data directory, the first run,
> backups, metrics and the ownership commands; `apps/partiesctl` manages
> a server from a terminal over the same connection a client uses, with
> an identity from a key file: settings, channels, roles, members, bans,
> join codes and the audit log, as tables or JSON, with exit codes a
> script can tell apart; with `--local`, on the server's own host, for an
> identity without rights, through the local token the server keeps in its
> data directory while it runs),
> `parties-store` (what the client keeps
> between runs: the client database, the keystore for identity keys, the
> settings) and `parties-ui` (the Glass window: a party with its
> voice room, its chat, its menu and its settings, Home, Settings, the join
> flow and the first run; on fixture data, or fed by the engine through its
> module `live`: Home with what the saved parties answer to the server
> query, the join and trust flow with what the address in the dialog
> answers, a party with its rooms and members, who is speaking, devices
> and levels, the party's settings, the chat with its files, profile
> pictures and the ownership claim, and video: the streams of the room,
> the share dialog, one watched stream with live pictures and the own
> preview, all of it seen in a real window with a real server on
> 2026-11-15 and 2026-11-16; on Windows the pictures of a hardware decoder
> stay on the graphics card and are drawn there, measured in a hidden
> window; the camera menu, the camera in a corner
> of a watched screen and the window of a popped-out stream are built and
> tested without a window, and were not seen in one). A client
> engine joins a real server process in the server's tests.
> `apps/parties-desktop` is the client executable for Windows (`parties`):
> it puts the engine, the client database, the audio devices and the
> window together and adds the system's part (one client per data
> directory, `parties://` links, autostart, the tray, notifications,
> global shortcuts, file dialogs, the log). Its tests run it without a
> screen against a server in the same process; the window was tried by
> hand with its own data directory, the tray, the notifications, the
> global shortcuts and the registry entries were not. Measured with the
> test kit, no
> stock congestion controller of the QUIC library passes all ten video
> scenarios. A controller of our own for media is in `parties-transport`
> as an opt-in profile: it passes nine of the ten in every run and the
> tenth (300 ms round trip with 3% loss) in 11 runs of 15, below the bar,
> so the default is still CUBIC (decision D-02 in
> [12-decisions.md](12-decisions.md)).

How to install and run the server is in
[self-hosting.md](../self-hosting.md).

This folder plans the complete rewrite of the Parties server and client in
Rust: what exists, what the target is, how the protocol and permission system
change, what a security review of the current connection handling found, and
how to get from one to the other.

## Requirements this plan answers

- Server and client in Rust.
- Client on Windows, macOS and iOS; server on Windows and Linux.
- Still QUIC.
- Roles and permissions as flexible as Discord's.
- All server management available from the client.
- A connection-security review, with its findings fixed by design.
- Feature suggestions for parity with Discord and TeamSpeak ahead of a public
  launch.

## Documents

| # | Document | Read it for |
|---|---|---|
| 01 | [Current state](01-current-state.md) | What the C++ system does per platform, what must survive, what is left behind |
| 02 | [Target architecture](02-target-architecture.md) | Workspace, crates, runtime model, technology mapping |
| 03 | [Protocol 2.0](03-protocol-v2.md) | Handshake, control plane, media plane, limits |
| 04 | [Connection security](04-connection-security.md) | The review's 28 findings and the security design that closes them |
| 05 | [Permissions and roles](05-permissions-and-roles.md) | Permission catalogue, resolution, hierarchy, enforcement |
| 06 | [Server design](06-server-design.md) | Admission, world task, media forwarding, storage, deployment |
| 07 | [Server management](07-server-management.md) | Ownership claim, admin surface in the client, `partiesctl` |
| 08 | [Client design](08-client-design.md) | Core, audio, video, UI toolkit choice, platform shells |
| 09 | [Feature parity](09-feature-parity.md) | Discord and TeamSpeak comparison with a recommended launch scope |
| 10 | [Migration plan](10-migration-plan.md) | Phases, exit criteria, porting map, risks, cutover; there is no data migration (D-37) |
| 11 | [Quality and release](11-quality-and-release.md) | Tests, supply chain, signing, updates |
| 12 | [Decisions](12-decisions.md) | Decision log and the questions that need the owner's answer |
| 13 | [Members, profiles, join codes, hardware keys, passkeys](13-profiles-access-and-hardware-keys.md) | Presence, profile pictures, renaming, join codes, YubiKey sign-in and keys kept in a passkey |
| 14 | [Review for conflicting decisions](14-conflicts-review.md) | What was found on 2026-12-16 where two decisions, or a decision and the code, contradict each other; what was decided for each, what waits for the owner, and the state of every fix |
| 15 | [End-to-end tests of the running client](15-end-to-end-tests.md) | The client driven through MCP as a person drives it: the test build, the runner `apps/parties-e2e`, what every screen is checked for, the rules |
| 16 | [Translating the client](16-translation.md) | Where the texts of the client and its installer are, how a language is added, what checks one, and what is not translated |
| 17 | [Depot](17-depot.md) | The service at `depot.parties.app` the updates come from, which has a repository of its own: what the client and the release rely on, what has to change in both places |

Suggested order: 12 for the open questions, then 01, 02, 10 for the shape of
the work, then the topic documents as needed.

## The plan in brief

| Topic | Proposal |
|---|---|
| Strategy | Build in parallel, freeze C++, cut over once; protocol 2.0 breaks compatibility with 1.4, and nothing of 1.x is migrated (decided, D-37) |
| Transport | `quinn` + `rustls`, confirmed by a spike that must pass the existing network-impairment tests |
| Protocol | Typed streams, Protocol Buffers for control, fixed headers for media, authentication bound to the TLS session |
| Trust | Server identity keys pinned through join codes, which name the key; no silent trust on first use |
| Permissions | Discord's model plus numeric role limits; one authorization gate that every request must pass |
| Management | Same connection, same permission gate; client UI and a CLI over the same requests |
| Client | Headless core, thin UI built with lurq (decided); accessibility is a work item in lurq |
| Codecs | Rust wrappers for AMF and NVIDIA's codec SDK, and a full port of `encdec` on top of them (decided); no C++ bridge |
| Performance | A requirement (decided): zero-copy media paths, no leaks, memory ceilings, all checked in CI |
| Access | Single-use join codes admit a new identity; access is bound to the member's public key (D-34) |
| Profiles | Members shown online and offline, pictures synchronised by SHA-512, rename yourself in place (decided) |
| Hardware keys | Optional sign-in with a YubiKey (decided); FIDO2 proposed as the mechanism. The 2.0 client on Windows derives the key from the security key once per start instead ([13](13-profiles-access-and-hardware-keys.md) section 6.7) |
| Passkeys | The identity key can be kept in a passkey (decided); proposed mechanism: the key is derived from the passkey, so servers and the protocol do not change |
| Launch scope | The list in [09](09-feature-parity.md) section 11 |

## Findings that should not wait for the rewrite

The security review found two critical issues in the server that is deployed
today:

1. A login signature is not tied to the server it was made for, so any server
   a user connects to can log in as that user elsewhere (F1).
2. An unauthenticated client can exhaust the server's memory through file
   streams (F2).

Both are fixed in the C++ code as protocol 1.5 (2026-11-10); servers and
clients have to be updated together.
[04-connection-security.md](04-connection-security.md) section 13 describes the
fixes and lists the remaining small ones. The project
README called transport encryption end-to-end encryption; since 2026-12-22 it
says what it is.

## Keeping these documents honest

- They describe intent. When implementation deviates, the document changes in
  the same commit.
- Facts about third-party libraries were checked against their documentation
  on the date above and are re-checked when the relevant phase starts.
- Line references to the C++ code are valid for commit `df60746`.
