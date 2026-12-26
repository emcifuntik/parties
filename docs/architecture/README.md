# How Parties is built, and why

Parties is a client for Windows and macOS, a server for Windows and Linux, and `partiesctl`, which manages a server from
a terminal. All of it is Rust. These documents say what was decided, how the parts work, and what was measured or tried.

New here? Read [02](02-target-architecture.md) for the shape of the whole, then the document about the part you want to change.
How to install and run a server is in [self-hosting.md](../self-hosting.md).

## Documents

Number 01 described version 0.1, which was written in C++; it is in the history.

| # | Document | Read it for |
|---|---|---|
| 02 | [Architecture](02-target-architecture.md) | The crates, who depends on whom, the tasks at run time |
| 03 | [Protocol](03-protocol-v2.md) | Handshake, control, media, limits |
| 04 | [Connection security](04-connection-security.md) | The threat model and what follows from it |
| 05 | [Permissions and roles](05-permissions-and-roles.md) | The permissions, how they are resolved, who outranks whom |
| 06 | [Server](06-server-design.md) | Admission, the world task, forwarding of media, storage |
| 07 | [Managing a server](07-server-management.md) | Ownership, the pages in the client, `partiesctl` |
| 08 | [Client](08-client-design.md) | The engine, audio, video, the window, the systems |
| 09 | [Features](09-feature-parity.md) | What Discord and TeamSpeak have, what Parties takes, what it leaves |
| 10 | [Plan](10-migration-plan.md) | Phases, what each has to show, risks, the change to version 2.0 |
| 11 | [Quality and release](11-quality-and-release.md) | Tests, licences, signing, updates, how a release is made |
| 12 | [Decisions](12-decisions.md) | What was decided, by whom and why, and the open questions |
| 13 | [Members, profiles, join codes, hardware keys, passkeys](13-profiles-access-and-hardware-keys.md) | Presence, pictures, join codes, where the key of a member lives |
| 14 | [Conflicting decisions](14-conflicts-review.md) | A review of 2026-12-16, with what became of each finding |
| 15 | [End-to-end tests](15-end-to-end-tests.md) | The running client, driven as a person drives it |
| 16 | [Translation](16-translation.md) | Where the texts are and how a language is added |
| 17 | [Depot](17-depot.md) | Where updates come from |
| 18 | [iOS client](18-ios-client.md) | What is there for the iPhone, the steps to TestFlight, the open questions |
| 20 | [Android client](20-android-client.md) | What there is for Android, what lurq lacks there, the steps and the open questions |

Reports of what was tried on real machines are in [spikes](../spikes/).

## In brief

| Topic | What it is |
|---|---|
| Transport | QUIC over one UDP port (`quinn`, `rustls`) |
| Protocol | Typed streams, Protocol Buffers for control, fixed headers for media; signing in is bound to the TLS session |
| Media | The server forwards voice and video and never decodes them. It is encrypted on the way, not end to end |
| Trust | A join code names the key of the server; nothing is trusted silently |
| Permissions | Roles, overrides for each channel and numeric limits, with one gate every request passes |
| Client | An engine without a window, and a thin window on top of it, drawn with [lurq](https://github.com/ivanzaida/lurq) |
| Codecs | Rust wrappers for the encoders and decoders of NVIDIA, AMD, Windows and macOS, and software where there is none |
| Identity | A key pair made on the member's computer. A recovery phrase, a passkey or a hardware key brings it back |
| Updates | Signed manifests from our own service, Depot |

## Keeping these documents honest

- They describe intent, and say what was built and tried. When the code deviates, the document changes in the same commit.
- A decision is a proposal unless [12](12-decisions.md) says that the owner decided it.
- "Written but not run", "run once" and "not measured" are different things, and the documents say which it is.
