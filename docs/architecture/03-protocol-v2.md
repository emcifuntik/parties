# 03 — Parties protocol 2.0

> Status: Draft — 2026-11-10. This is the design; the normative schema is the
> `.proto` files and constants in `parties-proto`, written in Phase 0. The
> first schema (2026-11-13) covers the handshake, the envelope, the state
> snapshot, the media plane and the areas Session, Voice, Structure and Roles,
> plus server settings and join codes. The second pass (2026-11-14) adds Chat,
> Bulk, Moderation, file transfer, the ownership claim, the statistics, the
> server query and the text rules. Of the catalogue only `ListSessions` is not
> in the schema: the first version leaves it out (D-30). The pass of
> 2026-12-16 takes the ownership claim out again (D-34): the first join code
> of a server makes its bearer the owner, and a join code that a server
> hands out is the whole code of
> [13](13-profiles-access-and-hardware-keys.md) section 5. Nothing was
> released before 2.0.0, so the numbers of what development removed are not
> reserved (D-37); the pass of that day also took the address out of bans.

Protocol 2.0 is a clean break from 1.4. It keeps what works (one QUIC
connection, voice in datagrams, one unidirectional stream per video frame,
server-side per-viewer gating) and replaces what does not (the auth exchange,
fixed roles, positional streams, hand-written serialization).

## 1. Transport profile

| Item | Value |
|---|---|
| Transport | QUIC v1 (RFC 9000) with the datagram extension (RFC 9221) |
| Port | UDP 7800 by default |
| ALPN | `parties/2`. The major version is the ALPN token, so an incompatible peer fails in the TLS handshake with a clear error |
| TLS | 1.3, default AEAD suites, no 0-RTT, no session resumption in 2.0 |
| Server certificate | Self-signed Ed25519. A CA-issued certificate instead is planned and not built yet. See [04](04-connection-security.md) section 4 |
| Idle timeout | 30 s; QUIC keep-alive every 10 s from the client |
| Congestion control | Selected by the server and the client independently; not negotiated |

0-RTT and resumption are off because early data is replayable and tickets add
client-side state that has already caused a fail-open edge case in 1.x.
Resumption can come back later as a pure latency optimisation; authentication
never depends on it. For the same reason the server hands out no
address-validation tokens (`NEW_TOKEN`); it validates an address with Retry.

## 2. What flows where

| Flow | QUIC primitive | Opened by | Priority |
|---|---|---|---|
| Control: requests, responses, events | One bidirectional stream, type `0x00` | Client, first stream | Highest |
| Bulk requests: history, search, member pages, audit log | One bidirectional stream per request, type `0x01` | Client | Normal |
| File upload / download | One bidirectional stream per transfer, types `0x02` / `0x03` | Client | Lowest |
| Profile picture upload ([13](13-profiles-access-and-hardware-keys.md) section 3) | One bidirectional stream per upload, type `0x04` | Client | Lowest |
| Video frames | One unidirectional stream per frame, type `0x10` | Publisher to server, server to viewer | Below control and above bulk; keyframes above delta frames |
| Audio, keyframe requests | Datagrams | Both | Sent ahead of stream data, bounded queue |

Every stream starts with its type as a QUIC variable-length integer. A peer
that receives an unknown type resets the stream with `UNKNOWN_STREAM_TYPE`
and keeps the connection. Stream roles never depend on the order in which
streams are opened.

## 3. Framing and encoding

- Control and bulk streams carry frames of `[length varint][protobuf message]`.
  The length, and every frame limit in section 9, counts the bytes of the
  message only.
- Control messages are Protocol Buffers (proto3, generated with `prost`).
  Unknown fields are ignored; new fields are always optional.
- Media headers are fixed binary layouts, little-endian, except identifiers
  that use the QUIC varint encoding.
- A frame longer than the limit for its stream, or one that does not decode,
  is a protocol violation: the receiver closes the connection with
  `PROTOCOL_VIOLATION`. There is no resynchronisation.

## 4. Connection lifecycle

```mermaid
sequenceDiagram
    participant C as Client
    participant S as Server

    Note over C,S: QUIC + TLS 1.3 handshake, ALPN parties/2
    Note over C: Check the server key against pin / WebPKI. Unknown key: ask the user before sending anything
    C->>S: open control stream, Hello
    S->>C: HelloAck (server identity, proof, join requirements)
    Note over C: Verify proof and pin
    C->>S: Authenticate (user key, signature bound to this TLS session, join credential)
    alt accepted
        S->>C: AuthResult(ok)
        S->>C: Ready (state snapshot)
        Note over C,S: Stream limits raised, datagrams accepted
    else more needed
        S->>C: AuthResult(join required / pending approval / banned)
    end
```

A client that reaches a server by name tries the name's addresses (at most
4, the families interleaved as RFC 8305 section 4 does), the next one when
the one before failed or 250 ms after it started. The first whose TLS
handshake passes the key check of [04](04-connection-security.md) section 4
gets `Hello`; the others are closed without anything else sent.

The server enforces a deadline of 10 seconds from accepting the connection to
a successful `AuthResult`. Until then the connection may open exactly one
bidirectional stream, no unidirectional streams, and its datagrams are
dropped unread. That one stream must be the control stream: a first stream
of any other type closes the connection with `PROTOCOL_VIOLATION`.

### 4.1 Channel binding

Both sides derive

```
exporter = TLS-Exporter("EXPORTER-parties-auth-v2", context = "", 32 bytes)
```

The value is unique to this TLS session and depends on the whole handshake,
including the server's certificate. Every signature in the handshake covers
it, so nothing signed for one connection is valid on another.

### 4.2 Handshake messages

| Message | Direction | Fields |
|---|---|---|
| `Hello` | C → S | `protocol_minor`, `features[]`, client name, version, platform |
| `HelloAck` | S → C | negotiated `protocol_minor`, `features[]`, `server_identity` (Ed25519 public key), `server_proof`, `join` (policy, password KDF parameters, minimum identity level), display name of the server unless hidden |
| `Authenticate` | C → S | `user_key`, `signature`, `identity_chain[]` (reserved for device keys), `identity_level_counter`, one optional join credential (`join_code`, `password_proof` or `local_token`), initial display name |
| `AuthResult` | S → C | `ok` with `user_id`, `session_id`; or a typed refusal: `BAD_SIGNATURE`, `JOIN_REQUIRED`, `PENDING_APPROVAL`, `BANNED` (with expiry), `SERVER_FULL`, `SESSION_LIMIT`, `IDENTITY_LEVEL_TOO_LOW`, `UNSUPPORTED_VERSION` |
| `Ready` | S → C | Full state snapshot, see section 5.3 |

On the wire a handshake message travels in a wrapper, one per frame: every
frame from the client until authentication has succeeded is a
`ClientHandshake` (`Hello` or `Authenticate`), and every frame from the server
up to the last `Ready` is a `ServerHandshake` (`HelloAck`, `AuthResult` or
`Ready`). The envelope of section 5.1 starts after that. A server that cannot
serve the client's version answers `Hello` with the `AuthResult` refusal
directly. A wrapper that holds none of these messages, or a message out of
this order, is a protocol violation.

```
server_proof = Sign(server_identity_key,
                    "parties-server-proof-v2" || 0x00 || exporter)

signature    = Sign(user_key,
                    "parties-auth-v2" || 0x00 || exporter
                    || server_identity || user_key)

password_proof = HMAC-SHA256(K, "parties-join-pw-v2" || 0x00 || exporter)
        where K = Argon2id(password, salt, parameters from HelloAck)
```

