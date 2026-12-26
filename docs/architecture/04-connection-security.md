# 04 — Connection security: review and design

> Status: Draft — 2026-11-10. Review of the C++ implementation at commit
> `df60746`; line numbers refer to that commit. The two critical findings were
> re-checked by hand against the code.

## 1. Scope and method

The review covered everything between a UDP packet arriving and a request
being executed: QUIC and TLS configuration, server trust, user
authentication, admission of connections, authorization of every control
message, resource limits, secrets at rest on both sides, the connectionless
server query, and the update channel. It read the code, not the docs.

Each finding is tagged **Impl** (a bug a careful rewrite removes) or
**Design** (the protocol or trust model must change). The right-hand column
points at the section of this document, or the document, that closes it.

## 2. Findings in the current implementation

### Critical

| ID | Finding | Evidence | Tag | Closed by |
|---|---|---|---|---|
| F1 | **The login signature can be relayed to another server.** The client signs only `public key ‖ display name ‖ timestamp`. Nothing ties the signature to the server or the connection. Any server a user connects to can replay that login to a different server within the 30-second window and act as that user there, including as owner. The replay guard is per server and does not help. | `client/src/app_core.cpp:900-903`, `server/src/server.cpp:463-475` | Design | §5.1 |
| F2 | **Unauthenticated memory exhaustion through file streams.** The third and later bidirectional streams become file streams without an authentication check. Their data is appended to a buffer with no limit until the stream ends; the 50 MB cap is checked afterwards. Eight streams per connection, unlimited connections. | `server/src/quic_server.cpp:866-896`, `1218-1222`; `server/src/server.cpp:274` | Impl | §6, §8 |

### High

| ID | Finding | Evidence | Tag | Closed by |
|---|---|---|---|---|
| F3 | No limits before authentication: `max_clients` and `listen_ip` are read from config but never applied, there is no auth deadline, and no per-address cap | `quic_server.cpp:253-365`, `781-811` | Impl + Design | §6 |
| F4 | Unbounded application queues and no rate limit on control messages (only keyframe requests are limited). Frames up to 1 MiB are queued even before authentication | `quic_server.cpp:1110-1136`, `908-919`; `server.cpp:182-187` | Impl | §8 |
| F5 | The server password can be guessed without limit (a failed attempt neither disconnects nor delays) and is sent as plaintext inside TLS, so a man in the middle on a first connection learns it | `server.cpp:477-489`; `app_core.cpp:922` | Design | §5.3, §6 |
| F6 | There are no bans. A kicked user reconnects immediately, and a ban on a key would be useless because a new key is free | `server.cpp:1054-1081` | Design | §6.3 |
| F7 | Most permission bits are never checked: `Speak`, `SendText`, `UploadFiles`, `ShareScreen`, `ShareWebcam`, `MuteOthers`, `DeafenOthers`, `ManagePermissions`, `ManageServer`. The defaults claim ordinary users cannot send text or share; the server lets them | `common/include/parties/permissions.h:15-32` against `server.cpp` | Impl | [05](05-permissions-and-roles.md) §7 |

### Medium

| ID | Finding | Evidence | Tag | Closed by |
|---|---|---|---|---|
| F8 | Any user can pin or unpin any message | `server.cpp:1484-1548` | Impl | [05](05-permissions-and-roles.md) |
| F9 | Text channels and attachments have no access control: history, search and downloads accept any id; attachments of deleted messages stay downloadable; chat is broadcast to every session | `server.cpp:1432-1481`, `1585-1647`, `306-334` | Design | [05](05-permissions-and-roles.md), [03](03-protocol-v2.md) §7 |
| F10 | Trust on first use is silent, a changed key is accepted with one click, pins are keyed by host name, and an empty fingerprint is treated as "resumed, trusted" | `app_core.cpp:873-888`, `3225-3234`; `client/src/settings.cpp:203-223` | Design | §4 |
| F11 | The seed phrase, the secret key and saved server passwords are stored in plain SQLite on every platform | `settings.cpp:53-77`, `144-160` | Impl | §9 |
| F12 | Key derivation is `SHA-256(phrase as typed)`: no checksum, no normalisation (a trailing space yields a different identity), and import accepts any twelve dictionary words | `common/src/crypto.cpp:122-170` | Design | §5.2 |
| F13 | Display and channel names are not validated (empty, 64 KiB, any bytes) and are logged raw | `server.cpp:420`, `521-525`, `865`, `958` | Impl | §7 |
| F14 | Each download reads the whole file into memory and copies it again; no limit on concurrent downloads | `server.cpp:325-332` | Impl | [03](03-protocol-v2.md) §7 |
| F15 | A framing error clears the buffer and continues instead of closing the connection | `quic_server.cpp:1117-1121`; `client/src/net_client_parsing.h:32-35` | Impl | [03](03-protocol-v2.md) §3 |
| F16 | Stream roles depend on the order in which streams are opened | `quic_server.cpp:866-886` | Design | [03](03-protocol-v2.md) §2 |
| F17 | The Windows updater accepts a binary signed by **any** trusted publisher, does not check revocation, does not restrict the download URL, and verifies in a temp directory before a later copy | `client/src/windows/auto_updater.cpp:222-244`, `393-416` | Design | §11 |
| F18 | The connectionless query has no per-source rate limit, its reply is not authenticated, and it reveals user count and "password required" to anyone | `vendor/ports/msquic/0001-unconnected-query.patch`; `quic_server.cpp:740-779` | Design | [03](03-protocol-v2.md) §8 |

