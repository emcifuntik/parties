# 06 — Server design

> Status: Draft — 2026-11-10.

## 1. Responsibilities and targets

The server authenticates identities, holds the community's state (members,
roles, channels, messages, files), enforces permissions, and forwards media
without decoding it. It is one process with one data directory and no
external services.

Capacity targets for one process on a small VPS (4 cores, 4 GB). These are
assumptions to confirm with the load tests in Phase 1, not measurements:

| Dimension | Target |
|---|---|
| Concurrent connections | 1,000 |
| Members in one voice channel | 100, with at most 8 speakers forwarded at once |
| Concurrent video tracks | 25, bounded by uplink bandwidth before CPU |
| Messages stored | Tens of millions, with full-text search |
| Memory before authentication | A few kilobytes per connection |

[11](11-quality-and-release.md) section 9.1 has what was measured of the first
three, on loopback.

## 2. Process structure

The overview diagram is in [02](02-target-architecture.md) section 5. The
parts in more detail:

| Part | Runs as | Owns |
|---|---|---|
| Socket wrapper | Inside the QUIC endpoint's I/O | Recognising server-query datagrams and handing them to a query task, which answers from a cached snapshot and signs each reply over the request's token (`ServerEndpoint::bind_with_queries`, `net::query`) |
| Admission | One task on the endpoint's accept loop | Connection counters, the delay after failed authentications, Retry policy |
| Connection task | One per connection | Handshake state machine, control stream parsing, rate limits, outbox, media ingress for that peer |
| World task | Exactly one | All community state; authorization; event fan-out; routing snapshots |
| Track forwarder | One per published video track | Ingress reorder buffer, per-viewer gates, keyframe request coalescing |
| Storage | The world's own connection, on its thread: every write, and the reads of a bounded page | SQLite |
| Search thread | One, with a queue of 16 | A read-only connection to the same database (section 5.2) |
| File workers | Blocking pool | Streaming uploads and downloads to and from disk |
| Maintenance task | Timer | Retention, quota, expiry of bans, join codes, timeouts and address records |

## 3. Admission

For every incoming connection attempt, before any per-connection state
exists:

```mermaid
flowchart TD
    A[Incoming] --> C{Global or per-address cap reached, or inside a delay?}
    C -- yes --> R[refuse]
    C -- no --> D{Address validated?}
    D -- yes --> ACC[accept]
    D -- no --> E{Under load, always_retry set, or an attempt of this address without a proof under way?}
    E -- yes --> RT[retry]
    E -- no --> ACC
```

An attempt that has not proved its address counts towards the global cap
and holds the one place such attempts have for their address; it is no
connection of the address. So whoever forges the address of a member costs
that member one round trip and nothing else.

Counters are kept per address (per /64 for IPv6) in a fixed-size table.
Addresses with recent authentication failures are delayed here, before a
handshake costs any CPU. Only what says something about the peer is such a
failure: a login that does not verify, a ban, a missing or wrong join
credential. "Server full" and "too many sessions" delay nobody.

When all `max_unauthenticated` places are taken, an attempt that has proved
its address takes the place of a connection that had two seconds and did not
sign in: the oldest one of the address that holds the most places. So
silent connections keep a member out for two seconds at most, unless new
ones come faster than a hundred a second from many real addresses.

Nothing is banned here: a ban names a member, not an address (D-37). Who
the peer is, is known only once its key has signed, and the admission
decision then refuses a banned key with `BANNED`. That refusal is a failed
authentication, so the attempts of a banned member are spaced out by the
exponential delay of their address and bounded by the caps of any address.
The owner cannot be banned and can lift any ban.

The cap on sessions (`max_sessions`) has one seat above it
(`RESERVED_SESSIONS`) for the owner and for a local session, so that a full
server does not refuse who can make room. It is one seat in all.

## 4. Connection task

```mermaid
stateDiagram-v2
    [*] --> Handshake
    Handshake --> AwaitHello: TLS done
    AwaitHello --> AwaitAuth: Hello valid
    AwaitAuth --> AwaitAuth: join required (max 3 attempts)
    AwaitAuth --> Active: AuthResult ok
    Active --> Closing: close, kick, ban, violation, slow consumer
    Active --> Left: client finished the control stream
    Left --> Closing: session ended, server's end acknowledged (3 s at most)
    Handshake --> Closing: deadline
    AwaitHello --> Closing: deadline or violation
    AwaitAuth --> Closing: deadline or failure
    Closing --> [*]
```