Two join credentials are secrets the server hands out, sent as they are (the
connection is encrypted, and the server's key was checked before anything was
sent):

| Field | What it is | What the server does with it |
|---|---|---|
| `join_code` (8) | The secret of a join code: the ten symbols the code holds beside the address, not the code ([13](13-profiles-access-and-hardware-keys.md) section 5). The address and the key hash of the code stay with the client, which used them to get here | Redeems the code. On a server without an owner, the secret of the first join code, which the server prints at its start ([07](07-server-management.md) section 2), admits its bearer once, whatever the join policy, and makes them the owner. A secret that is wrong, spent or expired is no credential: the login is decided as one without |
| `local_token` (11) | The local token of the running server, which `partiesctl --local` reads from the server's data directory ([07](07-server-management.md) section 7.1). Exactly 32 bytes | Accepted only on a connection from a loopback address, and only the token of the server's current run. The login then gets a local session; otherwise it is refused with `JOIN_REQUIRED`, whatever was wrong (the token, its length, the address, a lockout). A login that presents this field never gets the ordinary session of its key. A wrong one counts as a wrong join credential of its address ([04](04-connection-security.md) section 6.1) |

`server_identity` and `user_key` are the 32-byte public keys, the labels are
ASCII without a terminator, and `K` is 32 bytes. The exporter label, the
domain labels and these formulas are implemented once, in `parties-identity`
(not in `parties-proto`), together with the bounds on the Argon2id parameters
([04](04-connection-security.md) section 5.3).

`Authenticate` also carries the hash of the user's profile picture, and the
identity key may be a hardware-backed one with a different proof format;
both are specified in [13](13-profiles-access-and-hardware-keys.md).

There is no timestamp and no clock dependency. A connection gets at most three
`Authenticate` attempts; a failed attempt counts against the source address
(see [04](04-connection-security.md) section 6). Only the refusal
`JOIN_REQUIRED` leaves the connection open for another attempt. After any
other refusal, and after the third attempt, the server closes the connection
with `AUTH_FAILED`, once the client has acknowledged the `AuthResult` or one
second has passed.

What the server checks about a verified login, and in which order, is
written down with the code (`parties-server`, `src/world/admission.rs`). Two
points go beyond the table above. A join code that can still be redeemed
admits a new identity under every join policy: it is what vouches for a
person, and the only credential that grants roles. It grants the roles its
creator can still assign at the moment it is redeemed (the others are
dropped, and the code still admits), and a code whose creator is no longer
a member is answered like a code that is not valid (`JOIN_REQUIRED`). A
kick and a ban revoke the unused join codes of the member they remove.
`UpdateServerSettings` with a `min_identity_level` above 0 is refused with
`UNSUPPORTED` until a client can raise the level of its key, so the server
does not send `IDENTITY_LEVEL_TOO_LOW` for now. Only a
refusal that says something about the peer (`BAD_SIGNATURE`, `BANNED`,
`JOIN_REQUIRED`) delays the next attempt from its address
([04](04-connection-security.md) section 6.1); `SERVER_FULL` and
`SESSION_LIMIT` do not. The cap on sessions keeps one seat above it for the
owner and for a local session. And a member who is at
their session limit is admitted while their oldest session is closed with
`SESSION_REPLACED`, as in 1.x. The 2.0 server sends the refusal
`SESSION_LIMIT` in one case only: to a login without the local token whose
key has a local session at that moment ([07](07-server-management.md) section
7.1).

A client that already trusts the server key from the TLS handshake (pinned
self-signed key, or WebPKI with no pin on record) may send `Authenticate`
immediately after `Hello` without waiting for `HelloAck`. This saves one round
trip on reconnect and loses nothing, because the binding is the exporter.

## 5. Control plane

### 5.1 Envelope

```protobuf
message ClientFrame {
  uint32 request_id = 1;      // chosen by the client, unique among in-flight requests
  string reason = 2;          // administrative requests: text for the audit log
  oneof body { /* one field per request type */ }
}

message ServerFrame {
  oneof kind {
    Response response = 1;    // request_id, Status, optional typed result
    Event    event    = 2;    // seq, typed body
  }
}

message Status {
  Code   code = 1;            // OK, PERMISSION_DENIED, NOT_FOUND, RATE_LIMITED, INVALID, CONFLICT, ...
  string message = 2;         // for logs and developers, not for parsing
  uint32 retry_after_ms = 3;
  uint64 missing_permissions = 4;
  Rule   rule = 5;            // the hierarchy rule (H1 to H10) that refused, if one did
}
```

Every request gets exactly one response. Responses and events share the
control stream, so a client sees the response to a request and the events it
caused in a consistent order.

Field numbers in the three `oneof`s (requests, results, events) are assigned
in one range per area of section 5.4: Session 16–31, Voice 32–63, Chat 64–95,
Moderation 96–127, Structure 128–159, Roles 160–191, Server 192–223, Bulk
224–255. A typed result has the number of its request. An area added later
therefore breaks nothing. Bulk requests use the same envelope on their own
streams (section 7). Number 197 of the area Server is reserved for
`ListSessions`.

### 5.2 Identifiers

| Identifier | Type | Notes |
|---|---|---|
| User, role, channel, message, join code, attachment, audit entry, ban | `u64`, time-sortable (42-bit millisecond timestamp, 22-bit sequence) | Assigned by the server |
| Session | `u64` | One per authenticated connection; a user may have several |
| Track | `u32` | Assigned by the server per published media track; the only identifier on the media plane |

The timestamp of a time-sortable identifier counts milliseconds from
2026-01-01T00:00:00Z. An identifier therefore stays below 2^63 until 2095 and
fits the signed 64-bit integer SQLite stores. 0 is never assigned; in a
message it means "none".

A **track** is one published media source: a user's voice, auxiliary audio, a
screen share, its audio, or a camera. Tracks replace the 1.4 convention of
packing the source into the top bits of a user id. Every track is published
with `PublishTrack`, the microphone included.

### 5.3 State synchronisation

`Ready` carries everything the client needs to render: server settings, the
member's own record, all roles, the channels the member may view with their
permission overwrites, the member's effective permissions per channel, voice
states, active tracks, the member directory, unread markers and the member's
effective limits. Up to 1,000 members the directory is complete; larger
servers send the online members and page the rest on demand
([13](13-profiles-access-and-hardware-keys.md) section 2).

`Ready` also carries the *cache key* of the server (`picture_cache_key`):
32 random bytes the server made at its first start and keeps for as long as
it lives, the same for every member ([06](06-server-design.md) section
7.1). A client seals the pictures it keeps on disk with keys derived from
it, and holds it in memory only ([08](08-client-design.md) sections 2 and
6.4). The key is in the first frame of a snapshot and in no other message:
not in `HelloAck`, not in `AuthResult`, not in a refusal and not in the
server query (section 8), so a peer that has not signed in cannot obtain
it. It never changes; there is no rotation, also not after a ban. A field
of any other length than 32 bytes reads as no key, and a client keeps
nothing on disk of a server that gives none.

A snapshot that does not fit one control frame is sent as several `Ready`
frames in a row, at most 16; every frame but the last has `more` set. The
client appends the repeated fields in the order received; every other field
is sent in one frame only. A client that has not taken `AuthResult` and the
whole snapshot within 30 seconds is closed with `SLOW_CONSUMER`.