### Low and informational

| ID | Finding | Tag | Closed by |
|---|---|---|---|
| F19 | RSA-4096 certificate with serial 1 and no SAN; key file written with default permissions; the container runs as root | Impl | §4, §9 |
| F20 | `server.default.toml` contains keys the server does not read, including `admin_password = "changeme"` | Impl | [07](07-server-management.md) |
| F21 | A failed random-number call is not fatal; callers ignore the result | Impl | By construction: `getrandom` failure aborts |
| F22 | Role values are not range-checked | Impl | Typed enums |
| F23 | Kick reports success after a hierarchy check failed | Impl | Single authorization gate |
| F24 | Keep-alive link reports are served before authentication | Impl | Pre-auth state machine |
| F25 | The session token is generated, sent and never used | Design | Removed |
| F26 | Resumption tickets are issued to unauthenticated peers and stored in plaintext | Design | [03](03-protocol-v2.md) §1 |
| F27 | One public key identifies the user on every server, so operators can correlate users | Design | §5.4 |
| F28 | Crash reports attach the log and memory that may contain the secret key | Impl | §12: a report holds neither |

### State of the June 2026 backlog

Verified fixed in code: S1, S2, S3 (replay cache only), S4, S5, S9, S10, R1,
R4, C1. Partly fixed: S11 (failure is reported but ignored, F21). Still open:
S6 (now F2, and worse than recorded because it works before authentication),
S7 (F4), S8 (F18), R2 (F15), R5 (F16).

### Worth keeping

- The server stamps the sender on everything it forwards; a client cannot
  speak as someone else.
- Bounds-checked parsing, a length cap on every frame, prepared SQL
  statements everywhere.
- 0-RTT is off; the major/minor version split and typed error codes exist.
- Attachment files have server-generated names and an ownership check on
  upload.
- Video ingress is accepted only from active publishers and is byte-capped;
  keyframe requests are rate limited and coalesced.
- The query reply is never larger than the request.
- Identity is a key pair; the server stores no user passwords.

## 3. Threat model for 2.0

| Adversary | Capability | What they must not achieve |
|---|---|---|
| Network observer | Reads all packets | Learn content, identities or channel activity |
| Active network attacker | Intercepts, modifies, replays, spoofs source addresses | Impersonate the server or a user; downgrade; learn join credentials |
| Unauthenticated client | Any number of connections from many addresses | Exhaust memory, CPU, disk or file handles; reach any state-changing code |
| Authenticated member | Valid identity, minimal permissions | Act outside their permissions; see hidden channels; impersonate others; degrade service for others |
| Another server's operator | Runs a server the user also connects to | Use the user's login anywhere else; learn the user's secrets |
| Malicious server | The user connects to it deliberately | Compromise the client device; read other servers' data or the user's key |
| Device thief, local malware without admin rights | Reads the user's files | Extract the identity key from application data alone |
| Update-channel attacker | Controls a mirror, the network path, or obtains some code-signing certificate | Get a binary installed |

Trust assumptions, stated plainly: the server operator can read media and
messages in 2.0 (hop-by-hop encryption, §10). The user's operating system
account is trusted. The server's host is trusted by its operator.

## 4. Server identity and trust

Each server has a long-term **identity key** (Ed25519), created on first
start and stored with owner-only file permissions. The server's identity is
the hash of that public key, shown to people as six words: the first 66 bits
of `SHA-256(public key)`, 11 bits per word, as words of the BIP-39 English
list. The words are for people to compare; a pin is always the whole key.

| Mode | TLS certificate | How the client decides to trust |
|---|---|---|
| Self-signed (default) | Self-signed with the identity key, generated automatically | The key must match a pin |
| CA-issued (**not built yet**: the server refuses `[tls]`) | Operator-supplied chain for a host name, reloadable without restart | Standard WebPKI validation of the host name; the identity key is still proven in `HelloAck` and pinned on first contact |

A self-signed certificate is made from the identity key alone, so it is the
same on every start and only the key has to be stored. A client checks
nothing in it but the key: neither its names nor its validity period. It
sends no server name either, because in this mode a name means nothing.

How a pin is obtained, in order of preference:

