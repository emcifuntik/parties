# 08 — Client design

> Status: Draft — 2026-11-10.

## 1. Shape

```mermaid
graph TD
    subgraph "Platform shell (per OS)"
        SH[Window, tray, hotkeys, deep links, lifecycle]
    end
    subgraph "parties-ui"
        V[Views] --> VM[View models]
    end
    subgraph "parties-core (headless-capable)"
        ENG[Engine] --> SES[Session per server]
        ENG --> AUD[Audio pipeline]
        ENG --> VID[Video pipeline]
        ENG --> ST[Store + keystore]
        SES --> TR[parties-transport]
    end
    SH --> V
    VM -- commands --> ENG
    ENG -- state snapshots and changes --> VM
```

Three layers with one rule each: the shell knows the operating system, the UI
knows how things look, the core knows everything else. The core has no UI
dependency and runs headless; the test kit's bot and `partiesctl` are both
"clients without a UI".

## 2. Core

```rust
pub struct Engine { /* runtime, sessions, audio, video, store */ }

impl Engine {
    pub fn new(platform: Arc<dyn PlatformServices>, store: Store) -> Result<Engine, EngineError>;
    pub fn state(&self) -> StateReader;                          // snapshots + change stream
    pub async fn connect(&self, server: ServerRef) -> Result<Connect, ConnectError>; // a session, or an unknown server key for the user to decide on
    pub async fn request<R: Request>(&self, s: SessionId, r: R) -> Result<R::Response, RequestError>;
    pub async fn fetch<B: BulkRequest>(&self, s: SessionId, b: B) -> Result<B::Page, RequestError>; // bulk streams
    pub fn audio(&self) -> AudioControl;                         // devices, mute, PTT, volumes
    pub fn video(&self) -> VideoControl;                         // publish, subscribe, sources
    pub fn queries(&self) -> QueryControl;                       // how the saved parties are, what an address answers
}
```

- **Session.** One task per server connection is the single writer of that
  session's state: connection state, server info, roles, channels, members,
  voice rooms, tracks, chat windows, the member's effective permissions. It
  applies `Ready` and events in order and publishes changes.
- **State out, commands in.** The UI reads immutable snapshots and receives
  per-collection change notifications (so list views update rows, not whole
  lists). It never mutates state. This replaces `AppCore::tick()`, the
  recursive UI mutex and the cross-thread flags.
- **Several servers.** The engine can hold more than one session, for
  presence and unread counts across servers, with one session at a time
  owning the microphone. The 2.0 UI may ship with one active connection; the
  core does not assume it (decision D-14).
- **Reconnect.** The existing policy (backoff, flap guard, rejoin the last
  channel, keep mute state) is ported and driven by connection close codes
  instead of error strings.
- **Diagnostics.** The recorder and freeze classifier are ported as they are;
  the overlay reads them through the same state interface.

`PlatformServices` is the seam to the shell: keystore, notifications,
hotkeys, power management, file dialogs, deep links, clipboard.

`crates/parties-core` implements the control plane of this section, voice,
the text side, video and the client's side of the server query: the
sessions, the mirror of each server's state, a typed request for everything,
server trust, reconnect, `Engine::audio()` with the voice datagrams of each
session, the chat windows, file transfers, profile pictures,
`Engine::video()` with the frame streams of each session, and
`Engine::queries()`. Of the diagnostics of 1.x, the freeze classifier is
in `parties-video` (`freeze`: fed by the receive pipeline, its verdicts in
the statistics of a watched stream, and each written to the log as it
ends), and the recorder's history of the
last minute is the window's (`parties-ui`, `live::diagnostics`, section
6.4): the engine says what is, the window remembers a minute of it while
somebody looks. What the documents left open and the crate settles:

- **State out** is two things per session. The whole state is an immutable
  snapshot that shares its rows (latest wins, a `watch` channel); the changes
  are batches that name the rows of each collection that changed, on a
  bounded `broadcast` channel. A batch carries the revision of the snapshot
  it led to. The session never waits for a reader: one that falls behind is
  told to read the snapshot again.
- **`connect` has three outcomes** ([04](04-connection-security.md)
  section 4): a session; an unknown key, as a prompt that carries the
  fingerprint and the six words and is accepted or rejected; or an error
  that carries the pinned and the presented key, for a key that changed. A
  key from a join link connects without a prompt. A server that presents a
  key some party of the list is pinned to is that party, whatever address
  was typed. The pin and the party's record are written once the server has
  admitted the session, never before. A join code that names another key
  than the pin of the party at its address is refused before anything is
  sent (`LinkContradictsPin`, both keys); only the user's "Trust the new
  key" (`ServerRef::replacing_pin`) sets the pin aside for that sign-in, and
  the pin is replaced once the server proved the code's key. The secret of a join code or the join
  password goes with one sign-in and is never stored; a wrong one of either
  is the same refusal. The first join code of a new server is a join code
  like any other to the client: the server makes its bearer the owner
  ([12](12-decisions.md), D-34).
- **Reconnect** follows the close code ([03](03-protocol-v2.md) section 10)
  with the numbers of 1.x: the first attempt after 0.5 s, then 1, 2, 4, 8
  and 15 s without end; four sessions in a row that last under 5 s end it.
  A connection that ends without a close code of the protocol (a timeout, a
  reset) comes back; a code this version does not know does not. While
  reconnecting, a refusal ends it, except `SERVER_FULL` and `SESSION_LIMIT`.
  `RATE_LIMITED` waits at least 10 s.
- **What a reconnect restores** is the user's intent, not the server's
  state: the voice channel the session was in, as its own voice state last
  said (so a member who was moved comes back to where they were moved to,
  and one who was disconnected from voice does not come back to it), and the
  mute and deafen flags, which are the user's and are kept while the session
  is in no voice channel. A press the connection did not outlive, or one made
  while reconnecting, counts here too: after "Leave" the session joins
  nothing, also when the server had not answered it in time, and after a
  press for a room it joins that one. The exception is a
  user who is in a room of another server: a server that is away does not
  take them out of it, and the press fails. What the user shared and watched
  is not restored: see "Nothing of video outlives its room or its connection"
  below.
- **The member's own permissions** are the server's values. For a channel
  the server has sent none for yet (one that was just created), and for
  previews, the client resolves them with `parties-perm` from the roles and
  overwrites it mirrors.
- **A channel that is deleted** takes its voice states, tracks, unread
  marker and permissions out of the mirror with it, and a member who leaves
  takes their voice states and tracks. A member is never told what happens
  in a channel it cannot view, so nothing else would remove those rows.
  The member's name stays ("Former members" below).
  [03](03-protocol-v2.md) does not say how a client learns that it may no
  longer view a channel; the mirror is ready for `ChannelDeleted` to be
  that.
- **Texts of the server are cut to the length they may have**
  (`state::texts`): names, topics, descriptions, reasons and labels, to the
  lengths of [03](03-protocol-v2.md) section 9, in the greeting, the snapshot,
  events and results of requests alike. An address or a version of the server,
  for which the protocol names no length, to 260 characters.
- **Former members.** A session keeps the names of people who are no longer
  members (`SessionState::former`): what the server sends beside messages,
  join codes, bans and audit entries ([03](03-protocol-v2.md) section 5.6),
  and the name of a member who leaves while it is connected, or who is
  missing from the complete directory of the next snapshot. It takes only a
  name a member can have, and holds 4,096 (`MAX_FORMER_NAMES`); beyond that
  the one not named for the longest time is forgotten. They live as long as
  the session and are not written to disk. The window turns an id into a name
  in one place (`PartyData::member_name`): the directory first, then these.
  Where neither has one it says "Former member", or "Unknown member" while
  the session mirrors only a part of a large directory.
- **One voice room at a time.** "One session at a time owning the
  microphone" is taken to its end: the user is in one voice room across all
  servers, and the session whose room that is sends the microphone and plays
  what it receives. A join that a server confirms gives that session the
  microphone, and a session on another server that was in a room leaves it.
  The microphone can also be taken from every session: the room is kept and
  the voice is on hold in both directions.
- **The microphone's track** is asked for by the session itself
  (`PublishTrack`) once the server lists it in a room, and again after a
  reconnect or when the server ends the track. A member who may not speak
  there listens, and is asked for again once they may. After any other
  failure it is asked for again, after 0.5 s and then twice as long each
  time up to 10 s, for as long as the session is in the room. A session with
  the microphone that has been in a room without its track for 2 s says so
  (`VoiceIntent::unheard`), and the window says it in the voice block: a
  member who looks unmuted and whom nobody hears is never left to find out
  from the others.
- **Requests the server puts off.** Every request waits in the lane of its
  rate class ([03](03-protocol-v2.md) section 9), of which at most eight are
  unanswered. One that is answered `RATE_LIMITED` was not carried out: it
  goes back to its place in the lane and is sent again when the server said,
  for as long as somebody wants it (a track for the room the session has left
  meanwhile is not). From then on the lane sends no faster than the server
  said until it has been quiet, so what is sent again does not add up to the
  refusals a server closes a connection for. Requests that act on the same
  thing (the voice room, the flags, a track, the messages of a channel) keep
  their order. Who waits for an answer is told `RATE_LIMITED` only when the
  time of the request is over; the session's own requests wait on. A typing
  notice is dropped instead, which its caller hears as `RATE_LIMITED` too. A
  message is the other exception: it does not wait out the slow mode of a
  channel, nor a server that refuses it again and again ("A message the user
  sends", below).
- **From room to room.** The engine decides, for all servers together: it
  numbers every press for a room and every "Leave" as it is made, and the
  last one counts, whichever session it was for and in whatever order the
  servers answer. A later press withdraws the joins that wait elsewhere, a
  room that lets the user in after a later press is left again and gets
  neither the microphone nor the sound, and "Leave" ends every room and
  every way into one. From the press on, nothing of the microphone, of what
  the user shares or of its sound is sent to the room they are leaving. It
  is sent again once they are in the last room they asked for, or stay where
  they are because that room refused them or did not answer in the time of
  the request.

  Each session keeps what the user wants (`session/wish.rs`) until its
  server has them there or refuses it. A request for it that is given up,
  put off, replaced by a newer one or lost with its connection changes
  nothing about that:

  | What happened | Then |
  |---|---|
  | "Leave" is not answered in the time of a request, or the session leaves by itself for a room elsewhere and is refused | It is asked for again after 0.5 s, then after twice as long each time, five times in all. Nothing is sent to the room meanwhile or afterwards, and the session does not come back to it |
  | "Leave", pressed in the room, is refused | The user is still in the room and heard there, and is told so |
  | "Leave" gave its place to another room, which refuses | The user is in no room |
  | A join was not answered in time | They are where they were. The server may still carry it out, so a "Leave" pressed next is sent although the session is in no room |

  In one session one join or leave is under way at a time, and of the
  ones asked for meanwhile only the last is sent. The callers of the others
  hear what became of it. The one that waits goes before everything else in
  its lane. A press that leads to where the session is (back to the room it is
  still in, or "Leave" before the first join was sent) takes back what waits
  and asks the server for nothing; with a join or a leave under way it is sent
  after that one. The window therefore passes on every press and does not
  judge it by where the mirror still shows the user. The microphone's track
  is asked for once the session is in the last room. A join tells the mute
  and deafen flags of the moment it is sent.

  Whose voice the devices carry is decided in one place (`audio/service/route.rs`).
  A session says its route in every round, and it counts only while that
  session has the microphone: one that is late does not take the route from
  the session the user is on now, and one that got the microphone back before
  it noticed the loss is heard again.
- **The window says which room the user is on the way into**
  (`SelfState::going_into`), from the press on until the engine answers. The
  engine says only which session a press was for (`EngineState::on_the_way`),
  so the window keeps its own presses (`live/view/rooms.rs`): each has a
  number, the last one counts, and it ends with the outcome of its join, which
  always comes. "Leave" ends it at once. Nobody but the window asks for a room.
  One that was taken out of the party on the way cannot be named
  (`GoingInto::Unknown`).
  A room that is told as the user's own is not ahead any more, whether the
  outcome came or not. Whether nobody hears the user is one rule too,
  `SelfState::is_unheard`, for the desktop and the phone.
- **A press about the user's own voice waits for nothing else.** Mute, deafen,
  "Leave" and joining a room have a queue and places of their own in the
  window's runner, apart from the 16 effects under way at once, and 16 places
  in the session beyond the 64 requests that may be unanswered or waiting.
  The end of a session is asked for through the same queue: "Leave" on the
  phone gives up a party that is lost with its room, and the engine hears of
  the press first.
- **Mute and deafen** take effect before the server answers. When the
  server refuses the change, or the request could not be sent, the flag goes
  back to what it was; a connection that is lost meanwhile keeps it, and the
  next join carries it. The two are the user's own and not a server's: pressed
  on any session, they hold in the room the user is in and in the one they
  are on the way to. A deafened user does not send, as in 1.x. Server
  mute and server deafen are read from the member's own record and close
  the same two paths, whatever the user set.
- **The devices are open only in a voice room**, as in 1.x, or while the
  settings page asks for the input meter or one of its two tests (section
  4). Outside of that the audio worker has no thread and no device is
  open.
- **Who is speaking** comes from the level byte of the audio datagrams: of
  those that arrive for a member, and of those that leave for the user. A
  row turns on with the first audible packet, off 250 ms after the last
  (1.x: 200 ms), and changes at most every 100 ms.
- **What a client drops** of received audio, and counts: a datagram that
  does not decode; a track the mirror does not list in the user's room, or
  whose publisher is not in it; a track beyond 120 datagrams a second;
  everything while deafened; what a member sends whom the user muted for
  themselves.
- **The audio settings** start from the row of the client database
  ([section 3](#3-persistence-and-secrets)) and are written back to it:
  devices by name, the input mode, the sensitivity as the level at which
  the gate opens, noise suppression, echo cancellation, automatic gain, the
  input and the output volume. The row is the engine's to write: a caller
  sets all of it through the engine's audio, and what is written into the
  row past the engine is read at the next start.
- **How the user hears single members** is kept the same way, for each
  member of each party: the volume and the mute for oneself of their voice,
  of the sound of their stream and of their music, in whole percent. The
  key is the party as the client database knows it and the member's user
  id there, not the session. The engine puts them back as a session
  begins, before its first packet: a member who is muted for oneself is
  not decoded, and one who was turned down plays at that volume from the
  first sample on (the volume goes to the mixer with the packet that
  creates their source).
- **What was changed is written once it has rested** for half a second,
  the audio settings and the volumes alike, so a slider that is dragged is
  one write; what still waits is written as the client closes, and before
  the volumes of a party are read. A write that fails is told in the log,
  and what one hears stays as it was set.
- **A chat is a window, and only of the chats that are open.** At most
  eight chats are open in a session (the one used longest ago closes), and
  a window holds at most 400 messages. New messages grow it at its newest
  end and the oldest rows go, as in 1.x, which kept the newest 30; paging
  back grows it at its oldest end and the newest rows go, and the window
  then no longer takes new messages until it is brought back. Channels
  whose chat is not open keep only their unread marker current.
- **A message the user sends** is a row at once, marked as being sent, and
  the server's message takes its place when the answer comes. The event
  that announces the same message may come before or after the answer:
  before it, the oldest message under way with the same content is taken to
  be the one, so there is never a second row. A message whose answer did
  not come in 30 s, or that the server refused, stays as a failed row to
  retry or discard. Text is checked with the server's rules before it is
  sent. While the server puts it off ("Requests the server puts off", above)
  it stays on its way and can be discarded; the messages written after it in
  its channel wait behind it. Two things end the wait. The slow mode of a
  channel answers with the same status and nothing that names it, so for a
  member whom slow mode binds the time decides: more than one second, which is
  what one request of the chat's budget takes to come back at the most, is
  taken for slow mode. And a server that refuses the same message five times
  is not asked again, whoever sends it; the lane doubles its wait each time,
  so that is after 15 seconds at the most when the server names one. Then the
  message fails, and with it the ones behind it in its channel, and the
  channel takes no new message until the time the server named has passed. A
  message whose files are still going up is not among them.
- **A chat that closes** goes on with the messages the user sent there and
  goes when the last is delivered. One that failed keeps the chat, with its
  text and its files, until it is sent again or discarded; until then its
  files, ten at most, count against what the session may attach elsewhere.
  A chat that closes takes no new file. When one more chat than eight is
  opened, those without undelivered messages go first, then those with
  failed ones, and those with messages on their way last; what such a chat
  holds is lost then.
- **After a reconnect** each open window that follows its chat fetches the
  newest page, 100 messages. When the page reaches back to the newest
  message the window held, the gap is closed: new messages are added, and
  messages the page should hold and does not were deleted meanwhile.
  Otherwise more was missed than a page holds, and the page replaces the
  window. Events that arrive while a page is on its way are applied again
  on top of it, so a deletion that overtakes its page is not lost.
- **The read marker** moves at once and is sent 500 ms after it first
  moved, with its last position; a refusal puts it back. What the member
  writes counts as read.
- **Typing** is told when the user types and at most every 5 s; sending
  the message ends it, and the next key is told at once.
- **Files.** An upload is read twice, 64 KiB at a time: once for the hash
  `BeginUpload` announces, once to send it, hashed again on the way so that
  a file that changed meanwhile ends the upload here. Two uploads and two
  downloads run at once in a session; the rest queue. An announcement the
  server refuses for its rate, which ten files chosen at once can reach
  ([03](03-protocol-v2.md), "Rate classes"), waits in its lane like every
  request and the upload goes on by itself. A download is written
  to the caller's path with `.part` appended and renamed once it is whole
  and has the hash of its attachment; a partial file is continued by a
  later attempt at the same path. The row of a download has that path
  (`Transfer::path`), so when the user tries a failed one again the shell is
  told where it was to go (`FileRequest::Save`): a shell without a dialog
  gives the same path. The uploads of a draft are cancelled when its chat
  closes.
- **Pictures** are kept in memory, 16 MiB for the whole engine, least
  recently used first out, and behind that on disk (the next but one
  item; [13](13-profiles-access-and-hardware-keys.md) section 3.3). A
  fetched picture is taken only when it has its hash, is the
  format it claims and states no more than 256 by 256 pixels; the engine
  reads headers and decodes nothing. One the server does not have, or that
  does not pass, is asked for again after a minute; a request that failed
  on the way says nothing about its pictures, and they are asked for again
  after 5 s. A picture the engine holds stays whatever becomes of a request.
- **An attachment that is shown in place** (the picture of an image in a
  message) is fetched into memory on a download stream, with the checks of
  a download: the announced size and hash are those of the record, not one
  byte more is taken, and the bytes have the hash. Only a file of at most
  8 MiB; each file once, by its hash, whatever the number of messages and
  servers that carry it; two at a time, and never on one of the four file
  streams an upload or a download waits for; a file the server did not
  send is asked for again after a minute, or at once when the user says so.
  How much of a file has arrived can be asked while it is on its way. A
  server refuses a file that no message names yet, so it is asked for only once the server has the
  message. The files are kept in a cache of
  32 MiB and 256 files, least recently used first out, in memory, and
  behind that on disk (the next item). The
  engine fetches what it is asked for and nothing else, and does not look
  at what the bytes are: which images are on show, and decoding them, is
  the window's (section 6.4).
- **Both are kept on disk as well**, so that the next entry to a party and
  the next run of the client fetch neither again (`parties_core::cache`).
  The two caches in memory stay the first level, with their bounds; what
  they do not hold is looked for on disk before a server is asked, on the
  blocking pool, and what a server sent and passed its checks is written
  there. What is on disk is sealed with a key the party gives at sign-in
  (decided by the owner on 2026-12-16; what that protects against and
  what it does not is said in section 6.4).
  - *What is kept* is the bytes a server sent, sealed, and nothing about
    them: not which member or which message. Each party has a folder of
    its own, and a file is in the folder of the party that sent it: the
    same picture from two parties is two files. The small copies the
    window makes of images are not kept:
    making one again costs 8 to 100 ms off the window's thread (measured:
    a photograph of 12 megapixels 102 ms, a screenshot of 1920 by 1080
    20 ms, with optimised codecs), once a run for an image, and a copy is
    nothing a party vouched for, so nothing could check it when it is read.
  - *The key.* A server gives every session that signs in its cache key,
    32 random bytes, with the state snapshot ([03](03-protocol-v2.md)
    section 5.3). The engine takes the key out of the snapshot before the
    snapshot becomes the state of the session, holds it in memory for as
    long as the session lives, and writes it nowhere: not to the disk, not
    to the log, not into anything a `Debug` prints. The engine's copy of
    it and the keys derived from it are wiped when they are dropped; the
    buffer of the transport the snapshot arrived in and the working state
    of the cipher are not, so until the allocator uses that memory again
    the key can be found in the memory of the process after the session
    ended. Three values are derived from it with HKDF-SHA-256,
    the identity key of the server as the salt, each under a label of its
    own: the key that seals files (`parties/picture-cache/seal/v1`), the
    key that names them (`parties/picture-cache/name/v1`), and a mark of
    the folder that is no secret (`parties/picture-cache/check/v1`). The
    name of a file is HMAC-SHA-256 of the SHA-512 of its content under the
    naming key. A file is a random nonce of 12 bytes, the content sealed
    with AES-256-GCM under the sealing key, and the tag of 16 bytes; the
    folder and the name of the file are bound into the seal as associated
    data. The cipher, the derivation and the keyed hash are those of
    `ring`, which the TLS of the transport runs on already; nothing of
    them is written here.
  - *Who reads it.* A session that is signed in, and nobody else. A client
    that was started and has not signed in to a party has no key: it
    counts the files and removes them by their names when the bound or the
    user says so, and reads none. Nothing in the window waits for that:
    until the session is ready there is no picture to ask for, and from
    then on a picture comes from the disk the moment it is asked for.
  - *Nothing is trusted for its name.* A file opens only with the key,
    under the name and in the folder it was sealed for, which the tag of
    the cipher says; what comes out is hashed again and has to have the
    SHA-512 it was asked for by. A file that fails either (changed on
    disk, cut short, given the name of another file, moved from the folder
    of another party, sealed with another key) is removed and is not
    there: the picture is fetched from the party. Whether the bytes are a
    picture within the bounds of one, or as long as the attachment record
    says, is checked by who asked, as for bytes of a server.
  - *Where:* the folder `cache/pictures` of the data directory (section 3).
    In it one folder for each party, named by 32 hexadecimal digits that
    are stable and no secret (the first 16 bytes of SHA-256 over the label
    `parties/picture-cache/folder/v1`, a zero byte and the identity key of
    the server); in that one folder for each first byte of a name, a file
    under the 64 hexadecimal digits of its name, and `key-check`, the mark
    of the key the folder was filled with. A file gets its name only when
    it is whole: it is written under the `new/` of its party, flushed and
    renamed, and what a stopped client left there is removed by a later
    start. Nothing is
    created before the first write, nothing is written outside the folder,
    and an engine that was given no folder keeps nothing on disk.
  - *The bound* is a setting of the client database
    (`storage.picture_cache_mib`): 256 MiB unless set, 64 MiB at least
    (twice what the engine holds of such files in memory: less would save
    no fetch) and 4 GiB at most; and 32768 files whatever the setting. It
    is one bound over the folders of all parties, counted in the bytes the
    files take on disk (the content and 28 bytes each). A
    write that would pass it first removes the files that were used
    longest ago, whichever party they are of, and whether or not this run
    has its key. The engine follows the setting: lowered, the cache is
    within it by the time the write of the setting returns.
  - *When the files of a party go at once.* When a session ends because
    the member was kicked or banned (the server said so, or closed with
    `KICKED` or `BANNED`), and when a sign-in is refused because the
    identity is no member (`JOIN_REQUIRED`, `PENDING_APPROVAL`, `BANNED`),
    which is how a run that was not there when it happened learns of it:
    the engine removes the folder of that party and gives up the keys
    before it says that the session is over. When the user leaves a party
    or takes it off the list: `Engine::with_store` follows the list of the
    client database, and the folder of a server whose key the list no
    longer pins is gone when the write returns. (A party that was trusted
    for one session and never put on the list with its key has no row to
    follow: what was kept of it stays on disk, sealed, until the bound or
    "Clear" removes it.) And when a session finds
    in a folder the mark of another cache key than the one it was given
    (both keys live in one database, D-38, so only a folder that was
    damaged or put there by hand has one): those files
    can be neither found nor opened, and are removed instead of being left
    to take room. Keys that were given up write nothing back. What the
    engine holds of such pictures in memory stays until the bounds of
    memory or the end of the run remove it: a picture is one thing to the
    engine whichever party showed it, and another party may be showing it.
  - *Used* is read or written. The order is kept in memory and is exact
    within a run. On disk it is the time of modification of each file,
    which the cache sets itself: when the file is written, and on a read
    only when what the file records is more than a day old, so a read is
    a write once a day at most. The time of last access the file systems
    keep is not used: Windows and Linux leave it stale on purpose.
  - *What goes wrong.* A write that fails (a full disk, a folder that
    cannot be written) is counted, nobody is told, the picture is shown
    from memory, and nothing is written for a minute. A file that vanished
    is not there. Two clients on one data directory, which the
    single-instance check prevents on Windows and nothing prevents
    elsewhere yet (section 7), do each other no harm: a name is given to
    whole files only and every read checks what it opens; each keeps the
    folder within the bound as far as it knows what is in it, which it
    reads when it starts. A system that gives no random numbers for a
    nonce is a write that fails.
  - *Emptying it* (`CacheControl::clear`) removes every file of every
    party and makes the engine forget what it holds of them in memory;
    what is asked for afterwards is fetched again, and kept again.
- **What a server gets wrong in the chat** (a message or a page that breaks
  a rule of [03](03-protocol-v2.md), a picture or a download that is not
  what was asked for) is dropped and counted, and the connection stays; the
  connection is closed with `PROTOCOL_VIOLATION` for frames that do not
  decode and for events out of order, as before.
- **Video is one service of the engine behind a platform seam**, like audio.
  `PlatformServices` names a video host: the sources that can be captured and
  the codecs. The default host offers test patterns and the software codecs,
  so a headless client and every test touch no screen, no camera and no GPU;
  the shell selects the host of the system (Windows Graphics Capture, the
  cameras of Media Foundation, the hardware codecs), which is written and has
  not run yet. The pipelines are those of `parties-video`; the core decides
  when one runs and connects it to the session's connection.
- **One screen and one camera** per session, as in 1.x and as the track kinds
  of [03](03-protocol-v2.md) have it. A share goes into the voice room the
  user is in. Its settings are those of the share dialog: scale, a highest
  height, frame rate, bitrate, the preferred codec, and whether its sound
  goes with it. The bitrate, the frame rate, the scale, the height, the
  codec and the sound of a running share change without a new share.
- **The sound of a share is a track of its own** (section 5.1): it starts
  once the share is live and ends with it, with its setting, or when the
  party refuses its track; a share goes on without sound it cannot have,
  and its row says why. **Watching is hearing**: the sound of a watched
  stream is played with the voices, and whether its pictures are taken is
  a second thing a caller sets (section 5.2).
- **A share starts in steps, and every start has a generation.** The server
  gives the track (`PublishTrack`), then the source and the pipeline start
  off the session's task, because a capture may take seconds to open. A step
  that comes back for a start that is over (the user stopped, the room
  changed, the connection ended) is dropped: its track is unpublished, its
  pipeline stopped. This is the start job of 1.x, which compared the capture
  and the channel of a result with the current ones.
- **A format is announced before it is sent.** `PublishTrack` carries no
  codec and no size. The first frame an encoder makes names both; the
  session sends `UpdateTrack` and sends frames of that format only once the
  server has confirmed it, also when the encoder changes its codec or size
  later. The server never sees a frame whose format it was not told, and a
  size the member's roles do not allow is refused before a picture of it
  leaves.
- **The role limits** ([05](05-permissions-and-roles.md) section 6) are
  applied by the client before the server is asked, and again whenever they
  change: the frame rate and the bitrate are clamped, and the picture is
  scaled under the highest height, which the server checks when it is
  announced. A limit that leaves nothing (a height under 64 pixels, a
  bitrate under 200 kbit/s) refuses the share, or ends one that runs. The
  server refuses a member without `StreamScreen` or `StreamCamera`, and
  one that shares as many streams as its roles allow. It also holds the
  frames themselves to the limits ([06](06-server-design.md) section
  6.2): a frame over the bitrate or the frame rate by more than a
  quarter, measured over two seconds and one second, is stopped with
  `LIMIT_EXCEEDED`, as is a frame higher than allowed or not what the
  track announced, and after a refusal every delta frame until a keyframe
  passes. A share that keeps to its own clamp stays under that.
- **A share whose frames are refused all the same** (an encoder that
  makes more than its target, frames that arrive in a burst) holds, sends
  one keyframe, and lowers its rate. It hears of a refusal in two ways:
  the stop of the frame's stream, which arrives only while the frame is
  not acknowledged whole, and the event `FramesRefused`
  ([03](03-protocol-v2.md) section 6.3), which always arrives, the first
  of a track at once and at most one a second after that. Both name the
  frame by its sequence number, and a refusal is answered once whichever
  is heard first; an event for a track the session does not publish is
  counted and ignored. A server that sends no such event leaves the
  stops.
  - *One hold, one keyframe.* A refused frame is not a lost frame: it is
    counted apart (`VideoCounters::frames_refused`) and does not make the
    next frame a keyframe, which the server would refuse too. The
    pipeline sends nothing for one second (the window of the server's
    frame-rate check, in which its bitrate check regains more than a
    second of the limit), then one keyframe, however many frames were
    refused; that keyframe also answers the viewers' requests of its
    second. A refusal within two seconds after it doubles the next hold,
    up to four seconds. A frame the network lost is answered as before,
    with a keyframe on the next frame.
  - *Down.* Each hold lowers the share's ceiling to seven tenths: the
    bitrate, or the frame rate when that is what was over, down to
    200 kbit/s and 5 frames a second. What was over is what the server
    said in `FramesRefused`: the frame rate, the bitrate, or the size
    (the height or the announced format: the encoder is being replaced
    already, nothing is lowered). The share's own count adds what the
    server's one reason leaves out: more bits in the two seconds before
    the refusal than the roles allow, or more frames in the second
    before it, lower that ceiling too. The server's word decides where
    the share's count cannot: the server counts frames as they arrive,
    and frames that waited behind a stall arrive in a burst that the
    share's count does not show. Without the server's word (an older
    server, or an event that came later than 300 ms after a stop) the
    share's count decides alone: more frames is the frame rate, a
    stopped frame that is higher than the roles allow now or no longer
    the announced format is the size, and anything else, also nothing
    at all, is the bitrate.
  - *Up.* After 30 s without a refusal a lowered ceiling rises by an
    eighth of the configured one, never above the clamp of the role
    limits. A refusal that follows a rise doubles that wait, up to eight
    minutes, so a share whose encoder always overshoots settles under
    the limit and probes rarely.
  - *The end.* A share that is refused three times in a row with nothing
    left to lower cannot get under the limit and ends with
    `ShareEnd::Limit`: viewers of a share that only holds would see a
    still picture with no reason given. Before that the share's state
    does not change; the current ceiling is in the diagnostics next to
    the configured one (`VideoDiagnostics::ceilings`).
  - *How soon.* The first refusal of a track is told within a round
    trip; one that follows an event within a second is told when that
    second is over, so at the latest a second, the server's tick of
    100 ms and a round trip after the frame was refused. The stop alone
    would not do: a frame of a few packets on a fast path is
    acknowledged before the server has looked at its header (in the
    tests one stop in 250 refusals was seen on loopback with frames of
    6 kB, and every one behind an uplink of 4 Mbit/s).
- **The codec of a share** is the one the user prefers when every other
  member of the room lists it in `decode_codecs`, otherwise the best one all
  of them list, and H.264 when they have nothing in common or a member lists
  nothing. It follows when the room's members change.
- **Watching is the user's choice.** Nothing is subscribed to by itself, as
  in 1.x. A session watches at most 16 streams, the number of subscriptions
  the server gives one session; 1.x had no bound of its own. Each watched
  stream has one receive pipeline, and its pictures are read from the
  latest-frame slot of `parties-video` without waiting.
- **The user's own stream is shown as it was captured** (section 5.1), from
  a slot the capture fills on its way to the encoder. It costs nothing until
  somebody reads it.
- **Nothing of video outlives its room or its connection.** Leaving the
  room, being moved, a lost connection, the end of the session or of the
  engine stop every share and every subscription, and a share that ended
  without the user says why. After a reconnect the session is back in its
  room and lists the streams there; it shares and watches nothing until
  asked again, as in 1.x.
- **Frames do not pass through the session task.** Per connection one task
  opens a stream for every outgoing frame and one accepts the incoming ones;
  the session task publishes, subscribes and announces. What becomes of a
  frame that was sent is reported to its pipeline exactly once: delivered
  when the peer acknowledged the whole stream, refused when the server
  stopped it for a role limit, failed otherwise, also when the frame was
  dropped before a stream was opened for it. A failure makes the next
  frame a keyframe; a refusal is answered with a hold (above).
- **What a client drops** of received video, and counts: a frame of a track
  the user does not watch or no stream of the room has, turned away after
  its header; a frame longer than a frame stream may be; a frame beyond the
  16 MiB of unfinished frames a session holds; a stream that does not name
  its frame within 5 s or does not end within 10 s. None of it closes the
  connection, as with voice datagrams.
- **Keyframe requests** keep the discipline of the pipelines in both
  directions: a share forces at most one keyframe a second, and the requests
  of a session's watched streams together stay within the 4 a second of
  [03](03-protocol-v2.md) section 9; one over that is not sent, and its
  pipeline asks again with its backoff.
- **What the window needs of video is state**: the streams of the user's
  room by track (who shares what, the announced codec and size, whether the
  user watches it), the user's shares with what the limits left of their
  settings, and for the user's own streams how many watch them
  (`SubscriberChanged` is sent to the publisher only). The wire announces no
  frame rate. Per stream the statistics of the pipelines (size, frame rates,
  bitrate, codec and whether hardware, drops, keyframes, delays, freezes) are
  published beside the state, at most every 500 ms, and with them for each
  share its current ceiling of bitrate and frame rate next to the
  configured one.
- **What only a diagnostics view shows is sampled only while one is on
  show** (`Engine::diagnostics()`, `DiagnosticsControl::set_on_show`):
  per session the statistics of its connection (the server's address,
  round-trip times, the congestion window and the controller's estimate,
  packets and bytes sent, received and lost) and what became of the audio
  datagrams of each track of the room (`SessionDiagnostics`, once a
  second), and from the audio worker what the jitter buffer of each
  source did (`AudioControl::playout`, copied four times a second).
  Off, a session's task waits on one more channel that does not fire and
  the audio worker reads one flag a step; section 9 lists what each of
  them costs. The memory of the process is the platform's to say
  (`PlatformServices::process_memory`); the default says nothing, and
  the desktop client on Windows says its private working set (what the
  task manager shows for a program).

- **The server query asks two things, and only while somebody asks.**
  ([03](03-protocol-v2.md) section 8.) The saved parties the engine has no
  session with are asked how they are while the host says that somebody
  looks at them (`QueryControl::set_watching`), and what they answered is
  state like the rest (`QueryState`). An address the user named is asked
  once, for a join dialog (`Lookups::ask`). An engine that is told nothing
  sends nothing, and nothing is ever asked that the user did not save,
  type or open.
- **An answer is trusted as far as its signature goes.** A saved party is
  asked with the key pinned for it, and only an answer that key signed is
  the party's. When something answers at its address with another key, the
  party is "answered with another key": nothing of that answer is kept or
  shown as the party's, and it is not "online". A party without a pin (its
  key was accepted for one session) is not asked: nothing it answered
  could be verified. A lookup of an address that a saved party has is
  verified with that party's pin. The reply names the key it is signed
  with ([03](03-protocol-v2.md) section 8), so a lookup of a join code is
  verified with the code's hash: the named key must have that hash and the
  signature must hold under it. A lookup of a bare address (`partiesctl`)
  has no key: its answer is marked unverified, anybody who can answer from
  that address could have written it, and it is good for one line of text
  before the user connects, which asks about the server's key as if no
  answer had come.
- **The name in an answer** is a server's text. It is handed out only when
  it is a server's name by the text rules of [03](03-protocol-v2.md)
  section 9 (at most 64 characters, none invisible or changing how the text
  around it is drawn) and left out otherwise; the answer counts all the
  same. It is never interpreted and never logged.
- **Queries are bounded and paced.** At most 8 are under way, those of the
  saved parties and the lookups together; a place is held until the system
  has let go of the name it resolves, so no more than 8 names are being
  resolved either. A saved party is asked at most every 5 s (1.x: every
  3 s, one server after the other); one that does not answer is asked
  after 5, 10, 20, 40 and then every 60 s. A query waits 2 s for its
  answer and a name 3 s to resolve; a name that does not resolve, like
  every other failure, is a party that does not answer, never an error to
  show. An answer is held 15 s, so that two lost datagrams in a row do not
  turn a party off, and then the party is silent if it still is, or not
  known at all if nobody asks any more; silence is held 75 s. The first 64
  saved parties are asked. One join dialog sends at most 20 queries a
  minute. Looking again asks at once, but no party more often than every
  5 s.
- **What goes on the wire** is the protocol's request, padded to 512
  bytes, from a socket of its own that is connected to the address asked:
  the system drops what any other address sends there, the token ties an
  answer to its query, and the socket closes with the query, so a late or
  a second answer reaches nobody. At most 688 bytes of a datagram are read
  as an answer. An address that names no single host (unspecified,
  multicast, broadcast), typed or resolved, is never asked. The addresses
  of a name (at most 4) are asked in turn, 250 ms apart or at once when
  the one before failed, all within the query's 2 s and its one place:
  at most 4 datagrams, one each, with a token each. With a key, an answer
  it signed counts from whichever address; without one, the first answer
  with its token does.

## 3. Persistence and secrets

| Data | Storage |
|---|---|
| Identity keys and recovery entropy | OS keystore only |
| Identity key kept in a passkey | The passkey provider holds the secret; the client stores the passkey's id and the expected fingerprint in the database, and, after the first unlock on the device, the derived entropy in the OS keystore ([13](13-profiles-access-and-hardware-keys.md) section 7) |
| Identity key on a hardware key | The security key holds the secret; the client stores the credential's id and the public key in the database, and the derived key **nowhere**: it is held in memory from "Unlock" until the client exits ([13](13-profiles-access-and-hardware-keys.md) section 6.7) |
| Servers: name, address, pinned server key, order | Client database |
| Preferences, the profile picture, per-user volumes and local mutes, window state, drafts | Client database |
| The profile pictures of other members and the images of chats that were on show | Files in the folder `cache/pictures` of the data directory, one folder for each party, each file sealed with a key that party gives at sign-in, within the limit the user set (sections 2 and 6.4). A cache: the client works without it, and it may be deleted while the client does not run |
| Crash reports that wait to be sent | The folder `crash-reports` of the data directory ([11](11-quality-and-release.md) section 8). Deleted when the user switches them off |
| The cache key of a party | Nowhere: in memory while a session of the party is signed in, and given again by the party at the next sign-in |

The database moves to the platform's application-data directory on Windows
(today it is relative to the working directory): `%LOCALAPPDATA%\Parties`,
the local folder and not the roaming one, because the database is per device
and its keystore entry does not roam either. The logs are in the same
directory. Nothing of a 1.x client is read (D-37): not its identity, its
recovery phrase, its saved servers nor its settings. The first run starts
with onboarding, and the user joins each party again with a join code.

`crates/parties-store` implements this table (drafts are not in it yet:
they end with the client).

Per-user volumes and local mutes are one row for each member of a party
whom the user hears differently from the default, for their voice, their
stream and their music. A member who is back at the default has no row, the
rows of a party go with the party when it is taken off the list, and a
party has at most 256: past that the row that was changed longest ago goes.
A value that cannot be right reads as the default.

## 4. Audio

```mermaid
graph LR
    MIC[Capture callback] --> RB1((ring)) --> W[Audio worker]
    W --> AEC[Echo cancel] --> NS[Noise suppress] --> AGC[Gain] --> GATE[VAD / PTT] --> ENC[Opus encode] --> NET[Datagrams out]
    NETIN[Datagrams in] --> JB[Jitter buffer per track] --> DEC[Opus decode] --> MIX[Mixers: voice, aux, stream] --> RB2((ring)) --> SPK[Playback callback]
    MIX -. far-end reference .-> AEC
```

| Topic | Design |
|---|---|
| Real-time discipline | Device callbacks only copy samples to and from lock-free rings. DSP, encode, decode and mixing run on one real-time-priority worker. Today all of that runs inside the capture callback |
| Format | 48 kHz, 10 ms blocks, mono voice; resampling only at the device edge |
| Opus | Unchanged defaults: 40 kbit/s VOIP profile with in-band FEC; music profile for auxiliary audio. DTX becomes an option now that packets carry timestamps |
| Order of the capture stages | Input volume, echo cancellation, noise suppression, automatic gain, gate. The canceller needs the microphone before anything changes it by its content; the gain and the gate are steered by the suppressor's verdict on each block and must not level echo or noise; the gate and the meter see what is sent (`parties_audio::capture`) |
| Echo cancellation | The far-end reference is what the playback chain hands to the device, after the mix and the limiter: voices, auxiliary audio, cues. Both chains run on the audio worker, so the reference is handed over by a call, with no queue between threads. Anything the client plays must go through that chain (the sound of a watched stream too), or it comes back as echo; the interface sounds the desktop shell plays on a stream of its own, as 1.x did, are not in it yet. The delay between reference and echo is not known and drifts: the canceller finds and follows it; the worker only tells it of silence a starved device played. Off, nothing is built and nothing is copied (`parties_audio::echo`) |
| Automatic gain | Speech is brought to -23 dB. The gain rises by at most 10 dB a second, and only while the block is speech, and falls by at most 60; a limiter keeps every sample below -1 dB. No added delay. 1.x had no gain on the microphone: its "normalise" levelled what was received (`parties_audio::gain`) |
| Noise suppression | DeepFilterNet3, one suppressor with one switch (decision D-47, [spike 007](../spikes/007-deep-filter-net.md)). It holds the microphone back by 30 ms (1.x: 10), which is in the timestamps of the packets. The network is built and tried on a thread of its own when the first block comes, about 0.2 s; until then, and whenever it is not there, the microphone passes as it is, as late as with the network, so that nothing is lost or heard twice. A computer that is too slow for it: found out in the trial, nothing is heard of it; found out in the call, the network is taken off after two blocks that took longer than 10 ms, which the speakers may miss some ms by. It is tried again after 30 s, 2 min and 8 min and then not until the switch is turned. A network that breaks is built anew, three times. The page of the diagnostics says which it is: on, off, too slow for this computer, not loaded (`parties_audio::denoise`). It is the feature `denoise`, which only the clients turn on |
| Voice detection | Push-to-talk, or voice activity. With noise suppression on, a block opens the gate when it is over the threshold **and** is speech, so that typing leaves it shut (now and then not: beside a loud fan, or in an echoing room after speech, D-47). Speech is what stays near its loudest for 70 of 120 ms after suppression, or what DeepFilterNet3 and RNNoise both take for a voice for 40 ms (`parties_audio::denoise::judge`). When the gate opens, what came from 50 ms before the first loud block is sent ahead, 140 ms at most: in the trial every word of a normal or low voice kept its start in quiet, one of 448 lost 30 ms beside typing, and one or two of 28 lost up to 40 ms under a loud fan. The listener hears that talkspurt as much later. It stays open for 300 ms after the last such block. With suppression off, or while the network is not there, the level alone decides |
| Whom voice activity shuts out | With noise suppression on: whispering in a quiet room (at the threshold of a new client a fifth to a third is not sent, at a higher one more, up to a half), and music through the microphone, above all what is plucked or struck, which may be lost altogether. What the user sees: they whisper or play, and their own row does not show them speaking. What they do: turn "Noise suppression" off in the settings, after which the level alone opens the microphone. Push-to-talk opens it for everything too, but the network still takes away what it holds for noise, so who plays music switches suppression off |
| Nothing from before | Between the microphone and a packet some 200 ms of sound wait: in the ring of the device, the network, the pre-roll and the encoder. All of it is forgotten, and the gate is shut, whenever the microphone is another one or whom it is sent to changes: another session or track, muted, deafened, the key of push-to-talk (`CaptureChain::forget_sound`). The audio service numbers these changes (`parties_audio::worker::Outlet`), a packet carries the number it was made for, and the session sends none of another. The echo canceller goes on with what it knows of the room, so the first 10 ms it gives back are silenced; without noise suppression the next 50 ms are faded in, or its high-pass filter would be heard as a thump after a low voice that has just stopped |
| Volume sliders | One curve for every slider (`parties_audio::constants::volume_position_to_gain`): of a member, of a stream, of music, of the output, of the microphone and of the sounds. Below 100 % it follows loudness: each halving of the slider takes 10 dB off, which is heard as half as loud, so the gain is the position to the power of 1.66 and runs into mute without a step. 0 % is mute, 25 % is -20 dB (0.100 of the amplitude), 50 % is -10 dB (0.316), 75 % is -4.2 dB (0.620), 100 % is 0 dB. Above it the slider is linear in decibels up to +6 dB at 200 %. Until 2026-12-20 the curve was linear in decibels over 40 dB: half the slider left a tenth of the amplitude (-20 dB, a quarter of the loudness; music at 0.250 came out at 0.025), and the last step before mute was a jump from -40 dB |
| Jitter buffer and mixers | Port of `VoiceMixer`: priming, FEC recovery, concealment, resync, per-user gain and compression; separate auxiliary bus without make-up gain. A third mix plays the sound of watched streams: stereo, no make-up gain, no normalisation, a jitter buffer of its own depth that follows the path in both directions because a film has no pauses to start over in (`parties_audio::jitter`, `JitterDepth::STREAM`). After every block it renders, the worker says which capture moment of each watched stream is handed to the device, and when: the pictures of the stream are shown by that (`parties_audio::stream_clock`, section 5.2) |
| Devices | Hot-plug, follow-default, per-device sample-rate handling, clear errors when a device disappears |
| Level byte | The encoder path computes the per-frame level sent in the audio header |

Platform specifics:

| Platform | Capture and playback | Echo cancellation and suppression |
|---|---|---|
| Windows | WASAPI shared mode | Software chain (decision D-16): AEC3 through a port to Rust (decision D-32), DeepFilterNet3 (decision D-47), the gain above |
| macOS | CoreAudio | Software chain by default; the system voice-processing unit as an option |
| iOS | The voice-processing I/O unit and `AVAudioSession` (play-and-record, voice chat mode), a backend of our own (`parties_audio::device::ios`, on iOS alone). Built, not run: [18](18-ios-client.md) section 2 | The system unit, expected to be far better than a software canceller on a phone speaker and cheaper on battery. The software suppressor still runs beside it unless the user turns it off |
| Android | AAudio for a call, a backend of our own (`parties_audio::device::aaudio_backend`, on Android alone); the mode, the device and the permission through Java (`device::call`). Run in an emulator, not on a phone: [20](20-android-client.md) section 4 | The one of the system, which the voice preset asks for; the software canceller can be turned on |

macOS wakes ordinary threads together to save power, whatever their
priority or quality of service. Measured on a machine of GitHub (Intel,
macOS 15, on 2026-12-22): a sleep of 16 ms ended up to 60 ms late, one of
2 ms up to 7 ms; on a thread that asked for real time (the time-constraint
policy) at most 1 ms late. The audio worker asks for it. The threads that
pace pictures sleep as ordinary ones; how late a client with a window in
front is woken has to be measured on a real Mac.

Interruptions (phone calls) and route changes on iOS are handled by that
backend, and not tried on a phone; background audio is still to come. With
CallKit the voice room is a call of iOS: it is on the locked screen, a
telephone call puts it on hold, and iOS activates the audio session in place
of the backend. It is in the application alone (`apps/parties-ios`), the
backend is only told who activates the session, and it is off where CallKit is
not permitted. Written, not run: [18](18-ios-client.md) section 2.

Target: mouth-to-ear delay of at most 150 ms on a good connection.

**The two tests of the settings page** (2026-12-20) run in the engine, on
the devices and through the chains a call uses.

- *The microphone test.* While it is on, every packet the capture chain
  makes is also decoded into a mix of its own in the playback chain, which
  is the voice mix's kind and has the output volume: the user hears their
  microphone as a room would, after noise suppression, the gate, the
  gains and the codec, late by the jitter buffer of a voice. The test is
  the one thing played that is not in the reference of echo cancellation:
  with the user's own voice as the far end the canceller removes a held
  sound from the microphone, the test falls silent, the canceller lets
  go, and the voice comes back, about once a second (the owner's report
  of 2026-12-20). Over loudspeakers the microphone therefore hears the
  test again, and the page says to use headphones. Nothing is
  taken from the outgoing side: a room the user is in hears them as
  before, so the test
  runs across joining and leaving a room and needs no rule for a call.
  It opens the gate of push to talk for itself, not for the room. The
  test holds the devices open like the input meter does. What it plays is
  part of the far-end reference of echo cancellation, like everything the
  client plays, and it is heard while deafened: it is the user's own.
- *The test sound.* Two notes, 0.9 s, computed, at the output volume. It
  opens the output device alone, never the microphone, and lets go of it
  a quarter of a second after the sound. A request while it plays starts
  it again; a client whose output does not open gives the request up
  instead of keeping it for later. The audio state says while it plays.
- *What is logged.* Every device that is opened is logged at INFO with its
  name, its rate and whether it is the one that was chosen, and so are the
  lists of devices when they change, the test that is turned on or off and
  the sound that is played: a report from a real machine can be read
  against the log.

Echo cancellation and automatic gain are built (2026-11-16) and are off
unless the user turns them on. They were tested on computed signals only:
a simulated room for the canceller (`crates/parties-audio/tests/echo.rs`),
level steps for the gain. What that showed is in decision D-32 of
[12](12-decisions.md); what it cannot show is how either sounds. The
canceller adds about 9 ms to the way of the microphone, and it does not
correct for a microphone and loudspeakers whose clocks differ: it follows
the delay, and lets echo through in some seconds while it does.

## 5. Video

### 5.1 Sending

| Stage | Windows | macOS | iOS |
|---|---|---|---|
| Screen and window capture | Windows.Graphics.Capture; in-app picker with thumbnails | ScreenCaptureKit; in-app picker with thumbnails (macOS 14 and later; names and icons before) | ReplayKit broadcast extension (after launch) |
| Stream audio | WASAPI process loopback | ScreenCaptureKit audio | With ReplayKit |
| Camera | Media Foundation | AVFoundation | AVFoundation |
| Scale and convert | GPU | GPU | GPU |
| Encode | Media Foundation hardware encoders first; NVENC and AMF directly for AV1 and lower latency; software H.264 last | VideoToolbox H.264/H.265; software H.264 last | VideoToolbox; software H.264 last |

On a Mac the average bitrate is the only rate control given to VideoToolbox,
keyframes get a quarter of it, and a guard leaves out frames once a stream is
a second ahead of its rate. The two hard limits of 1.x are gone: on an Apple
M5 they left a third to two thirds of the bitrate unused, cost 2 to 9 dB and
bounded no frame (2026-12-22, `backends::video_toolbox` has the figures). A
frame of 1440 lines takes about 7.5 ms to encode.

Its capture draws NV12 of BT.709 into buffers of the system, and the encoder
reads those: nothing is copied and nothing is converted twice. Where the
share is smaller than the screen, VideoToolbox scales it, and the small
picture of the user's own preview is made the same way. The picker lists the
windows on the screen and those in full screen on a desktop of their own; the
system does not tell other windows elsewhere from hidden and minimised ones.

The encoder thread asks the ported `VideoSendController` before encoding each
frame (admission) and follows its bitrate decisions. Self-preview shows the
captured frame directly instead of decoding the encoder's output.

A window nothing moves in gives no frame, and a keyframe has nothing to be
made of. The capture thread therefore keeps the newest frame while it is a
texture (a counted handle; a frame in memory would be copied for every
frame captured, and the sources that stand still hand out textures) and
sends it again, with the time of now, when the source has given nothing
for 100 ms and a keyframe is owed (a viewer came, a frame was lost, a hold
ended) or the pacer had dropped it: viewers are left with the last picture
captured. One request gives one frame.

**A computer that does not keep up.** A game that takes the whole graphics
card leaves too little for the capture, the scaler and the encoder. The
viewers of one such share saw 7 to 20 of its 60 frames a second, up to
8.5 s late, for 10 to 60 seconds at a time; nothing was lost on the way,
and between the bursts an encode took under 5 ms. The one who shares sees
nothing of it, so the client says it.

The pipeline measures the time from the capture of a frame to its hand-over
to the transport (`parties_video::handover`: the mean and the longest of
the last second, and how many frames took over 2 s). The network is not in
it: the transport takes a frame without waiting, and a frame the controller
does not admit is never encoded. Neither is what a frame inside the encoder
waits for the source: an encoder may hold frames and give each only with a
later one. So the time
the encode thread had nothing to do is left out of the time of a frame
inside, up to the eighth frame after it and whenever the source gave
nothing for more than 100 ms; with it go the encodes in between that were
done before the next frame came. These count: the frame's own encode and
the one it comes out with, an encode the next frame had to wait for, and
what a frame waited until the last call that gave nothing, because no frame
was ready then: that is an encoder slower than its source. A frame that is
kept while more than eight follow is late, also from an encoder that
answers every call at once.

**After a hitch the share catches up.** While something else holds the
card, frames stay in the encoder, and then several are done at once. They
wait in a queue of 8 (`parties_encdec::limits::MAX_QUEUED_OUTPUTS`), and
the encode thread hands all of them over, the oldest first, before and
after each frame it encodes and on every turn without one (10 ms,
`ENCODE_TICK`; `VideoEncoder::take_finished`). No unit waits for a later
frame, so the last pictures of a window that stops in a hitch arrive too:

| Encoder | How a unit that is late is heard of while no frame comes |
|---|---|
| Media Foundation | Its event loop puts the unit into the queue; the next turn takes it |
| AMF | It has to be asked (`ask_finished`): one `QueryOutput` a turn, which waits about a frame interval when nothing is done, for a second after the last frame went in or came out, and every 250 ms after that. Nothing is asked while no frame is inside. That it answers without another frame was seen once, on one graphics unit ([spike 018](../spikes/018-amf-late-outputs.md)) |
| NVENC, VideoToolbox, OpenH264 | They give the unit of a frame in the call that takes it; there is nothing to take later |

A hitch that leaves more than 8 still drops the oldest and makes the next
frame a keyframe; if the source stands still, its last picture is sent
again for that. Late units keep their capture times and take their frame
numbers in order, are not asked admission again (the frames after them
build on them), and count as encoded and no longer as skipped. Neither do
they keep the next frame out, which is asked for before any of them can be
acknowledged: what is handed over beyond one frame for each that was
admitted is a burst (`VideoSendController::on_burst_enqueued`), and
admission leaves it out for a round trip and from then on less and less, at
half the pace of the bitrate. A link that carries one and a half times the
bitrate is done with it by then; on a slower one it counts as the queue it
is. At most 600 ms of the bitrate are left out (`SEND_BURST_MS`), and less
as soon as the bitrate falls, so a frame is admitted only while no more than
the in-flight time (a round trip, more under loss) and 720 ms of the bitrate
are outstanding. During the hold after a refusal they are not sent, and
their numbers stay unused. For the viewer they are a clump: the playout
delay goes up to at most 300 ms and comes down again by 100 ms a second, and
nothing is taken for lost.

That burst also decides whether a busy card is told, below. Over a link of
about one and a half times the bitrate or more it keeps no frame out. Over a
slower one admission may refuse frames after it, which excuses the second:
a share on a card that is busy in bursts is then not always told.

`parties_core::video::falling_behind` decides, from those times and the
frames dropped by reason, a second at a time:

| | Value | Why |
|---|---|---|
| A second is behind | 20 % of the frames the pacer let through were superseded, or they took over 100 ms on average, or frames went into the encoder and none came out | A healthy share loses next to none, and its encode takes a few milliseconds. Under 20 frames a second the limit is two frame intervals: the pacer may hold a frame for one of them |
| It is not judged | For a camera; while admission holds frames back, frames are not delivered, or the controller is under its ceiling; while the server refuses frames; without an encoder and 3 s from each new one; under 10 frames a second from the source where more than twice as many were asked for; for 3 s after the computer slept, when frames from before come out | Something else explains it, or there is nothing to be late |
| The share falls behind | 5 of the last 8 seconds, or one frame that took over 2 s | A hitch is not told; such a frame is one long hitch for viewers |
| It is over | 10 seconds in a row that were not behind | Bursts come one after the other |
| The user is told | Once in 10 minutes for each share | It comes and goes for as long as the game runs |

The thread that encodes publishes the statistics, so an encoder whose call
does not return leaves the last ones standing. (Media Foundation's returns
without a frame after a frame interval; the statistics go on then, and say
that nothing came out.) Statistics that come late count for all the seconds
they cover. While none come nothing is forgiven, and after 5 s of it, when
the source moved and nothing else held the share before, the share has
fallen behind. The state is in the row of the share (`Share::keeping_up`);
where it is told is in section 6.4 (the line under the stream, the card, the
notice) and in section 7 (the notification). The share is not lowered by
itself. A card so busy that the source gives almost no pictures is not told
from a window that stands still.

**Stream audio.** The sound of a shared screen or window is a second track
of the share (`ScreenAudio`, linked to the screen's; [03](03-protocol-v2.md)
section 6.2). The platform's capture hands interleaved stereo at 48 kHz to
a bounded lock-free queue it never waits on (200 ms; what does not fit is
dropped and counted: `parties_video::stream_audio`). A thread of the engine
cuts it into frames and encodes them; the session sends each as an audio
datagram through the gate the voice goes through. The capture leaves the
client's own process out, so what the client plays does not go round.

| What | Value | Why |
|---|---|---|
| Frame | 20 ms | As a voice and as 1.x: 50 datagrams a second, under the 120 a track may send; the frame the jitter buffers count in. Longer frames would cost their length against the pictures |
| Codec | Opus, stereo, music profile, 96 kbit/s | 1.x sent it at 64 kbit/s; a film is denser than a voice and nobody talks over it. A frame is 240 bytes on average |
| Queue behind the capture | 200 ms | Nearly empty in steady state; room for a stall of the encoding thread |
| Queue to the session | 8 packets (160 ms) | Sound later than that is not worth sending |

Every frame the capture hands over is sent; the capture of Windows hands
nothing over while there is nothing to hear (below). The sound starts when the share is
live and its capture has started, and stops with the share, with its
setting, and when the party refuses or ends its track; a share whose
sound cannot be had goes on without it and says so on its tile. The
capture of Windows is a module of `parties-audio` (below) that the desktop
shell joins to this seam; the tests run a synthetic capture, and the real
one ran through the engine on 2026-11-16 (section 5.2.1).

A picture and the sound captured at the same moment say so on the wire.
A frame's header has its capture time in milliseconds of the pipelines'
clock; an audio packet of the share has, in the `timestamp` every audio
datagram carries, the capture time of its first sample on the same clock,
in samples at 48 kHz, and a flag that says so (`CAPTURE_CLOCK`,
[03](03-protocol-v2.md) section 6.2: no field was added, and a viewer
from before the flag plays the sound as before). The encoding thread does
not know that time: between the capture and the stamp lie the queue and
the 20 ms frame. So the queue notes when each block was handed over and
counts the frames, and the stamp of a packet is the capture time of the
frame at its place in that count, less the look-ahead of the encoder
(6.5 ms), which shifts what a decoder makes of it.

| What | Value | Why |
|---|---|---|
| When frame 0 was captured | The earliest "hand-over minus frames so far" of the last half second | A hand-over is never early and often late (the capturing thread was not scheduled at once). The best one of fifty blocks is late by well under a millisecond |
| Follows the two clocks | Once per half second, and at once when a block says "earlier" | The sound device and the clock of the pictures are two crystals: an estimate that only went down would be wrong after an hour |
| A gap | 100 ms later than expected: the stamps jump there | The capture of Windows hands nothing over while there is nothing to hear; a thread that was only late is put right by the next block |
| The error of a stamp | Never early; late by what the platform holds a block back, under one block (10 ms on Windows, 20 ms on macOS) | The capture knows no more than when it got a block. A capture that stamps its blocks can say so (`StreamAudioSink::push_at`); the one of Windows does not yet, and what it delivers was not compared with a played tone |

The capture of a share's sound exists on Windows (2026-11-16):
`parties_audio::system_capture` reads WASAPI process loopback, the system
mix without the client's own process tree for a screen and the tree of the
window's process for a window, and hands 48 kHz stereo to a callback on its
own thread. The device delivers quiet packets while nothing plays, so the
module calls nothing while there is nothing to hear, says when that
begins, and says when the capture ended by itself (the target exited, the
audio service took the stream away). It ran for a second per scope on
Windows 11 build 26200. It was not compared with a tone that is played,
and not run on any Windows 10: Microsoft documents process loopback from
build 20348, the module tries it from build 19041 (Windows 10 2004), and
whether the excluding mode keeps the client's own sound out there is not
known. The desktop shell joins it to the seam above
(`apps/parties-desktop`): when the capture says that silence began, the
shell hands one frame of silence on, so that what was left of the last
frame is sent and not joined to the next sound; when the capture ends by
itself, the share goes on without its sound. The joint ran with a shared
window on 2026-11-16 (section 5.2.1). It is made only for a client that
runs on the machine's screens and on its audio (`--audio system` or
`--audio speakers`): with `--audio none` nothing of the system's sound is
read.