- A single deadline (10 s) covers everything before `Active`.
- Before `Active` the task reads only the control stream, with a 4 KiB frame
  limit. It never allocates based on a length it has not checked.
- On `Active` it raises the stream limits, starts reading datagrams and
  accepting typed streams, and registers its outbox with the world.
- Every inbound request is checked against its rate class first, then sent to
  the world as a command with a reply channel. Bulk and file requests are
  authorized by the world and then served by the connection task itself, so
  large transfers never occupy the world.
- The outbox is bounded. If it fills, the connection is closed with
  `SLOW_CONSUMER`; the world never blocks on a slow client.
- A client that finishes its side of the control stream leaves
  ([03](03-protocol-v2.md) section 10): the task stops serving its
  datagrams and other streams, the world ends the session behind the
  requests that came before, and only then is the server's side finished,
  which tells the client the session is over.

## 5. World

### 5.1 State

```rust
struct World {
    settings: ServerSettings,
    owner: UserId,
    roles: RoleTable,                      // ordered by position
    channels: ChannelTree,                 // categories, channels, overwrites
    members: HashMap<UserId, Member>,      // roles, nickname, moderation state
    sessions: HashMap<SessionId, Session>, // user, outbox, voice state, subscriptions
    voice: HashMap<ChannelId, VoiceRoom>,  // participants, tracks
    tracks: HashMap<TrackId, Track>,
    perm_cache: PermCache,                 // (user, channel) -> effective, keyed by epoch
    event_seq: u64,
}
```

Members and roles are loaded from the database at start. Messages are not
held in memory.

A live video track holds the latest preview picture its publisher sent
([03](03-protocol-v2.md) section 6.6): the bytes of a PNG of at most
384 KiB with its version, its size in pixels and the time it arrived. It is
kept in memory only, replaced by the next one and dropped with the track,
so the world holds at most 384 KiB for each live video track and nothing of
it reaches the database or the disk. The connection's file task reads the
bytes from the stream; the world is asked before the first byte whether the
session publishes the track and may send a preview now, and is handed the
bytes as one command. It reads the header of the PNG and never decodes the
picture.

### 5.2 Command processing

One command at a time:

1. Look up the request's requirement and authorize it
   ([05](05-permissions-and-roles.md) section 7).
2. Validate inputs into typed values.
3. Persist. Structural and moderation changes are written in a transaction
   and acknowledged only after commit. Chat messages are committed before
   they are broadcast, so nothing is shown that could be lost.
4. Apply to in-memory state.
5. Emit events to the sessions allowed to see them.
6. Write the audit entry when the command is administrative.
7. If routing changed, publish a new snapshot.

Because persistence is synchronous from the world's point of view, the
storage thread must be fast: prepared statements, WAL mode, small
transactions. The reads of a page (history, audit log, members) follow an
index, are bounded by the size of the page, and run on the world's thread
too; a pool of readers for them is not built.

A **search** is different: how long it takes depends on what the words are
and how often they occur. It runs on a thread of its own with a read-only
connection (`net::search`, `storage::search`):

1. The world checks the permission and the limits and names the channels
   the member may search. At most 16 words are taken, counted by the
   tokenizer of the index.
2. The thread asks the index for messages with all of the words, and checks
   phrases itself: a phrase that matches nothing keeps FTS5 busy where it
   cannot be interrupted. After 1 s the search is stopped.
3. The answer goes back through the world, which checks the permission
   **again** and reads the messages itself: a channel the member lost
   meanwhile, and a message that was deleted, are not in the answer. A
   member who may not search any more gets the refusal a new search would
   get.

At most 16 searches wait; a member has at most two under way over all of
their connections. What does not fit is answered with `RATE_LIMITED`.

The first pass of `parties-server` (2026-11-14) builds the world as a plain
value with no task around it: the task that owns it calls it with the
current time, and every call returns the events it caused with, for each
event, the sessions that may see it. The audit entry is written in the
transaction of step 3, so there is no change without its entry. Time is an
input like any other: the world names the next instant at which something
becomes due without a request (a timeout or a ban ends, a new member stops
being new, a join code expires) and carries it out when it is called then.
The interface is the crate documentation.

### 5.3 Routing snapshot