1. **From a join code.** A join code holds the address of its server, a
   128-bit hash of the server's key (owner's decision of 2026-12-16, D-34;
   the first 16 bytes of
   `SHA-256("parties-join-key-hash-v1" || 0x00 || public key)`) and,
   usually, the secret that admits
   ([13](13-profiles-access-and-hardware-keys.md) section 5). The same data
   has a second spelling, the link
   `parties://host:port/j/<secret>#h=<key hash>`, which is what a QR code
   holds: the hash travels in the fragment, written as unpadded base64url
   (22 characters), the port is always present, and a link without
   `/j/<secret>` only names a server and its key, as a code without a secret
   does. This is the way to join and gives authenticated
   first contact: in the TLS handshake the client accepts exactly a server
   whose key has the hash of the code, so a server with another key is
   refused before anything was sent to it, the secret of the code included,
   and the user is told that it was the key. The key that passed is then
   pinned whole, and from then on the pin decides: a later key that is not
   the pinned one is a key change even if a code names it, and a rotation
   statement is followed from a pin, never from a hash. To pass, an
   attacker needs a key of their own with the same 128 bits: a second
   preimage, about 2^128 work for one code. The exact grammar is the `join`
   module of `parties-identity`.
2. **From a previous connection** (the stored pin).
3. **Confirmed by the user.** When neither exists, the client finishes the
   handshake, sends nothing, and shows the server's six words with the choice
   to trust or cancel. Nothing is trusted silently. The server's deadline to
   authenticate keeps running meanwhile; a client whose user took longer
   connects again, with the accepted key as its pin. Since 2026-12-16 the
   window has no way to add a party by its address alone (D-34), so it comes
   here only for a saved party that has no pin; `partiesctl --server
   host:port` still does.

A name may resolve to several addresses, and the client tries them in turn
([03](03-protocol-v2.md) section 4), each against the same pin or
first-contact rule. With a known key the first address that presents it
wins; an address that presents another key fails in the TLS handshake and
is passed over, so it can neither be trusted nor keep the server's address
from being reached. That is a key change only when no address presented the
right key; when another address was not reached at all, a reconnect keeps
trying instead of stopping, since the server may be behind it. Without a
known key nothing tells the addresses apart: the first that completes a
handshake is the one whose words the user is shown.

A pinned server that presents a different key is a hard failure. The connect
path offers no "accept anyway" button, and a reconnect never re-pins: its
dialog says that a new join code from the party's owner is the way back.
Re-pinning is a deliberate action: a join code the user pastes that names
another key than the pin of the party at its address shows the trusted
fingerprint and the key the code names and offers "Trust the new key". On
yes the client connects with the code's key in place of the pin; the server
must present that key in the TLS handshake, and the pin is replaced only
once it has and the session was admitted (C-7 of
[14](14-conflicts-review.md)). A pin is also replaced automatically when the
server presents a valid **rotation statement**: the new key signed by the
old key.

```
rotation = Sign(old_key, "parties-server-rotation-v1" || 0x00 || old_key || new_key)
```

A server that changed its key more than once presents all its statements (at
most 32), and the client follows them from its pin (at most 16 in a row). A
statement is as trustworthy as the old key: it serves a planned change and is
no help once the old key has been stolen. The pin is checked inside the TLS
handshake, before the server can send anything, so the statements have to
reach the client another way. Which way is open; until it is settled a client
follows only the statements it holds before it connects.

Pins are stored per server record, keyed by the identity key, not by host
name; a server that moves to a new address keeps its identity: a join code
with the new address names the same key, and the client knows the party by
it.

## 5. User identity and authentication

### 5.1 Authentication is bound to the connection

Specified in [03](03-protocol-v2.md) section 4. The user's signature covers a
TLS exporter value and the server's identity key. A signature made for one
connection verifies on no other connection and no other server, which removes
F1 and makes timestamps and replay caches unnecessary. The server proves
possession of its identity key the same way.

### 5.2 Key derivation and continuity

| Version | Derivation | Use |
|---|---|---|
| v2 | Standard BIP-39 mnemonic with checksum → PBKDF2-HMAC-SHA512 seed → HKDF-SHA256 with a domain label → Ed25519 seed | Every identity |

New phrases are always generated, never chosen by the user. The derivation
of 1.x (`SHA-256` of the phrase as typed) is not read: a 1.x phrase is an
invalid phrase like any other, and its owner makes a new identity (D-37).

The parameters of v2: twelve words (128 bits of entropy) of the English
list; PBKDF2 with the salt `mnemonic` (no BIP-39 passphrase), 2048 rounds and
a 64-byte output; HKDF without a salt, with the label
`parties/phrase/identity/v2` and a 32-byte output.

### 5.3 Join credentials

A password is no longer needed on every connection. It is one of several ways
to **become a member**; after that the identity key is enough.

| Policy | A new identity becomes a member when |
|---|---|
| Open | It connects |
| Password | It presents a valid `password_proof` |
| Join code | It presents a valid, unused join code |
| Approval | A moderator approves the pending request |