After `Ready`, the server sends events with a strictly increasing `seq`. The
client applies them in order. `seq` is the server's own event counter:
`Ready` names the value the snapshot is current as of, and a session sees
gaps where it may not see an event. Protocol 2.0 always sends a full snapshot on
connect; resuming from a sequence number is reserved for a later minor
version.

Visibility is enforced in the snapshot and in events: a member never receives
the name, members or activity of a channel it cannot view. Nor its
identifier: a reference to such a channel (the category a channel is in, the
default channel of the settings, the channel of a voice state) is
sent as 0, and sent again with its value once the member can view the
channel.

### 5.4 Request catalogue

| Area | Requests |
|---|---|
| Session | `UpdateProfile`, `SetPresence`, `LinkReport`, `ListKeys`, `LinkKey`, `UnlinkKey`, `LeaveServer` |
| Voice | `JoinVoice`, `LeaveVoice`, `SetVoiceState`, `PublishTrack`, `UpdateTrack`, `UnpublishTrack`, `Subscribe`, `Unsubscribe` |
| Chat | `SendMessage`, `EditMessage`, `DeleteMessage`, `AddReaction`, `RemoveReaction`, `PinMessage`, `UnpinMessage`, `AckRead`, `Typing`, `BeginUpload` |
| Bulk (own stream) | `FetchHistory`, `SearchMessages`, `FetchPins`, `ListMembers`, `ListBans`, `ListJoinCodes`, `FetchAuditLog`, `FetchPicture`, `FetchTrackPreview` |
| Moderation | `KickMember`, `BanMember`, `UnbanMember`, `TimeoutMember`, `SetNickname`, `ServerMute`, `ServerDeafen`, `MoveMember`, `DisconnectMember`, `RemovePicture` |
| Structure | `CreateChannel`, `UpdateChannel`, `DeleteChannel`, `ReorderChannels`, `SetOverwrite`, `DeleteOverwrite`, `SyncChannelPermissions` |
| Roles | `CreateRole`, `UpdateRole`, `DeleteRole`, `ReorderRoles`, `AssignRole`, `RevokeRole` |
| Server | `UpdateServerSettings`, `CreateJoinCode`, `RevokeJoinCode`, `FetchServerStats`, `ListSessions` |

Each request names the permission it needs and how the role hierarchy applies
in one table in `parties-perm`; see [05](05-permissions-and-roles.md)
section 7.

`ListSessions` is not part of the first version (D-30). No request sets the
owner: a server that has none gets one at a login, from whoever presents the
secret of its first join code ([07](07-server-management.md) section 2,
D-27, D-34). `CreateJoinCode` answers with the whole join code, without
its hyphens: the address the host configured, the server's key and the new
secret ([13](13-profiles-access-and-hardware-keys.md) section 5). A server
whose host configured no public address refuses the request with
`FAILED_PRECONDITION`, because it has no address to put into the code;
`HostConfiguration` (in the statistics) tells the address and the port it
uses. `SetNickname` without a member
renames oneself ([13](13-profiles-access-and-hardware-keys.md) section 4), and
`RemovePicture` is the moderation of section 3.4 of the same document.
`UpdateServerSettings` also names the picture of the server
(`picture_sha512`; empty for none): a hash the server holds becomes the
picture at once, and for one it does not hold the settings stay as they are
and the result says `picture_wanted`. The session then sends the bytes on a
picture upload stream, as a member does for a profile picture, and the
picture is the server's when they arrived and passed the same checks
([13](13-profiles-access-and-hardware-keys.md) section 3.5). Every member
reads the hash in `ServerSettings.picture_sha512` and fetches the bytes with
`FetchPicture`. `ServerUpdated` carries the part that changed: the settings,
or the owner; `owner_id` 0 says that the owner is who it was, and a client
must not read it as "no owner".
`LeaveServer` ends the member's own membership as a kick ends it: roles,
seats and sessions go, the member's unused join codes are revoked, and the
messages stay. Every session of the member receives `Removed` with the kind
`LEFT` and is closed with `KICKED`; the session that asked gets its response
first. The owner cannot leave (`FAILED_PRECONDITION`), and the audit log
records `MEMBER_LEFT` with the member as the actor. A member who left needs
a join credential to come back. `CreateChannel` carries the overwrites the
channel starts with, so that a private channel is never visible for a
moment; overwrites that hold nothing but `ViewChannel` need no permission
beyond the one that creates the channel. A
request names a time span in seconds, counted by the server's clock (a
timeout, a ban, the lifetime of a join code), never an instant of the
client's clock.

### 5.5 Event catalogue

`ServerUpdated`, `ChannelCreated`, `ChannelUpdated`, `ChannelDeleted`,
`RoleCreated`, `RoleUpdated`, `RoleDeleted`, `MemberJoined`, `MemberUpdated`,
`MemberLeft`, `PresenceUpdated`, `VoiceStateUpdated`, `TrackPublished`,
`TrackUpdated`, `TrackUnpublished`, `TrackPreviewChanged` (section 6.6),
`SubscriberChanged`, `FramesRefused`
(section 6.3; to the publisher of the track only), `MessageCreated`,
`MessageUpdated`, `MessageDeleted`, `ReactionChanged`, `TypingStarted`,
`PermissionsUpdated`, `JoinCodeChanged`, `Removed` (kick, ban or
`LeaveServer`, sent just before the server closes the connection).

### 5.6 Chat

Every text channel has a chat, and so has every voice channel.

| Part of a message | Rule |
|---|---|
| Id | Time-sortable: it says when the message was sent, and the messages of a channel sort by id |
| Author | The id of the member who wrote it; none for a message the server wrote. The id stays when the author is no longer a member ("Former members" below) |
| Text | Kept as sent (section 9, "Text"). A message has text that is more than white space, or an attachment |
| Reply | The id of the message answered, in the same channel. The server adds a copy of what the line above a reply shows: author, the first 100 characters, whether it has attachments, whether it was deleted since. That is a piece of the channel's history: to answer a message needs `ReadMessageHistory`, and whoever lacks it gets the message without the reference |
| Attachments | At most 10, each uploaded first (section 7): name, size, media type as the server found it, SHA-512, and the pixel size the uploader stated as a layout hint |
| Reactions | At most 20 different emoji per message, each with a count and whether the reader is among them |
| Mentions | Lists of members and roles, and "everyone". The server never parses the text: a mention is what the lists say. In the text its place is written `<@id>` for a member and `<@&id>` for a role, the id in decimal. "Everyone" has no place of its own: what a client writes for it (the client of 2.0 writes `@everyone`) is text like any other. Mentioning everyone, or a role that is not mentionable, needs `MentionEveryone`. At most 50 members and roles together |
| Marks | When the text was last edited; whether the message is pinned (at most 50 per channel) |
| System message | Written by the server, with a typed notice in place of text. 2.0 has one: a member joined, with the member whose join code they used. It is posted in the server's default channel, when the server has one |

A deleted message is never sent again: not in history, not in search, not
among the pins. A reply to it keeps a reference that says "deleted".

`MessageCreated` carries the whole message. `MessageUpdated` names what
changed (the new text and mentions, or the pin), `ReactionChanged` names the
emoji, the member and the new count, so that each event is the same bytes for
every recipient.