On a Mac the same module reads ScreenCaptureKit (2026-12-22), under the
permission the share itself has: the system without the client's own sound
for a screen, one application for a window. The system counts the helpers
of an application as that application; a program without a window is no
application to it, and is refused. Compared on an Apple M5 (macOS 26) with
tones another program played: each came on its side at its level, the
client's own tone was not in it, no block was lost, and the capture of an
application ended with it. Blocks are 20 ms, and quiet ones come while
nothing plays. The sound of a real share from one client to another was not
heard yet.

**A real share on a Mac.** Two clients on an Apple M5 shared and watched
through a local server (2026-12-22), H.265 by VideoToolbox on both sides:

| | A window, 2880 x 1654 | The display, 2940 x 1912 |
|---|---|---|
| Sent, shown to the viewer | 60 and 60 pictures a second | 30 to 40, and 28 to 59 |
| Lost on the way | none | none |
| Encoding, decoding a picture | 5.7 ms, 1.9 ms | 9.0 ms, 2.3 ms |
| Processor, of one core | 28 % the sharer, 34 % the viewer | 22 %, 30 % |

The display itself changed fewer than 60 times a second, and at the 2 Mbit/s
a new client starts with the encoder left some of its pictures out. A share
that is stopped is gone from the viewer's room too. When the window that
is shared closes, the system says that the capture failed before the client
looks for the window; it said "the system did not start the capture" then,
and now looks before it speaks.

### 5.2 Receiving

Frame streams → ported receive router and reorder buffer → one decoder per
subscribed track → GPU frame → shared `wgpu` device → colour conversion →
UI texture. The multi-stream grid works on every platform, with the number
of simultaneous hardware decoders capped per device class.

**Stream audio.** A viewer plays the sound of the streams it watches
through the playback chain of section 4, as a mix of its own: stereo, no
make-up gain and no gain control, inside what is handed to the device and
to the echo canceller, silent while deafened. Each watched stream has a
volume (0 to 200 %, the curve of a voice) and a mute of its own, apart
from the voice of the member who shares it. Its jitter buffer waits for
three packets (60 ms; a voice waits for four, the fourth being the one
that carries the copy of a lost packet, and the music modes of Opus carry
none), holds sixteen (320 ms), leaves out a frame every half second while
more than five stay queued, and primes again when three packets in a
second arrived too late: a film has no pauses in which a buffer could
start over, so the buffer follows the path by itself.

**Sound and pictures on one clock.** The sound waits in its jitter
buffer and the pictures do not: shown as they arrive, they were 85 ms
ahead of what was heard (measured on loopback, below). Now a picture is
shown when the sound captured with it is handed to the output device.
The sound leads: it cannot be stretched or held without being heard, and
a picture can wait. Nothing tells the sound anything.

- **The sound says which moment it plays.** A packet of a stream's sound
  carries its capture time on the clock of the pictures (section 5.1).
  The jitter buffer keeps that stamp with the packet, the stream mix
  knows which sample of which packet it mixes next, and the audio worker
  knows how much sound lies between that sample and the device: after
  every block it renders it writes "the sound captured at this moment is
  handed to the device at that time" for each watched stream into a
  table of atomics (`parties_audio::stream_clock`). The worker never
  waits for a reader.
- **The pictures are placed by it.** The receive pipeline asks for a
  reading with every frame that leaves the reorder buffer
  (`parties_video::receive::sound_sync`), smooths the readings (they
  wobble by a few milliseconds with the phase of the device), and holds
  the frame until its moment. What is held is the encoded frame: it
  goes to the decoder ahead of its moment by what decoding took lately,
  and the decode thread keeps the one picture it is about to show for
  the rest. No pool of a decoder is held up.
- **Only while the sound is heard.** A stream without sound, a muted
  stream, one turned down to nothing, a deafened viewer and a client
  that plays nothing have no reading, and their pictures are shown as
  soon as they can be, as before: a screen share is also used to point
  at things, and every millisecond shows in the pointer.
- **The ported playout clock** times the pictures that follow no
  sound, as before. While they follow a sound
  it is not asked: the sound's own buffer has picked a delay, the
  pictures must not add theirs (they would come after the sound, which
  is noticed sooner than the other way round), and a clock fed by the
  audio device is even by itself. It goes on being fed, so that it is
  current when the sound stops. For that the router's playout is turned
  off and the pipeline runs clock and queue itself, unchanged.

| What | Value | Why |
|---|---|---|
| How close | 20 ms either way on a steady path | Below what is noticed (sound that comes 45 ms early, or 125 ms late: ITU-R BT.1359) with room for what a device adds |
| From one timing to the other | The timing moves by at most a quarter of the stream's time; at once across a picture that stood for 250 ms | When sound starts, stops, is muted or unmuted the pictures get there in under 400 ms at four fifths or four thirds of their speed. No picture is shown before an older one, and nothing freezes |
| A sound is believed | When two readings in a row agree on its timing; a timing that asks for a hold of more than 300 ms only once it has lasted 400 ms | One odd reading must not send the pictures anywhere, and a step of the sound's buffer (a frame left out: 20 ms) is taken for one by the same rule. A hold that long is what sound from before a pause asks for (below), and that is over within what a jitter buffer holds; a sound that really is that far behind is followed 400 ms later |
| Sound that pauses | The pictures stay on its timing for 300 ms after its last reading | A jitter buffer that primes again plays nothing for 60 ms and more; the pictures must not leave and come back for that |
| A frame is held for at most | 400 ms after it arrived, and 64 frames at once | All a working sound path can ask for (320 ms of jitter buffer, 60 ms of frames and device). Beyond it the pictures are shown anyway and counted |
| A decoded picture is held for at most | 20 ms, one at a time | The difference between how long decoding was expected to take and how long it took |
| A picture that arrives after its sound | Shown at once; not shown when it is more than a frame late and a newer frame waits | It cannot be earlier, and the newer one is nearer to what is heard |
| Counted as out of sync | A picture more than 40 ms from its sound | Twice the aim, and just under what is noticed |

A stream that is heard again after a pause must have nothing left from
before it. A jitter buffer that is not asked for frames stands still with
what it holds, and the mix keeps the rest of the frame it was playing:
after a viewer undeafened, the first tenth of a second was the film from
before the pause, and for as long the stream's clock named a moment
seconds old, which two readings in a row agreed on (found under load,
2026-12-15: the pictures drifted 8 ms a frame towards the bound for two
frames before the sound of now was read). So the stream mix throws away
what it holds when the viewer is deafened or undeafened and when the
output device goes or comes (`PlaybackChain::forget_stream_sound`); a
muted stream needs nothing, its source is asked for frames all along and
runs dry. The rule of the table above is the second line of defence, for
a source that keeps old sound all the same. The voice and auxiliary
mixes still keep theirs across a deafening, as in the C++: a word from
before it can be heard after it.

The statistics of a watched stream say whether its pictures follow the
sound, how long they are held, how far from the sound the last ones
reached the slot, and how many were out of sync
(`ReceiveStats::sound`); the diagnostics card shows the distance as
"sync" while the pictures follow a sound.

Measured with the software codecs in a debug build
(`parties-core`, `tests/stream_sound.rs`): a tone that sounds for 100 ms
of every second of the capture clock, the time each burst reaches the
virtual output device, and the time the pictures captured with it reach
the picture slot the window reads; five runs each.

| Path | | Sound: capture to device | Pictures: capture to slot | The sound after its pictures |
|---|---|---|---|---|
| Loopback | before | 96 to 97 ms | 10 to 11 ms (5 to 22) | 84 to 86 ms (79 to 89) |
| | now | 96 to 97 ms | 101 ms (96 to 103) | −4 to −5 ms (−7 to −1) |
| | no sound | | before 13 to 14 ms (5 to 22), now 12 to 13 ms (4 to 20) | |
| 2 % loss, 20 to 50 ms delay each way | before | 115 to 156 ms | 60 to 91 ms (52 to 133) | 34 to 77 ms (−10 to 99) |
| | now | 137 to 156 ms | 138 to 158 ms (135 to 170) | −2 to −5 ms (−8 to 2) |
| | no sound | | before 69 to 81 ms (53 to 164), now 63 to 69 ms (52 to 154) | |