```rust
struct RoutingTable {
    tracks: HashMap<TrackId, TrackRoute>,
    epoch: u64,
}

struct TrackRoute {
    owner_session: SessionId,
    kind: TrackKind,
    may_forward: bool,            // permissions, mute, timeout already applied
    recipients: Arc<[Recipient]>, // connection handle + per-recipient flags
}
```

The table is immutable and swapped atomically. A forwarder loads the current
pointer, looks up the track, and sends. It takes no lock shared with the
world and never calls into the permission code. This replaces the per-packet
scan of all sessions under a mutex in the current server.

The table the world publishes names owners and recipients by session. The
network part turns each new table into one that holds connection handles, so
that the world itself holds none.

## 6. Media plane

### 6.1 Audio

For each inbound audio datagram the connection task:

1. Parses the fixed header and looks up the track in the snapshot.
2. Drops it unless the track belongs to this session and `may_forward` is
   set.
3. Applies the per-track packet rate cap.
4. In rooms above the speaker limit, consults the room's loudest-speaker set,
   maintained from the `level` byte with hysteresis, and drops audio from
   members outside it. **Not built yet:** the limit is stored and carried
   with the routes, and every speaker is forwarded.
5. Sends the same buffer to each recipient's connection.

Each connection's datagram send buffer is sized for roughly 200 ms of audio.
When it is full the transport drops the oldest datagrams. The 1.3
datagram-backlog work had to build a bounded queue by hand on MsQuic, and
built it the other way round: it refuses **new** media datagrams at the
source while the queue holds 64 of them or its oldest has waited 200 ms
(`DatagramSendBacklog`, ported in `parties-media`). An age check on top keeps
the "hold off for 100 ms after a drop episode" rule.

### 6.2 Video

The per-track forwarder is a port of the current forwarding logic:

- Accept a frame stream only for a track the session is publishing; cap
  buffered ingress per session.
- Reorder by `frame_seq` before gating.
- For each subscribed viewer, compare bytes outstanding toward that viewer
  with the backlog threshold (`viewer_rate × (400 ms + (2.5 + min(loss ‰ /
  30, 2)) × max(MinRtt, smoothed RTT / 2)) + keyframe headroom`, clamped
  64 KiB–2 MiB; `video_backlog_threshold_bytes_loss_aware` in
  `parties-media`). Over threshold: drop the whole frame for that viewer and
  hold them until the next keyframe.
- Ask the publisher for a keyframe when a held viewer can resume, at most
  once per cooldown per track.

Before any of that, on the frame header, the network part holds each track
to the limits of its publisher's roles in the channel and to what the track
announced ([03](03-protocol-v2.md) section 6.3): the bitrate and the frame
rate as budgets with a quarter of tolerance, the height, the announced codec
and size. A frame over one of them is stopped with `LIMIT_EXCEEDED`, counted
by reason (`parties_video_limited_total`), and never reaches a viewer; the
delta frames after it are refused until a keyframe passes.

The publisher is told with the event `FramesRefused`, because the stop of a
stream reaches it only while the frame is not acknowledged whole. The
network part coalesces per track: the first refusal is reported at once, and
what is refused within a second after a report is reported together by the
media task's tick (every 100 ms) when that second is over. A report is a
command to the world, which sends the event to the session that publishes
the track through that session's outbox, with a sequence number like every
other event: video cannot starve it, and it cannot grow without bound,
because one report per track waits at most and one event per track and
second is sent. A report the world's queue has no room for stays with the
network part and is handed over with the next tick. The events handed over
are counted (`parties_video_refusal_events_total`).

A forwarded frame is one unidirectional stream. Its bytes count as
outstanding from the write until the transport reports that the peer
acknowledged all of the stream's data. Stale queued frames are reset.

### 6.3 Items to confirm in the transport spike

| Question | Why it matters |
|---|---|
| How the QUIC library schedules datagrams against stream data when the congestion window is small | Voice must not queue behind video |
| Cost of one short-lived task per frame per viewer at 60 fps | Determines whether forwarding uses tasks or a per-viewer poll set |
| Whether a custom congestion controller reproduces the patched-BBR behaviour (no ProbeRTT freezes) | The current tuning was hard-won |
| Raising per-connection stream limits after authentication | The pre-auth budget depends on it |
| Acknowledgement latency of the "all data acknowledged" signal | It feeds the backlog accounting |

The acceptance tests are the existing impairment scenarios, ported to the
test kit. See [10](10-migration-plan.md), Phase 0.