**Former members.** An account goes when its membership ends (a kick, a ban,
`LeaveServer`), and what it left behind goes on naming it by its id. The
server keeps the name the party last saw: the nickname, or the display name
without one. It travels beside the ids, in a field `former_members` of id and
name:

- of the pages of `FetchHistory`, `SearchMessages`, `FetchPins`, `ListBans`,
  `ListJoinCodes` and `FetchAuditLog`;
- of the events `MessageCreated`, `MessageUpdated` (in the edit) and
  `JoinCodeChanged`;
- of the results of `SendMessage` and `EditMessage`.

A page or an event names only people whose ids are in it, each once and never
somebody who is a member now. Whom the quote above a reply mentions belongs to
them, although only the quoted text has the id. A page has at most 512 names,
an event or a result at most 128. There is no request that lists former
members. An id without a name is one the server has none for, because the person was gone before servers kept
names (decision D-49) or because of the bound in
[06](06-server-design.md) section 7.1. Whoever comes back is a new member with
a new id, and what they wrote before keeps the old name. An edit keeps the
mention of a former member that was in the message and cannot add one.

A client checks a name as the server checks that of a member (section 9,
"Text") and takes no other. For an id it looks in the member directory first.

**Unread markers.** `Ready` carries, for every channel sent that has a message
or a marker, the newest message, the newest message the member acknowledged,
and how many messages since then mention them. `AckRead` moves the marker
forward, never back. After `Ready` a client keeps the markers current from
the chat events; another session of the same member learns of an `AckRead`
with its next snapshot. A member's own message counts as read by them: the
client moves the marker to it and acknowledges it.

**Typing.** `Typing` is repeated every 5 seconds while the user types; a
client shows `TypingStarted` for 10 seconds or until a message of that member
arrives. After the member's own message the next `Typing` is sent at once.

## 6. Media plane

### 6.1 Datagrams

```
+------+-----------------+ ...
| type | track_id varint |
+------+-----------------+ ...
```

| Type | Name | Body after `track_id` |
|---|---|---|
| `0x01` | Audio | `seq u16`, `timestamp u32` (48 kHz samples), `flags u8`, `level u8`, Opus payload (at most 1000 bytes) |
| `0x02` | Keyframe request | `reason u8`: 0 unspecified, 1 loss, 2 new viewer, 3 backlog recovery |
| `0x03`–`0x0F` | Reserved | Feedback and receiver reports |

Audio flags: bit 0 end of talkspurt, bit 1 payload is end-to-end encrypted
(reserved, see section 6.5), bit 2 `timestamp` is on the sender's capture
clock (section 6.2). A receiver ignores the bits it does not know, so one
from before bit 2 plays such audio as any other. `level` is the frame's audio level in −dBov
(127 = silence); the server uses it for speaking indicators and, in large
channels, to forward only the loudest speakers, without decoding anything.
The second is **not built yet**: the setting `speaker_limit` is stored and
carried with the routes, and the server forwards every speaker.

The layout is the same in both directions. The server checks that the track
belongs to the sending session and that the sender may speak, then forwards
**the same bytes** to every recipient. It never rewrites a media packet, so
one buffer is shared by all recipients.

`type` is one byte. Unknown datagram types are ignored. A keyframe request
with an unknown `reason` is still a request, and bytes after the `reason` are
ignored, so that a later minor version can append to it.

### 6.2 Audio rules