The password never crosses the wire. The proof is an HMAC over the exporter
keyed by an Argon2id hash of the password, so an attacker in the middle of a
first connection cannot relay it and can only attack it offline at Argon2id
cost. The server stores the Argon2id output, not the password.

The stored value is itself enough to make proofs for that server. Storing it
protects the password, which people reuse elsewhere; the server's database
still has to be kept secret.

The Argon2id output is 32 bytes (version 1.3). Client and server refuse
parameters outside 19 MiB to 256 MiB of memory, 2 to 16 passes, 1 to 16 lanes
and a salt of 16 to 64 bytes: the floor keeps a man in the middle from asking
for a proof that is cheap to attack, the ceiling keeps a hostile server from
exhausting the client.

Join codes are single-use by default and are specified in
[13](13-profiles-access-and-hardware-keys.md) section 5.

### 5.4 Reserved extensions

- **Device keys.** `Authenticate` carries an optional certificate chain so a
  device key, certified by the root identity, can log in instead of the root
  key. This lets the recovery phrase stay off the device and lets a lost
  device be revoked. Not implemented in 2.0; the field exists so it needs no
  protocol break.
- **Hardware-backed keys.** A user may sign in with a key held on a YubiKey
  instead of a software key, and an account may hold several keys. The
  channel binding is the same. See
  [13](13-profiles-access-and-hardware-keys.md) section 6.
- **Passkey-held keys.** A user may keep the identity key in a passkey: the
  key is derived from a secret the passkey releases after verifying the user.
  The server sees an ordinary key, so nothing in this document changes for
  it. It is a copy against losing the key, not a protection: whoever controls
  the passkey provider's account can obtain the key. See
  [13](13-profiles-access-and-hardware-keys.md) section 7.
- **Per-server identities.** Deriving a separate key per server from the same
  phrase stops operators correlating users (F27). It is an opt-in for a later
  release because it also removes the ability to prove the same identity on
  two servers.

## 6. Admission control and abuse resistance

### 6.1 Before authentication

| Control | Rule |
|---|---|
| Address validation | QUIC Retry when the source is not validated and the server is under load, or its address has an attempt under way that has not proved itself, or always if the operator enables it (`[transport] always_retry`). A first sign-in on a quiet server needs no Retry |
| Connection caps | Global cap on unauthenticated connections; per-address caps on unauthenticated and total connections; IPv6 counted per /64. Only connections that proved their address count towards the caps of an address: anybody can write any source address on a packet, and must not use up what belongs to its owner. The attempts without a proof are at most one for each address, and count towards the global cap |
| Deadline | 10 s to authenticate, independent of keep-alives |
| Budget | One stream, 4 KiB frames, no datagrams, no file or media streams |
| Failed authentication | The connection is closed; the address gets an exponential delay before its next attempt. What counts is what says something about the peer: a login that does not verify, `BAD_SIGNATURE`, `BANNED`, and `JOIN_REQUIRED` (no valid credential). A refusal for a state of the server (`SERVER_FULL`, `SESSION_LIMIT`, `PENDING_APPROVAL`, `IDENTITY_LEVEL_TOO_LOW`, `UNSUPPORTED_VERSION`) delays nobody: the next member behind the same address has done nothing wrong |
| Join credential failures | Counted per address and globally; lockout and an audit entry on a burst. The global lockout applies to the join password only: the secret of a join code (50 bits) cannot be guessed over the network, so their failures lock out the address that made them and nobody else, and a flood from many addresses cannot lock members out of joining |
| Local token ([07](07-server-management.md) section 7) | Accepted from a loopback address only and compared in constant time. A wrong one, or the right one from another address, counts as a wrong join credential of that address (256 bits: the lockout of the address, never of everyone), is answered like a wrong join code whatever was wrong with it, and a connection that uses up its three attempts that way is a failed authentication, with the delay of a failed authentication. A login that presents one is a local session or is refused: it is never admitted as the member its key belongs to |

### 6.2 After authentication

Rate classes per request type ([03](03-protocol-v2.md) section 9), bounded
queues everywhere, slow consumers disconnected, per-member limits on streams
and uploads from role limits ([05](05-permissions-and-roles.md) section 6).

Stream credit is per connection, so a connection that holds its streams
open hurts only itself; the library hands credit back once an eighth of the
limit has been freed and the peer has seen the ends. What is shared across
connections is the pool of file transfers, and one address (one /64 for
IPv6) holds at most an eighth of it (`MAX_TRANSFERS_PER_ADDRESS`, 32 of
256). Forwarded video is held to the publisher's role limits (bitrate over
a 2 s window, frame rate, height) and to the parameters it announced; a
refused frame is reset with `LimitExceeded` and counted.

### 6.3 Bans and free identities