The first pass of `parties-transport` (2026-11-13) answers the fourth
question: the stream limits and the connection's receive window are raised
after authentication, and its tests show both. On the first, the library
writes datagrams into a packet ahead of stream data; that was read in its
source and not measured under congestion. The signal of the fifth exists
(a finished stream reports when all of it is acknowledged); its latency is
not measured. The second and third questions are open.

The transport spike (2026-11-14, `crates/parties-testkit`) measured the
rest: quinn 0.11.12 on loopback through the ported impairment relay, three
runs of everything, on one Windows machine. The scenario results are under
decision D-02 in [12](12-decisions.md).

| Question | Measured |
|---|---|
| Datagrams against stream data | The library writes queued datagrams into a packet first and stream data into what is left of the same packet. Voice at twice what an 8 KB/s link carries did not starve the control stream, with a gate or without: 17 to 23 round trips were answered in 10 s, the slowest after 0.5 to 1.1 s. A bulk stream that takes all of a 2 Mbit/s uplink cost voice no datagrams (0 to 1 % lost) but delay, because both wait in the same queue on the path: the median went from 15 ms to 192–198 ms with CUBIC and to 179–180 ms with NewReno, which keep the relay's 200 ms queue full, and to 59–176 ms with BBR |
| Stream priorities | They change none of it. The bulk stream was given the priority of a file transfer, of a video frame and of the control stream: voice delay and the control round trip (209–218 ms with CUBIC) were the same within the run-to-run spread. A priority orders streams inside one connection; datagrams are ahead of every stream already, and what delays them is the queue on the path |
| The datagram send buffer | It is bounded in bytes, so it bounds delay only on the link it was sized for. On the 8 KB/s link the 32 KiB buffer alone held voice 2.33–2.35 s (95th percentile; the C++ limit is 1.5 s), 8 KiB 0.89–0.92 s, 4 KiB 0.67 s. The ported `DatagramSendBacklog` on top of the 32 KiB buffer gave 0.86–1.01 s. The library does not report when a datagram leaves its queue, which that gate needs; it was fed from the free space of the send buffer instead, which is enough because the buffer is a queue (`parties_testkit::dgram`) |
| One task per frame and viewer | One server thread forwarded 2,880 frame streams a second (a 60 fps track to 48 viewers, a task each) with 2 ms of added delay at the 95th percentile. Starting and finishing an empty task costs 0.2 µs. Tasks are affordable; a per-viewer poll set is not needed |
| A custom congestion controller | Not built, and needed: no controller the library ships passes every scenario (D-02). BBR shows no ProbeRTT freeze (`steady-rtt-50ms`: longest gap 18–24 ms; 18–34 ms on links capped at 6 Mbit/s), but for a bad reason: on a stream that is limited by the application it never leaves start-up, so it never probes and never limits either |
| Acknowledgement latency | On a clean 50 ms path "all acknowledged" came 51.7–51.9 ms after the write at the median and 53–68 ms at the 95th percentile, at 4 Mbit/s and at 800 kbit/s alike. Reordering makes it late by a whole round trip: a packet the library declared lost is not credited when its acknowledgement arrives after all, only when the retransmission is acknowledged. With 5 ms of jitter on a 300 ms path the median was 614 ms; with the reordering threshold raised from 3 to 16 packets, 309 ms |
| The limit of 64 frame streams | The library hands stream credit back in batches of an eighth of the limit. At 60 fps a publisher on a 300 ms path had up to 49 of its 64 streams open. Frames waited for a stream toward a viewer whose link carries half the track (BBR: 5 to 49 frames a run, up to 251 ms) and once under burst loss (CUBIC: 48 frames, up to 502 ms). The C++ line allowed 1,024 |

The controller for media (2026-11-14): `parties-transport` now chooses its
congestion controller and loss detection per end (`TransportProfile`),
reports the connection's statistics (`Connection::stats`), and brings its
own controller, `CongestionControl::Media`, a BBR-family model in the module
`congestion`. The opt-in profile `TransportProfile::media` pairs it with a
packet threshold of 6. The default stays CUBIC with RFC 9002's loss
detection. Measurements and what is open are under D-02 in
[12](12-decisions.md).