| Rule | Value |
|---|---|
| Codec | Opus, 48 kHz. Voice: mono, 20 ms frames, in-band FEC. Auxiliary and screen audio: stereo allowed |
| Sequence and time | `seq` starts at 0 with each track and grows by one per packet the sender means to send. A pause in speech leaves no gap in it; `timestamp` jumps instead. A packet the sender's own send queue rule drops keeps its number, so the receiver sees the gap that loss is |
| Capture clock | Without flag bit 2, `timestamp` counts samples from where the sender likes. With it, `timestamp` is read from the clock the `capture_ts_ms` of the frames of the linked video track is read from (section 6.3): the capture time, in milliseconds times 48 and truncated to 32 bits, of the first sample a decoder makes of the packet. That is the capture time of the first sample that was encoded, less the look-ahead of the encoder (6.5 ms for Opus as it is used here), which only the sender knows. A sender sets the bit on screen audio, on every packet of the track or on none. A viewer compares the two clocks modulo 2^32 samples (`capture_ts_ms` × 48 − `timestamp`, as a signed number), and shows a picture when the sound captured with it is played ([08](08-client-design.md) section 5.2). The stamp may be late by what the sender's platform takes to hand captured sound over (under a block: 10 ms on Windows) and is not early; consecutive stamps are a frame apart, give or take what the sender learns of its clocks meanwhile, so a receiver takes no stamp for the length of anything. The server neither reads nor changes the bit |
| Who receives | Voice and auxiliary tracks: every member in the channel who is not deafened. Screen audio: only subscribers of the linked video track who are not deafened, whether they take its frames or its audio only (`Subscribe.audio_only`) |
| Server drops audio when | The sender lacks `Speak` (or `UseAuxAudio` for auxiliary tracks), is self-muted (the voice track only: a member's own mute is of the microphone, and leaves auxiliary and screen audio), server-muted, or timed out; or the recipient's datagram queue is stale |
| Send queue | Bounded in bytes per peer; when full the oldest datagrams are dropped. This takes the place of the 1.3 "datagram backlog" rule, which bounds the queue by count (32 datagrams on the client, 64 per peer on the server) and by the wait of its oldest datagram (200 ms), refuses **new** media datagrams while either is reached, and holds media off for 100 ms after such an episode has drained the queue (`DatagramSendBacklog`, ported in `parties-media`). Enforced by the transport's send buffer plus an age check. The client (`parties-core`) keeps the ported rule in front of the transport's buffer: the transport does not say when a datagram leaves its queue, so the client reads that from the buffer's free space |
| Rate cap | At most 120 audio datagrams per second per track; excess is dropped |
| Speaker limit | In a channel with more speakers than `speaker_limit`, only the loudest are forwarded. Not built yet: the limit is stored and nothing reads it (section 6.1) |

### 6.3 Video frame streams

```
+-----------+-----------------+----------------------+-----------+
| type 0x10 | track_id varint | frame header (16 B)  |  payload  |
+-----------+-----------------+----------------------+-----------+   then FIN
```

```
frame header, little-endian
  u32 frame_seq        stamped after encode, wrap-safe comparison
  u32 capture_ts_ms    sender's monotonic capture time
  u8  flags            bit0 keyframe, bit1 discardable, bit2 encrypted (reserved)
  u8  layer            high nibble spatial, low nibble temporal; 0 today
  u8  codec            1 AV1, 2 H.265, 3 H.264
  u8  reserved         0
  u16 width
  u16 height
```

A whole stream may not exceed 4 MiB. As in 1.4, the server accepts frame
streams only for tracks the session is currently publishing, caps the bytes
buffered across a session's unfinished streams at 16 MiB, and aborts anything
else. The server forwards a frame to each subscribed viewer on a new stream
with identical bytes.

A subscription carries the frames of its track and the audio of the screen
audio track linked to it, or that audio alone: `Subscribe` has a flag
`audio_only`. A viewer whose window does not show the stream right now sets
it, goes on hearing the stream, and is sent no frame. `Subscribe` for a
track the session subscribes to already changes the flag and nothing else:
the publisher is not told (it counts a subscriber either way), and a viewer
that takes the frames again is sent a keyframe first, like a new one. A
track without linked audio can be held the same way; nothing is sent for it
then, so a client gives such a subscription back instead.

The server holds the frames of a track to the limits of its publisher's
roles in the channel ([05](05-permissions-and-roles.md) section 6) and to
what the track announced, on the frame header, before it reads the payload:

| Check | A frame is refused when |
|---|---|
| Bitrate | The track is over `max_video_bitrate` by more than a quarter (5/4), measured as a budget of 2 s of that rate. A frame may overdraw the budget; the next waits until it is refilled |
| Frame rate | The track is over `max_video_fps` by more than a quarter, with a budget of 1 s of frames, counted as the frames arrive |
| Height | The frame is higher than `max_video_height` |
| Announced format | The frame is of another codec than the track announced with `PublishTrack` or `UpdateTrack`, or larger |

A refused frame has its stream stopped with `LIMIT_EXCEEDED` (section 10)
and reaches no viewer. The frames that follow it build on a frame the
viewers never got, so the server refuses every delta frame of the track
until a keyframe passes.

The publisher learns of a refusal in two ways. The stop of the stream
reaches it only while the frame is not yet acknowledged whole: a frame of a
few packets on a fast path is acknowledged before the server has looked at
its header. So the server also sends the publisher's session, and nobody
else, the event `FramesRefused` on the control stream:

| Field | Meaning |
|---|---|
| `track_id` | The track |
| `reason` | Why the first of the frames was refused: `BITRATE`, `FRAME_RATE`, `HEIGHT` or `ANNOUNCED`. A value the receiver does not know, and `UNSPECIFIED`, say nothing: the publisher decides by what it sent itself |
| `count` | How many frames were refused since the last such event for the track, at least 1 |
| `last_frame_seq` | The `frame_seq` of the newest of them |

The first refusal of a track is told at once, and what is refused within a
second after an event is told together when that second is over: at most
one event per track per second (section 9), whatever a publisher sends. A
publisher that is told should send nothing for a second (the frame-rate
budget is full again then, and the bitrate budget has regained more than a
second of the limit), then one keyframe, at a lower bitrate or frame rate.
`last_frame_seq` lets it answer a refusal once when it hears of it both
ways: frames older than a keyframe it has sent since are answered already.

The `layer` field and the `discardable` flag are reserved. 2.0 sends
single-layer video, and no use of them is planned: a stream is watched as
its publisher sends it, and a viewer has no choice of quality.

Codec choice: `JoinVoice` lists the codecs the participant can decode, and
the room's voice states carry them. A publisher picks a codec every current
participant can decode, falling back to H.264, and may switch at a keyframe
when the room's membership changes. A participant whose codecs change while
it is in a room (a hardware decoder found or lost) sends `JoinVoice` for the
room it is in with the new list: the server keeps its seat, its tracks and
its subscriptions, replaces its flags and codecs, and says so with
`VoiceStateUpdated`. Such a `JoinVoice` counts against the same rate limit
as any other.

### 6.4 Flow control rules carried over from 1.4

These are ported unchanged, with their tests (`parties-media`).

- Publisher: admission before encode and bitrate adaptation
  (`VideoSendController`). A standing queue of outstanding bytes or a high
  share of admission drops lowers the bitrate, to just below the measured
  goodput when that is lower. RTT and loss size the data expected to be in
  flight; loss by itself never lowers the bitrate. New since 1.4: frames an
  encoder held back and gives all at once are not held against the next one
  ([08](08-client-design.md) section 5.1).
- Server: per-viewer backlog gate with whole-frame drops, hold until the next
  keyframe, and coalesced keyframe requests to the publisher.
- Viewer: reorder buffer keyed by `frame_seq`, paced keyframe requests,
  playout clock.

"Outstanding bytes" is measured per frame stream: a frame counts from the
moment it is written until the transport reports that the peer has
acknowledged all of the stream's data.

Keyframe requests are datagrams of type `0x02` in both hops (viewer to server,
server to publisher). They are best effort and rate limited to 4 per second
per session; the existing retry and coalescing rules cover loss.

### 6.5 Reserved: end-to-end media encryption

2.0 media is encrypted hop by hop by QUIC. The server can read it. The
`encrypted` flags, the track abstraction and the rule that the server never
rewrites media packets exist so that end-to-end encryption (SFrame payloads
with MLS key agreement) can be added in a minor version without changing the
packet layout. See decision D-11.

Two things that exist beside the media are written with that in mind:

- **Preview pictures** (section 6.6) are readable by the server today, as
  the media is. In a channel with end-to-end encryption a preview is
  encrypted with the media key of its track, and the server keeps and hands
  out bytes it cannot read; a client without the key shows the tile's fill.
- **Plugins that hear a channel** (D-35, planned only) run on the host and
  are given decoded sound, which a channel with end-to-end encryption does
  not have. Such a plugin can be turned on only in a channel without it.

### 6.6 Preview pictures of video tracks

A member who does not watch a video track sees a still of it: the publisher
sends a preview picture, the server keeps the latest one of each track, and
whoever may watch the track fetches it when it has a place to show it.

| Step | Rule |
|---|---|
| The picture | A PNG of at most 640 by 360 pixels and 384 KiB. The publisher scales what it captures down to fit, in its proportions, and never up; a file over the byte limit is made again from a smaller picture until it fits |
| When | Once after the first captured picture of the track, then every 60 s while the track is live |
| Sending | On a picture upload stream (`0x04`, section 7) whose header names the track in `preview_track_id`. It is a file stream, with the priority of file transfers: below control and media, so a preview holds up neither a control message nor a frame |
| Keeping | The server keeps the latest preview of each live video track in memory, never on disk, and drops it when the track ends. It reads the header of the PNG and never decodes the picture. Each preview of a track has a version, counted from 1 |
| Telling | `Track.preview_version` (0: none yet) in the snapshot, and the event `TrackPreviewChanged` with the track and the new version to everyone who sees the track. The bytes are never part of an event |
| Fetching | The bulk request `FetchTrackPreview`, for exactly the sessions that may `Subscribe` to the track, by the same check. The page gives the version, the size in pixels and in bytes, and the bytes in parts of 32 KiB, as a picture comes (section 7). A track without a preview answers with the version 0 and no bytes |

The server answers an upload with `completed` or refuses it:

| Refused with | When |
|---|---|
| `NOT_FOUND` | The session publishes no such track: it is somebody else's, or it has ended |
| `INVALID` | The track is not a video track; the bytes are not a PNG; the header of the stream names a hash or another format |
| `LIMIT_EXCEEDED` | No bytes, or more than 384 KiB; a PNG whose header states no size, or one over 640 by 360 pixels |
| `RATE_LIMITED`, with `retry_after_ms` | Sooner than 20 s after the previous preview of the track (the server's `min_track_preview_interval`) |

`FetchTrackPreview` is refused as `Subscribe` is: `FAILED_PRECONDITION`
outside a voice channel, `NOT_FOUND` for a track that is not in the
session's channel, `INVALID` for a track that is not video or is the
session's own.

## 7. Bulk requests and files

**Bulk request stream** (`0x01`): the client writes one framed request, the
server writes any number of framed result chunks and finishes the stream.
Either side may reset it. At most four are open per connection.

The request is a `ClientFrame` whose body is a request of the area Bulk; the
chunks are `Response` frames. A bulk request on the control stream, and any
other request on a bulk stream, gets the status `INVALID`.

| Frame of the server | Meaning |
|---|---|
| Status other than OK | The request is refused or failed. The frame has no page, nothing follows it, and what came before it is discarded |
| Otherwise | A part of the request's page: the result in `Response` with the number of the request. The receiver appends the repeated fields of the page in the order received (the names of former members, section 5.6, follow the entries); every other field of the page is sent in one frame only, as in `Ready` |
| End of the stream | The end of the result. A stream that is reset has no result, whatever arrived |

A request with a `limit` gets at most that many entries; 0 asks for the
default, and more than the maximum reads as the maximum (section 9). A client
closes a stream that carries more entries than it asked for. A page says
itself whether the end was reached; a short page does not. `FetchHistory`
takes at most one anchor (before, after or around a message) and returns
messages without a gap, oldest first. The other listings continue from the
id of the last entry received.

`FetchPicture` asks for up to 16 pictures by hash. A picture is larger than a
frame, so it comes as parts: each part names the picture by its index in the
request, the first part of a picture gives its format and size, and every
part but the last of a picture carries exactly 32 KiB. A picture the server
does not hold is one part that says so. The pictures come in the order of the
request; the client checks each against its hash.

**File transfer streams** carry, after the stream type, frames of at most
4 KiB from each side (headers and replies, protobuf like control frames) and
then the bytes of the file with no framing. A stream carries exactly the
bytes announced: one byte more is reset with `TOO_LARGE` as it arrives, and a
stream that ends early is not a file. A side reads and writes 64 KiB at a
time, to and from disk. A server that refuses a transfer says so in a reply
frame with a `Status`, finishes its side and stops the client's; a transfer
it cannot even answer is reset. Either side cancels by resetting its half
with `CANCELLED`.

**Upload** (`0x02`): the client first sends `BeginUpload` (channel, file
name, size, media type, SHA-512) on the control stream. The server checks
`AttachFiles` and the member's upload limit and returns an upload token. The
client then opens the stream, writes the 16-byte token and the bytes, and
finishes. The server writes to a temporary file as data arrives, aborts the
moment the declared size is exceeded, checks the bytes against the announced
hash, and replies with the attachment. The message is sent afterwards and
references finished attachments, so a message never points at a missing file.

The server answers an upload header with `accepted` and an offset, and the
last byte with `completed`. An upload that was cut off resumes on a new stream
with the same token and `resume` set: the client then waits for `accepted`,
which names how much of the file the server holds, and sends from there.
Without `resume` the bytes follow the header at once, from the first byte. A
token is good until its upload is complete or cancelled, or until ten minutes
have passed with no stream carrying it; a finished upload that no message
names within an hour is removed. A member has at most ten uploads under way or
unsent.

**Download** (`0x03`): the client writes the attachment id and an optional
start offset. The server checks that the member may read the channel of the
message that owns the attachment and that the message is not deleted, then
streams the file from disk. Its reply before the bytes gives the size, the
offset and the SHA-512 of the whole file; a client checks what it holds in
the end against the hash of the attachment record.

**Picture upload** (`0x04`): after `picture_wanted` (of `Authenticate` and
`UpdateProfile` for the member's own picture, of `UpdateServerSettings` for
the picture of the server), the client writes the hash, the format and the
size of the picture, then its bytes. The server knows from the hash which of
the pictures it asked this session for the bytes are, and takes no other. It
answers once, with `completed` or a refusal. The same stream carries the
preview picture of a video track (section 6.6): its header names the track
(`preview_track_id`), the format PNG and the size, and no hash.

File names from clients are metadata only. On-disk names are generated by the
server.

## 8. Server query 2

The connectionless query from 1.x stays, because a server browser that needs
no handshake is a real feature. It is implemented in the socket wrapper, not
by patching the QUIC library.

| Item | Rule |
|---|---|
| Request | 8-byte magic `C0 'P' 'A' 'R' 'T' 'Y' 'Q' '2'`, 4-byte token, padding to at least 512 bytes |
| Reply | `'PQR2'`, echoed token, fields (the server's public key, protocol versions, name, user count, capacity, flags), Ed25519 signature by the server identity key over token and fields |
| Size | The reply is never longer than the request |
| Rate | Token bucket per source address and a global cap, in fixed memory |
| Privacy | Operator setting: `off`, `basic` (name and versions) or `full` (adds counts and the "requires join credential" flag) |

The reply names the key it is signed with. A client that has pinned the
server's key checks that the reply names that key and that the signature
holds; a client that knows the key only by the hash a join code carries
checks that the named key has that hash and that the signature holds under
it. Either way a third party cannot spoof lobby information for a server the
client knows by its key or by its hash. A client asks the
addresses of a name as it connects to them, one request each with a token
each, within the one timeout of its query; with a pinned key only a reply
that key signed counts, from whichever address.

The reply, integers little-endian:

```
offset  length
     0       4  marker 'P' 'Q' 'R' '2'
     4       4  token, as received
     8      32  the server's public key (Ed25519)
    40       1  flags: bit 0 FULL, bit 1 REQUIRES_JOIN_CREDENTIAL
    41       1  protocol major version
    42       2  lowest protocol minor version the server serves
    44       2  highest protocol minor version the server speaks
    46       4  user count: sessions signed in              (0 without FULL)
    50       4  capacity: sessions admitted, 0 for no limit (0 without FULL)
    54       2  n, the length of the name in bytes, at most 256
    56       n  name, UTF-8
  56+n     ...  fields of a later minor version: ignored, but signed
   end      64  Ed25519 signature
```

The signature is over `"parties-server-query-v2" || 0x00 || token || fields`,
where the fields are everything between the token and the signature. With
privacy `basic` the flags and both counts are zero; `FULL` says that they
mean what they say. The reply is at most 376 bytes, so it is shorter than
any request that is answered: a request under 512 bytes gets no reply. The
magic cannot start a QUIC packet the server would accept: its first byte has
the long-header form, and the four bytes after it are not a QUIC version.

## 9. Limits

| Limit | Value |
|---|---|
| Control frame | 4 KiB before authentication, 64 KiB after, in both directions |
| Bulk frame | 64 KiB |
| State snapshot | 16 `Ready` frames, and 16,384 entries in their repeated fields together |
| Time to authenticate | 10 s |
| Streams before authentication | 1 bidirectional, 0 unidirectional |
| Stream data sent and not yet read, before authentication | 16 KiB per connection: four control frames |
| Streams after authentication | 9 bidirectional (1 control, 4 bulk, 4 file), 64 unidirectional, granted by the server. The protocol allows 16 bidirectional ones, and 7 are kept for later; a client counts on 9. The client grants the server 64 unidirectional streams and no bidirectional one |
| Stream data sent and not yet read, after authentication | 16 MiB per connection: the cap on buffered video ingress |
| Unidirectional stream receive window | 4 MiB. The QUIC library has one window for every kind of stream, so a bidirectional stream gets the same |
| Datagram queues | Send: 32 KiB per connection, about 200 ms of eight speakers; the oldest datagrams are dropped. Receive: 64 KiB, with the same rule |
| Video frame stream | 4 MiB |
| Buffered video ingress per session | 16 MiB |
| Audio payload | 1000 bytes |
| Chat message | 4000 characters by default (server setting, at most 8000) |
| Display name | 1–32 characters after normalisation |
| Outbox per connection | 2 MiB of control frames, twice the largest snapshot; overflow closes with `SLOW_CONSUMER` |
| Video backlog per viewer | The byte budget toward one viewer stays between 64 KiB and 2 MiB |
| Role limits on video frames | Bitrate: 5/4 of the limit, over a budget of 2 s. Frame rate: 5/4 of the limit, over a budget of 1 s. A frame over either, higher than allowed or not as announced is stopped with `LIMIT_EXCEEDED` |
| `FramesRefused` events | At most one per track per second, to the publisher: the first refusal at once, the following ones of that second together |
| Reorder buffer per video track | 240 frames and 8 MiB; a missing frame is waited for at most 1.5 s; 64 aborted frames remembered |
| Playout queue per video track | 64 frames; a frame is delayed at most 300 ms, from 3 s of transit history |
| Message | 10 attachments, 20 different reaction emoji, 50 mentioned members and roles; 50 pins per channel |
| Bulk pages (default / maximum) | History 50 / 100, search 25 / 50, members 100 / 200, bans 50 / 100, join codes 50 / 100, audit log 50 / 100; 100 members by id; 16 pictures |
| Names of former members | 512 in a page, 128 in an event or a result on the control stream. A client drops what a page has beyond that |
| Search | 16 words, counted as the index counts them: a repeated word once, `a-b` as two, `a-a-a` as three. More is refused as invalid. A search runs for at most 1 s: then it is answered with what it found and `reached_end = false`, or with `LIMIT_EXCEEDED` when that is nothing |
| Preview of a video track | A PNG of at most 640 by 360 pixels and 384 KiB; sent every 60 s, accepted at most every 20 s per track |
| Audit entry | 16 changed values of at most 256 characters each |
| File transfer frame | 4 KiB |
| Uploads per member | 10 under way or finished and not yet sent |
| Timeout of a member | At most 28 days |
| Uses of one join code | At most 1000 |
| Join code, as text | At most 292 characters; 1024 characters as pasted, with white space and line breaks |
| Local token | 32 bytes |

### Rate classes

| Class | Budget (rate / burst) | Requests |
|---|---|---|
| Authentication | 3 attempts per connection; per-address backoff | `Authenticate` |
| Presence, typing, voice state | 20/s, burst 40 | `SetPresence`, `Typing`, `AckRead`, `SetVoiceState`, `UpdateTrack`, `Subscribe`, `Unsubscribe`, `LinkReport` |
| Join, leave, move | 5/s, burst 30 | `JoinVoice`, `LeaveVoice`, `PublishTrack`, `UnpublishTrack` |
| Chat send | 10 per 5 s, burst 12, plus per-channel slow mode | `SendMessage`, `EditMessage`, `AddReaction`, `RemoveReaction`, `BeginUpload` |
| History and member pages | 10/s, burst 40 | Every bulk request but the search and the heavy reads; `ListKeys`, `FetchServerStats` |
| Heavy reads | 2/s, burst 4 | `ListMembers` with a query; `FetchAuditLog` for an action, or for a kind of target without its id; `FetchPicture` of more than 4 pictures |
| Search | 2/s, burst 4, for each connection and again for the member over all of theirs; at most 2 of a member under way | `SearchMessages`; any request that names a kind the server does not know |
| Administrative changes | 10/s, burst 40 | Every request of Structure, Roles and Moderation; of Server all but `FetchServerStats`; `DeleteMessage`, `PinMessage`, `UnpinMessage`; the member's own `UpdateProfile`, `LinkKey`, `UnlinkKey` |
| Keyframe requests | 4/s, burst 4 | The keyframe request datagram |

A request over budget gets `RATE_LIMITED` with `retry_after_ms`, before
anything of it is carried out: making it again never does a thing twice.
Sustained abuse closes the connection: 50 such answers within 10 s.

The budgets are there against floods, not against people: nobody reaches one
by hand. The first ones (2.0.0-beta.2: 5/s, 1/s, 5 per 5 s, 2/s, 1/s and 2/s)
were reached by going through three voice rooms, where one hop costs a join, a
track and, with a stream on, more. What bounds the cost instead:

- a session has at most eight requests at the world and four bulk streams at
  a time, whatever its budget, so one member cannot queue more;
- a page has at most 100 rows (200 of members), read in the order of their
  ids, and leaves on a stream the connection's flow control paces;
- a heavy read is one whose cost grows with the server and not with the page,
  or that carries many pictures (at most 16 of 128 KiB, by their hashes), so it
  has a small budget of its own (see below);
- a chat send is a transaction. Its burst is ten files announced for one
  message, the message, and one more;
- a search may take a second, so it keeps a small budget. It has to stay the
  smallest one: a request of an unknown kind is charged to it.

What a read costs the world's task, during which it does nothing else.
Measured once on 2026-12-24 with a release build on a desktop PC under
Windows 11, busy with other builds at the time: 30 requests of each kind, a
database on disk that the system had cached; the median, then the longest. The
largest server is at the limit of 100,000 members; the audit log has no limit,
only a retention that is off by default, and a million entries were chosen.

| Request | 10,000 members, 100,000 entries | 100,000 members, 1,000,000 entries |
|---|---|---|
| 200 members, no query | 0.02 ms, 0.1 ms | 0.02 ms, 1.8 ms |
| Members with a role nobody has | 0.02 ms, 0.1 ms | 0.7 ms, 2.2 ms |
| Members by a query nobody matches: every name is compared | 4.4 ms, 5 ms | 49 ms, 56 ms |
| 100 entries of the audit log, the newest or of one actor | 0.2 ms, 0.7 ms | 0.1 ms, 0.6 ms |
| Entries with an action that has none: the whole log is read | 9 ms, 10 ms | 114 ms, 186 ms |
| Entries of one actor, 1 in 50, with an action that has none | 5 ms, 6 ms | 68 ms, 100 ms |
| Entries with a kind of target that all have: all are sorted | 8 ms, 10 ms | 79 ms, 94 ms |
| 16 pictures of 128 KiB | 7 to 8 ms, 15 ms | 7 to 9 ms, 11 ms |

What may take more than about 5 ms is a heavy read. The budget bounds the
share of one connection, not the length of one read: at the largest size a
connection that asks for nothing else can still take about a tenth of the
world's time with member queries, and about a quarter with audit filters,
which need `ViewAuditLog`. Only an index for the filters, or a thread of their
own as the search has, would shorten the read itself.

A client that knows other budgets than its server is the normal case. It learns
them from the refusals ([08](08-client-design.md) section 2, "Requests the
server puts off"). A message takes ten files, so under the first budgets, which
took five requests of the chat at once, some of the announcements and the
message itself are refused once and made again (the same section, "Files" and
"A message the user sends"). The budget names the time one request needs to
come back, which is a second there and half a second now; the slow mode of a
channel answers with the same status and names what is left of its own wait.

### Text

Text is validated once, where it enters, by the same code on the client and
on the server (`parties_proto::text`); the rules of
[04](04-connection-security.md) section 7 in full:

| Text | Normal form | Characters | Not allowed |
|---|---|---|---|
| Display name, nickname | NFC, trimmed | 1–32; an empty nickname restores the display name | The forbidden characters below |
| Channel, role and server name | NFC, trimmed | 1–64 | The same |
| Topic | NFC, trimmed | 0–1024, one line | The same |
| Server description | Every CR LF and every lone CR becomes a line feed, then NFC, trimmed | 0–1024, line feeds counted, on at most 32 lines | The same but U+000A |
| Reason of an administrative request | NFC, trimmed | 0–512, one line | The same |
| Label of a join code or of a key | NFC, trimmed | 0–64 | The same |
| Search query | NFC, trimmed | 1–256 | The same |
| File name | Path separators and forbidden characters removed, then NFC, trimmed | 1–255 | Nothing is refused but an empty or overlong result |
| Message | As sent: not normalised, not trimmed | Up to the server's setting | U+0000 |
| Emoji of a reaction | As sent | 1–32 bytes | Anything that is not an emoji sequence: letters, digits (but for keycaps), white space |
| Media type | As sent | At most 127 bytes | Anything but `type/subtype` |

A character is a Unicode scalar value, counted after normalisation. Trimmed
means without the white space at both ends.

The forbidden characters are those that draw nothing or change how the text
around them is drawn: control characters, the line and paragraph separators,
format characters (the bidirectional marks, embeddings, overrides and
isolates, the zero-width space, joiner and non-joiner, the soft hyphen, the
tag characters), and the other invisible ones (Hangul fillers, the Braille
blank, the combining grapheme joiner, the code points Unicode keeps aside as
ignorable). Variation selectors are allowed. The exact list is
`parties_proto::text::FORBIDDEN_IN_NAMES`; it is part of the protocol and does
not follow new Unicode versions by itself. The price: an emoji joined with
the zero-width joiner, and the few words that need a joiner or non-joiner,
cannot be part of a name. They can be part of a message.

## 10. Connection close codes

A server that ends a session ends the control stream first, so that the
last events it queued arrive, and then closes the connection with one of
these codes. The end of the control stream is therefore not an error for
a client: it waits for the close and acts on its code. A server that ends
the stream and keeps the connection open is at fault.

| Code | Meaning | Client reaction |
|---|---|---|
| 0 | Normal | None |
| 1 | `PROTOCOL_VIOLATION` | Report, do not auto-retry |
| 2 | `AUTH_FAILED` | Show reason |
| 3 | `AUTH_TIMEOUT` | Retry with backoff |
| 4 | `KICKED` | Do not auto-reconnect |
| 5 | `BANNED` | Do not auto-reconnect |
| 6 | `SERVER_SHUTDOWN` | Retry with backoff |
| 7 | `RATE_LIMITED` | Retry after delay |
| 8 | `SESSION_REPLACED` | Do not auto-reconnect |
| 9 | `SLOW_CONSUMER` | Retry with backoff |

The auto-reconnect policy from 1.x keys off these codes instead of matching
error strings.

A client that leaves (the user disconnects, the program ends) does it the
other way round, and the end of the control stream is the whole message:

1. The client writes what it still has queued and finishes its side of the
   control stream. From then on it sends nothing.
2. The server takes that end as "this session leaves". It stops serving the
   connection's datagrams, bulk and transfer streams and video, answers the
   requests that came before the end, and ends the session as it does for a
   closed connection: voice left, presence, the grant of a local session,
   the uploads the session carried. Only then does it finish its side of
   the control stream, and once the client has acknowledged that end it
   closes the connection with code 0. A client that keeps the connection
   longer is closed with code 0 after 3 s (`LEAVE_LINGER`).
3. The client reads to the end of the server's side: when it arrives the
   session is over on the server, and a login that follows is not refused
   for it (`SESSION_LIMIT` after a local session). It closes with code 0.
   It waits at most 1 s (`LEAVE_TIMEOUT`); a server that does not answer in
   that time, such as a build from before the answer, gets the close all
   the same.

So the end of the server's side means two things, and the client tells them
apart by what it did itself: after its own end it is the answer to its
leave, and the client does not reconnect; without one it is the server's
stop above, whose close code decides. A client that closes without
finishing the stream (an older build, a crash) is served as before: the
server ends the session when it sees the close.

An end that goes away without one of these reasons closes with code 0. Two
closes carry no code of this table, because the QUIC layer makes them itself:
a connection that ends before the TLS handshake is done, and a peer that
breaks a rule of QUIC, such as a stream limit. Both are reported with the
QUIC transport error code.

### Stream reset codes

A stream is reset, or its sender asked to stop, with one of these codes. The
connection stays open. They share the number space of the close codes and
start at `0x100`, so a code means the same wherever it appears.

| Code | Meaning |
|---|---|
| `0x100` | `CANCELLED`: the stream is no longer needed (a bulk request abandoned, a transfer cancelled) |
| `0x101` | `UNKNOWN_STREAM_TYPE`: the receiver does not know the type the stream starts with |
| `0x102` | `NOT_ALLOWED`: the session may not open this stream now (not authenticated, not the publisher of the track, no permission) |
| `0x103` | `TOO_LARGE`: the stream is longer than its limit |
| `0x104` | `LIMIT_EXCEEDED`: too many streams of this type are open, the session's buffered video is over its cap, or a video frame is over a limit of its publisher's roles (section 6.3) |
| `0x105` | `MALFORMED`: the header of the stream does not decode |
| `0x106` | `FRAME_DROPPED`: the sender dropped a queued video frame that is no longer useful |

## 11. Evolution rules

- The ALPN token changes only for incompatible changes.
- `protocol_minor` and the `features` list gate additive behaviour. A peer
  never sends a message the other side did not advertise support for. The
  negotiated minor version is the lower of the two. A feature is named by a
  string of at most 32 lower-case ASCII letters, digits and hyphens, and a
  list holds at most 64 names; 2.0 defines no feature.
- Protobuf field numbers are never reused; removed fields are reserved. CI
  runs a breaking-change check on the schema. Both hold from the release of
  2.0.0: before it nothing shipped, and what development removed is not
  reserved (D-37).
- Reserved bytes and flag bits in media headers are sent as zero and ignored
  on receipt.

## 12. Mapping from 1.4

| 1.4 | 2.0 |
|---|---|
| `AUTH_IDENTITY` / `AUTH_RESPONSE` | `Hello`, `HelloAck`, `Authenticate`, `AuthResult`, `Ready` |
| `CHANNEL_LIST`, `CHAT_CHANNEL_LIST`, `CHANNEL_USER_LIST` | `Ready` snapshot and channel/voice events |
| `CHANNEL_JOIN` / `LEAVE`, `VOICE_STATE_UPDATE` | `JoinVoice`, `LeaveVoice`, `SetVoiceState` |
| `SCREEN_SHARE_START/UPDATE/STOP` with a source byte | `PublishTrack`, `UpdateTrack`, `UnpublishTrack` |
| `SCREEN_SHARE_VIEW` | `Subscribe`, `Unsubscribe` |
| `SCREEN_SHARE_STARTED/STOPPED/VIEWER/DENIED` | `TrackPublished`, `TrackUnpublished`, `SubscriberChanged`, response status |
| Voice `0x01`, VOICE2 `0x05`, stream audio `0x04` | Audio datagram `0x01`; the track kind distinguishes them |
| Per-frame stream `0x12` / `0x13`, legacy stream 1 | Frame stream `0x10` |
| PLI on stream 1 and as a priority datagram | Keyframe request datagram `0x02` |
| `ADMIN_*` and fixed roles | Structure, role and moderation requests |
| `CHAT_*` on the control stream | Chat requests; history and search on bulk streams |
| File streams, positional | Typed upload and download streams |
| `KEEPALIVE_PING/PONG` every 2 s | QUIC keep-alive; `LinkReport` on demand for the diagnostics overlay |
| `SERVER_ERROR` | `Status` in responses, close codes |
| Unconnected query `...Q1` | Server query 2, signed |