A ban names a member, that is their account and so their key, and nothing
else: no address, no range, no subnet (owner's decision of 2026-12-16,
D-37). It has an optional expiry and a reason, and a banned key is refused
with `BANNED` once it has signed. The delay after failed authentications per
address (section 6.1) is no ban and stays: it is a defence against guessing.
A banned member can come back with a new key; that is the known limit of
bans by key. Because a new identity costs nothing, these mechanisms give bans
teeth; operators combine them:

| Mechanism | Effect |
|---|---|
| Join policy other than open | A new identity needs a join code, the password or approval |
| Per-address registration limits | One address (one /64 for IPv6) makes at most 100 new members in 24 hours where the server is open or asks for a password (`[ceilings] max_new_identities_per_address`; 0 is no limit). A hundred is a school or an office that joins on one day; filling a server of 100,000 members takes a thousand addresses for a day. Beyond it the answer is `JOIN_REQUIRED`, and a join code still admits: a member vouches with it. Counted in memory, so a restart begins anew |
| Identity level | A proof of work attached to the public key (leading zero bits of a hash over key and counter). The server sets a minimum. Computed once, reusable on every server, the same idea as TeamSpeak's security level. Not in force yet: no client computes the counter, so the server refuses a minimum above 0 (`UNSUPPORTED`) and treats a stored one as 0, saying so at the start |
| New-member restrictions | Members younger than N minutes, or without a role, cannot speak, send or stream |

The identity level of a key and a counter is the number of leading zero bits
of `SHA-256("parties-identity-level-v1" || 0x00 || public key || counter)`,
with the counter as an unsigned 64-bit number in little-endian byte order.

## 7. Authorization and input validation

- Every request passes one gate that looks up the required permission and
  hierarchy rule in a table. The match over request types is exhaustive, so a
  new request cannot be added without stating its rule. See
  [05](05-permissions-and-roles.md) section 7.
- Visibility is part of authorization: lists, events, history, search,
  downloads and member lists are filtered by `ViewChannel`.
- Media is authorized continuously, not only at start. Losing a permission
  stops the track.
- Text input is validated once, at the boundary, into typed values:

| Input | Rule |
|---|---|
| Display names, nicknames | NFC, trimmed, 1–32 characters, no control, bidirectional-override or invisible formatting characters (the zero-width joiner and non-joiner included, so an emoji sequence that needs one is not accepted); optional uniqueness per server |
| Channel and role names | Same character rules, 1–64 characters |
| Messages | Length limit in characters, no NUL |
| File names | Metadata only; path separators and control characters removed; never used to build a path |
| Media types | Determined by the server from content, not taken from the client |
| Identifiers and enums | Typed; unknown enum values are rejected, not stored |

The rules in full, with the list of forbidden characters and the bounds of
topics, reasons and labels, are in [03](03-protocol-v2.md) section 9, "Text".

The client applies the mirror-image rules to data from the server: every
string from the network is untrusted text, images are decoded with size and
memory limits, downloads are never opened automatically, and a
`parties://` link always leads to a confirmation dialog.

An address in a message is text of another person too. The client opens only
one that begins with `http://` or `https://`, only after a press on it, and
checks it once more on the way to the browser (`parties_proto::links::is_link`):
no other scheme, no path of a file and nothing before or after the address
gets there. What is opened is what the message holds, letter for letter.

So that it is not drawn as another address, three things are no link and
stay text that can be selected and copied.

A line of a message has no links at all if it holds a character that is there
only to turn the direction of the text (those with the Unicode property
`Bidi_Control`: U+061C, U+200E, U+200F, U+202A to U+202E, U+2066 to U+2069),
wherever in the line it stands and whether or not it is closed. An override
before an address draws it from its end to its beginning, and
`https://evil.example/moc.elgoog//:sptth` then begins with
`https://google.com/`. The three marks turn no letters, but unseen they can
put the parts of an address in another order. The next line begins anew. A
person who writes such a character for a good reason loses the click, not the
address.