| Question | Measured with the media profile |
|---|---|
| A custom congestion controller | Built. Nine of ten scenarios pass in every run of six; `rtt-300ms-3pct` passed 11 of 15, under the bar of five of six, so it is not the default. No ProbeRTT freeze: on a link capped at 6 Mbit/s the longest gap was 33 ms and no ProbeRTT was entered, because the controller skips it for a flow that has been quiet (limited by the application) |
| Datagrams against stream data | With a bulk stream filling the 2 Mbit/s uplink, the voice median was 71–77 ms (95th percentile 76–82 ms) and the control round trip 85–94 ms, with no packet dropped by the relay's queue; the default gave 192–198 ms and 207–217 ms with 68–70 dropped. On the 8 KB/s link with the ported gate, voice was 0.47 s at the 95th percentile |
| Reordering | A packet threshold of 3 declared 17 % lost on the link that loses 2 %; 6 declared about 4 %, 16 about 3 % but found real loss later. The media profile takes 6 |
| After an outage | Voice was back 19–60 ms after a 2 s outage, because the controller sends one packet beyond a stalled window every 50 ms instead of waiting for the library's backed-off timeout (CUBIC: 1.0–1.2 s). Video still took about 1.6 s in most runs; why was not found |

## 7. Storage

### 7.1 Database

SQLite through `rusqlite`, bundled, with FTS5. WAL mode, foreign keys on, one
writer. Schema changes are numbered, forward-only migrations embedded in the
binary; the server backs up the database file before applying one.

| Table | Contents |
|---|---|
| `users` | Display name, nickname, joined and last-seen times, identity level, picture hash, moderation state |
| `former_members` | People whose membership ended: id, the name the party last saw, when it ended (below) |
| `user_keys` | The identity keys of an account, each with a label and the time of its last use ([13](13-profiles-access-and-hardware-keys.md) section 6.4) |
| `pictures` | The pictures the server holds, by hash, with their bytes: the profile pictures of its members and its own picture, whose hash is the setting `picture` ([13](13-profiles-access-and-hardware-keys.md) sections 3 and 3.5) |
| `roles`, `member_roles`, `overwrites` | See [05](05-permissions-and-roles.md) section 11 |
| `channels` | Kind, parent, position, name, topic, user limit, bitrate, slow mode, flags, revision |
| `messages`, `message_mentions` | Channel, author, text, reply-to, mentions, edited time, pinned. A deleted message is a deleted row |
| `messages_fts` | Full-text index over `messages` |
| `attachments` | Message, name, size, detected media type, state; the id is the storage key. An upload that no message names yet is a row without a message |
| `reactions` | Message, user, emoji |
| `read_states` | Per user and channel: last read message. Unread mentions are counted from `message_mentions` |
| `join_codes` | Hashed code, label, creator, uses and use limit, expiry, roles granted, who redeemed it |
| `join_requests` | Pending approvals |
| `bans`, `ban_keys` | The name and the keys of the removed member, reason, actor, expiry; never an address (D-37) |
| `audit_log` | Actor, action, target, changes, reason, time |
| `server_settings` | Runtime settings, with a revision counter; and four rows that are no settings: the server's identity key, the owner, the hash of the join code that makes one, and the cache key (below) |
| `address_events` | Short-lived records for rate limiting, expired on schedule |

All identifiers are the 64-bit time-sortable ids from the protocol.

The first migration (2026-11-14) creates the tables of members, roles,
channels, join codes, bans, the audit log, the settings, the pictures and
the chat. `join_requests` and `address_events` are added by later
migrations, with the code that uses them. A banned member is removed
([03](03-protocol-v2.md) section 5.4), so a ban keeps what refuses them
until it ends: the name they had and the keys of their account.

**Former members.** The second migration (2026-12-24) adds `former_members`
and nothing else: it reads no names out of the bans or the audit log, so
whoever was gone before it has none (decision D-49). The row is written in
the transaction that deletes the account, for a kick, a ban and a member who
leaves alike. It holds the nickname, or the display name without one, and
neither key nor picture nor role. What the messages, the join codes, the bans
and the audit log hold are ids; the name is looked up when a page or an event
that names the person is sent ([03](03-protocol-v2.md) section 5.6), and is not
held in memory.

- *Bound.* The server keeps 100,000 names (`MAX_FORMER_MEMBERS`). Beyond that
  the name of whoever has been gone the longest is dropped.
- *When nothing names the person any more*, because their messages, their
  audit entries and their bans are all gone, the name stays in the table until
  the bound drops it. It is sent to nobody then, since a name travels only
  with an id that is in the page. Finding out would mean reading the mentions
  of every message whenever one is deleted. Deleting a name on request is not
  built (D-49).