The numbers are the medians of the five runs, with the range of single
values in brackets; a negative distance is a picture that came after its
sound. On loopback the pictures of a stream with sound now reach the
slot 89 ms later than those of a stream without (101 against 12 ms after
their capture): that is what the sound's path has more than theirs. The
sound's 96 ms are the jitter buffer's three packets (40 to 60 ms from
the first of them), the 20 ms frame it is sent in and the block the
capture hands over (up to 30 ms for a sample), and the 20 ms the worker
keeps ahead of the device. The 4 to 5 ms the pictures come late are
what a reading of the sound's clock is late by with the phase of the
virtual device (it is advanced every 5 ms) and what the picture's way
from the decoder to the slot takes; both are within the aim. On the
impaired path the sound's buffer has gone deeper and the pictures with
it; they follow a buffer that moves at the slew, and a frame that
needed a retransmission arrives after its sound and is late by that (up
to 15 ms in these runs: single pictures 150 and 170 ms after their
capture with the sound at 137 and 156). Not in it: what a platform's capture stamps (section 5.1), what
an output device does with a sample after it took it (a shared-mode
device of Windows plays it about one period, 10 ms, later: the pictures
lead the room by that), and the window's own way from the slot to the
screen (a picture in the slot wakes the task that takes it, and the
window draws at the display's rate). Nothing delays the sound for
pictures that come after it: on a path where frames take longer than the
sound's buffer is deep, they are late and counted.

**Watching and seeing are two things.** Watching a stream is the user's
choice and lasts until they end it, leave the room, or the stream ends.
Whether its pictures are taken is the caller's
(`VideoControl::set_pictures`): a window that shows nothing of the stream
turns them off, the decoder goes, and the party is asked for the sound
alone (`Subscribe` with `audio_only`). A stream that has no sound, or
whose sound the user muted, is not subscribed to at all meanwhile: what
is neither seen nor heard costs nothing.

| Decoder | Windows | Apple | Android |
|---|---|---|---|
| Hardware | Media Foundation / D3D; NVDEC and AMF directly where they are faster | VideoToolbox | MediaCodec, through memory; run in an emulator only ([20](20-android-client.md) section 4) |
| Software | AV1 (`rav1d`, the Rust port of dav1d), H.264 | AV1 (`rav1d`) | AV1 (`rav1d`), H.264 |

### 5.2.1 What a first run on a real machine showed

On 2026-11-15 the desktop client shared a real screen for the first time:
a monitor of 3840 by 2160 on Windows 11 with an NVIDIA RTX 5090, to a
second client on the same machine through the real server. The capture,
the hardware AV1 encoder (about 48 frames a second at 7 to 9 Mbit/s for
a mostly still screen), the server and the viewer's picture all worked.
Three things did not, and they decide what comes next for video:

- **A screen larger than the role limit could not be shared.** The
  default role allowed 1080 lines then (2160 today, D-39). Captured frames stay on the graphics
  card, the send pipeline did not scale such frames, and the share ended
  at once (`ShareEnd::Limit(MaxVideoHeight)`). Since then the screen
  source gives the pipeline a scaler of its device
  (`parties_video::scale`, `source::windows::scaler`): a pixel shader with
  a box filter draws each frame into a texture of the encode size on the
  same device, so the scale setting and the size ceiling apply to screens
  as to cameras, and such a share goes out at the height the role allows.
  It ends for the size only when the scaler cannot be made or keeps
  failing. Verified the same day on the RTX 5090: the scaler's test
  passes on the card, and the 2160-line monitor went out at 1080 lines
  under the default limit, at 2160 lines when the limit was raised and
  at 720 lines when it was lowered, each change while the share ran.
- **Software AV1 decoding is far too slow for that picture.** Without
  the decoder's assembly routines one frame took six seconds and kept
  six processor cores busy; nothing turned the routines on, although
  `parties-encdec` says release builds do. The desktop client now turns
  them on (`av1-asm`, a default feature): 171 ms a frame, about three
  frames a second shown, two cores busy. That was a build with debug
  checks on, so a release build is faster, but 2160 lines in real time
  need a hardware decoder. None was used because the viewer ran with
  `--video none`, which registers the software codecs only, by design;
  a device was never the obstacle, since NVDEC, AMF and Media
  Foundation all have a path to system memory that needs none. With the
  default `--video system` a viewer now takes NVDEC, then AMF, then
  Media Foundation, before the software decoders. (Their pictures were
  copied off the graphics card then; since 2026-12-22 they stay there,
  section 6.4.) A decoder that cannot be made, or fails three
  times without a picture between, is left out for that stream and the
  next one takes over at a keyframe. The log names the decoder each
  stream got, and the stream's diagnostics card shows it next to the
  decode time. Verified the same day: the viewer got NVDEC and showed
  48 frames a second, decoding in 1.2 ms a frame at 1080 lines and
  3.4 ms at 2160 lines (a debug build); the ignored tests of
  `parties-encdec` (`tests/decode_4k.rs`) decode 2160 lines in about
  6 ms a frame with NVDEC (AV1 and H.264), 12 ms with Media
  Foundation (H.264) and 13 ms with AMF on the machine's integrated
  Radeon (H.264), each picture equal to the software decoder's. AMF
  AV1 did not run: its test makes the stream with the AMF encoder on
  the first adapter, which is the NVIDIA card here. Since then
  `VideoHost::system()` announces H.265 where a hardware decoder of it
  can be made (section 5.3).
- **The sharer sees no preview** of a real capture: its frames are
  textures of another device than the window draws with (section 6.1).
  The tile is empty and a notice says so. Since then the screen source
  gives the preview a reader of its device (`parties_video::preview`,
  `source::windows::preview`): while the user's own tile is on show, a
  pixel shader on the capture's device scales the frame into a box of
  1280 x 720 (aspect kept, never enlarged) and converts it to BT.709
  limited-range NV12, at the frame rate of the share; the two planes are
  read back through a ring of four staging pairs mapped without waiting,
  and copied into a bounded pool. (Until 2026-12-20 the preview was held
  to 15 pictures a second and a ring of two, whatever the share's rate:
  the owner saw his own share of 60 frames a second "as if a third of
  the frames" while viewers saw all of them. The preview's pacer now
  follows the rate the send pipeline starts its source with and every
  change of it: `GpuPreview::set_fps`.) The capture thread never waits for the
  graphics card, and a share nobody previews reads nothing back. This is
  the second exception recorded in [02](02-target-architecture.md) section
  10. A reader that cannot be made or fails gives the preview up for the
  share, which goes on; the tile is then empty with its notice, as
  before. The reader's test passes on WARP and on the RTX 5090, and on
  2026-11-16 the preview was seen in the window for a shared screen and
  for a shared window, in the tile and in the large view; still open:
  the copy goes away only once the window draws textures (section 6.1).
- **A name was tried at its first address only** (seen 2026-11-16): a
  server on `127.0.0.1` alone did not answer `localhost`, which is `::1`
  first on Windows; an AAAA record in front of an A record for a server
  reachable over IPv4 only fails the same way. Since then the connect,
  every reconnect (which resolves the name again) and the server query
  try every address of the name (`parties_core::Resolver`): at most 4,
  duplicates and addresses of no single host dropped, the families
  interleaved from the system's first address on (RFC 8305 section 4).
  The connect starts the next address when the one before failed or
  250 ms after it started; the first whose TLS handshake passes the key
  check wins, the others are dropped, and nothing of the user's is sent
  before that ([04](04-connection-security.md) section 4). Verified with
  a resolver of the tests that puts an address with nothing behind it in
  front of the server's, both ways round; not yet on a machine with a
  real name.

A second run on 2026-11-16 (one monitor of 3840 by 2160, two clients)
showed in the window what had only been tested: the share dialog opens
on the tab that was asked for and names the screen "Screen 1"; the
sharer's tile and diagnostics say "Sent at 1080p: the limit of your
roles"; a shared window (Windows Graphics Capture of a window) is
encoded, forwarded and decoded like a screen; the join dialog marks an
answer to an address without a key as not verified; a saved party whose
address another server answers gets the key-changed dialog on reconnect
and the "Different server" card on Home. It also showed:

- **A name was tried at its first address only**, by the query and by
  the connect: the finding and what was done about it are the last
  point of the list above.
- **The key-changed dialog after a reconnect** said "Trusted since"
  without a day. Fixed: the day the saved party's key was pinned.
- **"0 watching"** stood on a stream for everyone but the one who
  shares it: a party tells only the publisher who watches, and the
  window drew the missing number as a zero. With a second member the
  publisher's window said "1 watching" and the viewer's said 0. Fixed:
  a stream whose viewers are not known shows no number.
- **A link from the command line** stood in the join dialog over "Type
  the address of the party", because nothing is sent to a link from
  outside before the user acts. Fixed: the line says "Nothing was sent
  to this address yet."
A third run on 2026-11-16 was the first with sound (three monitors, the
clients on the left one, `--audio speakers`: the machine's speakers and no
microphone). A process with a window of its own played 440 Hz on the left
channel and 1000 Hz on the right at an amplitude of 0.08; its window was
shared with its sound, and what the viewer's process handed to the
speakers was measured by capturing that process's own sound
(`parties-audio`'s example `capture_probe`), not by ear:

| What | Left: 440 Hz, 1000 Hz | Right: 440 Hz, 1000 Hz |
|---|---|---|
| The source | 0.0800, 0.0000 | 0.0000, 0.0800 |
| The viewer before watching, and the sharer all along | silent | silent |
| The viewer watching | 0.0798, 0.0002 | 0.0000, 0.0798 |
| The viewer in a text channel, the stream still on show | 0.0798, 0.0002 | 0.0001, 0.0798 |
| The viewer with the stream muted | silent | silent |
| The viewer with the slider at a quarter of its way | 0.0055, 0.0000 | 0.0000, 0.0055 |

So the sound of a shared window is captured (the process tree alone: the
sharer played nothing back), sent, and played on a real device at the
level it had, each channel on its own, and it goes on while the pictures
are off. The ignored tests of the capture ran too: a tone the test's own
process plays comes back from its process tree at its frequency and level,
and a capture ends when its target exits. A shared screen with sound
started as well (the system scope, with the mark of sound on the tile);
nobody watched it, because two clients on one machine would send what the
viewer plays round again: the sharer leaves out its own process, not the
viewer's. It also showed:

- **A viewer who came to a shared window that did not change saw no
  picture**, only the sound: frame rate 0, no decoder made. The encode
  thread took a frame only when the capture gave one, and a window
  nothing moves in gives none, so the keyframe the viewer asked for was
  never made. Fixed in the send pipeline (section 5.1): the newest frame
  is sent again when the source stands still and a keyframe is owed.
  Screens were not hit before only because something on a screen moves.
  Seen in the window afterwards: a viewer who came six seconds after a
  window that never changes was shared got its picture at once.
- **A share whose window closes** ends with "Your screen share ended.
  What was shared is not there any more." on the sharer's side and
  leaves the room's tiles as they were: as meant.
- **A microphone the system withholds.** macOS asks the user once whether
  the client may hear the microphone; until they agree, a microphone opens
  as always and gives silence, which nobody would notice but the others in
  the room. So the client asks for the permission before it opens one
  (`parties_audio::device::permission`, macOS 14 and later): while the
  system waits for the answer the client tries again every second, and
  opens the microphone by itself once it may. After "Don't Allow" the
  client says where to change that, and the settings show "Microphone not
  allowed" in the field of the device.
- **A screen the system withholds.** macOS shows the screen only to a
  program its user allowed to record it, and counts the answer from the next
  start of the program. Opening the share dialog makes the system ask; until
  the client may, the dialog says in place of the sources where that is
  changed.
- **A client without a microphone** joins a room, says "The microphone
  cannot be used." once, and hears and watches like any other. The
  settings still named an input device "System default" there. Fixed:
  where the engine lists no input device and none opened, the field
  says "No microphone" and opens no list, and the test of the
  microphone, its level and the sensitivity are dimmed and take no
  press; the output and the notice are as they were. Not seen in a
  window since.
- The sharer's own tile of a shared window that is wider than high
  cropped it to the tile; the viewer's view showed it whole. Fixed: a
  tile draws the whole picture, as large as fits, with the fill of the
  tile around it, by the one rule the stream view has too
  (`stream_picture::stream_picture`); a picture in the proportions of its
  tile fills it as before. Not seen in a window since.
- The line beside "Share audio" in the share dialog, which says whose
  sound goes out and offers no choice (section 6.4), was drawn as the
  closed field of a list, caret and all. Fixed: it is a line of text
  beside the switch. Not seen in a window since.
- Seen in the window for the first time: a message that is only a
  picture without the empty line; "Show images in chat" off turning the
  picture into a file card with "Show image", and a press bringing the
  picture back (section 6.4).
- Not seen: the picture of an attached image in the composer (it needs
  the system's file dialog, which takes the focus), the sound over a real
  network, and the sound together with a voice.


### 5.2.2 What the first shared window showed (2026-12-20)

The owner shared a browser window that played a 60 fps video, from one
client to another on one machine: 20 Mbit/s and 60 fps set, 5.6 to
5.8 Mbit/s and 46 to 48 fps watched, and a fine pattern of coloured dots on
the flat dark side bar at the left and in the bottom left corner. Three
causes, none of them the network's (0 % loss, 2 ms).

**The bitrate.** Four numbers stand between the slider and the wire, and the
window showed one of them:

| | What decides it | In the report |
|---|---|---|
| Asked | The slider of the settings page, then 1 to 20 Mbit/s, since D-39 1 to 50 | 20 |
| Allowed | `max_video_bitrate` of the member's roles, clamped in `apply_limits` | 8 |
| Ceiling | The allowed bitrate, lowered by 0.7 per refusal of the server and raised again when it is quiet (`LimitBackoff`) | 8 |
| Encoder | What the send controller sets the encoder to: the ceiling from the first frame, less after a queue that stands (times 0.85 or 0.9 of what arrived), plus 10 % a second on a clean link | 8 |
| Sent | What the encoder makes of it | 5.8 |

The controller is not a ramp: a share starts at its ceiling (tested in
`parties-media`: 30 s of a clean link at 8 and at 20 Mbit/s without a step;
back from one step down within 2 s, from the floor within 25 s at 8 Mbit/s
and 34 s at 20; a ceiling raised from 8 to 20 while a share runs is reached
in 10 s). The last step of the table was the encoder's: a constant bitrate
is a budget per frame at the nominal frame rate, so 46 frames of 60 spend
46/60 of it (6.1 of 8 Mbit/s), and the quarter-resolution first pass of the
C++ settings undershot by another 7 % on a busy picture (7.45 of 8 Mbit/s at
a full 60 fps). The "10.0 Mbps" beside the bitrate's graph was the scale of
the graph.

What changed: the settings page says what is sent beside the value when the
roles allow less ("20 Mbps set, 8 Mbps sent", above a line that says it in
words: "Your roles allow 8 Mbps; you asked for 20 Mbps."); the diagnostics
card of a share has the four numbers ("asked", "role limit", "ceiling",
"encoder set to", and "bitrate" under Network), and its line names the
roles when they are what holds the share (section 6.4); and the encoder's
first pass is gone (below). "role limit" is what the roles allow, each
value that is a limit ("60 fps, 8.0 Mbps, 1080p"), and "no limit" without
one: it was what the roles left of what was asked, and without a limit of
the height it read "65534p", the bound of what a frame can announce
(`AppliedSettings::height_limit` is how that bound is read now, in the
card and in the log). What did not: a
share whose source delivers fewer frames than it asks for still spends less
than its bitrate, by the same ratio. An encoder told the rate of its source
would spend the whole budget on fewer frames, each larger; that is a
decision about bursts against the server's limit and is not made here.

**The frame rate.** The capture asked Windows for at least a frame interval
between two frames (`MinUpdateInterval` of 16.666 ms for 60 fps), as the C++
did. The system delivers at the first tick of the display that is at least
that long after the frame before: on a 144 Hz display two ticks are 13.9 ms,
too early, so every third tick delivers, 20.8 ms apart, 48 frames per
second. On a 60 Hz display the request equals the tick and the jitter of
the composition decides. The capture now asks for a quarter of the frame
interval (`pacing::source_min_interval_us`), which is shorter than a tick of
every display up to four times the share's rate, and the pacer thins what
arrives as it does for every source. The source's ring of four textures
was counted for one frame per interval; the pipeline now tells the source
which frames its pacer dropped (`VideoSource::last_frame_used`), and the
next frame is written over a dropped one, so the ring still moves once per
frame that goes on. Each frame the system delivers is still one copy on
the graphics card, up to four per frame of the share. This is arithmetic and a simulation of
that rule (the tests of `pacing.rs`: 48.0 fps before on 144 Hz and 55 on
165 Hz, the share's rate after on 60 to 360 Hz, a 60 fps video on a 144 Hz
display included); it is not a measurement of a real capture, which the
tests may not open. The share's statistics count what the source delivered
before the pacer (`SendStats::frames_delivered`, `fps_delivered`), the card
shows it ("from the source: 144 of 60 fps") and the log has it, so that a
run says whether the source was the cause.

**Half the frames of the source (the second trial, 2026-12-20).** With the
quarter interval the owner's share of a 3840 x 2088 window (60 fps and
20 Mbit/s asked, 8 Mbit/s allowed, NVENC AV1 at 2.4 ms a frame) logged, in
lines of ten seconds: 83.9 frames a second from the source and 37.5
through the pacer, 129.5 and 57.3, 136.8 and 59.2, 95.7 and 42.0, 81.7 and
43.8, and one line without a frame. The source delivered 2.2 to 2.3 times
what the pacer admitted in every line, and what was sent followed what
was admitted (4.8 to 7.9 Mbit/s).

What the pure tests prove (`pacing.rs`, `tests/still_source.rs`):

- *The pacer does not halve a source.* Fed 84 regular or jittered
  deliveries a second, pairs 2 ms apart every 23 ms (87 a second), or 2.2
  deliveries for each of 43, 60 and 120 pictures of content, it admits 60
  a second, or every picture of the content where that is less. Its
  deadline moves by one frame interval per admitted frame and its
  tolerance takes a frame that comes a quarter interval early, so the
  second frame of a cluster is not what is lost, and the clock it compares
  (the pick-up of the frame) only has to be steady within that quarter.
- *The same ratio comes from a source that moves part of the time.* A
  window that changes at 138 Hz for seven tenths of each second and stands
  for the rest delivers 97 frames a second and gets 43 through the pacer:
  2.2 to 2.35 for every such mix, the display's rate over the share's.
  The pacer admits 60 a second while the window moves and nothing while
  it stands, and the bitrate follows. That is a share as fast as its
  window; one rate over ten seconds could not tell it from a loss.
- *One pattern was lost by us.* The pacer took the first frame at or after
  its deadline and dropped every frame before it. Bursts of six ticks of a
  144 Hz display with 40 ms between them (80 frames a second) gave 47 of
  60, and the last picture of every movement was a dropped one, sent only
  by the repeat for a still source 100 ms later. The pacer now **holds** a
  frame that comes early and sends the newest one it holds when the
  deadline comes (`FramePacer::offer`, `take_held`;
  `SendStats::frames_held`): the same bursts give 60, the last picture of
  a movement goes out within one interval, and a 144 Hz source is sampled
  every 16.7 ms within a quarter interval where it was 13.9 and 20.8 ms in
  turn. The frame that is held is the one the source keeps
  (`last_frame_used`); a newer one takes its place. A held frame keeps
  the time it was captured at, which its sound is of: stamped with its
  deadline it would be shown up to an interval behind its sound. Only a
  picture sent again for a still source is stamped anew.
- *Two faults beside it.* The capture of a window answered "nothing new"
  when an arrival woke it whose frame it had already taken, which the
  pipeline read as a source that stands still; it now waits out its time.
  And the wish for a repeated picture, set at the first turn of the encode
  thread, stayed set and cost one duplicate at the first stillness.

What only the owner's machine can say is measured now
(`parties_video::delivery`), on the card of the share and in the "share"
line of the log:

| In the log | What it is | What to read off it |
|---|---|---|
| `moving_pct`, `fps_moving` | The part of the ten seconds outside gaps of more than 100 ms between two deliveries, and the frames admitted per second of that part | `fps_moving` near 60 with `moving_pct` well under 100: the window stood still the rest of the time and nothing is lost. `fps_moving` near 40 with `moving_pct` near 100: frames are lost while it moves, and the rows below say where |
| `interval_ms_p50`, `interval_ms_p95`, `interval_ms_max`, `interval_clock` | The time between two deliveries, the still gaps left out, on the clock of the compositor (`system`: the frame's `SystemRelativeTime`) or of the pick-up (`pickup`) | A median near 6.9 ms is the composition of a 144 Hz display. A 95th percentile of several frame intervals is a source in bursts |
| `close` | Deliveries within 4 ms of the one before | Many of them: clusters, a frame for something small right behind a frame of the content |
| `small`, `unchanged` | Deliveries of which under 1 % of the picture changed, and of which nothing did (the dirty regions of the frame; `unknown` where the system does not tell) | Many beside a video: the pointer, a caret or an overlay delivers frames of its own |
| `lag_ms_p50`, `lag_ms_p95`, `merged` | The time from the composition of a frame to its pick-up (`unknown` where the system does not tell), and frames the system replaced before they were picked up | More than a few milliseconds, or many merged: the capture thread is late |
| `stills`, `still_s` | The gaps of more than 100 ms, and their time | Reads with `moving_pct` |
| `held`, `stalls` | Frames sent at their deadline, and how often the pacer set its deadline anew after a hole of more than two intervals | Many stalls with few stills: holes of 33 to 100 ms in the source |

Not known, and what the next trial is for: whether Windows delivers a
frame for a move of the pointer or a small dirty region over content that
stands (the documentation of `Windows.Graphics.Capture` does not say; the
capture of the cursor, the border and the dirty region mode are left as
the system has them), and why the owner's window moved part of the time.
None of this ran against a real capture: the changed code of the window
source is compiled and not run, and a frame that is held is woken for by a
timed wait, whose precision on Windows was not measured.

**The camera on the software encoder.** A camera shared beside that window
was encoded by OpenH264 at 1920 x 1080 while NVENC was there. A camera
delivers its pictures in memory and its source names no device, and a
share was given the device of its source only (`OpenedSource::device`):
the factory offers NVENC first, NVENC refuses a configuration without a
Direct3D 11 device, and the next backend that takes the size is OpenH264.
Neither a second session of the card nor the format of the camera was in
the way: NVENC takes I420 from memory once it has a device. A camera share
is now given the device the screen captures use
(`VideoHost::share_device`, from `VideoSources::encoder_device`), gets the
hardware encoder of that card, and falls back as before where the card has
none or no session left. The log said `software=false` of that OpenH264:
the field was the pipeline's "after a fault of the hardware" switch. It is
now whether the backend is a software one, with `after_hardware_fault`,
`on_device` and `tried_before` (each backend that refused, with why)
beside it. Tested with stand-in encoders (`tests/still_source.rs`, and
`video::host`); no camera and no second session of NVENC was opened.

**The pattern of dots.** Reproduced without a window in
`parties-video/tests/gpu_share_path.rs`: a 3840 x 2088 picture of that
layout through the Direct3D 11 scaler to 1986 x 1080, NVENC at 8 Mbit/s and
NVDEC. The scaler is exact (a flat colour in is the same flat colour out,
the left edge starts at column 0); NVENC and both decoders keep every edge
and every corner at 1986 x 1080 and five other sizes that are not multiples
of 16 or 64 (`parties-encdec/tests/awkward_sizes.rs`: within 1 step of luma
and 4 of chroma against BT.709, the hardware and the software decoder
identical); the window's conversion and the toolkit's shader do not dither.
What makes the pattern is the encoder under a starved rate control: with
the C++ settings (a first pass at quarter resolution, no adaptive
quantisation) the first keyframe is squeezed into two frame intervals of
bits, the chroma of flat parts within a block or so of a hard edge or of
the busy picture comes out wrong by up to 14 steps, alternating from sample
to sample with the luma exact, and nothing repairs it while that part
stands still: the same values at frame 30 and at frame 900. With one pass
and spatial adaptive quantisation
(`parties_nvcodec::nvenc::EncoderConfig::low_latency` has the table) the
share of such samples falls from 2.8 to 3.3 % to 1.0 to 1.3 % for AV1, from
1.1 to 3.9 % to 0.3 to 0.6 % for H.265 and from 1.5 to 2.6 % to 0.1 % for
H.264, H.265 spends its bitrate (7.8 of 8 Mbit/s where it spent 1.9), and
the busy part of the picture is no worse. What is left for AV1 does not
heal either. Larger buffers of the rate control remove it and overshoot the
bitrate (10.0 of 8 Mbit/s at eight frame intervals); intra refresh, chroma
quantiser offsets, temporal adaptive quantisation, other presets and
tunings did nothing for it. Open: a repair of parts that stand still (a
periodic keyframe costs a burst the two-interval buffer exists to prevent),
and whether H.265 should be preferred to AV1 on NVIDIA for a screen: on
this synthetic picture its error in the busy part was a quarter of AV1's at
the same bitrate, which wants a measurement on real pictures first.

**The colours**, found on the way: NVENC converts an RGB input with a matrix
it picks by size when the stream names none. 642 x 362 came back as BT.601
(pure red as Y 81, U 90), 854 x 480 and larger as BT.709 (Y 63, U 102),
and the viewers convert with BT.709 at every size, so a small share (a
camera at 360 lines, a share scaled down) had its colours off. The stream
now says BT.709 in the studio range for all three codecs, and the encoder
follows it at every size. The software path's conversion
(`parties_encdec::convert::bgra_to_i420`, OpenH264) was BT.601 with the
top left pixel as the chroma of each block, and is BT.709 with the mean of
the block.

**One picture late in software**, found by the stricter reference: the
software H.264 decoder (OpenH264) handed out the picture of the unit before
for every unit of NVENC's H.264, under the time of the unit it was given
(26 dB against its own source, 54 to 59 dB against the one before; the
test's floor of 28 dB had let 29.7 dB pass). OpenH264 holds a picture back
for a reordering it assumes of streams above the baseline profile; no
encoder of Parties reorders, so the decoder now takes the held picture out
with its unit (`FlushFrame` after a `DecodeFrameNoDelay` that gave none).
The round trip's floor is 40 dB.

**The log** said nothing of a share at INFO. It now has, per share: one
line at its start ("a share starts": asked, allowed and starting frame
rate, bitrate and height, the kind of source, the codec), one when the
settings change, one for every encoder made (backend, codec, size, captured
size, where it is scaled, bitrate) and for every step of the encoder's
bitrate (from, to, ceiling, queue, acknowledged), and every ten seconds a
line "share" with the frames at each stage (delivered, paced, submitted,
encoded, sent, dropped, and of those the ones superseded, held back by
admission and refused), the rates, the five bitrates, the rhythm of the
source (the table above), and the time from capture to hand-over less the
wait for the source (`handover_ms` over the ten seconds, `handover_ms_max`
of the last one, `handover_stalls`: the frames of over 2 s since the start)
with whether the share is `behind`. A line of its own says when a share
falls behind and when it keeps up again (section 5.1). Per watched stream a
line "watched stream" comes every ten seconds beside the decoder's own.
A height that is no limit is written `none`.

### 5.3 Codec choice

Today the publisher prefers AV1 > H.265 > H.264 and every viewer must cope,
which is why a software H.265 decoder is bundled. In 2.0 each participant
lists what it can decode when it joins voice; the publisher chooses the best
codec every current participant can decode in hardware, falls back to H.264,
and may switch at a keyframe when the room changes. That removes the need for
a software H.265 decoder.

As built (2026-11-16, `parties_core::video::capability`): AV1 and H.264 are
always announced (the software decoders take them); H.265 only once a probe
has made a hardware decoder of it (`Registry::probe_hardware_decoder`, the
software backends left out, the decoder dropped at once). Making a host
probes nothing: the first probe runs on the blocking pool when a session is
first in a voice room, and the answer holds for the run (no cache in the
database: a probe costs about 80 ms, and a driver or a card may change
between runs). When it finds one, the session tells its room again with a
`JoinVoice` of the room it is in, which keeps its seat
([03](03-protocol-v2.md) section 6.3), and `VideoControl::decode_codecs` lists
H.265 for the next join. A watched H.265 stream for which no decoder can be
made any more (the device was lost, the decoder's sessions are used up, the
driver refuses it) is shown as "cannot be shown"
(`WatchedStream::cannot_be_shown`) and withdraws H.265: the room is told
without it, the publisher's pipeline makes a new encoder of the next codec,
which starts with a keyframe, and the viewer decodes that. A withdrawn codec
is probed again after 60 s, doubled after each withdrawal, and after three
withdrawals it stays out for the run (`HARDWARE_CODEC_RETRY`,
`MAX_HARDWARE_CODEC_WITHDRAWALS`), so it comes back at most twice. A refused
announcement is sent again after `CODEC_ANNOUNCE_RETRY`. A publisher still
prefers AV1 > H.265 > H.264 among what every viewer decodes, and a forced
codec the room does not decode falls to the best one it does.

The hardware tests of `parties-encdec` (`tests/decode_h265.rs`, 2026-11-16)
decode an NVENC H.265 stream with NVDEC at 2160 lines (about 9 to 13 ms an
access unit in a debug build, 46.8 dB from the source) and 1080 lines (2 to
3 ms, 48.3 dB), with AMF on the integrated Radeon at both (13 ms and 5 ms,
equal to NVDEC's pictures), and with Media Foundation at 1792 and 1080 lines
(12 ms and 6 ms, equal to NVDEC's). The system H.265 transform, as Media
Foundation is driven here (system memory, no Direct3D manager), takes every
access unit of a 2160-line stream and gives no picture; that backend now
refuses an H.265 stream above 3200 x 1792, so such a stream falls to the
next decoder or is undecodable instead of freezing. The probe found NVDEC in
75 to 86 ms. In the client (the same day): a share with H.265 chosen in the
share dialog reached a second member as "1080p, H.265", 60 pictures a
second, decoded by NVDEC in 1.4 ms; both clients logged the probe when
they entered the room. The withdrawal was not provoked on hardware.

### 5.4 The codec library: a Rust port of `encdec`

Decision D-12: no C++ bridge. The vendor SDKs get Rust wrappers, and `encdec`
is ported on top of them.

| Crate | Content |
|---|---|
| `parties-nvcodec` | Bindings generated from the NVIDIA Video Codec SDK headers (`nvEncodeAPI.h`, `nvcuvid.h`, `cuviddec.h`) and checked in, the CUDA driver subset written by hand; run-time loading of the NVIDIA libraries; safe types for encoder sessions, registered input resources, bitstream locks, the decoder and its parser, and CUDA contexts; decoding to system memory and into Direct3D 12 textures, with the sequence policy (`nvdec_sequence_policy.h`) they both apply |
| `parties-amf` | Bindings for AMF core and the encoder and decoder components; run-time loading of the AMF runtime; safe types for the factory, contexts (DX11 and DX12), components, surfaces, buffers and property access, with AMF's reference counting mapped to `Clone` and `Drop`; low-latency encoder and decoder sessions, with the decoder's reading of AMF result codes (`amf_decode_state.h`) |
| `parties-encdec` | The port of `encdec/`: the encoder and decoder traits below, backend selection and fallback order (`factory.cpp`), rate control (`rate_control.h`), what is left of the decoder state machines (`nvdec_surface_wait.h`, if the decoder still needs it), Media Foundation and VideoToolbox backends, the MediaCodec decoder of Android, and software AV1 decoding |

```rust
pub trait VideoEncoder: Send {
    fn encode(&mut self, frame: &GpuFrame, force_keyframe: bool) -> Result<Option<EncodedFrame>>;
    fn take_finished(&mut self) -> Option<EncodedFrame>;
    fn ask_finished(&mut self) -> Result<()>;
    fn owes_keyframe(&self) -> bool;
    fn set_bitrate(&mut self, bits_per_second: u32);
}
pub trait VideoDecoder: Send {
    fn decode(&mut self, frame: &EncodedFrame) -> Result<Option<GpuFrame>>;
}
```

Rules for the two wrappers:

1. **Usable without Parties.** No Parties types in their interfaces; they are
   complete enough to publish separately.
2. **Every SDK object is owned by a type** that releases it on drop. No raw
   handle crosses the crate boundary. Thread-safety markers follow what the
   SDK documents, nothing more.
3. **Errors are values.** SDK status codes become typed errors; a device loss
   is an error the pipeline handles, never a panic.
4. **Surfaces are shared, not copied.** NVENC takes D3D textures as
   registered input; NVDEC output is copied on the card into textures a
   D3D12 device shares; AMF takes and returns DX11 or DX12 surfaces. The
   wrappers expose those paths first and a system-memory path only as a
   fallback.

One protection of the C++ does not port: its NVDEC decoder wraps the parser
call in a structured exception handler, so that a driver that faults after a
device reset costs a decoder and not the process. Rust has no such handler;
`parties-nvcodec` reports a lost device through the status codes only.

One thing the wrapper's tests measured concerns the pipeline around it: fed a
BGRA texture at 1280 × 720, NVENC converts to YUV with the BT.709 matrix
(54 dB against a BT.709 reference, 30 dB against BT.601, for all three
codecs). Whatever turns a decoded frame
into RGB has to use the matrix the encoder used. That matrix depended on the
size while the stream named none (BT.601 below 854 × 480); the encoder now
names BT.709 in the studio range and uses it at every size (section 5.2.2).

The ported tests come along: the decoder state machines and sequence policy
as plain unit tests, and the hardware suites (`nvdec_d3d12_interop_test`,
`amf_decoder_hardware_test`, `dx12_video_converter_test`) on machines with
the matching GPUs.

Three things in `encdec/` are not ported. `nvdec_surface_wait.h` is dead
code: the C++ decoder no longer calls it, only its test does. The libhevc
decoder is not needed (section 5.3). And dav1d itself is replaced: software
AV1 decoding is `rav1d`, the Rust port of dav1d, which builds with cargo
alone; the hand-written assembly it inherits from dav1d needs `nasm` on x86
and a C toolchain on ARM, so it is a feature of `parties-encdec`
(`software-av1-asm`) that the desktop and the Android client turn on. On one
desktop machine a 1080p delta frame took about 26 ms without the assembly and
8 ms with it.

The wrappers do not depend on anything else in the workspace, so they start
in Phase 0 and run in parallel with the server and voice work; the video
phase needs them finished. Showing decoder output in the UI without a copy
is the other half of the same problem and is covered in section 6.1.

### 5.5 Preview pictures

A stream has a still for the members who do not watch it
([03](03-protocol-v2.md) section 6.6): a screen, a window and a camera
alike.

**Sending.** The picture is taken where the user's own preview is taken
(section 5.1), from the tee between the capture and the encoder, so the
encoder is given what it was given before, frame for frame. The session
asks for one picture when the share goes live and then every 60 s
(`TRACK_PREVIEW_INTERVAL`; a video host can be made with another interval,
which is how the tests shorten it). What the capture thread pays is what
one picture of the own preview costs: a copy of a picture in memory, or
one read-back of a picture on the graphics card (at most 1280 x 720), which
is never waited for. Everything else runs elsewhere: a job of the blocking
pool scales the picture to fit 640 x 360 in its proportions (never up),
converts it and encodes the PNG (`parties_video::still`), and makes it
again from a picture three quarters as wide and as high for as long as the
file is over 384 KiB; a task then writes it to a picture upload stream,
which has the priority of file transfers. One preview is under way per
share at a time. One that failed or was refused is not tried again: the
next one is due an interval after the one before; a server that says it is
too soon is asked again when it said. A share whose pictures on the
graphics card cannot be read back has no preview. There is no setting that
turns previews off; the place for one is where a share goes live
(`SessionTask::video_stills_begin`).

Measured on 2026-12-16, in a release build on the development machine
while it was in use, for one 3840 x 2160 picture in memory (medians of
five): 1.3 ms for the copy on the capture thread; off it, 8 ms to scale and
convert and 47 to 53 ms to encode the PNG, 55 to 61 ms together, for a file
of 273 to 311 KiB at 640 x 360. Of 101 pictures of the repository scaled to
fit 640 x 360 the median PNG was 64 KiB and the largest 253 KiB; the
largest of them as a 3840 x 2160 frame, a picture of a game, gave the
311 KiB. The limit of 384 KiB is above all of these, and the pixels of a
picture of 480 x 270, one step down, are fewer bytes than that before they
are compressed.

**Receiving.** The state of a stream carries the version of the preview
the server holds and, once fetched, the picture
(`VideoStream::preview_version`, `preview`). The engine fetches nothing by
itself: the caller names the streams whose still it shows
(`VideoControl::show_previews`, at most 32), and the session fetches, on a
bulk stream, the preview of each named stream of another member whose
version is not the one it holds, two at a time, and one that failed again
after 10 s. A fetched preview is checked as a page of the protocol and
handed out as the bytes of the PNG: the engine does not decode it. The
picture made of a share of the user is not fetched back: the session keeps
the last one it made in the row of that stream, so the user's own stream has
the still the others see. Previews
are held in memory only, at most 32 for a session (the ones that are no
longer shown go first) and one for each share of the user, and leave with their stream, their room and their
connection; nothing of them is written to disk.

### 5.6 Small pictures of what can be shared

"Share your screen" shows a small picture of every screen and every
window it lists, and the icon of a window's application (2026-12-20; until
then the tiles of the dialog were empty).

| What | How | Why |
|---|---|---|
| The picture of a screen | The desktop's picture, scaled in one call from the screen's device context (`StretchBlt`) | It is what the compositor shows, and what a share of the screen would send: every window on it, the client's own too |
| The picture of a window | `PrintWindow` with `PW_RENDERFULLCONTENT`, at the window's size, then scaled | It asks the compositor for the window's own picture: right for a window that draws with Direct3D, that is covered or partly off the screen |
| Not Windows Graphics Capture | | A session, a frame pool and a device per target for one picture, and a yellow border flashing around every target where the system draws one (before Windows 11, and wherever borderless capture is not granted) |
| Not DWM thumbnails | | The compositor draws them into a window of the caller: their pixels cannot be read, and the dialog draws its tiles itself |
| The icon | What the window answers to `WM_GETICON` within 50 ms, else the icon of its class | Titles alone do not tell two windows of a kind apart |
| Size | At most 432 x 244 pixels, in the proportions of the target, never scaled up; an icon is 48 x 48 | The tile of the dialog (204 x 112) on a display scaled to 200 % |

Nothing is drawn on the screen for a picture: no border, no window. The
pictures are taken by the video host (`VideoSources::thumbnail`, `icon`)
on the blocking pool of the engine's runtime, one at a time for the whole
engine (`parties_core::Thumbnails`), never on the window's thread. The
window's driver holds a `Thumbnails` only while the dialog is open, goes
round the sources of the tab on show about once a second
(`THUMBNAIL_REFRESH`), and gives the window a picture only when it
changed. When the dialog closes, or a share starts, every picture is let
go: the window holds none and the engine nothing.

| Target | What its tile shows |
|---|---|
| A window that is minimised | It draws nothing: the picture it had while the dialog was open, else its icon |
| A window that keeps its content out of captures (a film, a password manager) | Its picture comes back black: its icon |
| A window that does not answer | Not asked: the picture it had, else its icon |
| A window that closed | The dialog lists again at once; otherwise it lists again every third round |
| A window of more than 7680 x 4320 pixels | Its icon: it would have to be printed whole before it is scaled |
| The client's own window | Not listed among the windows, as before; it is in the picture of its screen |

One line of the log at INFO says how the pictures are taken when the
dialog opens (`backend = "GDI (desktop picture, PrintWindow)"`), one for
each target the first time and whenever the outcome changes (kind, id,
size or the reason there is none, the time it took), and one when the
dialog lets go. The code that draws was tested on a bitmap in memory and
on a desk of the tests; the picture of a real screen was taken once
(Windows 11, 2026-12-20), the pictures of real windows were not run.

### 5.7 Music

Music is what one application plays, or everything the computer plays,
sent into the voice room as a track of its own next to the voice: the
auxiliary audio track of the protocol ([03](03-protocol-v2.md) section
6.2). 1.x had it as "VOICE2" with a mixer of its own and no make-up gain.
Nothing was added to the protocol for it (2026-12-20).

| | The voice | Music | The sound of a shared screen |
|---|---|---|---|
| Track kind | `VOICE` | `AUX_AUDIO` | `SCREEN_AUDIO`, linked to the screen |
| Taken from | The microphone | What an application plays, or the system | What the shared window or screen plays |
| Permission | `Speak` | `UseAuxAudio` | `StreamScreen` |
| Who hears it | The room | The room | Who watches the stream |
| Encoded as | Mono, 40 kbit/s, voice | Stereo, 96 kbit/s or `max_aux_audio_bitrate` where that is lower, music; 20 ms frames | Stereo, 96 kbit/s, music |
| Listener's volume and mute | Per member | Per member, apart from the voice | Per member, apart from both |
| The member's own mute | Stops it | Leaves it | Leaves it |
| A server mute | Stops it | Stops it | Stops it |

**Choosing.** The "Music" row of the Stream menu opens a small dialog
that lists "Everything this PC plays" first and then the applications
that have a window, one row a process, by the name of its program. The
capture is the one a share's sound uses (section 5.1): the system's mix
without the client's own process tree, so the voices and the music of the
others do not go round, or the process tree of the chosen application.
The user's microphone is never part of it.

**Sending.** `VideoControl::share_music` starts the capture, asks the
party for the track and encodes on the thread that encodes a share's
sound, through the gate the voice goes through. A limit below 16 kbit/s
leaves nothing to share: under that Opus has left its music modes. The
`timestamp` of a packet counts samples; the capture clock flag is for a
sound that belongs to pictures and is not set. One piece of music per
session; a second is refused by the engine before the server would
(`CONFLICT`).

**Ends.** A second press of the row, or "Stop" on the user's own tile,
stops it. It also ends when the application that plays it exits, when the
party takes the track (the right was taken, the member was moved by
somebody), and with the room and the connection. Music belongs to its
room and its connection, like every share: after a reconnect it is not
started again by itself, and the user is told that it stopped. This is a
decision of the implementation, not of the owner: a capture of another
program that restarts unasked minutes later is a surprise.

**Receiving.** Music is decoded and mixed apart from the voices, in
stereo, without the levelling the voices get, and played to everyone in
the room who is not deafened. Each listener has a volume (0 to 200 %, on
the one curve of every slider: section 4) and
a mute for the music of each member, apart from that member's voice
(`AudioControl::set_music_volume`, `set_music_muted`); muted music is not
decoded. They are kept for the member of that party
([section 3](#3-persistence-and-secrets)).

**In the room.** Music has a tile without a picture on both sides: "Live"
and a note where a stream has its picture, the name of who shares it and
"Sharing music". It has no "Watch" and no way to the whole screen. The
user's own tile has "Stop"; the tile of somebody else has a speaker that
mutes it for this user, the slider of its volume and the percent. The card
of the member has the same slider and the same mute while they share music
into the room the user is in. The two are views of one value
(`ShellModel::music_volume_signal`): what one is set to the other shows.
Under every voice room of the left panel, also one the user is not in (the
party tells the tracks of each room a member can see), whoever shares music
has a note beside the mark of what they do: speaking, muted, deafened or
sharing a screen. Neither takes the place of the other.

One slider sets every number in the window that is set by hand
(`components::slider`): the volumes of a member, of music, of the output,
of the sounds and of a watched stream, the sensitivity, the bitrate and the
zoom of a picture.

The log says at INFO what was asked of the capture (the scope, the
backend: "WASAPI process loopback" on Windows, whether it started, how
long it took), that music is shared (track, source, 48,000 Hz, 2
channels, bitrate, frame) and that it is no longer shared, with the
reason. The capture of Windows ran with a share's sound (section 5.1);
with music it ran on the synthetic capture of the tests only.

### 5.8 Cameras and encoders outside a room

Two things a settings page needs before anything is shared (2026-12-20).

**The cameras.** `VideoControl::cameras` lists the cameras with the modes
each offers (size, frame rate, pixel format; at most 512 a camera), on the
blocking pool, and lists no screen and no window. On Windows it reads the
native media types of each device through Media Foundation, which starts
no capture; a camera whose types cannot be read is listed without modes
and is then taken to offer everything. On a Mac AVFoundation names the
modes, and neither turns a camera on nor asks its user; the camera of a
phone the system offers is one of the list, the view of a desk some
cameras make is not. `Camera::offers` says whether a
camera reaches a height at a rate, which is what a page builds its lists
of sizes and rates from. A host without capture devices lists its test
pattern, with the one mode it has.

**The preview.** `VideoControl::start_camera_preview` opens one camera
outside a room, through the host, as a share would, on a thread of its
own, and puts what it captures where a renderer reads it
(`camera_preview_frames`, a picture slot like the one of a share's own
preview). No encoder runs and nothing is sent. The camera is asked for
the box a share of the same height asks for, so a preview runs in the
mode a share runs in. There is one preview at a time: a second start
takes the place of the first, and waits until the first has let go of its
camera, since both may be the same device. The state says where it
stands (`Off`, `Starting`, `Running`, `Failed` with the reason); `Off` is
said only after the source is stopped and dropped, so it means that the
camera is released. A camera that is shared into a room is taken from the
preview first: `VideoControl::share` of a camera waits for that. A
dropped engine ends its preview. Opening, the first picture with its
size, and the release are logged at INFO.

**On a Mac** (2026-12-22) the system hands out NV12 in the mode that covers
the box best, and VideoToolbox scales it as it scales a screen. The encoder
says of its stream that it is of BT.709, so a picture of another matrix is
written anew first. The first camera that is opened makes macOS ask its
user, and the opening waits for the answer for at most a minute; a refusal
is told with the place in System Settings. macOS ends a program that opens
a camera without having said in its `Info.plist` what for, so a bare
executable is refused before the system sees it.

**The encoders.** `VideoControl::encoders` says which encoder a share
gets on this machine for each codec a user can prefer (AV1, H.265,
H.264). The first call starts the look on the blocking pool and returns
at once; it happens once per run. For each codec an encoder is made as a
share of a screen makes its first one (1280 x 720, 30 fps, the default
bitrate, hardware first) and dropped at once, so the answer is the
selection a share runs, not a list of what is installed. The hardware
encoders of Windows take textures and refuse a configuration without the
Direct3D 11 device those live on, so the look makes a device like the one
a capture of a screen makes for itself (`VideoSources::encoder_device`)
and hands it to the encoders; nothing is captured with it. A share of a
camera has no such device today: its pictures are in memory, and it is
encoded by software whatever the look says of a screen. A codec no backend makes on
this machine answers with the codec and the backend a share falls back
to. The name of the graphics card comes from the adapters the system
lists: the NVIDIA one for NVENC, the AMD one for AMF, and for Media
Foundation the hardware adapter when there is exactly one. Each answer is
logged at INFO. A video host can be given another probe, which is how the
tests name encoders without a graphics card.

The look ran once on the development machine (2026-12-20), with nothing
shared: NVENC on a GeForce RTX 5090 for AV1, H.265 and H.264, in 0.1 s for
the three. Without the device it had answered OpenH264 for each, which is
how the need for the device was found. Not run on real hardware yet: the
listing of a real camera's modes and a preview of a real camera. The
tests use cameras with scripted modes that open as test patterns, and
encoders and probes of their own. On a MacBook Air with an M5 the modes of
three real cameras were listed, and its own camera gave 1280 x 720 and
1920 x 1080 (2026-12-22): 30 pictures a second, already of BT.709, handed
over 37 ms after they were taken, the first after two seconds with a cold
camera and 0.4 s with a warm one. In a window and a room it was not tried
yet.

## 6. User interface

### 6.1 Toolkit: lurq

Decision D-04. The UI is built with
[lurq](https://github.com/ivanzaida/lurq) (0.58 when this was written, 0.60
when the first window was built on it, 0.61 since 2026-11-13), a
Rust toolkit with typed component builders, retained state and reactive
signals.

What it provides, according to its guide:

| Need | lurq |
|---|---|
| Rendering | A `wgpu` renderer (Direct3D 12 on Windows, Metal on macOS); one renderer state per window |
| State binding | Signals, stores, memos and effects; view models map onto them directly |
| Windows | Several windows per app; frameless windows with custom chrome, drag and resize zones; close interception; native menu bar on macOS |
| Long lists | `VirtualizedList` with keyed rows and height estimates; on the pages of the phone `phone/long_list.rs`, whose rows have known heights and share one scroll with other panels |
| Chat text | Selectable `Text` and `Markdown` with selection across elements; text inputs with clipboard and IME composition |
| App plumbing | Router, forms, modals, internationalisation, persistent storage, async queries |
| Theme | Palette, typography, radius, spacing and shadow roles, each extensible with application-defined entries |
| Tooling | Headless tests, GPU screenshots, a DevTools window, frame profiling, and an MCP server through which an agent can inspect and drive the running app |

What its guide does not document and Parties needs. These are work items,
most of them in lurq itself:

| Gap | Why it matters | Work |
|---|---|---|
| Showing a GPU texture the app already owns | A picture that is already a texture could only be read back, against the rules in [02](02-target-architecture.md) section 10 | Done in lurq (`images::CardFrames`, used since 0.85): a few shared textures by handle, NV12 or two planes, a crop, a lease that ends when the card has finished with a frame, and word of how it draws them, on both renderers. On Windows the window draws the hardware decoders' textures with it (section 6.4); the user's own preview of a captured screen is still read back small (section 5.2.1). On macOS and iOS lurq draws a `CVPixelBuffer` the same way (`images::CvPixelBufferFrames`, in 0.85); the client does not use it yet, because it has no decoder there |
| One GPU device for UI and video | A decoder's texture can only be sampled without a copy on the card that owns it | Done for the card: `card_frames_adapter` names the adapter that draws, and the decoder is made on it. The devices stay apart; textures cross by shared handle |
| iOS | A shell with touch, safe areas and the software keyboard | In lurq since 0.85, which names iOS among its systems (`app/winit_shell/ios.rs`). Tried in the simulator ([spike 013](../spikes/013-ios-client-in-the-simulator.md)). Ours: a layout for the phone, the audio session, calls in the background |
| Accessibility | A public product needs screen-reader support; lurq has a semantic tree (used by its MCP server) but no platform accessibility | In lurq: map that tree through `accesskit` to UI Automation on Windows and to the Apple accessibility interfaces. Ours is done: every control has its name, role and state (section 6.7) |
| Tray icon, global hotkeys, native menus on Windows | Not part of the toolkit | Stay in the platform shell |
| Backdrop blur behind a translucent element | The Glass design blurs what is behind every panel and menu. lurq 0.60 had no backdrop filter; 0.61 has `.backdrop_blur(radius)` on both renderers | In use since 0.61. Checked against a CPU Gaussian: at most 2/255 off, rounded corners and window edges included. When lurq first had it, blurring every glass of this window cost +0.4 ms of work per frame and about twice the GPU time, on every frame. Since [pull request 113](https://github.com/ivanzaida/lurq/pull/113) (in 0.61) a blur is kept while what is behind its glass stays the same; blurring every glass now costs +0.3 ms of work on a frame that changes something (1.4 to 1.7 ms) and a fifth more GPU time (0.19 to 0.23 ms). `parties-ui` still blurs only what floats over content (the menus): panels rest on the smooth backdrop, where the blur changes no pixel by more than 3/255 (the lower edge of the switcher by up to 11/255, the bleeding described below). The blur of an open menu costs 0.05 ms of work on a frame that changes something and nothing measurable on a frame that only moves a hover highlight |
| Gradient borders | Panels have a border that fades from top to bottom; `Border` takes one colour | Composed today from two clipped rings and two lines (six nodes per panel). An upstream gradient border would remove them |
| Windows 11 snap layouts on the maximise button | The flyout needs non-client hit testing, which lurq does not do; the window buttons are ordinary elements | Upstream, or in the Windows shell |
| Draw-call batching | The chat window takes 251 to 301 draw calls, about one per quad, icon and picture | Texts that follow one another now share a draw (see "Text rendering" below): 316 to 280 on this window. The rest are quads, icons and pictures that sit between the texts; batching those is the next step, upstream |

`parties-ui` builds against lurq 0.88 from crates.io (0.61 until
2026-12-21, 0.85 until 2026-12-25; the move to 0.88 needed no change in the
crate). Moving to 0.61 from the clone of lurq's master that the first
window was developed on needed no change in the crate, and the captures of
the window stayed the same within 1/255 on both renderers. The move to 0.85
took the pictures to `lurq::ui::Picture` (`components/picture.rs`, the old
`Image` is deprecated), the shrink of texts to one factor for all of them
(lurq now shares by factor times size, as CSS does), and the window's own
pacing of live pictures away (section 6.4). Since 0.84 lurq draws a
window's frames on a thread of its own on Windows; what the window's thread
did before (the passes of the components, the host's jobs) stays there. To work on lurq itself, put a clone under `vendor/`
and select it with a `[patch.crates-io]` in an untracked
`.cargo/config.toml`; `Cargo.lock` changes while that is active, and that
change must not be committed.

Three more things about lurq showed up while measuring the blur. One is
fixed: a frame was requested whenever the hovered element changed, even when
nothing had a hover style, so moving the pointer over the message list redrew
at the display rate. Since
[pull request 114](https://github.com/ivanzaida/lurq/pull/114) (in 0.61) a
hover that shows nothing asks for no frame. With the pointer flicked across
this window in a loop for ten seconds, the window draws 241 frames in place
of 897, and 19 in place of 429 while the pointer is over the message list
(median of three runs each, the two builds run in turn). The frames that are
left belong to rows and buttons that do have a hover style. Two are open: the
renderer picks the default GPU adapter and offers no choice; and a backdrop
blur samples up to 1.5 radii outside its box, so bright content next to a
glass bleeds into its edge.

Asked of lurq on 2026-11-16, from the measurements of section 9.1 and the
trials of section 6.4: a choice of wgpu's memory hints, which reserve about
180 MB a window ([issue 131](https://github.com/ivanzaida/lurq/issues/131));
a choice of its instance flags, so that a debug build can run without the
debug layer ([issue 132](https://github.com/ivanzaida/lurq/issues/132)); a
hidden pointer for a stream that fills the screen
([issue 133](https://github.com/ivanzaida/lurq/issues/133), answered by
`CursorIcon::None`); and, for the
first row of the table above, NV12 on the wgpu slot, a fence from the
producer, a release signal and a choice of adapter
([issue 134](https://github.com/ivanzaida/lurq/issues/134), answered by
`CardFrames`). The snap
layouts of the maximise button are
[issue 128](https://github.com/ivanzaida/lurq/issues/128).

The last four rows come from building the chat window of the Glass design in
`crates/parties-ui` on lurq 0.60 (2026-11-12). The same exercise confirmed
what works: a frameless window with our own title bar (maximise, restore,
minimise, close and double-click were driven on a real window; dragging and
edge resizing were not, they need a physical pointer), radial and linear
gradients, shadows, rounded clips, selectable text, headless tests with real
pointer input, and no frames at all while nothing changes. Measured on that
window at 2160 × 1350: 1.5 ms of work per frame on average, 4.1 ms at worst,
about 129 MB of working set. On 0.61 a frame that changes something takes
1.4 ms of work (1.49 to 1.41 ms against the clone it replaced), in 264 draw
calls, or 280 with a menu open; the working set is 125 MB. Smaller defects
found on the way (a scale
override that is stored and never read, a popup that grows to the window
height around a percentage-height child, popup anchors that must be
focusable, and a child that cannot fill a parent whose height comes from its
content, so a glass card, whose border is an overlay, computes its own
height) are worked around in the crate and should be reported upstream.

Built on the same shell since (2026-11-13), from the Glass frames and still
on fixture data: the Home view (the user's parties with their state, the
identity card, "Add a party") and
Settings with its navigation and its seven pages (Profile, Keys, Voice and
audio, Video and sharing, Hotkeys, App and notifications, Appearance), and
the voice room in the middle panel of a party (a tile for everyone in the
room and for every stream, in lurq's grid; from two streams on, a grid of
two columns of stream tiles in the shape of a picture, in the middle of the
panel, where a click watches a stream and the header says what is live), with the view of a watched stream
(the stream over the panel, its diagnostics card and bar of controls, and a
strip under it with the other streams of the room and its people; on fixture data the picture is a still, and fed
by the engine it is the live picture of the stream, section 6.4).
The tiles of the room are the streams first and then the people, in the
order the room has them in the left panel; the strip has both in the
same order (`VoiceRoom::people_without` is the one home of it). Nobody
moves because somebody speaks: the tile of who does is lit, and that is
all. Both grids share their rows (`components::stage_grid`): a row is at
most 285 px high, but for the row of the one screen or camera of a room,
which has its whole share of the stage for the picture while the people
beside it keep their height in its middle; the grid stands in the middle of the stage in both
directions, a low row has a smaller picture of the person, and a room with
more people than fit scrolls. The line under the name has a place of one
height on all the tiles of a room, and what the hint how to rename oneself
needs besides hangs under it: the pictures and the names of a row are level,
and stay where they are when somebody speaks. A row of people whose
second line is empty (online and in no room, or offline since nobody knows
when) has no second line, and the name is level with the middle of the
picture (`typography::if_any`).
The three panels and the cards of the pages lie on the backdrop beside each
other and throw no shadow: it ended in hard edges at the corners of the
panel next to it (the owner's decision of 2026-12-23). What floats over
content does: menus, dialogs, notices, the small picture of a camera. The
panels of a phone throw one as well: none lies beside another there.
Somebody in no party sees a card in place of the list that says what a
party is, with that button on it; "Add a party" and the count of who is
online are left out then (the owner's decision of 2026-12-22). Home's "Join with a code" opens the "Join a party" dialog over a scrim,
empty and with the caret in its field (the only field a join code or its
link is pasted into; the name in the party, the refusal of a code; the
dialog is as high as what it shows), and a key that changed can only be refused, as
[04](04-connection-security.md) section 4 asks, unless a join code the user
pasted names the new key and the user trusts it. The switcher in the title bar moves
between Home, Settings and the party. The settings of a party (2026-11-14)
take the place of its channels and chat, with their own navigation above the
voice block: Overview (the numbers of the party, its name, picture and
description, its address and key, who can join), Channels (the settings of a
room or channel, and what it allows or denies each role, permission by
permission), Roles (the roles in their order, the editor of one of them with
every permission of the catalogue of [05](05-permissions-and-roles.md), and a
bar that holds unsaved changes, as Overview has one for the name and the
description), Members (a table with filters, a search and
the menu of what a moderator does to a member), Join codes (the list, the
defaults, and the panel that shows a new code in full once), Bans and the
audit log. The permission sets are `parties_perm::Permissions`, so the pages
and the server name the same bits; the words a person reads for each bit are
in the model of the crate. The name and the description of a party are saved
with the button of the bar, with Enter in the name, and with Ctrl + Enter
(Command + Enter on a Mac) in the description, where Enter is a new line.
The rules are the server's (`parties_proto::text`), so a description may
have up to 32 lines: while it would refuse a text, the bar says why and
"Save changes" is off; nothing is cut and nothing put back. What was typed
stays on another page, during a save, after a refusal and when somebody else
changes the party; a field that was not touched follows the party. One save
of the profile and one of a role may be under way in a party
(`live::view::Saves`): until the window has the revision the party answered
with, or the save has failed or found no place in the queue, a second one is
not sent, "Save changes" is drawn at rest and takes no press, as for a text
the party would refuse, and no text is taken for saved. The description is
drawn on this page and nowhere else, and the line under its field says that
only people who can open the page see it. lurq's own slider and text input serve
as they are; the switch, the level meter and the radio cards are composed
from rows and rectangles. The button in the header of a party opens its menu (a join
code shown once, the settings, the address, and for a member the way out),
and small dialogs over the scrim name a new room or channel, rename one, and
ask before a kick, a ban, leaving, or deleting a role or a channel. A press
of the right button on a channel opens its menu. Before there is an identity the window shows the first run in place of
every view, with no switcher in the title bar: "Create your identity" (a
name, a picture, and where the key lives: a passkey, this device, a hardware
key), "Restore your identity" (how the key was kept; a recovery phrase is
typed into twelve boxes through one input that lies over them, so a pasted
phrase fills them all), and "Save your recovery phrase" for a key made on
this device, which lets the user on only after "I wrote it down". The
fixture knows one phrase. The dialogs around keys are built as dialogs over
the scrim: a passkey being asked for, explained before it is made, and the
parties it is then linked to; a hardware key being touched, unlocked with its
PIN (masked, with the tries the key still allows) and named; and what went
wrong, each with "Try again" and a way around. "Add passkey" and "Add
hardware key" on the Keys page open them, and so do the first run and
"Restore your identity" when the key lives in a passkey or on a hardware key.
Each of these is offered only where the system can be asked for such a key.
With the live core they ask the system (on Windows, `webauthn.dll`): the wait
is shown while the system's dialog is open, each failure has its own words,
and an identity whose key is not at hand opens "Unlock with your passkey" or
"Unlock with your hardware key" at the start
([13](13-profiles-access-and-hardware-keys.md) sections 6.7 and 7.5).

Where the system has no dialog for a security key, as a Mac, the same dialog
asks itself and follows the key step by step: plug it in, choose one of
several, its PIN, a PIN for a key that has none, take it out and put it back
after three wrong ones, a finger, a touch, and one touch more for a new key.
The authenticator tells the steps over the seam of
[13](13-profiles-access-and-hardware-keys.md) section 7.5
(`live/authenticator.rs`), the core turns each into a dialog
(`model/key_steps.rs`, `live/view/key_request.rs`), and time adds two things:
"Plug in your security key" comes when no key was seen for 300 ms, and after
15 seconds its note says to take the key out and put it in again. The PIN is in the
fields and in no state (`view_model/key_fields.rs`), and a one-time code that
a key types itself is taken back and never sent as a PIN. **The part that talks to a
key over USB is not there yet:** on a Mac the core has no authenticator, the
client offers no hardware keys, and these steps open in tests and in the
fixtures only.

Choosing a key file needs the system's file dialog. The "Screen" and "Camera" rows of the Stream menu open "Share your
screen" before anything goes out: screens, windows and cameras in tabs, the
source to share, and how (resolution, frame rate, codec and whose sound);
the same row stops a share that is live. A double click on the user's own name in the channel list turns it
into a field (Enter saves, Escape keeps the old name): the new name is
theirs in that party only. Their name on their own tile does the same. A
rename that a key began (Enter or F2) gives the keyboard back to the name it
was begun on, with its ring; after one that the mouse began nothing has the
keyboard, and no ring shows (`room_members::OwnRename`). The card of a member
opens with the right button from every place the window draws one: a row
under a voice room, a row of the members panel, a tile of the room or of the
strip under a watched stream. On the rows of others under a room the left
button opens it as well; on the user's own row there that one renames. In the
members panel the left button of a mouse only holds a member (see "Moving a
member"), and the tap of a finger opens the card as it does in the left panel
(`card_place::toggles_card`, `toggles_card_without_mouse`). Enter and the menu key open it on the rows of both panels, and the menu
key on the tile of a stream in the strip. The tiles of people are no stops of the
keyboard: whoever has a tile has a row under the room in the left panel,
which is the way to their card without the mouse. The card
stands beside what it was opened from and level with it, and is moved as far
as it takes to lie wholly inside the window (`components::card_place`). It
says who they are in the party, and holds their volume for the user and
"Mute for me" (kept per member), the volume and the mute of their music
while they share some (section 5.7), and for a moderator the server mute and
"Move to another room" over the whole width with kick and ban under them in
two equal halves; what
the user may not do is left out and leaves no hole. The card is a layer of the shell and not
a lurq popup: a picture inside a popup was not drawn (lurq 0.61; seen once,
not investigated, to be reported upstream). A reconnect is announced by
a banner under the title bar, and short notices ("Join code copied") stand
under it until the core takes them away; in the fixture a click does.
"Add member" of a role, "Change roles" of a member, "Add" (a role to
override in a channel) and the member whose permission the Channels page
explains open one small dialog that picks from a list (`Picker`): people
are searched and picked with one press, the roles of a member are ticked
and saved. The core fills the rows, so it decides who is on the list and
which rows are locked (a role above the user's own). "Change nickname"
of a member and the pencil next to a party on the Profile page open the
dialog of a name in a party: an empty field goes back to the display
name. The order of roles and of channels changes one place at a time: two
arrows on the row of the role in the editor (a role moves only among the
roles the party made), "Move up" and "Move down" in the menu of a
channel. Not
built yet in the settings of a party: reordering by dragging, the role
preview, and the notification settings of a party. The QR button next to
the link of a new join code shows the link as a QR code for a phone to
scan; the window makes the code from the link itself (`qrcode`, drawn as
rectangles, dark on white whatever the light). A field that shows one of several choices (in Settings:
the devices, the camera and its format, the format of a share, the
sound; in a party: who can join, the default room, the bitrate and
the limit of a room, the defaults of join codes, the role and the lifetime
of a new code; and the lists of the small dialogs and of "Share your
screen") opens its list under itself: one layer of the shell draws
whichever list is open, anchored to its field, and the core supplies the
choices when the list opens (`OpenList`), so a device that was plugged in a
moment ago is on it. "Change picture" opens "Adjust your picture": the
picture is dragged under a round frame and zoomed, the window keeps only
which square is kept (`PictureCrop`), and cutting, scaling and storing the
256 px square is the core's. Not built yet elsewhere: reading the keys of a
new shortcut (the page shows the capture; the keys come from the core),
asking the address typed
into the join dialog (the fixture knows one party),
and popping a stream out or to full screen. "Change" on the Overview page of
a party's settings opens the same dialog for the picture of the party
([13](13-profiles-access-and-hardware-keys.md) section 3.5). "Show recovery phrase" on the
Keys page opens a dialog with the twelve words, "Copy" and "Save as file":
the core hands the words over only after whatever unlock the key needs, and
the window's state holds them only while the dialog is open.

**Moving a member** (the look is in
[the spec](../design/specs/move-members.md)). Whoever may move a member holds
their row, in either panel, with the left button and lets go over another
voice room: over its row, over anybody in it or anywhere in its block. The
user's own row goes the same way and is then the same command as a click on
the room, `JoinRoom`; everybody else is `AdminCommand::MoveMember`. The card
has "Move to another room" with a list of the rooms, which is the way for the
keyboard and sends the same command.

- **One rule.** Who can be held and what each room answers is worked out once
  with the state of the party (`live::project::moves`), by the functions of
  `parties_perm::moves` the server's gate calls
  ([05](05-permissions-and-roles.md) section 7.2), and lies in
  `ShellState::moves`. A row, the light of a room, the list of the card and
  the command itself ask that one answer (`Movable::taken_by`).
- **A hold is no drag of the toolkit** (lurq 0.85). There a press of the left
  button selects text when text that can be selected lies level with it,
  wherever in the window, and then starts no drag: the chat has such text
  beside most rows. So the row of a member who can be held keeps its press
  from the toolkit; the root of the view hears the pointer until it is 4 px
  away (less is a click), and from then on a layer over the view does, so
  that nothing under it does. `view_model::holding` has the state. Escape,
  the right button, a window that loses the keyboard, a pointer that leaves
  the view (nobody would hear that the button went up), a member who leaves,
  goes to another room or can no longer be moved, a lost connection, a
  window that goes to another view, to another party or to the settings of
  this one, a stream that fills the window and a picture that opens at its
  full size end the hold, and what the pointer does until the button is up
  does nothing. A press that became a hold is neither a click nor the first press
  of a double click.
- **Where the pointer is** is heard by the layer that follows it alone
  (`components::member_hold`); a room is told only when its own look changes.
  Within 24 px of its upper and lower edge the list scrolls by itself, faster
  the nearer the edge, and what is under the pointer is asked anew with each
  frame. The wheel scrolls that list too, wherever the pointer is.
- **The grip** lies over the whole row, clear until the pointer is on it. It
  has a hover of its own: what lurq lights by the hover of a group
  (`within_hovered_style`) stays dark inside a glass panel, whose grid takes no
  pointer (`surface::glass`), for lurq 0.85 looks for groups no deeper than an
  element that is not hovered.
- **The window waits for the party.** The row stays where it is and looks
  held until the server says that the member is in the other room; after
  300 ms the room says "Moving". A refusal is a notice with its reason, a
  room that is known to refuse gives the notice without asking the party. A
  move that finds no place in the queue of the driver is over at once
  (`ViewState::not_asked`). Each move has a number, so that an answer that
  comes late settles the move it answers and not the next one of that member.
  A connection that is lost meanwhile gives no notice: its banner says it. At
  most `MAX_MOVING_MEMBERS` are on the way at once.
- **Who is moved** hears and sees the new room as if they had gone there: the
  microphone, the streams they watch and the middle of the window follow the
  session, "Share your screen" and the camera menu close, and a short notice
  says where they are now. The event names nobody who did it, so the notice
  does not either.

In the chat a press of the right button on a message opens its menu:
reply, the two quick reactions and "Add reaction" (any emoji, from the
picker), copy, on a link also "Copy link" and "Open link" for the one under
the pointer or with the keyboard, and for those who may: edit (one's own),
pin and delete (one's own, or any for a moderator; deleting asks first).
The smiley of the composer opens the emoji picker above itself: the emoji
used lately (kept in the client database, 27 at most), the nine groups of
Unicode as pages, and a search by name whose field has the keyboard when
the picker opens. A pick goes into the draft where the caret is and the
picker closes; from the menu of a message it is the reaction. The names
and the groups come from the `emojis` crate (tables, no code that runs).
The picker is the window's and no core knows of it; a snapshot of the
state names it all the same (`ShellState::emoji_picker`), so that whoever
reads the state sees every layer that lies over the window.
The field of the composer has several lines: Enter sends, Shift+Enter
starts a new line, and the field grows to six lines before it scrolls.
The caret is in the field wherever a person would go on typing: after a
message was sent, a mention or an emoji was taken, a file was attached,
"Reply" or "Edit" of the menu, a change of channel, the button down to the
newest message, and when a dialog or a menu closed.
The composer does one thing at a time: it writes a new message, answers
one (a bar above the field names it) or changes one (the draft is its
text; sending saves the change, Escape gives it up). Typing `@` opens a
list of names above the field, over the messages: the members who can
read the channel, the roles that may be mentioned and, for who may,
"everyone"; what is typed behind the sign narrows it, the arrow keys move
its choice, Enter, Tab or a press take a name, and Escape closes it. A
name that was taken stands in the text as `@name` and is a mention; one
that was typed by hand is text. A message that mentions the user is
tinted, and a channel with unread mentions shows their number in place of
its dot. A line under the
messages says who is typing, a row above the first message loads the
older ones, and a message the party did not take says why ("Not sent. You
are writing too fast. You can write again in 4 s.", a timeout, a missing
right, a text the party does not accept) and offers to send it again. The
paperclip and Ctrl+V (Cmd+V on macOS) attach files to the message being
written (up to ten, as the protocol allows; pasting is in section 6.4): each stands above the field with how
far the party has it and a cross, and the message goes out once all of
them arrived; files alone are a message. The card of a file in a message
saves it to this device, shows how far that got, stops it, and asks again
after it broke off. An image is drawn as a picture where its message is,
248 by 140, with its name and size under it. A press on it, or Enter or
Space while it has the keyboard, opens it at its full size (the viewer,
section 6.4); the right button, or the menu key, opens a menu of its own
with "Open" and "Save", where a save that runs is stopped. How far a save
is stands under the picture. The menu of the message is one press beside
it: on the text, the author, the line under the picture or the free space of
the message, or the menu key while the message has the keyboard. The
system's file dialog is the shell's, and moving
the bytes is the core's. The pin and the magnifier of the header open a
panel under themselves: the pinned messages, or a search field with what
it found (Enter searches; the core asks the server, whose search is whole
words). A press on a message of either list closes it and lights the
message in the chat; scrolling to a message that is out of view is not
built. The pointer is an I-beam over all of a text field from which a press
puts the caret into it (`theme::typography::text_input`, `text_area`). The panel is part of the chat and not a popup, for the pictures in
its rows. Not built yet in the chat: dropping files onto the window, and a
list that draws only the rows in view.

#### Text rendering

Text is most of what the client draws, so lurq's text path was benchmarked on
a chat screen (206 texts, about 5,700 glyphs, both renderers) and optimised
upstream ([pull request 108](https://github.com/ivanzaida/lurq/pull/108),
part of lurq 0.61.0). CPU time of one pass, median of nine runs on a
Ryzen 9 7950X:

| Scenario | Before | After |
|---|---|---|
| Resize the width, every frame | 1.67 ms | 0.49 ms |
| Switch to a channel not seen yet | 3.44 ms | 2.05 ms |
| Second frame of a new window | 2.93 ms | 1.60 ms |
| First frame at a new scale factor | 4.67 ms | 1.71 ms |
| Scroll through 10,000 messages (99th percentile) | 3.41 ms | 1.60 ms |
| Idle frame, hover, typing | 0.20 to 0.24 ms | 0.16 to 0.19 ms |
| First frame, fonts prepared with the new `App::warm_text_styles` | 19.7 ms | 2.5 ms |

Draw calls for that screen fell from 210 to 9, and every capture stayed
pixel-identical on both renderers. What it costs: the text caches hold about
twice the memory (1.8 to 3.2 MB for a settled screen). What it did not change
much is this client's own window, where text was already a small part of a
frame: 1.06 to 1.00 ms. The full tables are in lurq's
`docs/src/content/docs/text-chat-optimization.md`.

That work left one regression in 0.61.0: texts over 384 bytes of one length
that differ only between the three samples their hash reads (rows of a log,
two versions of a document) take the cache entry from one another and are
laid out again on every frame. What is drawn is right; a frame with eight
such paragraphs costs 134 µs in place of 19 µs. The fix is
[pull request 121](https://github.com/ivanzaida/lurq/pull/121), not merged
as of 2026-11-13.

The largest costs left, in order: the first use of a font face that was not
prepared (4 to 11 ms on that frame, inside cosmic-text's font matching, so the
client calls `warm_text_styles` for its faces at start-up); about 0.1 ms per
frame of copying each text into the draw list (a public type owns a `String`);
shaping of newly visible text on the UI thread; and the native DX12 renderer
uploading the whole glyph atlas on every change.

lurq keeps every glyph it ever drew in one atlas for the whole application:
a glyph is there once for each size and each quarter of a pixel it was drawn
at, and once more, at twice the size or up to four times, for each view it
moved in as that opened. Nothing leaves the atlas. It is 1024 pixels wide and
gets twice as high when it is full, and lurq asks the card for textures of
8192 at most, so the client 2.0.0-beta.2 ended when the atlas got to 16384
rows. `parties-ui` wraps lurq's renderer (`window/renderer.rs`) for that:

- **What the card holds is bounded.** An atlas of up to 4096 rows is drawn
  from as it is. From a higher one the glyphs of the frame are copied onto a
  sheet of ours (`window/glyph_sheet.rs`), 2048 wide and as high as the frame
  needs, `MAX_SHEET_HEIGHT` = 8192 at most. A sheet that is full begins again
  with the glyphs of the frame, so what is not drawn any more leaves it. A
  frame whose glyphs fill the highest sheet goes without the rest of them.
- **An error of the card ends no window.** lurq answers a validation error of
  wgpu with a panic, which on its render thread ends the program. The wrapper
  catches it, puts it into the log, and says that the renderer is lost; lurq
  then makes another, for every window, as after an update of the driver.
  After `MAX_FAILED_FRAMES` = 5 failures, each less than
  `FAILURE_FORGOTTEN` = 30 s after the one before it, the panic goes on. The
  count is one for the main window and its pop-outs, and a good frame does
  not begin it anew: a pop-out that never draws would otherwise take the
  renderer of the main window every second for good. Whoever asked for a
  picture of a frame that failed is told so.
- **Less goes into the atlas.** lurq knows the content of a popup again by
  its id, and the emoji picker had none. So whatever rendered the chat panel,
  the turn of a page or a message that arrived, played the opening of the
  picker again, with all the emoji of the page at twice their size. A fresh
  client got to 16384 rows by turning each page once at a scale of 2; now the
  same takes 4096 at most, nearly all of it for the one opening.

lurq's own atlas in memory still grows, 4 MiB for each 1024 rows, by what the
user has seen in every size. To bound it lurq has to let go of glyphs.

An emoji of Windows is a pile of coloured outlines, which `swash` puts
together. Its picture began a row above the lowest pixels, so nearly every
emoji lacked its lowest row, and some their right column. The workspace
builds a copy of swash 0.2.10 with that corrected (`vendor/swash`, selected in
the root `Cargo.toml`), and with a second place, where it joins letters of
Hangul (below). It goes with the first release of swash that has both
corrections: the first is
[pull request 153](https://github.com/dfrg/swash/pull/153), open as of
2026-12-24, the second has not been reported yet.

#### Texts that ended or froze the client

lurq lays out every text with cosmic-text: plain and rich text, what is typed
into a field, and what is only measured. In 0.19.0 two kinds of text ended the
program there, and one message was enough to do it to everybody who opened the
channel:

- **A paragraph separator between two directions.** For the rules of the
  directions a paragraph ends at U+2029, U+0085 and U+001C to U+001E as it does
  at a line break. cosmic-text cuts plain text and the text of a field only at
  `\r` and `\n`, and asserted that all the paragraphs of a line run the same way:
  a Hebrew letter, U+2029 and "abc" are two that do not. Where they do, it and
  lurq go through the whole line once for each of them: 64 KB of U+001E kept an
  optimised build busy for 48 s (one run on one computer, 2026-12-25).
- **A row all at the deepest level.** 125 embeddings before a few words put the
  words at level 126, the last there is. When they wrapped, the order of a row
  was worked out from the next odd level, which does not exist.

Two more froze it. A page of 50 messages of 4,000 characters, the default
limit, took 0.2 to 0.3 s for words, but in the same optimised build:

- **What no font has.** Every font of the system, 177 on the computer this was
  measured on, shaped the whole run, and the glyphs that came out of it were
  compared each with each. 57 s for U+0001, 55 s for U+10FFFF, 44 s for
  hieroglyphs of a late block.
- **One cluster without end.** A letter with thousands of accents or joiners is
  one cluster, and each of its glyphs stands for all of it. For the places a
  caret may be at, lurq goes through the cluster once for each glyph. 25 s for
  U+0301, 39 s for joined emoji.

The workspace builds a copy of cosmic-text 0.19.0 with neither
(`vendor/cosmic-text`, selected in the root `Cargo.toml`; its changes are marked
"Changed by Parties"). Where a line takes its text it puts a space in the place
of each separator, one of as many bytes. So a line is one paragraph for
everything that reads it, a separator is drawn as a space, and every place in
the line is the place in the text. The text itself, in the model and in a field,
is not touched: what is copied is what was sent. Rich text was cut at the
separators and counted one byte for each, whatever it had, so a selection behind
one was off; it is cut where plain text is.

A font is asked to shape a text only when its character map may have something
that is still missing. Once a text gets beyond the few fonts that are asked
first, the copy also knows which characters the fonts have together, and for
each 64 characters which fonts have one of them. What no font has is not looked
for: it stays the empty box it was. For the rest it goes straight to the fonts
that may have it. The maps are read in every form that harfrust, which
shapes the text, reads. harfrust also draws characters a font lacks out of
others: a letter with its accent taken apart or joined, a space of another
width, a mirrored bracket, old forms of Hebrew, Thai and Lao. The filter
follows the rules we know of, and where it cannot tell it asks. It goes by what
it knows of the characters, so a font that harfrust would have drawn a cluster
with may be passed over (below).

To join characters it uses `char::compose` of swash, which made an invalid
character of a consonant of Hangul and an old vowel (U+1112 U+119E). That is
undefined behaviour, and the end of a build with debug assertions. Our copy
joins what the Unicode Standard joins; `crates/parties-ui/tests/composing.rs`
holds it to that for every character and every pair that can join.

The glyphs of a cluster of more than 32 characters
(`MAX_WHOLE_CLUSTER_CHARS`) share its characters among them; the longest emoji
have about ten. Only a caret or the end of a selection within such a cluster
comes to stand elsewhere. For the same reason more than 32
vowels AM of Thai or Lao one after another, with or without marks between, stay
clusters of their own: harfrust joined each to all before it, and went through
them for each.

What is drawn stays the same, but for the exceptions below. Each character of
the blocks in use, alone and between a letter and an accent, letters and
syllables of Hangul in all orders, and 340,000 random texts of many scripts gave
the same glyphs, fonts and places as cosmic-text 0.19.0 did, with all fonts of a
Windows computer and with twelve random sixths of them (2026-12-25; the program
that compared them is not in the repository; macOS and Linux were not compared).
The exceptions we know:

- In a chain of more than 32 vowels AM with other marks between, each part takes
  the font that has it, and not all of them one. No text had more empty boxes for
  it.
- With a font that has only a map of Mac Roman, harfrust draws some characters
  beyond U+FFFF as an unrelated letter. Here they stay an empty box.
- Marks that are not in the order of Unicode are followed up to 33 characters in
  a cluster, about as far as harfrust orders them. A letter with more of them may
  be an empty box where a font has the joined letter only.
- Of 25,000 further random texts of mixed scripts two were drawn otherwise. An
  Arabic letter with a vowel sign of Gurmukhi became an empty box where a font
  would have drawn the letter and a dotted circle, without the sign. And a mark of
  Syriac is no longer drawn a second time beside the empty boxes of its cluster,
  from a font that has the mark and not the rest.

What a page of messages takes now is in
[04](04-connection-security.md) section 7.

This is the one home of the rule because it cannot be passed by: lurq draws and
measures nothing but such lines. `crates/parties-ui/tests/hostile_pages.rs`
opens a page of each kind of slow message and compares it with one of words.
It also holds that the time for one long word grows with its length.
`hostile_texts.rs` next to it holds the rest, with separators wherever the chat
shows a text, and with random texts made of what the rules of directions,
graphemes and fonts treat in a way of its own. The copy goes with the first
release of cosmic-text that passes those tests; the faults have not been reported
to its authors yet.

Pictures on the graphics card are drawn through `CardFrames`, pictures in
memory through `StreamingImage` (section 6.4).

Readiness checklist, to pass before the video phase ends:

1. 1080p60 hardware-decoded video in a tile with no copy through system
   memory between decoder and screen, on DX12 and on Metal. Met on DX12
   (2026-12-22, 2160p60, section 6.4). On Metal the path is there: a stream
   of 720 lines at 30 frames went from VideoToolbox to the window without a
   copy on an Apple M5 (2026-12-22, 1.2 ms a picture to decode, 9 to 14 %
   of a core for the client); 1080p60 is to be measured once a Mac can
   share.
2. A chat list of 10,000 messages: virtualised, smooth, with Markdown, emoji,
   selection and copy.
3. The room view at the performance and memory budgets in section 9.
4. A second window (pop-out stream) and popovers on desktop.
5. iOS: the custom shell with touch, text input, keyboard avoidance and safe
   areas, passing App Store validation.
6. A screen reader can read the channel list and operate the main controls
   on Windows and macOS.

Because of principle 6 in [02](02-target-architecture.md), the toolkit is
visible only to `parties-ui` and the shells.

### 6.2 Structure

| Concept today | In the new UI |
|---|---|
| `LobbyModel`, `ChatModel`, `ServerListModel`, … with `Prop<T>` | View models that map core state changes to toolkit models; no business logic |
| `DocumentRouter` routes and settings sections | A navigation state machine in `parties-ui`, same routes plus server settings |
| `theme.rcss` tokens | lurq's theme, extended with application-defined palette, radius, spacing and shadow entries, defined in one module |
| `typography.rcss` semantic roles | lurq typography roles, with application-defined entries for the roles it lacks (`heading-page`, `micro`, `symbol`). Components may not set font properties directly; a check in `xtask` enforces it, as `ui_stylesheet_test` does today |
| `desktop.rcss` / `mobile.rcss` | Two layout shells over shared components |
| Custom elements: video frame, level meter, diagnostics graph, gradient circle, selectable text | Custom components; video and graphs render through `wgpu` |
| Designer with fixtures and screenshots | Fixtures built from recorded core state, lurq's screenshot capture for regression images in CI, and its DevTools and MCP server for inspection |

**Two roots, one model.** `parties-ui` has two root components: `Shell`, the
three panels of the desktop, and `PhoneShell` (`components/phone/`), one page
at a time over four tabs. Both take the same `ShellModel`, so a phone has the
state, the commands and the rules of the layers of the desktop; the root is
chosen by the shell that opens the window (`StartOptions::form`), and with it
the sizes of its texts. A phone's window opens no other for a popped-out
stream, and tells its host of a "back" by a key that found nothing to go back
to (`StartOptions::on_back`). What only a phone has, the
chosen tab and the pages of each, is view state of its root. One module,
`phone/places.rs`, says which view of the state every page is, in both
directions; no page sends `ShowView`, `ShowRoom`, `ShowChat` or `ShowLists`
on its own. What a phone draws is in `docs/design/specs/phone-frame.md`. The example
`phone_shell` opens it on fixture data and takes its pictures.

The pages by which somebody gets into the application and into a party,
and the one a picture is adjusted on, have the window of a phone for
themselves (`docs/design/specs/phone-people-and-you.md`). They are no pages
of a tab: `phone/whole.rs` reads from the state which of them is asked for,
as the desktop reads its dialogs from it. Two rules hold there for safety. A
key that changed is trusted only where a join code names it, by a button
that is not drawn anywhere else, and the core refuses `TrustParty` for every
other changed key. A recovery phrase is in the state only while its step is,
and what is typed for one in a signal that is emptied when the step is left.
They come and go at any moment, with a late answer or a link, and their
buttons stand where others stood: what took the place of another hears no
tap for the first 400 ms (`phone/just_came.rs`). The same holds of a page
that opened over the one with the row that leads to it, of a sheet from the
moment it is brought up, and of the page a sheet was put away from. A page
is scrolled in that time as at any other, where the toolkit lets it.

Three rules around them hold for every window, and are kept in the core
(`live/route/trust.rs`, `live/route/join.rs`), not by the pages:

- **"Trust" names a key.** `TrustParty` carries the key the user was shown.
  The state may have another question by the time the press arrives, and the
  engine another prompt even before that: the core takes the press only for
  the key it asks about, and the driver answers only the prompt with those
  words (`live/driver/trust.rs`). A press for another key does nothing.
- **A join has a number** (`JoinAttempts`). Its outcome carries it, and an
  answer to a join that was given up is dropped. The connect itself is not
  ended: a party that lets the user in all the same is connected and in the
  list. A question about a party of the list, and its answer, touch no join.
- **What is secret is printed by nobody.** A recovery phrase and a join code
  are `Secret<_>` in the state, the effects and the outcomes: their `Debug`
  says that there is one. A PIN is in no state, and the effect that takes it
  to the key hides it as well. The MCP tool `app_state` prints the state
  that way. What it adds of the system is not hidden: `system.clipboard` is
  what was copied last, whole, so after "Copy" the code or the phrase is in
  it. The end-to-end scenarios read it there; the tool is there only in a
  client that was started for trials.

The voice room of a phone, with its streams and a stream that fills the
phone, is in `docs/design/specs/phone-room.md`. It draws the same state as
the room of the desktop: the picture of a stream has one home,
`components/stream_picture.rs`, and whether it fills the window is
`StreamView::fullscreen` on both. That a phone was turned is read off the
size of its window (`phone/turning.rs`), and changes that state by the
command the button sends.

The page is that of the room ahead as soon as there is one: `room_shown`
(`phone/own_room.rs`) says which room it is about, and `OwnRoom::is_ahead`
that nothing of it is heard or watched yet. What the strip, the head of a
channel and the line over the controls say of the way, and of a user nobody
hears, comes from one place (`phone/voice_notice.rs`).

The chat of a phone, `phone/chat/`, is in `docs/design/specs/phone-chat.md`.
What a message says of itself and how a mention is followed have one home
for both roots, `components/message_facts.rs` and `components/mentions.rs`.
Two fields of `Chat` tell what an empty list of messages cannot: `loading`,
that the first page is not there, and `may_write`, that the user has the
right to send in the channel as far as the mirrored roles say. The party
decides when the message arrives. A third, `has_newer`, says that the
messages are an older part of the chat, which gets nothing that comes: the
phone offers the way to the newest while it is set.

A phone gets the files somebody chose for a message one after another, and one
that is only in a cloud first from there, so between the choice and the rows
of the files may be minutes. `Chat::files_coming` says so. The shell answers
`ChooseFiles` with the files when it has them all, as a dialog of a computer
does, and calls the function it was given with the question as soon as the
user has chosen: with that call `driver/files.rs` puts the chat into
`ViewState::files_coming`, and with the end of the question, whatever that is
(files, none, a shell that panicked), it takes it out again, after the files
have their rows. A shell that says nothing, as that of a computer, changes
nothing. On both phones the call comes from one place, `Choices::ask` in
`parties-phone`: with an answer that holds something, or before it where the
system tells of the choice earlier. The chat is kept with its session: the
files of a chat that is gone go nowhere else. Until the question is over
nothing more is attached in any chat, because the phone has one question at a
time; messages are sent meanwhile.

A picture of a message at its full size is the viewer of the state on both
roots. The phone has a layout of its own for it (`phone/viewer.rs`,
`docs/design/specs/phone-picture-viewer.md`), as a layer over the page of the
channel, and turns the pictures of a message as pages. For the pages beside
the one that is looked at `PictureViewer::pages` has the small copy and the
stated size of each picture; the desktop does not read it. A page a finger
turned becomes one `StepPicture`, and a step the state took turns the page
(`phone/viewer/steps.rs`): the state decides which picture is looked at.
Whenever nothing moves and no step is unanswered, the page in the window is
the picture of the state. A step without an answer is given up after two
seconds. The pages are a list of their own (`phone/viewer/strip.rs`) and not
the toolkit's `Pager`, which loses a page it is given while a finger's throw
still glides. The toolkit also begins the next gesture where a list was going
when a finger stopped it. Where that may be another page than the one that is
seen, a new list takes the place of the old one.
What the two viewers share is in `components/picture_viewing.rs`.

The members of a party, the sheet of one, and the user's own pages
(`phone/members.rs`, `phone/member.rs`, `phone/you/`) are in
`docs/design/specs/phone-people-and-you.md`. Which members a search finds and
how they are grouped, the name of a role, who may do what and the ranges of
the sliders are those of the desktop. A page of the user is a page of the tab
"You" (`phone/own_pages.rs`), and `places.rs` says which page of the settings
it is told to the state as. That is what the microphone hangs on: the level
runs only while the state shows the page "Voice and audio" in a window that is
seen, and a test ends with the level, whichever way the page went
(`meter_in_view`, `live/project`). A page of the whole window over it counts
as leaving it. The state is told the page before the view, or it would have
the page of last time for a moment. The host of the window says whether it is
seen: a phone application calls `LiveCore::set_shown(false)` when it goes to
the background and `set_shown(true)` when it comes back.

Every layer the state can have is one "back" goes through, so the phone must
draw it or give it up. It draws the card of a member only over the party and
the recovery phrase only over "Keys" with no page of the whole window over
it; any other card or dialog about a key it cancels as soon as the state has
it (`phone/navigation.rs`).

A list that scrolls keeps the row in view where it is while rows before it
come and go (`phone/held_rows.rs`): it looks for the first row in view that is
still there and still between its neighbours, and moves by what it moved.

A chat is read by being on show, with its end in view ("Read is 'the
end is on show'", below), so the state has to know when it is on show. On
the desktop the chat is beside the lists whenever the middle of the party
is not a room. A phone shows one page: `CenterView::Lists` (`ShowLists`)
says that no channel is in front, and then nothing that arrives is marked
read and no picture of the chat is fetched. Once a window said so, `Lists`
is also what takes the place of a room that was left and what another party
comes to the front with, so that no chat is on show before the phone could
say otherwise. The desktop never sends it. A phone does not say where the
end of its list is (`Command::ChatEndInView`), so for the state it is always
in view: what comes while the user reads further up is read there too.

Some of what the desktop has a phone does not have yet, and nothing on it
offers it: links in messages to press (`LiveOptions::open_link` is not given,
and an address is text), pasted pictures and files, moving a member to another
room, the count of messages below the end of the list, the interface sounds,
the notification that the user's own share falls behind, and crash reports,
which no phone client starts. The settings of a phone have no switch for any
of them: its page "Notifications" has the three about others (section 7).

A text field takes its style from the theme of the application it is drawn
in (`typography::text_input` and `text_area`), like every other text, so
that a phone writes at the sizes of a phone.

What the platform under the window can do is no part of the state. Whether a
copied text reaches a clipboard is `ShellModel::copies_texts`: the live core
sets it once, from whether the shell gave it one (`LiveOptions::clipboard`),
and a view asks nothing else before it offers what is of use only once
copied. `ShellModel::picks_files` says the same of a way to choose a file
(`LiveOptions::files`), and `ShellModel::notifies` of notifications of the
system (`LiveOptions::notifies`). The three are the `Abilities` of
`view_model/platform.rs`. Only the phone asks for the last two: every
desktop has both.

Cut, copy and paste in a field are lurq's, on the clipboard of the
system; where lurq has none, as on Android, the shell hands the window one
(`StartOptions::clipboard`).

Whether the window shows a secret now, a recovery phrase or a join code, is
one question to the model, `ShellModel::secret_on_show`. A phone keeps
pictures of the window from being taken by its answer
([20](20-android-client.md) section 4).

The typography contract in `AGENTS.md` (semantic roles, two font families,
Inter as primary) carries over unchanged in intent.

The fonts are built into the client (D-46): Inter for titles and text,
Geist Mono for codes and fingerprints. Their files are in
`crates/parties-ui/fonts/`, each with its licence, and
`theme::typography` is the only module that knows them: it gives them to
lurq once per application and points the family aliases of the roles, the
generic families and the family of a text without a role at them. A text
is as wide on Windows as on macOS and Linux, so a layout that is measured
on one of them holds on the others.

The families in the two files are renamed to "Parties Inter" and "Parties
Geist Mono". The text engine finds a font by its family among those of the
system too, which are loaded first, so on a computer with an Inter of its
own the interface would be drawn in that one. `fonts/rename.py` changes the
names and nothing else, and is how a newer release of a font is taken.

Both are variable fonts: one file has every weight of the type scale.
Inter covers Latin with its accents, Cyrillic and Greek. Geist Mono has no
Greek, and nothing that is drawn in it is written in Greek. A script the
family lacks (Chinese, Japanese, Korean) and emoji fall back to the
system's face for it.

A number that changes where it stands (the latency, the percent of a
slider, a time that runs down) is drawn with the figures of Inter that are
all of one width, its feature `tnum`: `typography::figures` puts it on a
line, and nothing else asks a font for a feature. The place of the latency
holds three figures, so the mark beside it stands still between 9 and
120 ms. Geist Mono is not used for these: it is for codes.
`tests/figures.rs` measures that lurq applies the feature.

`tests/typography.rs` measures every role in Latin and in Cyrillic
against the widths of the letters in the two files, at each of the four
weights, and does so again with other fonts loaded first under the names
"Inter" and "Geist Mono". It measures Greek and accented Latin against
Latin, and checks that a script the family lacks is still drawn.

### 6.3 New for a public product

- **Accessibility:** the keyboard reaches everything the mouse does, every
  control has a name, the contrast of the tokens is held by a test, and
  motion can be reduced (section 6.7). A screen reader is not served yet.
- **Localisation:** every text is a message in `l10n/` (Fluent), with English
  as the only language so far ([16](16-translation.md) is for translators,
  D-40 has the reasons). `parties-l10n` reads the messages, and
  `parties-l10n-build` makes a function of each when a program is built, so
  a wrong id or a missing argument does not compile. A text without
  arguments is formatted once per language and handed out as a constant; one
  with arguments is formatted where the state of the window is made or a
  view is rendered, never in an unchanged frame. Measured on the chat window
  (1440 x 900, release, 12 runs each): an unchanged frame takes 95.7 µs in
  the median against 95.2 before, one in which every view is rendered again
  1037 µs against 1030. The client grew by 1.0 MB (2 %), the installer by
  0.3 MB to 0.8 MB. The language changes while the program runs: the next
  pass renders every view again; a notice already on the screen stays as it
  was written, and a dialog that asks for something closes.
- **Onboarding:** identity creation that explains the recovery phrase, and
  joining with a join code or link as the primary path.

### 6.4 How the window is fed

`parties-ui` has the seam (section 6.2): the window's state as plain
data (`ShellState`), the user's intent as `Command`s, and a view model that
holds the state as signals. The module `live` of the same crate (feature
`live`, on by default) is what stands between that seam and the engine. It
has four parts, three of them pure:

| Part | What it is |
|---|---|
| View state | What only the window knows and no server does: the party in front (the engine holds several sessions, the window shows one), the page, open menus and dialogs, drafts, filters, notices. Plain data. It also keeps the pages the bulk requests of the party settings brought, since nothing else holds them |
| Projection | A function from the rows of the client database, the state of every session, the audio of the engine and the view state to a `ShellState`. No I/O, the time is an argument, every list has one order that does not depend on the order rows arrived in |
| Routing | A function from the view state and a command to a changed view state and a list of effects (a request, a bulk request, a connect, the answer to a trust prompt, a write to the client database, a setting of the engine's audio). What a list offers and what a dialog that picks people or roles lists is decided here too, from the same sources. The outcome of an effect comes back through a second function that changes the view state: a dialog opens, a notice says why a request was refused |
| Driver | The only part that waits. It owns the engine, runs the effects, follows the engine's list of sessions, the snapshot of each session and the engine's audio, and gives the view model a new projection |

- **Turns.** A command, an outcome, a change of the sessions: each is one
  turn under one lock, without waiting for anything, so turns are one after
  the other whichever thread they come from. Several changes of the engine
  that arrive before a turn ran are one turn, which reads the latest state.
- **Snapshots, not row changes.** The driver follows each session's snapshot
  (latest wins) and projects whole lists; the view model compares each slice
  with what it holds and notifies only what changed. The row-level change
  stream of the engine is for a list that is virtualised, which the chat
  is not yet; the driver reads it only for what is not state, such as the
  news that a profile picture arrived.
- **Threads.** A lurq signal may be written from any thread, and a write off
  the event loop's thread wakes the loop by itself, so the driver applies
  the state on a runtime thread. The toolkit writes some signals itself, on
  the window's thread and without a command: the text of an input, a slider,
  a popup that a press outside closes. A turn takes what the toolkit changed
  before it projects, and a turn off the window's thread writes such a
  signal only where it changed it on purpose (`ShellModel::apply_over`), so
  what the user types while the driver works is never written over. A host
  that wants every write on its own thread lets the driver wake it and
  applies there instead.
- **Bounds.** The queue of effects and the number of effects that run at
  once are bounded; a command that cannot queue its effects says so in a
  notice. Writes to the client database and what is set of the engine's
  audio run in the order they were asked for.
- **Audio.** The Voice and audio page shows the engine's audio. The input
  mode, the sensitivity, noise suppression, echo cancellation, automatic
  gain, the output volume and the two devices are set of the engine, which
  keeps them between runs: the window does not write them a second time.
  The lists of devices offer what the engine lists, read again each time
  a list opens; a choice is the engine's device at once, in a call too,
  and a chosen device that is gone is said in a notice when the engine
  has fallen back to the default. How loud a member is, and whether they
  are muted for the user alone, is set of the engine as well, and the
  engine keeps it for the member of that party. What the window set is
  shown at once; while the effect that tells the engine is
  still queued, a turn takes from the engine only what the engine alone
  knows (the devices, what went wrong), and the turn after the last such
  effect takes the engine's word for everything again. The engine listens
  to the microphone for the input meter only while the page with the meter
  is in view.
- **The two tests.** "Test microphone" turns the engine's microphone test
  on (section 4) and reads "Stop test" while it is on, with "You hear
  your microphone. Use headphones." beside it; the test ends with
  a second press and when the Voice and audio page leaves the view. "Test
  output" plays the engine's test sound once and reads "Playing" while the
  engine says that it plays. Neither is offered a reason to stop for a
  call: the test takes nothing from what a room hears.
- **The level.** The level of the microphone comes up to twenty times a
  second. It does not take a turn and nothing is projected for it: the
  task that follows the engine's levels writes the one number into the one
  slice of the view model that holds it (`ShellModel::set_input_level`),
  and only while the meter is in view. A whole projection carries the
  number that path brought last.
- **Words.** One function turns an error of a request, and one an error of a
  connect, into the sentence a notice or a dialog shows. Text of a server is
  shown as a name where it is one and is never part of such a sentence.
- **One chat is open.** The window shows the text channel selected in the
  party in front, and that chat is the one the engine has open: a task of
  the driver closes the chat that was on show and opens the one that is,
  always the latest wish. A closed chat costs nothing, but for one that
  still has a message of the user, and its unread marker
  stays current. A message that fails in a channel that was left is said in
  the notice while its party is in front, and is a row when the user
  comes back. A draft belongs to its channel: the text, the answer and
  the mentions of a chat that was left are kept for it while the client
  runs (at most 64 chats), and a chat whose draft has files is not closed,
  so that the engine keeps them, up to the eight chats it keeps open. The rows of the panel are projected whole from the
  engine's window of the chat, which is bounded; the row-level changes of
  the engine are not used for it, because the panel is not virtualised.
- **Where the list of messages is** (`components::chat_scroll`). It
  follows the newest message only while the end of the chat is in view, or
  at most 24 px under the edge: when one comes, when a row grows, when the
  composer grows and when somebody types. Further up it moves nothing the
  user reads: after every layout it looks where the first message in view
  went and scrolls by as much in the same frame, whether older messages
  came in above, rows left at the top of the engine's window, or a message
  was edited or deleted. A message sent from this window, a press on the
  channel that is on show and the button below go to the end from anywhere
  (`ChatEnd::returns`), and a chat opens there.
- **The button to the newest message** (`components::to_newest`) hangs over
  the lower right corner of the messages. It is there when something came
  that the user has not seen, when they are at least one height of the list
  above the end, and always when the engine's window of the chat does not
  reach the newest message (`Chat::has_newer`); once there it stays until
  the end is in view. It counts the messages of others since the end was
  last in view (`Unseen`, up to 99): not the user's own, not the notices of
  the party, not what was deleted meanwhile. Where the window does not reach
  them, nobody has counted them, and the button has a dot, unless the
  newest is the user's own, written on another device. A press
  (`Command::ShowNewestMessages`) goes to the end and gives the keyboard to
  the composer. Newest messages the window lacks are fetched first, and the
  list stays where it is until they are there; if they do not come, a notice
  says so and the button stays. The wheel over the button turns the
  messages under it.
- **Read is "the end is on show".** A chat is read up to its newest message
  while the window is on it, somebody looks at the window (the shell says
  so), the engine's window of the chat reaches the newest message, and the
  end of the list is in view. The panel says when the end comes into view
  and when it leaves it (`Command::ChatEndInView`), and never else. What
  comes while the user reads further up is not read: the channel keeps its
  marker and the number of its mentions until the end is in view. The "new
  messages" rule lies under the message the user had read when the chat
  came into view, until they write or leave; when something comes that they
  do not see, it goes under the last message they read. A window of a chat
  that was paged far back, or moved to an old message, returns to the newest
  messages when the user sends, presses the channel again or presses the
  button to the newest message.
- **What was not delivered** is a row, and its reason is a notice once,
  when the row fails. A message the engine did not take at all (slow mode,
  a text that is too long) goes back to the composer.
- **Typing** costs no turn: an effect of the toolkit reads the composer's
  text and wakes the task that keeps the chat open, at most every three
  seconds.
- **Links in messages** (`components::message_text`). Every address with
  `http://` or `https://` in the text of a message is a link: in the tint of
  the accent, underlined under the pointer and with the keyboard, which
  reaches it as it reaches the reactions and the files. A click or Enter
  opens it in the browser of the system. The text always shows the whole
  address, nothing is a link that only looks like one (`example.org`), and
  nothing is asked of the address before the click: there are no previews.
  Which part of a text is an address is one function
  (`parties_proto::links`), for every client; it finds 16 in one message at
  most, and what comes after them stays text. The bound is for a flood: when
  the colours change, 100 of the longest messages take 105 to 137 ms with 16
  links in each, 275 ms with 64 and 8 ms with none (on one machine,
  optimized). Opening is the command `OpenLink`, which looks at the address
  again and sends nothing but one whole address to the browser
  ([04](04-connection-security.md) section 7, which also says which lines
  have no links). A message without a link is drawn as any paragraph is. One
  with links is lurq's styled text, drawn without its editor and given as
  text with ranges, never as Markdown: it is selected, copied and wrapped as
  one text, and built when its message or the colours change, not in a
  frame. Line breaks at the end of a message are drawn in neither. Topics,
  descriptions, names and the list of pinned messages show addresses as
  text.
- **Pasting into the chat** (`model::paste`). The clipboard often holds one
  thing in several forms, and one rule says what a paste is. Files that were
  copied in a file manager are attached, whatever lies beside them. A picture
  is attached when there is no text with it, or when the text only says
  where the picture is: the address of an image, or the markup of one, as a
  browser puts beside a picture it copied. An address is that of an image when
  its path, without the query and the fragment, ends in the name of one
  (`.png`, `.jpg` and the others `FileKind` knows), or when it is the image
  itself (`data:image/`). Everything else is text and goes where the caret is:
  a copy out of a document or a table has a picture of itself beside its text,
  and the text is what was meant, also when it is the one link of a cell. The
  toolkit does not say what HTML the clipboard holds, so the markup is looked
  for in the text.
  A paste into the composer attaches, and so does one while the chat is in
  view and no text field has the keyboard, which gives it to the composer.
  Another field keeps its paste, and under a dialog, the viewer, a menu or
  the emoji picker nothing is pasted into the chat.
  What is attached goes the way of the paperclip: the same uploads, chips,
  bounds and notices, and nothing is sent before Enter. Of what was chosen
  or pasted the files that fit are attached, and each reason why others were
  not is said once: a folder, more than ten, a file the party does not take.
  From the paste, or the choice in the dialog, until it is an upload, the
  window holds a row for it (`ViewState::attaching`): a chip like that of an
  upload, which can be taken off, and which holds the message back, so that
  Enter right after a paste does not send the text without it. The row ends
  when the driver says what became of it, which it does on every way out;
  when its chip is taken off; when the connection is lost; and when the window
  leaves the chat or the party. What lost its row is not attached any more,
  and unless the user took it off, a notice says so.
  A path is another program's choice, and only files are read. A folder, a
  socket, a FIFO and a device are refused by what the disk says they are; on
  Windows a path into the devices (`\\.\COM1`, `NUL`, `\\?\pipe\…`,
  `\\server\pipe\…`) is refused before anything is asked, for a pipe says
  there that it is a file and a read of it never ends. A path that is not there
  or not to be read by the user is left to the upload, which says which. One
  the disk can say nothing about, as on a share that dropped out, is refused
  as a file that could not be read.
  Who may not attach files in the channel is told so before anything is
  asked for or encoded, by a preview of the rights; what the party refuses
  all the same is said as for the paperclip.
  A picture that is no file becomes a PNG named by when it was pasted
  (`Screenshot 2026-12-23 at 23.41.07.png`). It is made off the thread of
  the window and uploaded out of memory: no temporary file is written, so
  none can stay behind. The pixels are another program's: at most 16384 a
  side and 128 MiB together (`MAX_PASTED_PICTURE_SIDE`,
  `MAX_PASTED_PICTURE_BYTES`), and at most three pictures are made files at
  once (`MAX_PICTURES_PASTING`); one more is refused. The toolkit has
  read the picture into memory, on the thread of the window, before these
  bounds are asked: it offers no size to look at first.
  The clipboard is read by the toolkit alone. On Windows a picture is the
  "PNG" another program put there, or else the bitmap (`CF_DIBV5`), and files
  are `CF_HDROP`; on macOS a picture is read as TIFF only, and files as their
  addresses; on Linux a picture is `image/png`, read through X11, which under
  Wayland is XWayland. Read in the code of the toolkit; not tried with the
  real clipboard of any of them.
  On macOS the "Paste" of the menu bar pastes into what has the keyboard, and
  a key that stands beside a menu entry never reaches the window. The entry
  therefore has no key beside it (`window/menu.rs`), and Cmd+V comes to the
  window as a key. Not tried on a Mac.
- **Files and dialogs.** The paths of files to attach, of the picture to
  choose and of where to save a download come from a hook the shell gives,
  called on a thread that may block; without it those commands do nothing.
  No path is ever made from the name a file has in a party.
- **Pictures.** The driver asks the engine for the pictures of the members
  each session mirrors and carries what it got with the sources; the
  projection never asks and never waits, and a picture that arrives later
  starts a turn. The user's own picture is cut out of the file they chose,
  scaled to 256 by 256 and encoded with the image codecs the window draws
  with already: JPEG, or PNG when the picture has transparency and fits.
- **The join dialog has one field** (owner's decision of 2026-12-16,
  [12](12-decisions.md) D-34): a join code, or the link that spells the
  same. It is the only field of the window a code is pasted into: Home's
  "Add a party" has a button, "Join with a code", that opens the dialog
  empty with the caret in the field, and a link from outside (the command
  line, a second instance) opens it with the link in the field. There is
  no way to add a party by its address. What the text holds
  is read from the text alone, at every keystroke, and shown before
  anything is sent: where the code leads, that a server with another key
  is refused, whether the code admits, or what is wrong with it (a typing
  mistake is told by the check of the code). The code names the key the
  server must present, so no key is shown to compare: a server with
  another key is refused before anything was sent, and the dialog says
  that it was the key. A code that names another key than the pin of a
  saved party at its address asks whether to trust the new key (C-7). The
  field is emptied when the dialog closes, and
  the code is kept in no state after that.
- **Mentions.** The text of the composer shows names; what goes out holds
  the places the protocol writes ([03](03-protocol-v2.md) section 5.6) and
  lists who is named. The window remembers who each name taken from the
  list is, and turns the names that still stand in the text into places
  when the message is sent; a name typed by hand stays text. The list is
  made from what the session mirrors, with no request: the members whose
  roles let them read the channel, the user aside, found by either of
  their names whatever the case (the rule of the member search, which
  does not fold marks: "e" does not find "é"); the roles anybody may
  mention; and for who holds `MentionEveryone` in the channel every role
  and "everyone". Eight rows, fifty names a message. The composer tells
  the core which mention is being written only when that changed, so
  typing that is no mention takes no turn. The count of unread mentions
  of a channel and whether a message names the user are the engine's.
- **The pictures of images.** An image of the chat on show is fetched by
  itself and drawn as a picture: a file the party calls a PNG, a JPEG, a
  GIF or a WebP, of at most 8 MiB, among the newest 48 images of the chat.
  Only a file that a delivered message names is fetched: the party hands
  out no other. An image in a message on its way is the empty frame until
  the message is delivered, or the picture when the window has it; in a
  message that was not sent it is a file card, which offers no picture,
  unless a delivered message shows the same file as a picture.
  The engine fetches the file (section 2); the window reads from its bytes
  what it is, decodes it off its own thread with the bounds 8192 pixels a
  side and 128 MiB of pixels, one file at a time, turns it as its EXIF
  says, cuts the middle to the shape of the frame and keeps a copy of at
  most 496 by 280 pixels and 256 KiB. The window is given the copy, never
  the file; it holds 96 copies, 24 MiB at most, and drops the ones that
  were on show longest ago. Anything else is a file card: a file that is
  no picture whatever it is called, one beyond a bound, one that failed to
  decode. An animation is its first picture. Seen in the window on
  2026-11-16, with the mentions: the list over the composer, a name
  taken from it, the tint and the count of one at the other member, and
  a PNG attached through the system's dialog drawn as a picture there.
  Two things that run showed to be wrong are put right, and were not
  seen in a window since. A message that is only its files has no row
  for a text: its first file stands where the text would. And the chip
  of an attached file in the composer has the sign of what the file is,
  by the one rule the file card of a message follows too (the ending of
  the name, and before it what the party found in the file, where that
  is known); the chip of an image shows a small copy of the picture,
  made from the file on this device within the bounds above.
  A long file name ran out of its card, of the line under a picture
  and of its chip. Put right, and not seen in a window since: the
  toolkit cuts it in its middle, with an ellipsis, to the width its
  place has left (`TextOverflow::ElipsisMiddle`), so that its ending
  stays (`a-very-long-nam…ture.png`). The size of the file and what
  became of it stand beside the name and do not give way to it. The
  toolkit cuts by halves and knows nothing of an extension. So the line
  under a picture, the narrowest place, is measured
  (`components/picture_caption.rs`): where the detail leaves a name too
  little to keep its extension, the detail goes on a line of its own
  under the name. A pointer that rests on
  a name that was cut for half a second is told all of it in a tooltip
  (`components/file_name.rs`).
  The chips go on in rows, and beyond three rows they scroll inside the
  composer: ten files leave the messages room in the smallest window. A file
  that comes to them is scrolled into view. The crosses are one stop of Tab;
  the arrows go from one to the next.
  Open, read in the same components and not put right: a picture smaller
  than its frame is stretched to fill it; "Copy text" on a message
  without text copies nothing and says it did; the send button looks
  inert while a file uploads and still sends; an answer to a deleted
  message draws an empty picture and name; the emoji button did
  nothing (it opens the picker since 2026-12-20); messages of one author
  in a row are not grouped; and the
  Appearance page now fits the design height by 8 pixels, while a
  settings page that scrolls loses presses in a band of its right
  column in the headless tree (not tried in a window).
- **The viewer of a picture** (`components::picture_viewer`; the look is in
  [the spec](../design/specs/chat-picture-viewer.md)) shows an image of a
  message as large as the window lets it, never cut and never larger than
  its own pixels: one pixel of the picture is at most one of the screen,
  whatever the screen is scaled to. The arrows go through the images of the
  same message and stop at its ends. It is a layer over the view, under the
  notices and the dialogs. The scrim of the dialogs lies behind the title
  bar, which stays bright and keeps its presses. The cross, a press beside
  the picture and Escape close it, and the keyboard is on the picture of the
  message again. It closes by itself when the message is deleted, when the
  message was not sent and so shows a file card again, and when the window
  turns to something else. A picture of a message that was not sent is
  fetched and saved as the same file of a message that was, when there is
  one. The chat behind the viewer is drawn as it is without it: a file that
  is no picture after all stays a file card there, and is counted by the
  viewer, which says that it cannot be shown.
  A lost connection does not close it. The small copy stays, the engine
  keeps the file among those it is to fetch and fetches it from its
  beginning on the next connection; if it is not to be had then, the viewer
  says so and offers to try again. Once the session is over (the user left,
  was removed or gave up connecting) the window goes Home and the viewer
  closes with the chat.
  It also closes when so much was written during the loss (about a hundred
  messages) that the chat starts anew and its message is no longer held.
  The engine fetches the file into memory as it does for the small copy, so
  the two share one fetch and its bound: 8 MiB a file (`MAX_INLINE_LEN`). A
  longer image is a file card and has no viewer: it is saved. A file that
  states more than 8192 pixels a side, or more than 128 MiB of pixels as it
  has them (`MAX_PREVIEW_SIDE`, `MAX_PREVIEW_DECODE_BYTES`), is not decoded:
  it "cannot be shown here". What the viewer keeps is bounded apart from
  that, because it takes four bytes a pixel whatever the file took, and its
  smaller copies with it: 128 MiB together (`MAX_FULL_PICTURE_BYTES`), a
  photograph of 25 megapixels. A larger one is shown from its half, or from
  half of that, and saving gives the file as it is.
  While it is made it takes more, for a moment: the pixels of the file and
  their copy in four bytes are both there, up to 214 MiB, and a photograph
  that is turned as its EXIF says is there twice, up to 256 MiB. What a
  decoder takes for itself comes on top; it is told the bound of 128 MiB,
  and how well each of them keeps to it was not measured. The small copies
  of the messages and those of files being attached are decoded by two
  other tasks, each one file at a time and within the same bounds of
  decoding, and all three may be at it at once. These numbers follow from
  the bounds and are not measured.
  Until the file is there the small copy stands in its
  place, and after 200 ms a card says how much has arrived. A picture that
  did not come says so and offers to try again; a file that is no picture
  the window can decode offers to be saved.
  There is one full picture at a time. It is decoded off the window's
  thread and given to the window beside its state, with copies at half its
  size, at half of that and so on: the toolkit draws from the nearest pixels
  of a picture, so the copy next above what is drawn is taken. All of it is
  dropped when the viewer closes or turns to another picture.
- **What fetching by itself gives away.** The party sees which images a
  member's window fetched, and when: that the chat was on show. It knows
  already that the member receives the messages. Nothing is fetched for a
  chat that is not what the window draws, nor in a window that is in the
  tray or minimised, nor for a message the party does not have; each file
  is fetched once. "Show images in chat"
  turns it off: a switch in the card "Chat" of the Appearance page, a
  row of the client database (`appearance.show_chat_images`), on in a
  new client. Off, an image is a file card with "Show image" beside its
  size; a press fetches that one file and draws it where the card was,
  and what was asked for so is remembered while the client runs (48
  images) and no longer. The switch works at once on the chat on show,
  both ways. The engine is not told of it: it fetches a file when it is
  asked for, and the window stops asking.
- **What keeping pictures on disk gives away, and to whom.** To a party,
  less than before: a file is fetched once for all runs of the client, not
  once a run, so the party no longer sees every time the chat came on
  show, and never sees it again for a picture that is kept (section 2).
  To somebody who can read the disk of the user: the files are sealed
  with a key each party gives its members at sign-in and the client
  never writes down (section 2). Such a reader learns how many files
  the folder of each party holds, how long each picture is (a file is 28
  bytes longer than its content), and within a day when each was last
  shown; and nothing of what they show. The name of a file is a keyed
  hash, so a reader who has a file of their own cannot tell whether the
  user was shown it. The name of a folder follows from the identity key
  of its party, which is public: a reader who knows that key can tell
  that the user kept pictures of that party, which the client database
  beside it, which is not encrypted, says anyway. No text of a chat is
  kept. With "Show images in chat" off only the images the user asked
  to see are fetched, and so kept.
- **What the sealing protects against, and what it does not.** It
  protects against reading the disk afterwards and against the standard
  client. A client changed to keep the key or the pictures while it was
  a member is not stopped by anything.
  - *Afterwards* is whenever no session of the party is signed in: the
    client does not run, or the user is no member any more. The key is
    then in no place on the computer, and a copy of the folder (a
    backup, an image of the disk, the disk itself) is opened by nobody
    who is not given the key by the party, which gives it to its members
    only.
  - *The standard client*, when its user is kicked or banned or leaves,
    removes the folder of that party at once and forgets the key
    (section 2).
  - *Not stopped:* a member whose client was changed keeps the key, or
    the pictures as they are, for as long as they like. The key is the
    same for every member and is never changed, also not after a ban,
    so whoever kept it opens any copy of any member's folder of that
    party that comes into their hands, files written after they were
    removed included. Whoever runs the server has the key. And while a
    session is signed in the key is in the memory of the client, and
    whoever can read that memory has it. The pictures a party shows its
    members are theirs to see; nothing takes back what was shown.
- **The Storage page** of Settings is where the user bounds and empties
  what is kept: one card, "Picture cache". "Keep up to" is a list of
  limits (64, 128, 256 and 512 MB, 1, 2 and 4 GB; a row of the client
  database, `storage.picture_cache_mib`); a lower limit removes what is
  over it at once. "In use" says what is kept now ("38.2 MB in 412
  pictures", or "Nothing kept right now") and has "Clear", which removes
  every file; the pictures the window draws at that moment stay on show,
  being the window's own copies, and are fetched again when they are next
  needed. The last line says what keeping them means: "Encrypted with a
  key each party gives when you enter. Without the party they cannot be
  read." A turn
  reads what is kept from the engine, which holds the numbers in memory;
  a change of them starts a turn only while the page is in view. The
  page is a page of its own because App and notifications is longer than
  the window the design is drawn at already, and Appearance (8 pixels
  left; a setting takes 68) has no room for one more without starting to
  scroll. A client whose engine was given no folder says
  "Pictures are not kept on this computer" there and offers neither.
- **Streams are state, frames are not.** The room the user is in lists
  the streams the session mirrors (who shares what, what was announced,
  and for the user's own how many watch); every other room lists who
  shares what from the tracks of the party. The window watches one
  stream, the one the user opened, which fills the room in place of its
  tiles; like the chat that is open it is a wish a task of the driver
  follows, and the stream that left the show is given back. The engine
  would watch sixteen. A stream is named by who shares it and what it
  is (`Command::WatchStream(UserId, StreamSource)`): a member who shares
  a screen and a camera has two tiles, and either opens its own stream.
- **A stream is watched as it is sent.** Nothing is transcoded, and a
  viewer has no choice of quality: the bar of the stream view has no
  such control, the model no such field, and there is no command for
  one. What a stream is sent as is chosen by the one who shares it.
- **A stream nobody opened shows a still.** The tile of a stream of
  another member shows the preview picture its owner's client sends
  (section 5.5), from soon after the stream starts and anew once a
  minute. The window names the streams whose tiles it draws
  (`route::wanted_stills`, at most 32) and a task of the driver tells the
  engine, which fetches the previews of these and of no others: none
  while the chat is in the middle or the window is not on the screen;
  none for the one stream of a room while it is watched, whose picture is
  live; none for the user's own, whose tile shows what is captured, and whose
  still the engine made itself. While a stream is on show in place of the
  tiles, the strip under it has the stills (next point). Until the first
  one arrived the tile
  shows its fill, as before. The still fills its tile and is never
  squeezed: it is scaled the same in both directions until it covers the
  tile, and what reaches past the tile is cut off, the same on both
  sides, so a preview twice as wide as its tile loses its left and its
  right quarter. The rule is one function (`model::cover`: the size of
  the picture and of the block give the part that is drawn); the toolkit
  draws that part (`Image::cover`), and a test holds what it paints to
  the function. A live picture keeps the other rule: all of it, as large
  as fits. The window keeps one copy of each still the engine holds, in
  memory, and the toolkit decodes it on a thread of its own. Until a
  picture is decoded the toolkit draws nothing of it, so the window keeps
  the still from before as well (`RoomStream::preview_before`), and the
  tile shows that one until the new one is decoded: a tile does not go
  empty once a minute. That is two pictures a stream at most.
- **The strip under a stream switches between streams**
  (`components/stream_strip.rs`, `stream_tile.rs`). Once the room has two
  streams with a picture, each has a tile there, the one on show too, in
  the order of the room, and the people without one follow; a press sends
  `Command::WatchStream`. With one stream there is nothing to switch to:
  the strip has the people without its owner. Whoever shares only music
  is a person with a sign. The tiles show stills, that of the stream
  above too: `wanted_stills` then asks for those of every stream of
  others, and nothing is watched or drawn live for the strip, so the
  stream above loses nothing to it. None are asked for with one stream,
  on the whole screen, or in a hidden window. The user's own tile has the
  still the others are sent, not the capture: a second live picture would
  be read back from the graphics card for it. The tiles of streams are 206 px
  wide and 116 px high, and people give way down to 176; what does not fit is scrolled to
  with the wheel, the arrows over the ends, and the keyboard. The press that
  reaches an end takes its arrow away; the place of the arrow takes the
  presses that follow for half a second (`ARROW_LINGER`) or until the pointer
  leaves it, so a double press puts no stream on show. By itself the
  strip scrolls only to a stream that comes on show.
- **A camera next to a screen is a picture in a corner of it.** When the
  member whose screen is on show has a camera on, the camera is a small
  picture in a corner of the stream's area, with rounded corners and the
  edge of a panel. It is the one pair of streams the window watches at
  once, a second wish of the driver with a task of its own
  (`route::video::camera_wish`). The rule of the next point holds for it:
  the camera is watched only while its picture is drawn, so not while the
  user put it away (a button of the stream's bar puts it away and brings
  it back), not while the room is out of view or the window in the tray,
  and not while the stream is in a window of its own. A camera has no
  sound, so nothing of it is kept in between. The picture is dragged
  with the pointer and never leaves the stream's area; let go, it goes
  to the nearest of the four corners, where it rests clear of the bar
  and of who shares. The drag is the toolkit's and the arithmetic the
  model's (`InsetFrame`: where a corner is, how far a drag goes, which
  corner is nearest), so that it is tested without a window. The corner
  is the window's, for whichever stream has a camera, while the client
  runs; it is in no database, and neither is that a picture was put
  away, which holds for the stream it was put away on. The picture
  leaves when the camera ends. The user's own screen shows their own
  camera the same way, from what was captured, with nothing watched.
- **A stream can be popped out.** The button of the stream's bar moves
  the stream on show to a window of its own (`Command::PopOutStream`):
  small, without a frame, above the other windows, drawing the stream
  alone (a screen without the camera of its owner). It is moved by its
  picture and resized by its edges in the proportions of the picture;
  two controls come while the pointer is over it, one that puts the
  stream back into the main window and one that closes it, which stops
  the watching. Meanwhile the main window says where the stream is, with
  the way back, and draws no picture of it: the stream is still the one
  stream on show, and is watched once. Its own window is on the screen
  for as long as it is open, so its pictures are taken whatever the main
  window shows, the tray included; how it comes to draw them is under
  "Pictures" below. The window leaves with the stream:
  when it ends, when the room is left, when another party comes in
  front. What is decided is in the state (`StreamView::popped_out`) and
  tested there; the root of the main window opens the second window
  when the state says so (`window::follow_pop_out`), and that window
  closes itself when it no longer does. Where it was is remembered while
  the client runs, and a first one opens inside the bottom right corner
  of the main window. The toolkit opens it at its place, above the other
  windows and without giving it the keyboard focus
  (`WindowOptions::always_on_top`, `no_activate`, `position`); once it
  is open, a press on it is a press on any window and may give it the
  focus. A resize by an edge keeps no proportions in the toolkit, so
  that one thing is the platform shell's (`window::HoldShape`). On
  Windows (`apps/parties-desktop/src/os/windows/win32.rs`) a second
  window procedure answers `WM_SIZING` in the proportions of the
  picture. **Not seen in a window** there: built, and tested as far as a
  tree without a window and a message-only window go. On macOS
  (`src/os/macos/stream_window.rs`) AppKit keeps the proportions, and
  the shell tells them to it again at every step of a drag (section 7).
- **The pictures of a stream that is not in view are not taken; the
  stream stays watched.** The wish has two parts
  (`route::video::stream_wish`). The stream on show is watched for as
  long as it is on show: that is the user's choice, and it ends when
  they close the stream, leave the room, or the stream ends. Its
  pictures follow what the window shows: they are taken only while its
  room is what the middle of the window draws, in a window that is on
  the screen (`route::video::wanted_stream`). In a text channel, in the
  settings of the party, on Home or in Settings, during the first run,
  and in a window that is in the tray or minimised, the engine is told
  to take none (`VideoControl::set_pictures`): no frame is forwarded
  and nothing is decoded ([02](02-target-architecture.md) section 10,
  rule 5), and **the sound goes on**, because the engine then asks the
  party for the sound alone. A stream without sound, or one the user
  muted, costs nothing meanwhile: it is not subscribed to. A window that
  is merely behind another one is on the screen and goes on taking
  pictures. When the user comes back the pictures are asked for again
  and start with a keyframe. In between, the stream has no picture: the
  surface of a stream whose pictures went is dropped with them, and a
  new one is made only from the new slot, so the last picture from
  before is never shown as if it were live. Another party in front
  still puts the stream away for good, sound and all.
- **The sound of the stream on show** has a slider (0 to 200 %) and a
  speaker that mutes it, in the bar of the stream view and of the whole
  screen. Both are the engine's, for the member who shares, apart from
  that member's voice, and kept for that member
  (`AudioControl::set_stream_volume`, `set_stream_muted`). A stream
  without sound the user hears (a camera, a share without sound, the
  user's own) has them dimmed. The tile of a stream with sound carries a
  speaker next to its format. A share of the user that was to have sound
  and has none says so on its tile ("Shared without sound: ...") for as
  long as it runs. The switch "Share audio" of the share dialog and of
  the Video and sharing page is the share's setting, also while it runs;
  whose sound goes out follows from what is shared (everything the
  computer plays for a screen, its application for a window), so the
  dialog says which and offers no choice.
- **Pictures.** A task of the driver takes the pictures of the streams
  on show (the watched one, or else the user's own shares on their tiles,
  which are what was captured) from the picture slots of the engine to
  pictures of the toolkit, drawn by its `Video` node with the colours
  converted in the shader. A picture a hardware decoder left on the
  graphics card is handed over as it is ("Pictures on the graphics card"
  below). One in memory is copied into lurq's `StreamingImage` in NV12:
  one copy, from the I420 planes of a software decoder or the NV12
  planes of a hardware decoder (whole planes when the strides match)
  into a buffer the toolkit hands back, on a thread of the runtime, and
  it is counted. The view model hears of
  a surface when a stream comes on show, leaves or changes its size, and
  of a frame only that there is one: no turn runs for one and nothing is
  projected.
  The main window draws one frame for a new picture, and none for
  the display: the picture of the toolkit (`StreamingImage::new_nv12`)
  wakes its window when it gets new pixels, and the window draws again
  only a picture whose version it has not drawn (lurq 0.65 and later).
  No pass of the main window's components runs for a picture: the window
  presents the render list of its last pass with the new picture put in.
  Before 2026-12-20 the picture was one the toolkit redrew at the rate of
  the display for as long as it was on show: the camera preview of 30
  pictures a second had a window on a 144 Hz display draw 144 times a
  second with nothing else changing. From then until the move to lurq
  0.85 the window asked for each frame itself (a counter of copied
  pictures that a component read, `PictureDriver`), which cost two whole
  passes per picture; that is gone. Tested without a window
  (`tests/shell.rs`: one second of 144 refreshes with 30 pictures asks
  for no pass, and each picture is a new version of the one on show);
  the rate of a real window was not measured.
  **The window of a popped-out stream has to be told.** lurq 0.85.0 does
  this for its main window alone. A second window is drawn only when
  something of its own tree changed, and a new picture is no such thing,
  though the loop turns without a rest until it is drawn (`winit_shell.rs`:
  `video_to_present`, `check_redraw`, `about_to_wait`). Measured on
  Windows, that window drew no frame in 5 seconds of a stream of 60 a
  second. So the driver counts the pictures it has put into the
  surfaces in a signal of the view model outside the state
  (`ShellModel::announce_pictures`), after the pictures and never before,
  and the picture in that window, a small component of its own
  (`PopOutPicture`), reads the count: it alone is rendered anew for a
  picture. A component that is rendered inside a pass makes lurq add a
  second pass, so the count also starts a callback of that window for one
  frame: lurq renders what is due before such callbacks, ahead of the
  pass, and a picture costs one pass. Nothing in the main window
  reads the count, where it would be a second reason to draw. The
  announcement can go when lurq draws a second window for a new picture as
  it does the main one. Tested without a window (`tests/pop_out.rs`,
  `tests/live_pop_out.rs`), and measured in windows beside the screen: 57
  to 59 frames a second of a stream of 60 in 15 runs of 16, 52 in one
  with pauses nobody explained, and the thread of the windows at 1 to 3 %
  of a core ([spike 005](../spikes/005-pop-out-frames.md)).
  Nothing is copied while the room is not in view.
  **A picture wakes the task that takes it.** A slot of the engine keeps
  the waker of the one reader that waits on it
  (`parties_video::WaitingReader`, `VideoFrames::poll_newer`) and wakes it
  after a picture was put in and the slot's lock released: the thread of
  the decoder or the capture waits for nobody. The reader registers before
  it looks at the slot, so a picture that comes between the two is not
  missed. The task waits on the slots of every stream on show, and on that
  of the camera preview, in the same way. Next to that it looks at them
  every 250 ms (`SURFACE_CHECK`), for what wakes nobody: the engine keeps
  pictures of the user's own share and of the camera preview only for a
  second after the last read, so a source that paused for longer would
  never be shown again; the toolkit says how it draws a picture after it
  was given one; and a stream that has been quiet that long may have
  another slot by now. A stream on show that has no slot yet is asked for
  every 50 ms (`SLOT_POLL`). While nothing is on show, nothing runs.
  Until 2026-12-23 the task looked at the slots every 4 ms, which on
  Windows was every 10 to 15: a picture was some 11 ms old (median) when
  it was in the surface. Since then it is less than 0.1 ms old (median);
  on a busy machine 95 % were there within 9 ms, and single ones took up
  to 43 ([spike 006](../spikes/006-picture-wait.md)).
  The user's own preview of a captured screen or window is a small copy
  the engine reads back, as NV12 in memory, at most 1280 x 720, at the
  frame rate of the share (section 5.2.1); only a preview whose reader
  failed reaches the window as the capture's texture, which is not drawn,
  and the window says so once.
- **Pictures on the graphics card** (Windows, since 2026-12-22). The way of
  a picture, with everything that is copied:

  ```text
  decoder's surface ── one copy on the card ──▶ one of six shared textures
                                                    │ number and lease
                                                    ▼
                       lurq samples it, in every window that shows it
  ```

  The decoder is told which card draws when it is made
  (`DecoderConfig::card`; the window's renderer names it, and the engine
  asks for it through `VideoHost::with_drawing_card`). The decoder of
  that card's vendor goes first then, and NVDEC, AMF and Media Foundation
  (with a Direct3D 11 device) each leave their pictures in textures they
  share (`parties_encdec::card`). The copy is waited for on the decoder's
  thread, so a picture is complete when it is handed out and no fence is
  needed. The pool is six textures for one picture size (75 MB at 2160
  lines). Each picture carries a lease, which lurq drops when the card has
  finished drawing it; a texture with a lease is never written, and while
  all six are leased a picture is decoded and not shown. The textures
  live as long as anyone holds a picture of them, so a stream may end or
  change its size with frames in flight. A new size is a new set of
  textures and a new picture of the toolkit. A popped-out stream and the
  main window draw the same set.

  lurq takes raw handles by an `unsafe` function, and `parties-ui`
  forbids `unsafe`. The one call is in the desktop shell's module of
  Win32 calls (`card_frames` in `win32.rs`, the only module of the shell
  that may be `unsafe`), given to the window as
  `LiveOptions::card`: it duplicates the handles, since lurq closes those
  it is given.

  **The way back to memory.** A decoder whose card is not the one that
  draws, and one that cannot make the textures, hands out NV12 in memory.
  When lurq finds that it cannot draw the textures at all, the picture
  leaves the window, so that the stream's place says it waits and is not
  black, a keyframe is asked for, and the decoder is made anew at it for
  memory, for the rest of the stream. When lurq has to copy them through
  memory itself, because another card draws by now, they stay on show and
  the decoder is asked for once more, on that card, in the same way
  (`LatestFrame::ask_anew`). A lost device ends the decoder as before
  (section 5.3).

  The diagnostics card says "shown from": "graphics card", or "memory"
  when a copy through memory was made anywhere on the way, lurq's own
  included.

  Measured with a release build, H.265 and AV1 at 3840 x 2160 and 60
  pictures a second for ten seconds, NVDEC on an RTX 5090, drawn by lurq's
  Direct3D 12 renderer into a hidden window of 1280 x 720. All 600
  pictures were shown in every run:

  | | H.265 before | H.265 now | AV1 before | AV1 now |
  |---|---|---|---|---|
  | Processor time a picture, whole process | 3.5 ms | 0.8 ms | 3.3 ms | 0.6 ms |
  | Copied through system memory a picture | 49.8 MB | 0 | 49.8 MB | 0 |

  What lurq draws of the textures equals, sample by sample, what it draws
  of the same pictures from memory, in two windows at once and across a
  change of size.

  Not seen: a laptop with two cards (there an Intel card draws and NVDEC,
  first in the chain, decodes through memory), and a window on a real
  screen.
- **A stream this device cannot decode says so.** When no decoder of a
  watched stream's codec can be made (`WatchedStream::cannot_be_shown`:
  an H.265 stream after the hardware decoder was lost), the stream view
  shows one quiet line in place of the picture, "This device cannot
  decode H.265 right now. The stream will switch.", and no picture under
  it; it leaves with the first picture of the codec the stream switched
  to. The state normally lasts a second or two (section 5.3), so there is
  no notice for it, unless it has lasted five seconds: then one, once
  for a stream. The state comes with the statistics; a sample that
  changes it starts a turn whether or not the statistics are on show.
- **The whole screen.** The stream on show can fill the screen
  (`Command::SetStreamFullscreen`): the window then draws the stream and
  nothing else (no title bar, no lists, no strip), and the
  shell is told to make the window as large as its monitor
  (`LiveOptions::full_screen`, carried out with lurq's borderless full
  screen; the system puts the window back to the place, the size and the
  maximised state it had). On Windows winit would leave a maximised window
  short by the taskbar, so the shell answers for the client area of a window
  in full screen itself: it is the whole monitor, whatever the window was
  before (`os/windows/win32/full_screen.rs`, until winit has its pull request
  4918). A window that is minimised or in the tray when its stream ends stays
  there: winit would show it as it takes it out of full screen, so the shell
  asks for that only once the window is on the screen again, and it opens as
  it was before. `tests/full_screen.rs` checks both on a desktop that is never
  on the screen. Who shares the stream and the bar of controls
  (volume, diagnostics, the way back) come when the pointer
  moves and leave three seconds after it stopped. Escape and the button
  of the bar go back into the window; so does the end of the stream, a
  move to another room and leaving the room. What the window reports of
  itself while it fills the screen is not kept as its place. Seen in
  the window on 2026-11-16: the button, the end of the share and Escape
  each brought the window back to its place and size. The pointer is
  hidden with the controls, and soon after it rests in the cursor parking
  slot (section 6.5). Open: a window that did not have the focus when it went
  full screen stays behind the windows above it.
- **Sharing.** A row of the Stream menu stops a share that runs. The
  "Screen" row otherwise opens the share dialog, for which the engine
  lists what there is: screens and windows, or the test pattern of a
  client without capture devices. The dialog has those two tabs and
  opens on the screens; the lists arrive after it has opened and do not
  move the tab while the tab has something to show. Every source is
  listed; past six the grid scrolls. A line under it says that the
  members who can join the room see a still of the share until they open
  it; the camera menu says the same under the name of its room. A camera
  is not in it (the next point).
  What the engine listed is kept in the view state, bounded; a window's
  title is text of another program, cut and shown. A screen is listed by
  its number and not by the name of its device: the engine names and
  orders them (`parties_video::source::targets::arrange_screens`: the
  main one is "Screen 1", the others follow from left to right), and the
  line under the name says its size and which is the main one
  ("3840 × 2160, main"). The dialog
  starts from the formats of the Video and sharing page, and what a
  share is started with becomes the page's. So the page holds what was
  chosen last, for the next share: a change of it while a share runs
  does not touch that share, which only its own controls change. A frame
  rate above what the
  user's roles allow where the user shares is marked in its list ("120
  fps (your roles allow 60)"), and the bitrate of the page says the limit
  when the slider reaches above it. A
  share that ended without the user is said once, with its reason, from
  the session's changes; a refusal of the party or of a role limit is one
  notice in the window's words.
- **Sharing the active window.** A shortcut (Ctrl + Shift + E in a new
  installation) shares the window the user works in, a game for example,
  at once and without the dialog, with the formats used last. The engine
  asks the system which window is in front
  (`VideoSources::active_window`) and takes only what the dialog would
  list: not the desktop, and no window of the client, which the window
  says in a notice. Pressed again it stops the share, also when another
  window is in front by then: a press that was meant to end a share never
  shows a window. The user's own share, however it was started, has the
  sound of a stream that starts, since nothing else tells a player that
  it runs; its end is silent.
- **A camera is a stream of its own.** It is never part of sharing a
  screen: the "Camera" row of the Stream menu opens a small dialog of
  its own, the camera menu, and stops a camera that is on. The menu
  lists the cameras the engine lists, with the one that was used last
  chosen (the row `video.camera_device` of the client database, which
  the Video and sharing page shows), and the resolution and the frame
  rate of that page, which a choice in the menu writes as a choice on
  the page does. Until the engine has answered it says that it is
  looking; a machine without a camera is told so there ("No camera found
  on this PC") and is offered no start. "Start camera" shares the camera
  and writes its name to that row. It has no preview; the Video and
  sharing page has one. A screen and a camera
  run at once (section 2: one screen and one camera per session). The
  engine lists everything that can be shared in one call, so the menu
  asks for all of it and keeps the cameras.
- **The camera of the Video and sharing page.** The page lists the
  cameras through the engine (section 5.8) when it comes into view and
  again when its list of cameras opens, so a camera that was plugged in
  shows up without a restart; it forgets them when it leaves the view.
  It is about the camera the client database names, while that one is
  there, else the first: "No camera" without one. Its two lists offer the
  sizes and the frame rates the chosen camera reaches, and the page shows
  what the camera gives for the size and rate that were wished for (the
  wish itself, the highest size below it, else the lowest there is; the
  same for the rate at that size). The database keeps the wish as it was
  made, so it counts again with a camera that reaches it. "Start preview"
  opens the camera in the engine in what the page shows; the box says
  "Starting the camera" until the first picture, then draws the camera
  with "Stop preview" over its lower edge. The preview follows a choice
  in any of the three lists, ends with the button and when the page
  leaves the view, and is refused with a notice while the user's camera
  is on in a room. The engine's word on the preview is what the page
  shows: a camera that does not open ("The camera could not be opened.
  Another app may be using it.") or is pulled out is said once, and a
  preview the engine ended for a share is shown as off.
- **The encoder of the Video and sharing page.** The window asks the
  engine for the encoders of the machine once, when it starts (section
  5.6), and the page reads "Checking this PC" until the answer is there.
  Then it names the encoder a share of a screen with the chosen codec
  gets: "NVENC (GeForce RTX 5090), hardware". "Automatic" names the codec it picks
  with it ("AV1 with NVENC (GeForce RTX 5090), hardware"), and a codec
  this machine has no encoder for names what a share runs on instead
  ("H.264 with OpenH264, software"). The maker's name at the start of a
  card's name is left out where the encoder says it. While a share runs,
  the page names the encoder of that share.
- **A share that goes out lower than it was set says so** to the one who
  shares, in one line on the tile of the share and, whole, in its
  diagnostics card. The server refused frames of the share for a limit
  of the member's roles and the share lowered the ceiling of its bitrate
  or of its frame rate (section 2): "Sent at up to 1.4 Mbps: the server
  refused a higher bitrate", until the ceiling is back where it was set.
  Or the picture is higher than the roles allow and is scaled down
  before it is sent (section 5.2.1): "Sent at 1080p: the limit of your
  roles"; the engine says so from the size that was captured and the
  size that is encoded (`Share::height_held_by_roles`). Before all of
  them comes a computer that does not keep up (section 5.1): "Your
  computer can't keep up: viewers see this lag", for as long as it lasts.
  A stream that lags is worse for viewers than a smaller one, only the
  user can end it, and it passes, which leaves the line to the others
  again. When it begins, a notice in the window says what helps: "Your
  computer can't keep up, so your stream lags. In a game, lower the
  graphics or limit the frame rate.". A camera is
  asked for a format under the roles' height in the first place, so
  nothing is scaled and nothing is said for it. A sample of the
  statistics that changes what the line is made from starts a turn
  whether or not the statistics are on show.
- **The card of a share names the first thing that holds it**, in the
  line under its readings (`live::project::share_limit`). A share goes
  through its source, the pacer, the encoder, the limits of the roles,
  the refusals of the server, the connection and the viewers, and the
  first of them that holds it below what was asked is the one named;
  "Nothing holds this share back" is said only when none does (it was
  said of a share whose source gave 30 of the 60 frames asked for). A
  screen or a window that changes less often than the share asks is no
  fault, and keeps the green dot; everything else has the yellow one.

  | What holds | When | The line |
  |---|---|---|
  | The server, now | Its frames are refused and the share waits | "On hold: the server refused its frames" |
  | The computer | The share has fallen behind (section 5.1): judged over seconds, so it is said through a second that was good, and before the source, which a busy card slows too | "This computer: it is too busy, and pictures wait too long before they are sent" |
  | The source stands | A screen or a window moved for under a tenth of the last second | "What you share stands still: there is nothing new to send" |
  | The source moves part of the time | Under nine tenths of the frame rate goes on, and while the screen or the window moved the share had its rate | "What you share stood still for 30 % of the last second: 60 fps while it moves" |
  | The source is slow | It delivers under nine tenths of the frame rate | "The source: what you share changes only 30 times a second; you asked for 60 fps"; for a camera, which gives pictures all the time and has the yellow dot for it, "The source: your camera gives only 30 pictures a second; you asked for 60 fps" |
  | The pacer | The source delivers enough, in bursts, and under nine tenths goes on | "The pacer: the source gives 96 pictures a second in bursts, and 42 of 60 fps can go on" |
  | The encoder | None could be made; it takes longer than a frame interval; or under nine tenths of what it is given comes out while the connection holds nothing | "The encoder: none could be made on this device", "The encoder: 21.3 ms a picture is too slow for 60 fps", "The encoder: 40 of the 60 fps it is given come out" |
  | The roles | They allow less bitrate, frame rate or height than was asked | "Your roles allow 8 Mbps; you asked for 20 Mbps", "Your roles allow 30 fps; you asked for 60 fps", "Your roles allow 2.5 Mbps and 30 fps; you asked for 20 Mbps and 60 fps", "Your roles allow 1080p; what you share is 1440p" |
  | The server | It refused frames and the ceiling is under what the roles leave | "The server refused a higher bitrate: sent at up to 4.2 Mbps", "The server refused a higher frame rate: sent at up to 30 fps", "The server refused more: sent at up to 4.2 Mbps and 30 fps" |
  | The connection | The encoder is set under its ceiling | "The connection: the encoder is held at 5.1 Mbps of 6 Mbps" |
  | A viewer | Whole pictures were asked for five times or more in ten seconds | "A viewer keeps asking for whole pictures: 6 times in the last 10 s" |

  The Video and sharing page says the limit of the roles under its
  bitrate in the same words: "Your roles allow 8 Mbps; you asked for
  20 Mbps." (with the height when the roles limit it: "Your roles allow
  8 Mbps and 1080p; you asked for 20 Mbps."), "Average. Your roles allow
  up to 8 Mbps." while the slider is under it, and "Average. Your roles
  allow pictures up to 1080p." when only the height is limited. A limit
  that is none (an administrator's) is never a number, in the card, on
  the page or in the log.
- **The statistics of the video** take a turn only while the Video and
  sharing page names the encoder of a share that runs. The freezes "of
  the last five minutes" are counted by the driver from every sample; the
  engine counts them from the start of a stream.
- **The diagnostics** are in three places, built from one set of parts
  (groups of readings, graphs of the last minute, a line about health,
  the last freezes with what each was). *The card of a watched stream*
  (the button of the stream's bar) has what belongs to that stream: the
  picture (size, codec, the decoder and whether it is hardware, frames
  received, decoded, shown, lost and dropped with each reason that has a
  count, keyframes and the requests for them), its sound (packets, lost,
  concealed, late, the depth of its jitter buffer), timing (jitter, the
  playout delay, the decode time, the offset to the sound) and network
  (bitrate, the share of its frames that was lost, round trip), with
  graphs of the frame rate, the bitrate, the playout delay and the frames
  lost. *The card of a share of the user* (the same button when the own
  stream is opened, and a button on the tile of the share, which lays the
  card over the tiles) has the encoder (encoded and captured size, codec,
  encoder and whether hardware, what was asked, what the roles allow,
  the ceiling after refusals, what the encoder is set to, how it is
  scaled), the frames (from the source against the rate asked for,
  captured, paced out, the rhythm of the source: "moving" as "70 % of the
  time, 60 fps", "between pictures" as "6.9 ms, 95 % within 13.9 ms",
  "within 4 ms", "picked up after", "small changes" and "sent at the
  deadline", which section 5.2.2 explains; then to the encoder, encoded,
  sent, dropped with the reasons, keyframes and the requests of viewers,
  encode time), the network (bitrate, acknowledged
  rate, queueing delay, bytes in flight, loss, round trip, decreases, how
  many watch) and its sound, with graphs of frame rate, bitrate, queue
  and loss. *The overlay* ("Show overlay" of the App page, and the hotkey
  "Show diagnostics overlay", which turns the same switch; its close
  button turns it off) lies over the window on every view and shows the
  session as a whole: the connection (address family, round trip,
  traffic, loss each way, congestion window, the controller's estimate,
  datagrams queued, datagram size), the server's view of it
  (`LinkReport`), the microphone (level, gate, what was sent and not
  sent, echo cancellation and noise suppression on or off), the voice
  received, a row for everyone who is heard (packets, lost, concealed,
  late, buffer), one line for every stream sent and received, the last
  freezes, and the memory of the process. It takes no input but on its
  close button, as in 1.x.
- **The diagnostics are sampled once a second, and only while one of the
  three is on show**: a card while it is open and its room is what the
  window draws, the overlay while its switch is on in a window that is
  on the screen. The driver then takes one sample of everything the
  engine says and one turn for it; rates (traffic, loss, pictures drawn)
  and the values of the last minute are made from the samples, sixty of
  each at most. Between two samples the numbers stand still whatever
  else starts a turn, since they are read from the sample. With nothing
  on show nothing is sampled, in the window or in the engine (section
  2), and the minute is forgotten. A value that is not known is a dash,
  never a zero. Of the screen of 1.x two things have no source: the last
  lines of the log, and a stall of the window's own drawing among the
  freezes.
- **The server query: Home.** While Home is on show in a window that is
  on the screen, the engine asks the saved parties it is not connected to
  how they are, and a turn takes what they answered. A card says "online"
  only for an answer the party's pinned key signed, with the count when
  the party tells one ("7 of 32 online", "7 online" without a limit,
  "Online" when it keeps its numbers to its members) and with "Private"
  when it says that it needs a join code. A party that does not answer
  and one that was not asked are the same card: offline. One at whose
  address another key than the pinned one answers has a card of its own:
  "Different server", "Answers with another key", not online and without
  a count, and nothing of what was answered there is shown; its button,
  "Check", connects, and the connect shows the two keys and refuses
  ([04](04-connection-security.md) section 4). On any other view, or in a
  window in the tray or minimised, nothing is asked and what was known
  runs out; a window without the focus on a second monitor still asks.
- **The server query: the join dialog.** The line under what the code
  holds says what the party of the code answered: looking, found (its
  name, and how many are there when it tells), that a server answers
  there, or that no party with that key answers at the address. Like the
  chat on show it is a wish a task of
  the driver follows. The field is the toolkit's, so an effect of the
  toolkit tells that task that it was written; that turn sends nothing.
  Nothing is asked before the field holds a whole join code (or its link)
  and has been left alone for 700 ms, a keystroke ends a query that is
  under way, and the engine holds the dialog to its queries a minute. A
  code names the party's key by a 128-bit hash (D-34), and the answer to
  the query names the key it is signed with ([03](03-protocol-v2.md)
  section 8): the engine takes it when that key has the hash of the code
  and the signature holds under it (at the address of a saved party, when
  its pin signed it), and then the name and the count are shown. An
  answer of another key, or one whose signature does not hold, is shown
  only as "A server answers at this address. Its key is checked when you
  join." A link the shell put there for a link from outside is not asked
  about until the user acts.
- **A key that changed.** A reconnect to a party that presents another
  key than its pin is refused; its dialog shows both keys and says that a
  new join code from the party's owner is the way back. A join code pasted
  on purpose that names another key than the pin of the party at its
  address opens "Trust a new key for {party}?" with the trusted key, the
  hash the code names and one line of what trusting it means; "Trust the
  new key" joins with the code again, and the pin is replaced once the
  server proved that key in the handshake and admitted the session
  ([04](04-connection-security.md) section 4).
- **Who the user is.** "Restore" reads a recovery phrase as a key and
  shows the fingerprint of that key before anything is stored; a second
  press stores it. A phrase with a word out of place that still passes its
  checksum makes another key, and the user sees so. An identity whose key
  is missing from the keystore (the data was copied to another computer,
  or the system credential is gone) opens "Enter your recovery phrase" at
  the start, which takes the phrase of that key only and says so for the
  phrase of another. "Use another identity" (Settings, Keys, and beside
  that step) asks first, saying that the key leaves the device and with it
  every membership unless the phrase is kept; it ends the sessions and
  removes the key. The parties stay in the list.
- **Layers, Escape and Enter.** What is open over the window is a stack
  of layers, and one function of the model says which is on top
  (`model::layer`): a menu or a list, the list of mentions, a dialog or a
  prompt, the viewer of a picture, a rename in place, the capture of a
  shortcut, the card of a member, the drawer of the chat (pins, search), an
  edit or a reply in the composer, a stream on the whole screen, a watched stream. The root of
  the window has the one handler for Escape: it closes the topmost layer
  and nothing under it, so two presses close two layers. A layer that
  must not be dismissed stays and says why (the dialog with a join code
  that was just made: "Shown once. It names the party's address and
  key."). A press beside a dialog does what Escape does. Enter presses the default button of the topmost
  dialog, when it has one that is safe to press blind: a question that
  removes something ("Kick…?", "Trust this key?") has none. Components
  have no Escape handlers of their own. While a dialog is open the
  keyboard is its own: its first field has the caret; without a field the
  first Tab, or the key that opened the dialog, goes to the control it
  starts with (section 6.7).
- **A press beside a menu** closes it and does what it is on, with either
  button and wherever it lands, the title bar included: Settings opens, a
  field takes the caret, a second list opens. One rule at the root of the
  window and one at the title bar do it (`view_model::menus`), and no menu
  puts anything over the window to catch the press. A press on what the menu
  belongs to only closes it, a press of the right button on a message moves
  the menu there, and a press inside the menu or the card stays inside. A
  dialog over a scrim stays modal: a press beside it does not reach what is
  under the scrim, and leaves the dialog, or with a menu open only the menu,
  as Escape does. The picker of emoji, a list of a field, the card of a member
  and the lists of the chat's header (pins, search) are menus here.
- **Back and forward** (`model::history`). The window remembers up to 50
  places the user was on: Home, a page of Settings, and in a party its chat
  with the channel, the voice room, the stream that is watched, or a page of
  its settings. The same place twice is one, and a new place drops what
  Forward would lead to. `GoBack` and `GoForward` turn the window with the
  commands a press would use. Back first closes what lies over the place, by
  the rule of Escape, one layer at a time; Forward does nothing under a
  layer. A place that is gone (a party that was left or is not connected, a
  deleted channel, a room the user is no longer in, a stream that ended) is
  passed. Neither ever joins or leaves a room, connects, leaves a party or
  shares, and there is none before the first run is done. lurq's router is
  not used: it changes the view by itself, and here only a command does.
- **A watched stream** is left without leaving the room: the first
  control of its bar (an arrow back) and Escape go back to the tiles;
  on the whole screen the first Escape goes back into the window and the
  second back to the tiles.
- **No source yet.** What the window shows that nothing can give yet
  (the still of a stream in a room the
  user is not in, the key of another member, the pictures
  of images beyond the bounds) is listed in one table
  in the documentation of the
  module, with the neutral value it shows. A list with no source does not
  open. A control with no source is not drawn: the rule of 2026-12-20 is
  that whatever the window draws as a control works, so "View as role",
  the voice bitrate of a channel, the default lifetime of a join code, the
  switch "Always ask for hardware key" and the key of another member (with
  its copy button) left the window until the protocol has what they need.
- **The shell's part.** What is the platform shell's to do reaches it
  through the hooks of the module: an observer that sees every command
  before it is routed (the key file and the recovery phrase, the logs
  folder, the capture of a shortcut, the autostart switch), a notice the
  shell shows when it has done its part, the file dialogs the chat and
  the profile picture ask for, whether somebody looks at the window
  (what arrives in the chat is read only then), whether the window is on
  the screen at all (the saved parties are asked how they are only then),
  and the user's time zone for dates. The clipboard was the first such
  hook.
- **Updates.** The shell tells the window what its updater does, and the
  window tells the shell when to restart. An update that is ready is a chip
  in the title bar, beside the window's buttons, on every view; the Updates
  card of the App page holds the state, the channel, "Check now" and the
  same restart. During a call the restart is a question first. A client
  without an updater has neither chip nor card.
- **Crash reports.** The switch "Send crash reports" is in the Diagnostics card of the App page, under the one of the
  overlay, with a line that says what is sent and what never is. It is on from the first start (D-48), nothing asks about
  it, and it works at once. A client that was built without an address for reports has no such switch.
- **Features.** While Ctrl is held (Command on a Mac) the Updates card has a button
  "Features", which takes no room on the page. It opens a dialog with the test builds
  there are for this system; Ctrl + F opens it too, on that page, when nothing lies over
  it and no text field has the keyboard. A global shortcut on the same keys goes first.
  To choose one follows it and closes the dialog; neither "Stable" nor "Beta" is
  marked then, and either of them leaves it. The card says in words that a feature is
  followed, that one was removed (once), and that a version cannot open the data that is
  here. The held key is view state: how it is followed, and what happens to the
  keyboard's place when the button goes, is in `view_model/updates.rs` and
  `components/updates_card.rs`. Spec: `docs/design/specs/update-features.md`.

### 6.5 Motion

Every change of state the window shows is drawn in steps: nothing appears,
leaves, moves or changes its colour in one frame, unless the user asked for
less motion. The rules, in the order they bind:

1. **Motion is drawn, never waited for.** A state changes with the click
   that changes it. What comes in takes the pointer and the keyboard from
   its first frame; what leaves stops taking them at once and is only drawn
   a little longer. No command and no layout waits for an animation.
2. **A motion ends where the window would be without it.** A headless test
   steps the clock through each motion and compares the end with a window
   that has reduced motion on (`tests/motion.rs`).
3. **A window at rest runs nothing.** After the last step no animation is
   active (`Tree::has_active_timeline` is false), so an idle window is not
   drawn again. The same test checks it for every view and page.
4. **One module chooses.** `theme::motion` holds every duration, curve,
   distance and keyframe. A component names what happens (`Enter::Dialog`,
   `Exit::Fade`, `motion::fill()`); it never writes a number.

The tokens:

| Token | Value | For |
|---|---|---|
| `duration::FAST` | 140 ms | A colour that follows the pointer or a state, the colour of a text, a focus ring, a press, the way out of a menu or a view |
| `duration::BASE` | 220 ms | The way in of a menu, a row, a tile, a page; a switch, a check box, a radio mark; the way out of a dialog |
| `duration::SLOW` | 320 ms | The way in of a dialog, a view, a side panel, a notice; a row that leaves a list |
| `duration::SLOWER` | 480 ms | The controls over a stream that fills the screen, going |
| `easing::STANDARD` | cubic-bezier(0.4, 0, 0.2, 1) | Between two states it can return from: a colour, the thumb of a switch |
| `easing::ENTER` | cubic-bezier(0.3, 0.2, 0.2, 1) | A way in: it gathers speed in its first frames, then settles |
| `easing::EXIT` | cubic-bezier(0.4, 0, 1, 1) | A way out: it gathers speed |
| `easing::SPRING` | cubic-bezier(0.25, 0.35, 0.2, 1) | What has weight: a dialog, a panel, a notice. Quicker at first than `ENTER`, longer in coming to rest, never past its end |

**Why these numbers (2026-12-20).** The first set was 120/180/240/320 ms
with cubic-bezier(0.16, 1, 0.3, 1) for a way in and lurq's spring for what
has weight. Recorded in the running client, most movements had 60 to 94%
of their change in one frame and read as no movement at all. The cause is
arithmetic, not a fault of the recording: a curve that starts at its full
speed spends its way at the start, and the frame after a press is the
slowest frame there is (the state changed, the views render and are laid
out anew). The share of the way the first frame carries:

| Curve and duration | First frame 17 ms | 33 ms | 50 ms |
|---|---|---|---|
| old `ENTER`, 180 ms | 47% | 72% | 86% |
| lurq's spring, 240 ms (a notice) | 16% | 40% | 62% |
| lurq's spring, 180 ms (a switch) | 23% | 55% | 73% |
| new `ENTER`, 220 ms | 7% | 20% | 38% |
| new `SPRING`, 320 ms | 9% | 19% | 32% |
| `STANDARD`, 220 ms (a switch now) | 1% | 7% | 19% |

So no curve of the interface starts at its full speed, the steps are a
little longer, and the thumb of a switch moves on `STANDARD` in step with
its track. At sixty frames a second no frame of a movement carries more
than a fifth of the way, and a first frame of 50 ms no more than two
fifths; a unit test of `theme::motion` holds every way in, every way out
and the slide of a switch to these bounds. (A colour that follows the
pointer blends in 140 ms and may take a third in a frame: that one should
feel immediate.)

Distances are as small as the durations: a view rises 10 px into place, a
page, a row or a menu 6 px, a dialog and a menu grow from 96%, a tile from
94%, a notice comes down 8 px.

lurq has two means and both are used. A *transition* follows a value a
render changed and can turn round at any moment, so everything with two
states uses one. A *keyframe animation* plays when an element is mounted
or, as its exit, when it is removed; the keyframes are registered in the
tree (`theme::motion::install`, called for the main window and for the
window of a popped-out stream).

Where each applies:

| What changes | How it is drawn |
|---|---|
| The pointer over a row, a button, a tile, a tab | The fill blends in and out (`hover_fill`, `hover_tint`), 140 ms |
| A press on anything that can be clicked | It dims to 72% while held (`pressable`) |
| The keyboard on a control | A ring fades in on it (`ringed`); a click of the mouse never shows one (section 6.7) |
| A switch | The thumb slides and the track blends, both in 220 ms on the same curve; a second click turns it where it is. One function draws every switch (`settings::switch`) |
| A check box, a radio mark | The fill and the border blend, the tick fades and grows from 60%, the dot fades. One function each (`settings::check_mark`, `settings_voice::radio_mark`) for every place that ticks: the first run, the trust dialog, the roles of a member; the mark of the chosen source in the share dialog fades the same way |
| The colour of a text | Every text blends from the colour it had to the one a render gives it, in 140 ms: the name of the channel that becomes current, a label that is turned off, a value that turns into a warning |
| The selected row of a list, a tab, a segment, the item of the party switcher | Both the old and the new one keep the same shape, clear or filled, so the selection blends from one to the other (`selectable`); the label of the switcher's item fades in |
| A card or a button that is lit or chosen (a codec, an input mode, a filter chip, the members button) | Its surface blends: every `surfaced!` element carries the two transitions |
| A list of a field, the menus of a party, a channel, a message, a member, the presence and the stream menu, the list of mentions | Drop in from the control they hang from, or lift when they open upwards; leave half that way, fading |
| A dialog | The scrim fades; the dialog grows from 96% and rises 10 px on `SPRING`, and shrinks away in 220 ms |
| A notice | Comes down into a slot that opens for it, so the ones under it are pushed down; when one leaves, its slot closes and the ones under it move up |
| The members panel | Its slot opens from nothing to its width on `SPRING` while the panel fades in, so the middle of the window narrows with it; the reverse when it closes |
| Home, a party, Settings, the party's settings | The new view rises 10 px and fades in over the old one, which fades out in the same place (`swapped`) |
| Chat and room in the middle panel; the pages of Settings and of the party's settings; the steps of the first run | The same (6 px for the panel and the pages, 10 px for a step) |
| The diagnostics overlay | Drops in under the title bar and fades out, as a menu does |
| A member who leaves a voice room (the rows under the room in the channel list), a row of the members panel that goes (a member who left, a search that no longer finds them) | The row fades in its place, and then its place closes from its height to nothing, so the rows under it move up: 320 ms in all, the first 45% of them the fade (`Exit::Row`). The fade comes first because lurq plays the exits of everything inside a panel or a view that leaves: rows that closed from the first frame squeezed every list of a view on its way out. By the time these rows move, what holds them has faded |
| The list of pinned messages and the search of a chat; the profile card | Drop in or fade, and fade out |
| The bar under the Roles page and under Overview (`components/unsaved_bar.rs`) | It is there whether or not something is changed. What it says ("No unsaved changes" with its two buttons at rest, or what is changed with "Reset" and "Save changes") changes through a fade. It was a bar that came with the first change: it took the last 72 px of the page from under the pointer, the switch just pressed among them, and put "Save changes" where that switch had been |
| The picture of the Profile page and the initials that stand for it; its "Remove" button | Change places through a fade; the button fades as it comes and goes, and stands before "Change picture", which keeps its place |
| A message that arrives; somebody joining the room; a stream that starts | The row rises 6 px, the tile grows from 94%. Only what comes after its list was first drawn: the rows a view opens with stand still |
| A tile of the strip under a stream that comes or goes; "Watch" and "Watching" on it; the arrows of the strip | A tile grows from 94% and fades out; the rest fades. The other tiles stand in their places at once: none glides, and the one that fades pushes nobody |
| The button down to the newest message, and the count or the dot over it | Fades in and out where it is. The number changes at once, and the list jumps. A chat that opens far back has it from the first frame |
| A message on its way and then delivered | Dimmed, and it brightens |
| Somebody starts or stops speaking | The ring around the picture fades in and out; the tile's surface blends |
| The controls over a stream on the whole screen | Fade in 220 ms and out in 480 ms |
| The two buttons of a popped-out stream, as the pointer comes over its window and leaves it | Fade in 220 ms and out in 140 ms |

**Reduced motion.** `Motion::Reduced` is in force when the system asks for
less motion (lurq reads the setting) or when "Reduce motion" is on, a
switch of Settings > Appearance kept with the other appearance settings
(`appearance.reduce_motion`, off by default); the switch can only add to
what the system says. Then nothing slides, grows or scales. What lies over
the window (a dialog, a menu, the controls of a stream) and a view or a
page fade in 140 ms; the wheel of a mouse scrolls in one step (the toolkit
glides otherwise, and is told of the switch too); what is part of the layout (a side panel, a notice, a
row, a tile, the thumb of a switch) is there or gone at once. Colours
still blend: a blend is no motion. The headless tests of every other file
run in this mode, so what they find after a pass is where it stays.

The switch has a card of its own, "Motion", between "Glass" and "Chat".
In a window at least 1280 px wide the three stand side by side under the
lights, so that the page does not scroll at the size the design is drawn
at; in a narrower one they stand under each other.

**Looking at a motion.** The example `glass_shell` records one:
`--record <dir> --act "click:chat-members" --frames 12 --every 20` stops
the animations' clock, does the steps of `--act`, draws the window at
twelve moments 20 ms of that clock apart and lays the frames out on one
sheet (`sheet.png`, a bar under each frame says how far it is).
`--crop <id>` or `--crop x,y,w,h` records a part of the window, and
`--reduce-motion` starts with the switch on. A recording that the window
never draws a frame for ends with an error after 45 seconds.

**Five rules the toolkit sets, found the hard way (2026-12-20; the fifth
2026-12-23).**

1. *An element that changes its id is a new element.* lurq carries an
   element from one render to the next only when its key **and** its id
   are the same (`Node::can_reuse_id_from`). The glass of the middle panel
   was named `chat-panel` or `room-panel` by what it showed: with the name
   the whole panel was replaced, and the content that should have faded
   out under the new one went with it in one frame. The name now sits on
   the part that changes (`swapped_as`), and the glass has a key. No
   element of the interface takes its id from a state any more.
2. *A sibling without a key after one that comes and goes is rebuilt.* The
   row of a permission gains a "Changed" mark before its switch when it
   differs from what is saved: the switch moved one place on, was a new
   element, and showed its new state in one frame while every other
   switch slid. Both have keys now. The rule for components: a child that
   is there only in some states has a key, and so has every sibling after
   it that has a transition.
3. *A live picture is drawn when it changes, and a movement asks for its
   own frames.* A `Video` source that the toolkit redraws by itself is
   presented at the rate of the display from the render list of the last
   pass with the new picture put in (`can_reuse_cached_render_list`), and
   such a frame does not take a transition or an animation a step
   further; with it on show the shell also skips its own request for the
   frames of a timeline. So the bar over a stream on the whole screen,
   told to fade by the idle timer, stood until the pointer moved (2
   frames of 16 in a second), and the lists of the Video page opened in
   two or three steps while its camera preview ran. A pulse of our own
   closed that gap at first (a whole pass after each such frame while a
   timeline ran), then a frame asked for by the window for each picture
   (`PictureDriver`, 2026-12-20). Since lurq 0.85 the toolkit closes the
   gap itself: a pass whose timeline draws something else by now does
   not reuse the list (`can_reuse_cached_render_list`), and a playing
   picture's frames carry the frames a movement asks for meanwhile. The
   main window has no pacing of its own for pictures any more; the window
   of a popped-out stream is told of each ("Pictures" in section 6.4). A
   movement over a running stream is to be looked at in the next run on a
   screen.
4. *What leaves takes everything inside it through its way out.* When a
   container with presence keeps a child that was removed, lurq turns the
   whole subtree to its exit animations (`Node::begin_exit`), and keeps
   the child for as long as the longest of them. An exit that moves the
   layout (a row closing its place) therefore plays when the panel or the
   view around it leaves, too. The rule for components: an exit that
   changes a size begins with a fade that is longer than the way out of a
   view (140 ms) and changes the size after it.
5. *A component without a key is known by its turn.* `ctx.mount` matches
   the components of a render with those of the last one by the order they
   are mounted in. The shell mounts the members panel before the title
   bar, the profile card, the notices and the dialogs, so with the panel
   gone or back each of them had another turn, was made anew, and played
   its way in once more: the item of the switcher and the name in it faded
   in again. The shell mounts them with `mount_keyed` now. The rule for
   components: what is mounted after something that comes and goes has a
   key.
6. *What leaves keeps the nodes of the components in it.* A component that
   an element declares and that has not changed is not rendered again: lurq
   (0.85) moves its live nodes from the old tree into the new one. When
   they are in a row that leaves by its animation, the row has taken them
   before, and the new place keeps an empty node for good. Components
   without a key are told apart by their order, so the row of a member who
   goes to another voice room gave its picture's component to the new row:
   the picture was gone there until the window was opened anew. The
   pictures of the window are therefore never taken for unchanged
   (`components/picture.rs`): they are rendered with what they are in, and
   their pixels come from the cache of decoded images.

**The window opens complete.** A keyframe animation plays from the moment
its element is mounted, and at the start everything is mounted at once:
the whole window faded and rose into place in its first third of a
second. That is no movement of anything the user did, and the system
already shows a new window with a movement of its own, so the decision is
that the window has no opening movement. `window::open_complete` makes the
first pass before the window exists, at a clock it then moves two seconds
on: every way in has ended, and lurq never plays an ended one again. What
is mounted later comes in as designed. A test mounts the shell the same
way and finds nothing on its way in at the first frame.

What is not animated, and why:

- *The colour of an icon.* An icon is an SVG with a fill, and lurq has no
  transition for it. (The colour of a text is animated now. The first
  round left it out because a transition on every text makes the tree's
  animation walk visit every text. Measured on the chat with a command
  every 250 ms, a debug build, two runs each: 5.7 and 6.0 ms of work a
  frame with the transition, 5.7 and 6.0 ms without. It costs nothing
  that can be measured, and a window at rest still runs nothing.)
- *A width or a height that follows its content*: the item of the party
  switcher getting its label, a card that grows by a line. A transition
  needs two numbers, and layout decides these. The label fades in; the
  item takes its width at once.
- *A width that is a share of its parent*: the bar of a party's storage.
  The same reason, and a transform cannot stand in for it without the
  width in pixels.
- *A fill that is a gradient.*
- *A tile leaving the grid of a room, a message leaving the chat.* What
  leaves keeps its place until it is gone, and then the rest takes its new
  place in one frame: the grid of the room is laid out anew (three tiles
  become two larger ones), and a message has no height a keyframe could
  name. Only lurq can animate a layout from where it was to where it is.
  Rows of a known height do leave with a movement, see the table.
- The level meter of the microphone follows the sound and has no motion
  of its own.

**The cursor parking slot.** On a stream that fills the screen the pointer
of the mouse is hidden together with the controls: three seconds after it
last moved, and again shown by the move that brings them back. For a
pointer that should go at once there is a place to put it: the *cursor
parking slot*, 168 px wide in the middle of the bar, level with it above
and below, on an opaque ground with a dashed line and the words "Cursor
parking slot" (the owner's wish of 2026-12-22; it was a faint square in the
bottom right corner, and stood out of the line of the bar). The controls
keep to the two halves beside it. The slot takes the pointer from the top of
the bar to the edge of the screen, so a pointer thrown down lands in it.
A pointer that stands still in the slot for 200 ms is hidden and everything
on the picture fades out, and small moves inside the slot bring nothing
back; leaving the slot brings both back. The 200 ms are for the pointer that
crosses the slot on its way from the volume to the buttons. The slot is
drawn only while the controls are, and fades with them. The pointer is also shown again when it leaves the window,
and when the stream leaves the whole screen. It is the toolkit that hides
it: while the controls are away the picture asks for no pointer
(`CursorIcon::None`), and so does what stays on it and has a pointer of
its own, the small picture of the camera and the button of the
diagnostics card. Over another program's window the pointer
shows as ever.

### 6.6 Layout at every size

The window is drawn at 1440 x 900 and must hold from its smallest size to
a maximised 4K screen, at any scale of the system. "Hold" means: nothing
is drawn outside the window or outside its own box, no text lies under
its neighbour or is cut in the middle of a letter, the title and the
buttons of every page and dialog can be reached, and what cannot fit
scrolls inside its own region.

**The smallest window stays 1020 x 640** logical pixels. A laptop of
1920 x 1080 at 150% has 1280 x 672 after the taskbar, so a smaller least
height would be of use to nobody and a larger one would not fit there;
1020 wide leaves the middle panel 720 px beside the left panel (444 px
with the members panel open), which is the narrowest the chat and a
stream tile were laid out for. Below 1360 px a page of two columns has
one, so the smallest window needs no layout of its own beyond the rules
below.

The first version laid out by the numbers of the design: cards and
dialogs of a fixed height, rows of fixed widths, two columns always. At
1020 x 640 content left the window on most pages. The causes, and the
rule that replaced each:

| Cause | Rule |
|---|---|
| A card, a panel or a dialog had the height the design drew it with | A surface is as high as what is in it (`glass`, through a grid of one cell), with the designed height as its least where the design depends on it. What wraps makes it higher |
| Two columns side by side at every width | `split` and `beside` (in `components`): side by side from `TWO_COLUMNS_FROM` (1360 px), under each other below it. `Fit` travels with the tokens, so a view is rendered again only when the window crosses a width that changes a layout |
| A table of five or six columns | Below 1360 px a row has two lines (members, join codes, bans, the audit log): who and what on the first, the rest on the second |
| A text had the width of its content and pushed its neighbours out | Every text is one of four kinds (`theme::typography`): `text` is one line that gives way and ends in an ellipsis; `fixed` keeps its width (a count, a time, "you"); `paragraph` wraps; `excerpt` is a line that is cut by design because the whole is shown elsewhere, and says so with a class, so that an audit does not report it |
| lurq shares what a row lacks by the shrink factor alone, not by size: "5" beside a name of 64 letters went to nothing | The factor of a `text` is its length in letters, so two texts give way in proportion; a short label that must stay is `fixed` |
| A row as wide as its content never asks its texts to give way | A row that holds a name fills its parent (`width(FILL)`) |
| A child that grows (`flex`) takes what is left and makes no sibling give way | A name that should give way last has its own width, and a spacer after it grows |
| A row that had to give way has nothing left to grow: when a part went entirely (`Drop`), the room it freed beyond what was lacking went back to the texts that had been trimmed, never to the spacer before the buttons, and the buttons stood in the middle of the row (the header of a chat at 1020 px, the footer of a stream tile with a note) | What must stand at the right edge is a direct child of the row, and all that may give way is one group before it that grows (`flex(1.0)`) and gives way inside itself: the name, the topic and the line between them in a header; who shares, the note and the count of who watches in the footer of a tile; the volume and the count in the bar over a stream; the name and the mark in a tile of the strip |
| Everything in a row gave way at once | The least important goes first (`shrink_order`), and may go entirely (`ShrinkLimit::Drop`, `shrink_drop_below`): the topic of a channel, the count of people watching, the quality mark of a stream, the label of a button whose icon says the same |
| A dialog was as large as the design drew it | No dialog is larger than the window less 16 px on each side and the title bar (`dialog::room`). One that is higher adapts where it can (the picture of the crop dialog shrinks to 200 px, the grid of the share dialog scrolls and keeps its buttons) and otherwise scrolls as a whole |
| The steps of the first run stood in the middle of the window whatever its height, and their cards are 550 to 673 px high | The card of a step has a head (its title) and a foot (its buttons) that stay, and a middle that scrolls where the window is too low for all of it (`onboarding::step_card`): the smallest window, and a laptop of 1920 x 1080 at 150% or of 1366 x 768, where 20 to 70 px of the middle are out of sight. A step is lifted above the middle of the window only by what the window has over 780 px. A window lower than the head, the foot and 160 px of the middle scrolls the whole step |
| A page of settings was as wide as the window: on a 4K screen at 100% a switch stood 3000 px from its name | A page of Settings and of the settings of a party is 1720 px wide at most (`metrics::PAGE_MOST`), beside its navigation |
| A card over the stage (diagnostics) had its designed size | What lies over the middle panel is given the panel's size (`metrics::main_panel`): the diagnostics card has one column where two do not fit, a fixed head, and a body that scrolls |
| The diagnostics overlay takes no input and so cannot scroll | In a low window it drops whole parts, the least important first: freezes, then streams, then voices |
| A layer was positioned by a number of the design (`absolute(0, top, FILL, FILL)` reached 40 px past the chat) | A layer is laid out inside what it covers |
| The name of the party in the title bar had no limit | 220 px, then an ellipsis |
| Another language says the same with more words (`tests/translated.rs` draws every screen in a made-up one, 40 % longer) | A dialog grows with its sentences (`Height::AtLeast`), a hint wraps, a button and a list have a least width instead of a fixed one. Where only one line fits (the tiles of a room in the smallest window, the numbers of the diagnostics, a row of the voice block) the text ends in an ellipsis: the list `TIGHT` in that test names every such place |

The full text of a name that ended in an ellipsis is one click away
everywhere (the card of a member, the settings of a party, the list of
rooms). The name of a file has no such place: a tooltip says all of it
where it was cut.

**How it is checked.** `tests/layout_sizes.rs` lays out every screen,
dialog, menu and page of the fixtures at nine sizes from 1020 x 640 to
3840 x 2160 without a window and holds each to the rules the end-to-end
runner applies to the running client: nothing outside the window, no text
outside its box, no text without room, no text cut to less than its
usual width (an `excerpt` excepted), nothing over its neighbour. The same
screens are checked with the longest names a party admits (64 letters in
one word, Latin and Cyrillic, a long party name, German-length labels;
`fixtures::with_long_names`, `glass_shell --long-names`). Pictures of all
of them at 1020 x 640, 1280 x 720, 1600 x 900, 2160 x 1350 and 3840 x 2160
were looked at once (2026-12-20); a picture is the only check of what a
rule cannot say, such as a page that holds but looks empty.

Two rules have tests of their own, because the audit cannot see them
(nothing is out of its box when a button stands in the middle of its
row, or when a button is below the fold): `tests/right_edge.rs` holds the
buttons of the headers, of a stream tile and of the bar over a stream at
the right edge at 1020 and 1180 px, with short and with the longest
names, and `tests/onboarding.rs` holds the title and the button of every
step of the first run inside the window at 640, 672 and 720 px of height.
The end-to-end runner audits the running client at the smallest size,
1280 x 720, 1600 x 900, 2160 x 1350 and maximised.

What the scale of the system changes is the number of logical pixels:
a 4K screen at 200% is the window at 1920 x 1080. Larger text inside an
unchanged window is another matter (section 6.7).

### 6.7 The keyboard, names and contrast

**One building block.** `components/control.rs` makes every control:
`control()` is a stop of Tab that Enter and Space press, `filled()` the
same on the accent, `stop()` one that does not look like a button.
`arrows()`, `menu_arrows()` and `grid()` make one stop of Tab of a list, a
menu or a set of choices; `hangs()` is what every menu and list of a field
opens with; `dragged()` gives what is dragged its arrows; `named()` ends
the chain of a control that shows no text. A component makes no button of
the toolkit's by itself.

Two tests walk every fixture screen, dialog and menu at two sizes
(`tests/keyboard.rs`). One clicks everything that answers a click, then
goes through the same screen with Tab and the arrows and presses each
stop: a command only the mouse can send fails it. The other fails for a
stop without a name.

**The keys.**

| Where | Key | What it does |
|---|---|---|
| Anywhere | Tab, Shift+Tab | To the next or the previous control, in the order the window is read. A list, a menu, the tabs of a page and a set of choices are one stop |
| | Enter, Space | Press the control |
| | Escape | Closes the topmost thing that is open, one at a time, and gives the keyboard back to what opened it |
| | Alt+Left, Alt+Right (Cmd+[, Cmd+]) | Back to the place before, and forward again. So do the two side buttons of a mouse |
| | Menu key, Shift+F10 | The menu of a voice room, a text channel, a message or a picture; the card of a member |
| A list, tabs, choices | Arrows | To the next or the previous |
| | Home, End, Page Up, Page Down | To the ends, or a page on |
| Rows with several controls (parties, messages, channels of the settings, emoji) | Up, Down | To the row above or below, at the same place in it |
| | Left, Right | Along the row |
| A menu, the list of a field | Up, Down | Through the rows, from the end round to the beginning |
| | A letter | To the next row that begins with it |
| A dialog | Enter | Its default button, unless a button has the keyboard. A question about what cannot be undone has no default, and starts on the button that leaves |
| The messages of a chat | End | To the newest message. Tab leads from the messages to the button there, where it is on show, and then into the composer; pressing it leads into the composer too |
| The composer | Enter, Shift+Enter | Sends; a new line |
| | Up, Down, Enter, Tab, Escape | In the list of mentions: choose, take, close |
| The chat, unless another field has the keyboard | Ctrl+V (Cmd+V) | Pastes into the composer: files and a picture are attached |
| The viewer of a picture | Left, Right | To the picture before or after it in the message |
| The search of the emoji | Down | Into the emoji |
| Your own name in a room | Enter, F2 | Renames you in this party |
| A slider | Arrows, Home, End | Moves it; to its ends |
| A picture that is being adjusted | Arrows | Move it; the slider under it zooms |
| The description of a party in its settings | Enter, Ctrl+Enter (Cmd+Enter) | A new line; saves |
| The streams in the strip under a stream | Left, Right, Home, End | To the previous or the next, to the ends: one stop, which Tab enters at the one on show. Enter and Space watch it, the menu key opens the card of who shares |
| The camera over a stream | Arrows | To another corner |
| A popped-out stream | Tab | Shows its controls |
| | Arrows, Shift+arrows | Move the window; change its size |
| Channels and roles in the party's settings | Move up, Move down | In the menu of a channel, and beside the name of a role: what dragging does |
| While talking | The shortcuts of Settings > Hotkeys | Work whatever has the keyboard |

**The ring** shows only while the last thing a person used was the
keyboard. A click never gives a control the focus, and it takes the focus
from the field the caret was in, so a key typed after a click presses
nothing. A menu or a dialog that the mouse opened leaves the focus where it
is; the first arrow or Tab goes into it. The ring lies inside the edge of
its control, because a list cuts off what reaches out of it. Without the
keyboard the window draws what it drew before.

**Shortcuts against buttons.** The platform reads a global shortcut by
itself, so the window hears the same key as well. The root of the window
drops a key that belongs to a shortcut in force, before any control sees
it, unless a text field has the keyboard. Push to talk and push to mute are
in force in a room and in their own mode only. Somebody who talks with
Space presses buttons with Enter during a call. A side button of the mouse
that is a shortcut does not lead back: any chord with it, push to talk or
push to mute while it is the chosen mode, whether in a room or not, and
every button while a shortcut is being chosen. The keys lead back always.

**Names.** A control that shows no text is called by a message of
`l10n/en/ui/controls.ftl`, which its tooltip shows after a rest of the
pointer and at once under the keyboard. The name, the role and the state
(on, open, chosen, off) stand on the element under the keys of the
toolkit's semantic tree. They are there only in a build with the feature
`mcp`; lurq drops them otherwise.

**Contrast.** `tests/contrast.rs` finds the ground under every text and
icon the fixtures draw, in the eight lights, and asks for WCAG 2.2 AA: 4.5
for a text, 3 for a large one, an icon, the mark or the thumb of a control
and the ring. Glass is measured as what is drawn under it. A control that is off is
dimmed as a whole, which WCAG exempts. Two edges are fainter than 3 to 1 and
were left as they are, because more than the edge tells what they are: the
outline of a field (1.6 to 1; it has a label, a placeholder or an icon) and
the track of a switch that is off (1.7 to 1; its knob is white).

**Colour alone** still tells one state from another at the dot of a
presence: online, idle and do not disturb have one shape. The word stands
in the profile card, and beside a member who is in no room.

**Larger text and high contrast** of Windows are not followed. lurq fills
the size of the text in from the system on iOS only, and takes high
contrast for "light", which this client has no theme for.
`Theme::set_text_scale` would scale every text of `theme::typography` but
that of the input fields. The rows, buttons and dialogs have fixed heights
and would have to grow with it: with nothing else changed, texts leave
their boxes or are cut short on 39 of the 85 fixture screens at 125% (13
at 100%, those with the longest names a party admits) and on every screen
at 200%.

## 7. Platform shells

| Concern | Windows | macOS | iOS |
|---|---|---|---|
| Host | Rust executable on lurq's desktop shell | Rust executable in an app bundle, same shell | Rust executable in an app bundle, same shell ([18](18-ios-client.md) section 2) |
| Tray / status item, menus | Yes. The icon is the mark on its square, in the size the taskbar draws at its scaling when the client starts | Yes. The icon is the mark alone, as a template picture: the system gives it the colour of the menu bar | — |
| Global hotkeys and push-to-talk | The state of the keys, polled every 8 ms as the C++ client does (`GetAsyncKeyState`): it gives key-up and bare keys, and works while a full-screen game has the focus | The state of the keys, polled in the same way (`CGEventSource`); while another application is in front it needs the Input Monitoring permission, asked for when the user chooses push to talk or a shortcut of their own | — |
| Deep links (`parties://`) | Registry registration | Bundle URL scheme | URL scheme and universal links |
| Single instance | Yes; second launch forwards its link | Yes: a socket and the lock of a file | — |
| Sleep inhibit during voice | Yes | Yes | Idle timer disabled |
| Notifications | Toasts | User notifications | Local now; push after launch through a relay (see [09](09-feature-parity.md)) |
| Updates | An installer the client starts; see [11](11-quality-and-release.md) | The client puts the new bundle in its own place; see [11](11-quality-and-release.md) section 6.1 | App Store / TestFlight |
| Secrets | DPAPI-backed credential | Login keychain | Keychain |
| Passkeys and hardware keys | System WebAuthn interface (`webauthn.dll`) | Hardware keys: over USB, asked by the client's own dialogs (the USB part is not written yet). Passkeys: later, through AuthenticationServices; the bundle is associated with the product's domain | AuthenticationServices; associated domain |

`apps/parties-desktop` is the Windows column, without sleep inhibit, and of
the macOS column what `src/os/macos` has: the menu bar icon, the keys, the
links, the start at sign-in, the notifications, the keychain and the
proportions of a popped-out stream. The
window, its lights and the pages up to the settings were looked at on a Mac
once (2026-12-22); the menu bar icon, the Dock, the keys, the links, the
notifications and the microphone were not yet. The updater of both is
`src/updates.rs`; what installs is `apps/parties-setup` on Windows and
`src/os/macos/installer.rs` on a Mac
([11](11-quality-and-release.md) sections 5 and 6). Passkeys and hardware keys are written and have not met a real
authenticator yet ([13](13-profiles-access-and-hardware-keys.md) section
7.5). Everything of the operating system is
behind small traits in it, and the macOS column is a second set of
implementations. What every shell needs and no system answers is in `crates/parties-shell`,
once for the desktop and the phones: when a change in a party is a cue or a
notification (`facts`) and the task that finds the changes (`follow`), the
check of a `parties://` link and its wait for the end of the first run
(`links`), and the name a file of another member is saved under
(`file_names`). What the table leaves open and the shell settles:

- **One client per data directory.** The first client owns a named pipe
  whose name is made from its data directory; a second start writes one
  bounded message into it ("come to the front", or a join link, which is
  checked as one) and ends. A client started with another data directory is
  another client. The name of the pipe can be worked out from the path of
  the data directory, so another account on the same machine could make
  the pipe first. A second start therefore asks the system which process
  serves the pipe it opened and whether that process runs as the same
  user, before it writes anything; a pipe of another account is handed
  nothing, and the client starts as the first of its own account without
  the check, which the log says. The refusal itself has not been tried
  with a second account: the tests run as one user. On macOS the pipe is a
  socket in the user's temporary directory, and the first client is the one
  that holds the lock of a file beside it, so a crash leaves nothing in the
  way of the next start.
- **Only the installed client registers with the system.** The autostart
  entry (the per-user `Run` key), the `parties://` handler and the name of
  the notifications are written by a client on the default data directory
  and by no other. The handler passes the link as the only argument of
  `--open-link`, and a command line with that option and anything else is
  refused: a link is text of a web page.
- **What macOS does in its own way.**
  - *A bundle.* The microphone, the notifications and the links belong to
    `Parties.app`, by the identifier and the `Info.plist` of it
    ([11](11-quality-and-release.md) section 5.6). A bare executable
    has none of the three and says so in the log.
  - *The buttons of the window* are the system's three lights at the left
    end of the title bar, put by the toolkit where the bar marks its
    buttons. In full screen the bar has none.
  - *Closing and quitting.* The red light closes the window, to the menu
    bar when that is set. Command+Q, "Quit" in the Dock and the end of the
    session end the client. The toolkit reports the light, the Dock and the
    end of the session as one request; what tells them apart is whether
    the last event of the application is a click or a key of the last
    second. The toolkit also answers the end of the session with "not
    now" before it closes, so the user may have to sign out twice; that
    is its to change.
  - *The window of a popped-out stream* keeps its proportions through
    `contentAspectRatio`, `contentMinSize` and `contentMaxSize`, which are
    about the picture and leave a title bar out. AppKit forgets the first
    of them whenever the toolkit's window sets its steps of resizing or
    its style, and winit does one or the other as a drag begins, at each
    step of it and as it ends; so the shell says all three again at each
    of these. The narrowest and the widest width are pixels, as on
    Windows, and become points by the scale of the screen the window is
    on. AppKit makes whole points of a size, so the proportions are right
    to within a point. A window pulled by its right edge grows upwards and
    downwards alike, and so for each edge; on Windows its top stays.
    Tried on a Mac with a screen of two pixels to a point (2026-12-23,
    [spike 002](../spikes/002-macos-window-proportions.md)): the client's
    own window, dragged by AppKit's own loop with events the program sent
    to itself. **Not tried**: a drag with the pointer of a user, a screen
    of one pixel to a point, a move between two screens, and Macs of
    Intel. AppKit took hold of the right edge of such a window up to three
    points inside of it. The zones the window draws for its edges are six
    points wide and start nothing themselves on macOS, where the toolkit
    has no way to: by the code, a press on their inner half does nothing,
    under a pointer that says it would.
  - *The Dock.* Going to the client, in the Dock or from the keyboard,
    brings a window back that was closed to the menu bar.
  - *The icon in the menu bar* is made once the event loop runs, because
    the system takes none before.
  - *The start at sign-in* is a launch agent, a file in
    `~/Library/LaunchAgents`, listed under "Login Items" in the system's
    settings.
  - *The words.* A text that names a thing of Windows has a second one for
    the Mac, whose name ends in `-mac` (the menu bar for the tray, Option
    and Cmd for Alt and Win, iCloud Keychain for Windows Hello).
  - *The codes of the keys* are those of Windows on both systems, so the
    names, the first chords and the check for a shortcut in the window
    are the same code; one table says which key of a Mac has which.
- **"Start minimised" is for a start by the system.** The autostart entry
  passes `--autostart`; only such a start goes straight to the tray, and
  only when there is a tray icon. The window is then made without being
  shown (`StartOptions::hidden`), so nothing of it is seen before it is
  opened from the tray. A close goes to the tray under the same
  condition; without an icon it quits, as the C++ client does.
- **Shortcuts.** Held actions and toggles follow the rules of the C++
  client (`hotkey_combo.h`), with up to four keys. The chords of a new
  installation are the ones the Hotkeys page shows. Push to talk and push
  to mute are watched only in their input mode. A capture for the page
  ends when the page or the view changes, when the window loses the focus
  and after ten seconds; keys another action has are not taken from it:
  the page asks which of the two keeps them. A shortcut can be unset from
  the page. On a Mac whose user has not allowed Input Monitoring the page
  says above the shortcuts that they work only while the client is in
  front; its button makes the system ask, or opens the page of System
  Settings for a user who refused before.
- **Links from outside.** Wherever a link comes from (an argument, a second
  start, an event of the system), it is checked as a join link, at most
  `MAX_LINK_LEN` bytes long, and put into the join dialog. While the first
  run is not over the dialog cannot open, and the newest link waits for it.
  The window does not ask the host of such a link anything before the user
  acts.
- **Cues and notifications.** The shell follows the engine's state and
  plays the cues where the C++ client plays them, on an output of its own
  that is open only while a cue sounds, until the engine's audio plays
  them. The App page has a card for what is heard and one for what the
  system shows (`docs/design/specs/notification-settings.md`), and a
  switch of the one changes nothing of the other:

  | Happening | Sound | Notification |
  |---|---|---|
  | A message mentions the user | `sound_mentions` | `notice_mentions` |
  | Somebody joins the user's room | `sound_room` | `notice_room` |
  | Somebody leaves it | `sound_room` | None |
  | A stream of somebody else starts in it | `sound_streams` | `notice_streams` |
  | The user's own share falls behind (section 5.1) | None | `notice_own_stream` |
  | What the user does, connecting, disconnecting | Always | None |

  A new client has every sound on and every notification off: the owner's
  word of 2026-12-26. A notification is shown only while the window is
  not in front. The sounds play at the volume of their slider, and not at
  all with the sound "Off", which leaves the notifications as they are.
  "Do not disturb", chosen in the presence menu, is kept in the client
  database, silences every notification and the sounds of what others do,
  and is sent again to a party each time the client connects to it.
  A sound of what others do is not started while the same one still plays
  (`CuePlayer::play`): twelve messages at once, the most a server takes
  from one member, are as loud as one, and others never take all the
  voices of the player from the sounds of what the user does. The user's
  own share sounds like a stream of somebody else and is a cue of its own
  (`Cue::ShareLive`), so each is heard while the other still plays.
  Channels have no setting of their own yet.
  A phone has the same settings with the same defaults, and shows only the
  switches of the three notifications about others: it plays no interface
  sounds and shares nothing.
- **What a mention is.** It is read from the unread markers of the engine:
  a channel whose count of unread mentions rose, with a newer message,
  while the session stayed signed in. What a sign-in finds waiting is not
  news, and neither is a count that is back because the server refused to
  take the channel as read. The engine raises
  the count in the chat on show too, and the window takes it back when it
  marks the message as read, so the shell asks the window which chat it
  shows (`LiveCore::chat_on_show`): with the window in front, a mention
  there has neither sound nor notification, wherever the chat is scrolled
  to. In front on another channel, on a voice room or on another page it
  has its sound. The notification names the channel and not the author,
  which the marker does not say. A phone asks for no chat: it plays no sound of
  its own for a mention, and shows its notifications only while the user is not at the
  window.
- **A key file** is, for now, the text file the backup step saves: the
  recovery phrase. Choosing it puts the words into the boxes of the phrase.
- **Audio.** The shell gives the engine the audio devices of the machine,
  or with `--audio none` silent ones (no device is opened, nothing is
  played), or with `--audio speakers` the speakers alone: no input device
  is listed or opened, as on a machine without a microphone, and the
  client says once that the microphone cannot be used. The last is for a
  trial that is to be heard and must not listen. The sound of a share
  (section 5.1) is captured only with the machine's video and with
  `--audio system` or `--audio speakers`.
- **Video.** The shell gives the engine the video of the machine (Windows
  Graphics Capture, the cameras of Media Foundation, the built-in codecs,
  hardware first), which first ran for a sharer on 2026-11-15 (section
  5.2.1) and for a viewer, with NVDEC, the same day. `--video none`
  gives it test patterns and the software codecs instead, as `--audio
  none` gives it silent devices: a trial and the tests capture no screen,
  no window and no camera and do not ask the graphics card to encode or
  decode. Like `--audio none` it needs neither a data directory of its own
  nor a debug build: it opens less of the machine, not more.

## 8. Closing the Apple gaps

| Gap today | Plan |
|---|---|
| Push-to-talk and hotkeys on macOS | Written (section 7), to be tried with the permission given |
| Camera on macOS and iOS | Written for macOS with AVFoundation (section 5.8), to be tried in a room; iOS in Phase 6 |
| Multi-stream viewing on Apple | Same grid as Windows, Phase 3 |
| Chat attachments on Apple | Cross-platform file dialogs and the iOS document picker, Phase 4 |
| In-app share picker on macOS | Done with ScreenCaptureKit (section 5.1) |
| iOS publishing (screen, camera) | Camera in Phase 6; screen through ReplayKit after launch |
| CallKit and notifications on iOS | Written, not run: [18](18-ios-client.md) section 2 |
| Localisation | Done for every platform the window runs on (section 6.3); a macOS or iOS shell takes its own texts from `l10n/` in the same way |

New in the redesigned client, specified in
[13](13-profiles-access-and-hardware-keys.md): a member list that shows who
is online and offline, profile pictures, renaming yourself in place, join
codes, signing in with a hardware key, and keeping the identity key in a
passkey.

## 9. Budgets

| Metric | Target |
|---|---|
| Mouth-to-ear delay, good network | ≤ 150 ms |
| Added video latency over capture + encode + network + decode | ≤ 1 frame in the UI path |
| Idle CPU in a voice room, nobody talking | < 1% of one core on a current laptop |
| Memory, voice only | No more than the C++ client on the same machine, and at most 100 MB |
| Memory, watching one 1080p stream | At most 220 MB, plus at most 150 MB of GPU memory |
| Growth over an eight-hour session | None beyond the cache budgets |
| Allocations per audio or video frame in steady state | Zero; one exception, the network of the noise suppression (below) |
| Cold start to usable UI | < 1.5 s on desktop |

These are targets to measure against the C++ client on the same hardware
during Phases 2 and 3.

**What noise suppression costs** ([spike 007](../spikes/007-deep-filter-net.md)):
0.7 to 0.9 ms for every 10 ms of an open microphone on a desktop processor of 2022.
That is 8 % of one core, and more than the row for an idle voice room allows by
itself; a muted microphone costs nothing of it. `tract`, which runs the network,
allocates 260 times a block and frees as often. The client is 36 MB larger. All would go down with a
runtime written for this one network; nobody has decided that.

The diagnostics are inside these budgets. What they added to the paths
that run whether or not anybody looks:

| Where | What | Cost |
|---|---|---|
| `parties-video`, receive | The freeze classifier (`freeze`): a lock held for a few comparisons per frame handed to the decoder and per picture shown, and 32 freezes of 24 bytes in the statistics; a line in the log for each freeze | Two uncontended locks a frame; no allocation |
| `parties-video`, send | A count of the frames the encoder produced | One addition a frame |
| `parties-media`, playout clock | The jitter it already computes is kept | One store a frame |
| `parties-core`, voice | Per track of the room: datagrams received, lost and late | Three additions a datagram |
| `parties-audio`, worker | Whether somebody looks at the diagnostics | One atomic read a step (2 ms) |
| `parties-core`, session | One more channel the task waits on | Nothing while it does not fire |
| `parties-ui`, driver | A count of the pictures drawn per stream on show | One uncontended lock a picture drawn |

And only while a diagnostics view is on show: once a second per session
the statistics of its connection (one copy of the transport's counters and
of the congestion controller's state) and a list of its tracks; four times
a second eleven atomic stores per source of the audio worker; once a
second one turn of the window; and for the overlay one `LinkReport`
request a second to the server of the session it is about. None of this
was measured as processor time yet.

### 9.1 First measurement (2026-11-16)

One machine (32 logical processors, an NVIDIA RTX 5090), the server and
two clients on it, a build with optimisation and with debug checks still
on, windows of 1800 by 1125 pixels, `--audio none`. Processor time is in
percent of one core over 15 to 25 seconds; the graphics card by kind of
engine, from the system's counters. The shared screen showed the two
windows, one of them the stream itself, so its picture kept changing.

| What ran | Processor | Memory | GPU memory | Graphics card |
|---|---|---|---|---|
| Server, idle | 0.0% | 17 MB | 0 | idle |
| Server, forwarding one stream to one viewer | 1.2% (1080 lines), 2.2% (1600 lines) | 18 MB | 0 | idle |
| Client on Home, idle | 0.1% | 289 MB | 271 MB | idle |
| Sharing a 2560x1600 screen at 1080 lines, 60 a second, own tile on show | 12.6% | 381 MB | 518 MB | 3D 6%, encode 21% |
| The same at its own 1600 lines | 15.2% | 403 MB | 558 MB | 3D 4%, encode 34% |
| Watching it at 1080 lines (NVDEC, 60 shown, decode 0.9 ms) | 17.7% | 453 MB | 767 MB | 3D 4%, decode 7% |
| Watching it at 1600 lines (NVDEC, 59 shown, decode 2.3 ms) | 20.7% | 492 MB | 799 MB | 3D 3%, decode 11% |
| Sharing with nobody watching and the own tile off screen, a still screen | 1.1% | 401 MB | 558 MB | encode 6% |

What it says against the targets:

- **Processor time is fine.** An idle client costs nothing to speak of,
  and a stream of 60 pictures a second costs a fifth of one core on
  either side, most of it the copies the window still needs (section
  6.4).
- **Memory is far over.** The target for watching one 1080p stream is
  220 MB and 150 MB on the graphics card; measured are 453 MB and
  767 MB. An idle window alone holds 289 MB and 271 MB, against 100 MB
  for voice only. Nothing here has looked for where it goes yet.
- **Sharing again and again looked like a leak of graphics memory, and
  is not one.** The process's counter
  (`\GPU Process Memory(pid_*)\Dedicated Usage`, what Task Manager
  shows) grows by one buffer of the captured size with every share
  (+31.9 MB at 3840x2160), and by one of each size a window had while
  it was shared, which made the window's growth irregular. The cause is
  Windows Graphics Capture: each frame pool that was filled leaves one of
  its buffers charged to the process after the session and the pool are
  closed and the device is gone; a bare session (make a pool, start,
  close) does it, whatever the adapter, the order of the `Close` calls,
  the session's options, the thread or a `Flush`. The memory is not
  held: in the same rounds the process's own use (DXGI's
  `QueryVideoMemoryInfo`) and the whole adapter's (`nvidia-smi`) stay
  flat, and the counter's excess goes with the process. The GPU memory
  in the tables below is that counter's too: after several shares in
  one run it overstates what the process holds by one such buffer per
  share.
  `parties-video`'s `tests/share_leak.rs` shares a screen in a loop and
  asserts the process's own use; its counter is printed, not asserted.
  Read GPU memory from DXGI or the adapter, not from that counter.
- **A watched stream was still received and decoded when the room was
  not in view** (the viewer in a text channel: decode at 2% for a still
  screen, the pictures not copied). The window kept the stream it
  opened as a wish while the user was in the room; rule 5 of
  [02](02-target-architecture.md) section 10 wants nothing decoded that
  nobody sees. Changed since: the wish follows the view
  (`route::video::wanted_stream`, section 6.4), so the stream is given
  back while its room is not what the window draws or the window is not
  on the screen, and asked for again on the way back. Seen in the
  window (a debug build): the viewer's decode engine went from 5% to
  idle and its GPU memory from 774 MB to 278 MB in a text channel, and
  both came back with the room, a picture within a quarter of a
  second. Changed again since the sound of a stream is played: the
  stream stays watched and only its pictures are turned off, so that
  its sound goes on (section 5.2); what the decoder and the memory do
  is the same, and was not looked at again in the window.

**Where the memory goes (2026-11-16, second run).** The build above had
debug checks on in every crate, which also turns on wgpu's validation and
the Direct3D 12 debug layer (`InstanceFlags::from_build_config`): about
160 MB of the idle client's working set. From here the dependencies are
built without them (`--config profile.dev.debug-assertions=false`, the
`parties` binary itself keeps them). Same machine, windows of 2160 by 1350
pixels (scale 1.5), a 3840x2160 screen shared at 1080 lines and 60 a
second, AV1 on NVENC and NVDEC, `--audio none`. Working set and private
bytes are the process's counters, GPU memory the system's dedicated usage
per process; the heap is counted by the allocator (feature `heap-count`),
wgpu's own allocations by its allocator report (`--log-memory`); the bare
window is `crates/parties-ui/examples/memory_baseline.rs`.

| Part (wgpu renderer) | GPU memory | Private bytes | Working set | Heap |
|---|---|---|---|---|
| A bare wgpu window on Direct3D 12, configured as lurq does, nothing drawn | 278 MB | 335 MB | 94 to 133 MB | |
| of it: wgpu's memory blocks for `MemoryHints::Performance`, 192 MiB reserved for under 1 MiB used | about 180 MB | about 185 MB | | |
| lurq with an empty tree | 270 MB | 358 MB | 129 MB | |
| The client on Home (lurq's atlas and buffers: 9 MiB) | 270 MB | 365 MB | 158 MB | 7 MB |
| Sharing: adds the capture ring (4 textures of the screen's size, 126 MiB at 3840x2160), the scaler's targets (32 MiB), the Direct3D 11 device and NVENC | +335 MB | +386 MB | +64 MB | 15 MB |
| Watching: adds NVDEC with its CUDA context, the decoder's surfaces, the NV12 pool and the streamed picture (before the decoder's cuts below; the decoder alone now 227 MB of GPU memory) | +496 MB | +653 MB | +158 MB | 25 MB |

The same client on lurq's own Direct3D 12 renderer, which was the default on
Windows from 2026-12-16 to 2026-12-23 and reserves no large blocks:

| State | wgpu: working set, private, GPU | lurq's DX12: working set, private, GPU |
|---|---|---|
| Home | 158, 365, 270 MB | 125, 202, 123 MB |
| In a voice room | 150, 362, 277 MB | 126, 200, 124 MB |
| Sharing | 222, 751, 612 MB | 201, 591, 461 MB |
| Watching | 316, 1018, 773 MB | 290, 865, 623 MB |

The private working set (what the task manager calls memory) of the
client in a voice room on that renderer is 60 MB. Its captures of the room,
the share, the watched stream and the menus looked the same as on wgpu;
it went when its author gave it up (decision D-33).

Measured again on 2026-12-23 with lurq 0.85, which asks wgpu for memory
sparingly: the first screen of a new client, without the debug checks of the
libraries, 20 seconds after the start, in a window off the screen, both
clients at once, the last two of three runs alike:

| Renderer | Working set | Private | GPU |
|---|---|---|---|
| wgpu | 145 MB | 181 MB | 93 MB |
| lurq's DX12 | 112 MB | 188 MB | 111 MB |

So going to wgpu costs about 33 MB of working set and gives back 18 MB on the
graphics card. A share and a watched stream were not measured again.

Two buffers in place of three in the capture's frame pool changed nothing
(the system's buffers are not charged to the process), so it stays at
three.

Leaving and watching again gives the memory back, but for about 20 MB of
private bytes that stay the same over further rounds. By the system's
counter every share seemed to leave one texture of the captured size on
the graphics card (32 MB for the 3840x2160 screen, about 11 MB for a
window of 2160x1350, on both renderers); that is the counter, not memory
that is held: see the point about it in the list above.

**The decoder's memory (2026-11-16, third run).** Measured headless by
`parties-encdec`'s `tests/decoder_memory.rs` (ignored; RTX 5090, driver
617.42), as the process's own use of the adapter through DXGI
(`QueryVideoMemoryInfo`, local segment). CUDA's allocations do go through
the system's video memory manager: DXGI, the per-process counter and
`nvidia-smi` all saw a context and a decoder made and dropped three times
alike (to 4 MB). A 1080p AV1 stream on NVDEC held 517 MB: the CUDA
context 449 MB, of which 252 MB was the stack the driver reserves for
every thread the GPU can run (1 KiB each), and the session 68 MB (13
decode surfaces where the stream needs 9, two output surfaces). Each
watched stream made its own context. Now the context is made without a
stack (the decoder runs no kernel; a kernel that needs one gets it at
launch), the session has the parser's minimum of surfaces and one output
surface, and every decoder of the process shares one context, destroyed
with the last decoder (made again in about 70 ms): one stream holds
**227 MB** (context 180 MB, session 47 MB), two 272 MB (1033 MB before),
none 0, and decoding takes as long (1.5 ms per picture). A 2160p session
is 139 MB (AV1), 151 MB (H.265), 109 MB (H.264) on top of the context;
the session is made for the stream's size, not for the largest.

The vendor-neutral alternative costs less. Media Foundation, as the
registry makes it (no device), decodes H.264 and H.265 on the processor
(no decode engine ran) and holds no GPU memory. Given a Direct3D 11
device (DXVA, `MftDecoder::with_d3d11`), it decodes on the GPU, AV1 too,
in 68 MB for a 1080p AV1 stream, device included (45 MB H.265, 49 MB
H.264, 235 MB AV1 at 2160p), and gives all of it back; but reading the
picture back costs more than NVDEC's copy: 2.0 ms per 1080p picture
against 1.2 to 1.5 ms, 6.2 ms against 3.4 ms at 2160p. On the Radeon, AMF
and Media Foundation with a device cost the same (about 130 MB for 1080p
AV1, mostly shared memory, 5.5 to 6.3 ms). Since 2026-12-22 Media
Foundation is given that device when it is the decoder's turn and a card
draws (section 6.4). Proposed, not done: now that the window draws the
decoder's textures and nothing is read back, make it the first decoder on
Windows, ahead of NVDEC, for its smaller memory; it was not measured
against NVDEC on that path.

The client measured again after the decoder's cuts (the same day, the
same build flags, working set and the system's GPU counter, one share
per run so that the counter is not off):

| State | wgpu: working set, GPU | lurq's DX12: working set, GPU |
|---|---|---|
| Home | 154 to 166 MB, 277 MB | 125 MB, 123 MB |
| In a voice room, not watching | 180 MB, 277 MB | 151 MB, 124 MB |
| Sharing a 3840x2160 screen at 1080 lines | 266 MB, 662 MB | 224 MB, 511 MB |
| Watching it (NVDEC) | 316 MB, 497 MB (was 773) | 287 MB, 347 MB (was 623) |

Processor time while watching is 17% to 18% of one core on either
renderer, 6% to 12% while sharing.

Against the targets: voice only is met as a private working set (60 MB)
and over as a working set (125 MB), which a bare window on the same driver
nearly reaches by itself (93 to 107 MB); watching is over by the decoder,
not by the window: 227 MB of GPU memory for the decoder alone, against
150 MB for the whole client, of which 180 MB is a CUDA context that no
setting found here makes smaller. Proposed, not adopted: count "memory"
as the private working set and give GPU memory its own rows, voice only
at most 150 MB of GPU memory, and for watching state the decoder's share
separately.