An address with a letter, a digit or a sign of a script that is read from the
right is none (the blocks UAX #9 gives to such scripts). In a line that begins
with such a letter it is drawn from its last part to its first, and
`https://google.com/` at its end stands where its host is looked for. One of
other letters stays a link beside them, for the scheme it begins with keeps
its parts in order. Browsers copy a path of such letters percent-encoded.

In a line with such a letter, an address is none if it has a bracket whose
other half is not in it. A pair of brackets takes the direction of what is
between the two (rule N0 of UAX #9), and one that opens in an address and
closes behind a letter read from the right parts it as such a letter in it
does. It is none either if it has a character that is not of ASCII and is no
letter with a direction of its own: an emoji, a sign, a numeral like `①`. At
the end, what has no direction takes the direction of the line, and
`https://google.com@①②③④`, whose host is 0.0.4.210, would be drawn as
`④③②①@https://google.com`.

A character that is not seen ends an address. The exceptions are the two
joiners (U+200C and U+200D) and the variation selectors: words of some
scripts and many emoji are written with them. They reorder nothing and hide
nothing beside them, and stand in the address that is opened as they do in
the one that is shown. The client itself never contacts an address.

A malicious server sends texts that break the rules of the table, a message may
hold any character but NUL, and people paste what they like. So no text that is
only drawn may end the client, whatever is in it, and none should freeze it. Two
things work for that, each in one place, and some texts are still slow (below):

- **What is in a text** is the matter of the place where all of the client's
  texts become lines: the copy of cosmic-text the workspace builds
  ([08](08-client-design.md), "Texts that ended or froze the client"). No text we
  tried ends the program there, and for every kind we timed the time grows with
  the length of the text and not with the square of it. No component checks a
  text before it shows it, and the server refuses no character for the sake of
  the client's drawing.
- **How long a text is** is bounded where it comes in. The client cuts the
  names, topics, descriptions, reasons and labels of a server to the lengths
  above (`parties_core::state::texts`); it refuses none, since nothing else is
  wrong with the channel such a name belongs to. A message that is too long, or
  has a file whose name is, does not become a row
  (`parties_core::chat::validate`).

What remains is a page of messages that costs more than one of words. In an
optimised build 50 messages of the default 4,000 characters opened in 0.31 s when
they were words. Of 20 kinds of hostile text 18 took less than 1 s (the vowel AM
of Thai alone 0.96 s, joined emoji 0.89 s, rare ideographs 0.55 s). At 8,000
characters, the most a server can allow, that was 0.39 s and at most 1.6 s.

**Open:** these pages still keep the window busy for seconds.

| A page of 50 messages | 4,000 characters | 8,000 characters |
|---|---|---|
| Grantha without a space | 11 s | 21 s |
| Balinese without a space | 2.9 s | 5.1 s |
| A random mix of U+FE10 to U+FE3F | 4.2 to 4.7 s | 9.1 to 9.4 s |
| A random mix of U+FE00 to U+FE3F | 3.3 s | 8.0 s |
| Half marks with other accents and U+FE30 to U+FE3F | 2.4 s | 4.8 s |
| A random mix of U+0080 to U+00BF | 1.2 to 1.4 s | 1.9 to 2.1 s |

For the first two it is the shaping: harfrust takes some 50 µs a letter with
"Sans Serif Collection" of Windows 11, which draws both. One such text took
cosmic-text 0.19.0 longer. For the mixes it is the search for a font: many fonts
have some of the characters, and a word took about 250 µs where another takes 25.
cosmic-text 0.19.0 took 13 to 19 times as long as the copy for these. A cure for
all of them is to lay out only what is in view, or not on the thread of the window.

Measured on one Windows computer with other work running, 2026-12-25; a kind
nobody thought of may take longer still. The tests hold the ratio of seven kinds
that repeat and three that do not, none of them in the table, and that the time
for one long word of five kinds grows with its length
(`crates/parties-ui/tests/hostile_pages.rs`).

## 8. Resource limits

Named bounds for every buffer and queue are listed in
[03](03-protocol-v2.md) section 9. The rules behind them:

1. Nothing is buffered without a cap that is checked while receiving.
2. Uploads and downloads stream to and from disk.
3. Per-connection memory before authentication is a small constant.
4. Database work for one request is bounded (page sizes, the words and the
   time of a search) and never runs on the task that forwards media. A
   search also never runs on the thread of the world
   ([06](06-server-design.md) section 5.2).
5. Disk use is bounded by the retention and quota settings; hitting a quota
   refuses uploads instead of failing writes.

## 9. Secrets at rest

| Secret | Where it lives in 2.0 |
|---|---|
| User identity key and recovery entropy | OS keystore: DPAPI-backed credential on Windows, Keychain on macOS and iOS; on Android a file of the application's own, sealed with AES-GCM under a key that Android's Keystore does not hand out, readable once the phone was unlocked after its start and left out of backups. Never in the SQLite file. Viewing the recovery phrase asks for OS-level user presence where available |
| User identity key kept in a passkey | In the passkey provider, and in the OS keystore of each device after its first unlock there, like a software key. The passkey is a copy against loss, not extra protection. See [13](13-profiles-access-and-hardware-keys.md) section 7.3 |
| Server pins, preferences | Client database (not secret, integrity matters) |
| Saved join passwords | Not stored; membership replaces them |
| Server identity key | A row of the server database, made in the transaction that creates the database and read from there at every start (D-38). The database files (`parties.db`, `-wal`, `-shm`) and `backups/` are owner-only, set before the first byte is written: the database is as secret as the key |
| TLS key | Data directory, owner-only permissions, refused if group- or world-readable on Unix |
| Join password | Argon2id hash in the server database |
| Join codes | Stored hashed (the secret; the rest of a code is not secret); shown once. **The hash hides them from a glance, not from a search:** the secret has 50 bits, few enough to try all of them against a copy of the database. Whoever steals the database or a backup can find the codes that are still open and join with them. The same copy holds the server's identity key and every message, so it is to be kept as secret as those; after a theft, revoke the open codes |
| First join code of a server without an owner | Its secret hashed in the database, and the code in `first-join-code.txt` in the data directory, with the permissions of the server database, so that every start can print the same code until it is used; removed once the server has an owner. Not written, and no code made, when those permissions cannot be set |
| Local token | A file in the data directory with the permissions of the server database, new at every start and removed at a clean stop; not written when those permissions cannot be set. The server itself keeps a hash of it in memory and nothing in its database, so a token of an earlier run matches nothing. Never printed, never logged, never an argument |

Secret types are zeroed on drop and cannot be formatted for logs. Copying the
recovery phrase marks the clipboard entry as sensitive where the OS supports
it and clears it after a minute. The server container runs as a non-root
user.

## 10. Media confidentiality

In 2.0, media and messages are encrypted between each client and the server.
The operator of a server can access them. This is the same trust model as
in 1.x, and it is described honestly: `README.md` and `SECURITY.md` say that
the encryption is not end-to-end.

End-to-end media encryption is a planned minor-version feature (decision
D-11). The protocol reserves what it needs.

## 11. Updates

The update channel is part of connection security: it is how an attacker
reaches every user at once.

- Update metadata and packages are signed with a dedicated release key
  (Ed25519). The public key is compiled into the client. The signature is
  checked on the exact bytes that get installed. The key is a secret of the
  release workflow, in an environment that waits for the owner's approval, with
  a copy kept offline: what that costs is in decision D-17.
- Platform code signing (Authenticode, Developer ID, notarisation) stays, as
  a second, independent check. The client also pins the expected publisher
  when its build names one: on Windows the name in the certificate, on macOS
  the developer team.
- Downloads are HTTPS from an allow-listed host; version downgrades are
  refused, and so is a manifest that was signed before one the client has
  seen on that channel. The one exception is a client that goes into a
  feature or out of it: it is offered the version that is there, signed for that
  channel like any other ([11](11-quality-and-release.md) section 6). No version
  is offered that cannot open the data that is here.
- **Accepted limit (decision D-17).** Going into a feature is always the user's
  choice, and going out of it is not: a client also leaves a feature when the feed
  says that it is gone. Whoever controls the feed can say so of any feature, and
  then serve an old release that was once signed for `stable` or `beta`, with a hole
  that is known by now. A client that has never seen a newer manifest on that channel
  cannot tell, and offers it. It is not installed before the user presses "Restart to
  update". Clients that are not on a feature are not reached this way.
- The list of features to choose from is not signed. It is read with a strict form
  and bounds, and decides nothing about what is installed.
- The server binary and container image are signed and ship with checksums
  and a software bill of materials.

Details and tooling: [11-quality-and-release.md](11-quality-and-release.md).

**Finding F17 in the Windows client of 2.0.** The update is trusted because
of the release key alone, whatever its Authenticode signature says. The
address is compiled in and redirects are not followed. The package is
fetched into a private directory, and the installer is hashed again through
a handle that keeps others from writing it, and started while that handle
is held. A build that names a publisher asks Windows on the same file who
signed it, and whether the certificate was revoked. The workflow that makes
the packages names the publisher in every client with an updater, and signs
with the certificates of 1.x, in jobs that compile nothing and do not start
the client ([11](11-quality-and-release.md) section 5.7, which also says what
is left of that risk). It was never run.

**The macOS client of 2.0** keeps the same rules with the same manifest and
the same key. A Mac has no handle that keeps others from writing a file, so
the image lies in a folder only the user can enter, is hashed again right
before it is opened, and what is checked last and then gets into place is
the copy that was taken out of it, in another such folder. A program that
runs as the same user can get in between, and could as well change the client
itself. `codesign` checks the copy: its seal, the identifier of the client,
the version of the manifest, that it runs on this version of macOS and, in a
build that names one, the developer team under Apple's certificate. Whether that certificate was revoked is not
asked separately. Details: [11](11-quality-and-release.md) section 6.1.

## 12. Logging and privacy

- Logs never contain keys, tokens, join codes, message text or recovery
  phrases. Peer-supplied strings are escaped and truncated.
- Crash reports are on in the client from its first start and off in the
  server until its operator turns them on (decision D-48). A report holds no
  memory at all, neither the heap nor the stack: of the calls it has the
  addresses, and only those that lie in our program or in a module of the
  system: any other number on a broken stack may be a piece of a key. So
  there is no secret to scrub (F28). It holds no log lines and
  no text that was put together while the program ran, since a peer may have
  written a part of it. One function builds it from a list of allowed
  fields at the moment it is sent, whatever lies in the folder; the list is in
  [11](11-quality-and-release.md) section 8.
- The server records IP addresses only where a security control needs them
  (rate limiting, the delay after failed authentications, audit) and expires them on a schedule the operator
  sets.

## 13. Interim hardening of 1.4.x

The rewrite will take months and the current server is already deployed. These
fixes are small and worth making in the C++ code now, in this order:

| # | Fix | Finding | Status |
|---|---|---|---|
| 1 | Refuse file streams from unauthenticated sessions; enforce the size cap while receiving | F2 | Done in protocol 1.5 |
| 2 | Add an authentication deadline; apply `max_clients`; add a per-address connection cap | F3 | Open |
| 3 | Close the connection on a failed login and delay the address | F5 | Open |
| 4 | Add a server challenge: the client signs a server nonce and the certificate fingerprint it observed | F1 | Done in protocol 1.5 |
| 5 | Check the permission bits that exist, or correct the defaults; require a permission for pin/unpin; refuse downloads of deleted attachments | F7, F8, F9 | Open |
| 6 | Pin the expected publisher in the Windows updater and verify the installed bytes | F17 | Open in 1.x; closed by design in 2.0 (section 11) |
| 7 | Correct the README's encryption wording; delete the stale default config; run the container as non-root | §10, F20, F19 | The wording is corrected (2026-12-22); the rest is open |

What protocol 1.5 does (2026-11-10):

- **F1.** The server sends `AUTH_CHALLENGE` when the control stream opens. A
  1.5 client signs the nonce and the fingerprint of the certificate it saw;
  the server verifies with its own. This is not additive: a 1.5 server refuses
  the old signature unless the operator sets `allow_legacy_auth`, and a 1.5
  client refuses a server that sends no challenge, because falling back would
  let a hostile server withhold the challenge. Servers and clients therefore
  have to be updated together.
- **F2.** A file-transfer stream is admitted before any of its data is kept:
  the session must be authenticated, the attachment must have been announced
  by that session, and the stream may carry exactly the announced size.
  Memory is bounded by reserving the announced size per session and
  server-wide; an upload that does not fit waits under QUIC flow control
  instead of being refused, so honest multi-file uploads are not lost. The
  server now also closes a completed upload stream; before, each finished
  upload kept one of the connection's eight file-stream slots and the ninth
  transfer on a connection never started (reproduced, then fixed).
- **Resumption tickets (part of F10).** The client used to store a ticket from
  every server it connected to, including one whose changed certificate the
  user then rejected. A resumed session exchanges no certificate, so the next
  connection to that address would have skipped the pin check, and the bound
  login (which then uses the pinned fingerprint) could have been relayed to
  the real server after all. The client now stores a ticket only once the
  server's certificate has matched the pin, discards tickets on rejection, and
  drops all tickets stored under the old rule once.
- Regression tests: `tests/connection_security_test.cpp` covers the server
  side of both fixes. The client-side rules (wait for the challenge, refuse a
  server that sends none, the resumption rule) live in the client application
  and have no automated test.

Known limits of the 1.5 fixes, left for the rewrite or a later patch:

- A session that is admitted for an upload and then stops sending keeps its
  reservation until it disconnects. One session can hold a quarter of the
  server-wide reservation this way; four identities can stall everyone's
  uploads (not exhaust memory). A stall timeout would close this.
- The main loop may still use a download stream's handle after the peer
  aborted the stream (seen in code, not introduced or fixed here).
- `parties_voice_congestion` is a flaky test: on the unmodified code it failed
  3 of 20 runs, always because the control stream starved behind voice
  datagrams for the rest of the congested phase. With 1.5 it failed 5 of 14
  runs and answered fewer pings per run (6.4 against 7.9). Nothing on that
  path changed after login, and reverting either connection-setup change by
  itself gave in-between results, so the cause is not established. The likely
  explanation, not verified, is that the congestion controller's state when
  the test starts shaping depends on the few packets exchanged at login. Worth
  re-measuring on a connection that has carried voice for a while first.

## 14. Verification plan

| Activity | When |
|---|---|
| Fuzz targets for every parser: control frames, media headers, query packets, join links, stream prefixes | From Phase 0, run continuously |
| Authorization matrix test: every request type against a member without the permission, and against hidden channels | Phase 1 onward, generated from the requirement table |
| Handshake tests: relay attempt, wrong exporter, wrong server key, replay, pin mismatch, rotation statement | Phase 1 |
| Pre-authentication abuse tests with the test kit: connection floods, slow handshakes, oversize frames, stream floods | Phase 1 |
| Dependency audit and licence checks in CI (`deny.toml`, `.github/workflows/supply-chain.yml`) | Phase 0 onward |
| Independent security review of protocol and server | Before public launch |
| Published disclosure policy (`SECURITY.md`) | Written 2026-12-22, completed by the owner 2026-12-23: 0.1.x gets no security fixes, reports come in privately on GitHub and are answered within 7 days |