**The cache key.** When a server first opens its database it takes 32
random bytes from the operating system's generator and keeps them in
`server_settings` (`picture_cache_key`). Every session that signs in is
given them with its state snapshot ([03](03-protocol-v2.md) section 5.3),
and nothing else carries them: not the greeting, not a refusal, not the
server query, not a log line, and not what the server prints of its state.
Clients seal the pictures they keep on disk with keys derived from it and
hold it in memory only ([08](08-client-design.md) section 6.4). Every
member has it, so on the server it protects nothing and needs no more
protection than the database, which holds the pictures themselves. It is
in the database, and not in a file of its own, so that it lives exactly as
long as the data it belongs to: a backup holds it and a restore brings it
back, and a server that is set up anew makes a new one together with a
new identity key, so its clients see a new server. The key
is never changed: there is no rotation and no command for one, also not
after a ban. A server that needs a key and is given no random bytes does
not start.

**The identity key.** The server's Ed25519 identity key is a row of
`server_settings` too, made once in the transaction that creates the
database and read from there at every start (D-38). There is no key file:
no backup, move or restore can separate the key from the data it belongs
to, and the database is as secret as the key (section 7.3). A data
directory without a database is a new server, with a new key, and only a
start makes one. The offline commands (`owner show`, `owner reset`,
`backup`) work on a database that is there and never make a key or a
database; `owner show` and `owner reset` look for it over a read-only
connection first.

### 7.2 Files

Attachments are stored under `files/` by a server-generated key, in
subdirectories by key prefix. Uploads go to `tmp/` and are renamed into place
when complete and verified. The server detects the media type from content.
Retention ("keep N days", "keep under a size quota") runs in the maintenance
task and removes rows and files together. Nothing else removes a file for
the size of the store: an upload that does not fit is refused, never made
room for, and the host's ceiling (`max_file_storage_gb`) only refuses
uploads. Only the retention settings delete, each step that removed
something writes an audit entry (`server updated`, no actor, the setting
and what went), and with `file_storage_quota` at 0 nothing is deleted for
size.

### 7.3 Data directory

```
<data_dir>/
  first-join-code.txt   present only while the server has no owner: the join code that makes one, owner-only
  local-token.txt       present only while the server runs: the local token, owner-only
  parties.db            plus -wal and -shm, owner-only; holds the identity key and the cache key (section 7.1)
  files/                attachments
  tmp/                  uploads in progress
  backups/              pre-migration, scheduled and manual backups, owner-only: each a database, with the key in it
  logs/                 the log, only where the server is a Windows service (section 10.1)
  server.toml           optional: the configuration, read when no --config names another
  tls/                  not built yet: optional CA-issued certificate chain and key
  server.lock           locked while a server or an offline command uses the directory
```

On Windows, a directory the server makes, the database files (`parties.db`,
`-wal`, `-shm`) and `backups/` get an access list of their own (the
server's account, `SYSTEM`, `Administrators`), set with `icacls` before
the first byte is written; on Unix they are `0700` and `0600`. The database
holds the server's identity key, so it is as secret as the key. When the
access list cannot be set, the server logs a warning and goes on: it cannot
run without its database. `first-join-code.txt` is written as the local token is: restricted
before a byte of it is written, and not written at all when that cannot be
done ([07](07-server-management.md) section 2). Backups are copies made with SQLite's
online backup; see [07](07-server-management.md) section 11.

An offline command is often run by somebody else than the server's account:
`root`, or an administrator beside a Windows service. What it makes in the
directory (a backup, the first join code of `owner reset`, the files SQLite
keeps beside the database, `server.lock`) stays the server's, or its next
start could not open it: on Unix a new file gets the owner of the data
directory, on Windows its access list names the account of the service too
when that of the directory does.

`local-token.txt` holds the local token of `partiesctl --local`
([07](07-server-management.md) section 7) with the loopback address and the
key of the server. It is made at every start, after the server listens, and
removed at a clean stop; a file a run left behind that did not stop cleanly
is removed at the next start, before anything else. It gets the same
restriction as the database, before the token is written into it, and is
held to more: when the restriction cannot be applied, the file is not
written, the server accepts no local token, and its log says that there is
no local access. The server keeps the token in memory only.

## 8. Configuration

Two layers, on purpose.

**Bootstrap file** (`server.toml`, plus `PARTIES_*` environment overrides for
containers). Only what the process needs before it can open the database or
what must not be changeable remotely. `--config` names the file; without
it, `server.toml` in the data directory (`--data-dir`, `PARTIES_DATA_DIR`,
or the default) is read when there is one, and the defaults hold when there
is none. A file found that way which names another `data_dir` is an error.
`parties-server check-config` and the first lines of the log say which file
was read:

```toml
[listen]
addresses = ["0.0.0.0", "::"]
port = 7800

[public]                 # where people reach the server: what its join codes hold
address = "voice.example.org"   # a host name, an IPv4 or an IPv6 address; without it no join codes
port = 7800              # optional: only when it is not the port of [listen]

[storage]
data_dir = "/var/lib/parties"

[log]
level = "info"
format = "text"          # or "json"

[ceilings]               # runtime settings cannot exceed these
max_connections = 2000
max_unauthenticated = 200
max_file_storage_gb = 50
max_new_identities_per_address = 100   # new members a day from one address without a join code; 0: no limit

[transport]
always_retry = false     # true: every connection proves its address first, for one more round trip

[crash_reports]
send = false             # true: a crash is reported to the makers of Parties

# Not built yet: a server with this section does not start.
# [tls]                  # optional: CA-issued certificate
# cert_chain = "tls/fullchain.pem"
# private_key = "tls/privkey.pem"

[owner]                  # optional: without it the first join code decides
key = "<identity key>"   # names the owner once; the recorded owner then stands until `owner reset`
```

The owner and the existence of the server belong to this layer: no request
transfers ownership or deletes a server (decision D-27).

Unknown keys are an error, so a stale or misspelled option is noticed
(compare finding F20).

**Runtime settings** live in the database and are edited from the client or
`partiesctl`: server name, description and icon; join policy, password,
minimum identity level, new-member restrictions; member and session limits;
default channel; voice and video caps; chat limits and slow-mode
default; file size, quota and retention; message retention; server-query
visibility; speaker limit. See [07](07-server-management.md).

## 9. Observability

| Signal | Form |
|---|---|
| Logs | `tracing`, text or JSON, rotated by the service manager. No secrets or message bodies |
| Metrics | Optional Prometheus endpoint bound to localhost by default: connections by state, admission decisions, auth failures, request rates and latencies by type, world queue depth, datagrams forwarded and dropped by reason, video frames forwarded and gated, database latency, disk use |
| Health | `partiesctl status` and an optional localhost HTTP health check for container orchestrators |
| In-product | `FetchServerStats` and `ListSessions` feed a statistics page in the client for members with `ManageServer` |
| Crashes | Crash reports to the makers of Parties, off unless the operator sets `send = true` under `[crash_reports]` (`PARTIES_CRASH_REPORTS=true`). They need HTTPS outward. What a report holds is in [11](11-quality-and-release.md) section 8 |

The first pass (2026-11-14): `[metrics] listen = "127.0.0.1:9100"` (or
`PARTIES_METRICS_LISTEN`) serves `GET /metrics` in the Prometheus text
format and `GET /health` (`200` when the world task answers within 2 s).
Off by default; an address that is not loopback is refused unless
`[metrics] allow_remote = true`. The text holds counts only: no name, no
address, no token. `parties-server healthcheck` asks `/health` for a
container's health probe. Database latency and disk use are not exported
yet.

## 10. Deployment

| Platform | Form |
|---|---|
| Linux | `.deb` and `.rpm` (x86-64, arm64) with a hardened systemd unit (dedicated user, `ProtectSystem=strict`, `NoNewPrivileges`, writable data directory only) |
| Container | Minimal image, non-root user, `/data` volume, `7800/udp`; x86-64 and arm64 |
| Windows | Executable that can run in a console or install itself as a Windows service |

Upgrades are in place: stop, replace the binary, start; migrations run
automatically after a backup. Downgrades across a schema migration are not
supported and the server refuses to open a newer database.

What an operator does is in [self-hosting.md](../self-hosting.md); how the
artifacts are built is in [11](11-quality-and-release.md) section 5.3. The
files are in `packaging/server/`.

### 10.1 Windows service

`parties-server service install | uninstall | start | stop | status`
(built 2026-12-22; the service manager is behind an interface and the
commands are tested with a fake one: **no build has been installed as a
service yet**).

| | |
|---|---|
| Name and account | `PartiesServer`, under the virtual account `NT SERVICE\PartiesServer`: Windows makes it with the service, it has no password, and it has no rights over other services, unlike `LocalService`, which many share |
| Data directory | `%ProgramData%\Parties`, or the one `--data-dir` names at the installation. It is written into the command line of the service. `server.toml` is read from it; the service takes no `--config` |
| Its access list | Every user can make directories in `%ProgramData%`, so one that is there is not trusted for that: `install` makes `Administrators` the owner of all of it and leaves access to the service's account, `SYSTEM` and `Administrators` only. It refuses a drive root, a link, and a directory that holds anything a server does not keep in one, since those permissions would be lost. It also refuses one in which anything belongs to an account other than `Administrators`, `SYSTEM`, the one that installs and the service's own, and names it: whoever prepared the directory could have put a database into it that makes them the owner. The owners are read with .NET through Windows PowerShell, once before the service is registered and once more after the directory is closed to others |
| The executable | Stays where it is. One in a user's profile is refused (the account cannot read it there); one outside `Program Files` is installed with a warning, because whoever can replace it runs as the service |
| States | "Running" is reported when the server listens, not when the process starts; `service start` waits for it and fails when the server stops instead. The stop, and the notice Windows gives before a shutdown (30 s, not the 5 s of the shutdown itself), run the same shutdown as Ctrl+C |
| Failure | A crash, and a stop with an error, start the service again after 5 s, 30 s, then every 5 minutes |
| Log | `logs/parties-server.log` in the data directory, 10 MiB a file and four older ones. A mistake in `server.toml` is written there too, as nothing else shows it. No code and no token, as in every log |
| Firewall | Not touched; `install` says that the port has to be opened |

A service is not started by its installation, on Windows or on Linux: without
`[public] address` it could give nobody a join code, and it would listen
before anyone has looked at its configuration.

### 10.2 Linux packages

| | |
|---|---|
| Files | `/usr/bin/parties-server`, `/usr/bin/partiesctl`, the unit, a `sysusers.d` file for the user `parties`, `/etc/parties/server.toml`, the self-hosting guide |
| Configuration | `/etc/parties/server.toml`, kept over upgrades. `/var/lib/parties/server.toml` is a link to it, so that the unit and every command by hand (`owner reset`, `check-config`) read the same file without a flag |
| Unit | `StateDirectory=parties` (`0700`) is all it can write. No capability, no device, no other user's processes, only IPv4 and IPv6 sockets, `@system-service` without `@privileged` and `@resources`, no memory that is writable and executable. `packaging/server/linux/parties-server.service` |
| Standard output | Goes nowhere. The first join code is printed there, for a person at a console; in a unit that is the journal, which is a log, and logs do not get the code ([07](07-server-management.md) section 2). The log is on standard error and goes to the journal |
| Upgrade | Restarts a server that runs. Failures: five within five minutes, then systemd stops trying |
| Removal | Keeps the data. `apt purge` deletes it, with the configuration; rpm has no such request |
| Linked against | glibc of Debian 12, not static: `partiesctl` is built on the client engine, which needs ALSA's shared library though it plays nothing. Without that dependency both programs could be static |

### 10.3 Container

`packaging/server/Dockerfile`: built on Debian 12, run on
`distroless/cc-debian12` as its user `nonroot`, without a shell. One volume,
`/data`. The image sets `PARTIES_METRICS_LISTEN=127.0.0.1:9187`, and
`parties-server healthcheck` is its health check. The console of a container
is its log, so the first join code is in `docker logs`; it is worth nothing
once it was used.

## 11. Failure handling

| Event | Behaviour |
|---|---|
| Graceful stop | Stop admitting, send `SERVER_SHUTDOWN` to all sessions, flush the database, exit. Clients reconnect with backoff |
| Crash | State is rebuilt from the database; voice rooms are empty until clients reconnect, which they do automatically |
| Disk full or quota reached | Uploads are refused with a clear status; messages and admin changes keep working until the database itself cannot write, at which point the server refuses writes and logs loudly |
| Database error on a command | The command fails with `INTERNAL`; in-memory state is not changed because persistence happens first |
| Panic in a connection task | That connection closes; the process continues |
| Panic in the world | The process aborts and the service manager restarts it; a crash report is sent if enabled |

## 12. Growth path

The single world task is not the bottleneck: it handles control traffic only,
and media forwarding is spread across connection tasks. If one server ever
needs more than one machine, the natural split is by voice room, with the
world remaining the authority. Nothing in the protocol prevents a later
multi-process SFU, and nothing in 2.0 pays for it.
