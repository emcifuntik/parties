# 13 — Members, profiles, join codes, hardware keys and passkeys

> Status: Draft — 2026-11-10; passkeys (section 7) added 2026-11-11. Specifies
> decisions D-22 to D-26 and D-28 in [12-decisions.md](12-decisions.md).
> Statements about operating-system and YubiKey capabilities marked "to
> verify" come from memory or from secondary sources, not from a test.

## 1. Scope

| Decision | Feature |
|---|---|
| D-22 | Every member is listed, online or offline |
| D-23 | Profile pictures, uploaded only when they change |
| D-24 | Rename yourself by double-clicking your own name |
| D-25 | Single-use join codes |
| D-26 | Optional sign-in with a key on a YubiKey |
| D-28 | Optional: the identity key kept in a passkey |

Each section gives the behaviour, the protocol and storage it needs, and the
rules that keep it safe. Section 9 lists further suggestions; section 10 lists
the screens and elements this adds to the redesign.

## 2. Members and presence

Today the client only shows who is in a voice channel. In 2.0 a server has a
member directory, and the client shows all of it.

| Presence | Meaning | Set by |
|---|---|---|
| Online | At least one session is connected | Server |
| Idle | Connected; the user set themselves away | User |
| Do not disturb | Connected; the user asked for no notifications | User |
| Offline | No session | Server |

A member with several sessions has the "most present" state among them. Voice
state (which channel, muted, sharing) is shown next to presence, not instead
of it.

Delivery:

- `Ready` carries every member for servers up to 1,000 members: id, name,
  nickname, role ids, picture hash, presence. Larger servers send the online
  members and page the rest through `ListMembers`.
- `PresenceUpdated` and `MemberUpdated` keep it current. Presence changes are
  coalesced per member so a flapping connection cannot flood the server: a
  member is shown as offline five seconds after their last session ended, and
  one who is back before that causes no event.
- A member only learns about members of a server they belong to. Presence is
  not sent to anyone else, and the unauthenticated server query still reports
  a count at most.

When a membership ends (a kick, a ban, or the member leaves) the account goes
with its keys, roles and picture. One thing stays: the name the party last
saw, the nickname if there was one and the display name otherwise, so that
the messages, mentions, join codes, bans and audit entries that name the
person can still be read. It is not a list of who was here: a client is given
the name only together with something that names the person
([03](03-protocol-v2.md) section 5.6), and never key, picture or roles. Whoever
joins again is a new member; what they wrote before keeps the old name.

"Last seen" is stored for offline members and shown only if the server
setting allows it.

The user changes their presence from the menu that opens on their own picture
in the profile block at the bottom of the left panel, one click from
anywhere. It is not a settings page (owner, 2026-11-12).

Not in the first version (decision D-30): setting Idle automatically after a
time without input, an "appear offline" state ("Invisible"), and a status
text. The design drew all three; they were removed from the Glass frames.

In the client the member list is a panel on the right of the server view:
online members grouped by their highest displayed role, then one collapsed
group "Offline" with its count. It has a search field. Clicking a member
opens their profile card.

## 3. Profile pictures

The user picks a picture once. It lives on the client. Servers get it only
when they do not have it yet.

### 3.1 On the client

1. The user chooses an image and crops it to a square.
2. The client normalises it: 256 × 256 pixels, JPEG or PNG, at most 128 KiB.
   What is stored and hashed is this normalised file, so the hash is stable.
3. The file is saved in the client database, which lives in the application
   data directory, and its SHA-512 is computed.

### 3.2 Synchronising with a server

```mermaid
sequenceDiagram
    participant C as Client
    participant S as Server
    participant O as Other members

    C->>S: Authenticate (..., picture_sha512)
    alt server already holds this hash for the user
        S->>C: AuthResult (ok)
    else hash differs or is unknown
        S->>C: AuthResult (ok, picture_wanted)
        C->>S: upload stream: the picture bytes
        Note over S: check size, type, dimensions and that SHA-512 matches
        S->>O: MemberUpdated (picture hash)
    end
    O->>S: FetchPicture (hash), only if not in their cache
```

- The hash is sent on every connect. If nothing changed, nothing else
  happens: no upload, no download.
- Changing the picture while connected sends `UpdateProfile` with the new
  hash, and the same exchange follows.
- An empty hash means "no picture"; the server drops its reference.

### 3.3 Distribution and caching

Pictures are addressed by their hash everywhere. A member record carries the
hash; a client that has that hash in its cache shows it without asking. The
same picture used on five servers is stored by each server once, however
many members use it, and a client that runs holds it in memory once for all
five. On disk a client keeps one sealed copy for each server it fetched the
picture from: what is kept of a server is sealed with a key that server
gives its members and is removed when the membership ends
([08](08-client-design.md) section 6.4), so over several runs a peer fetches
the picture once from each of the five, not once in all.

| Cache | Limit |
|---|---|
| Client, on disk | A setting: 256 MiB unless the user chose otherwise, 64 MiB to 4 GiB, least recently used first, one limit over the folders of all servers. The files of the images of chats are in the same cache and count against the same limit ([08](08-client-design.md) section 2) |
| Client, decoded in memory | Part of the image budget in [08](08-client-design.md) section 9 |
| Server, in its database | One row per distinct hash, at most 128 KiB; removed when neither a member nor the settings of the server (3.5) refer to it |

### 3.4 Rules

| Rule | Reason |
|---|---|
| The server verifies the hash of what it receives, the declared type against the content, the dimensions and the size | A client is never trusted about a file |
| Clients verify the hash of what they download | The server is not trusted about another member's picture either |
| Pictures are decoded with size and memory limits | Decoder bombs |
| Upload has its own stream type, a 128 KiB cap and a rate limit | Cheap to enforce before buffering |
| A moderator with `ManageNicknames` can remove a member's picture | Moderation |
| A server setting can turn pictures off | Operators' choice |

The hash is public within a server. Like the identity key, it lets operators
of two servers notice that two members use the same picture.

### 3.5 The picture of a party

A party has a picture of its own, by the same means and under the same
rules as a member's.

- **Who sets it.** A member who may change the party (`ManageServer`), on
  the Overview page of its settings: "Change" opens the dialog that cuts a
  file to a square, "Remove" goes back to the built-in icon. The client
  sends the hash in `UpdateServerSettings`; the server asks for the bytes
  when it does not hold them, and the picture is the party's once they
  arrived and passed the checks of 3.4. The right is asked again at that
  moment. The change is an entry of the audit log like any change of the
  settings, with the start of the hash and no bytes.
- **The bounds** are those of a profile picture: 256 by 256 pixels, JPEG or
  PNG, at most 128 KiB. The server stores it in the same table, once per
  hash, and drops it when neither the settings nor a member refer to it.
- **Who sees it.** Every member: the hash is part of the settings every
  member receives, and the bytes are fetched once with `FetchPicture` and
  cached like a member's picture (3.3). The window draws it wherever it
  draws the party: on its card on Home, on its item of the switcher in the
  title bar, above the channels and in the settings of the party.
- **Not without a session.** A client shows the picture of a party it is
  signed in to. The card of a party it has not connected to in this run has
  the built-in icon: the cache on disk is sealed with a key the server hands
  out at sign-in (3.3), and the answer to a server query carries no picture.
- **Apart from the members' pictures.** The setting that turns profile
  pictures off does not take the party's picture away.

## 4. Renaming yourself

A member's name on a server is their nickname there if they set one, and
their default display name otherwise.

- Double-clicking your own name starts editing it in place: in the member
  list, on your own tile in a voice room, and on the user panel at the bottom
  of the sidebar. Enter saves, Escape cancels. F2 does the same from the
  keyboard; on touch screens a long press offers "Rename".
- Saving sends `SetNickname` for yourself. It needs `ChangeNickname`. If the
  member lacks it, the name is not editable and a tooltip says why.
- An empty name restores the default display name.
- The name goes through the validation in
  [04](04-connection-security.md) section 7 on the client and again on the
  server, and the request is rate limited.
- Everyone sees the change through `MemberUpdated`. It is recorded in the
  audit log only when someone renames another member.

## 5. Join codes

A join code admits one new identity to a server, and since 2026-12-16 it
also says where the server is and which key it has (owner's decision, D-34):
one code is all a person needs to be handed. It is the default way to grow a
private community, and the only way a party is added in the window.

### 5.1 Lifecycle

```mermaid
sequenceDiagram
    participant M as Member with CreateJoinCodes
    participant S as Server
    participant N as New user

    M->>S: CreateJoinCode (label, expiry, roles)
    S->>M: the code, shown once, also as a QR code
    M-->>N: hands it over out of band
    Note over N: reads address and key out of the code;<br/>a typing mistake is told here, before anything is sent
    N->>S: connect to that address; the server must present that key
    N->>S: Authenticate (identity key, the secret of the code)
    Note over S: one transaction: the secret is valid and unused,<br/>mark it used, create the member with this identity key
    S->>N: AuthResult (ok), Ready
    Note over S,N: later connections need no code: the key is a member
```

### 5.2 Properties

| Property | Value |
|---|---|
| Form | Section 5.5. About fifty characters of base64url (44 for an IPv4 address, 55 for a host name of fifteen characters), in one piece; it holds the address, the port, a 128-bit hash of the server's key, a secret of ten symbols (50 bits) and a check |
| Uses | One by default. More than one needs `ManageJoinCodes` |
| Expiry | Seven days by default; the server sets the maximum |
| Grants | Optional roles, limited to roles the creator could assign anyway (rules H3 and H4 in [05](05-permissions-and-roles.md)) |
| Label | Free text for the creator, for example who it is for |
| Storage | The secret hashed; the rest of a code is not secret, and the server puts it together anew from its configuration. The code is shown once, when created |
| Limits | A cap on unused codes per member; attempts are rate limited per address and globally |
| Link | `parties://host:port/j/<secret>#h=<key hash>`: the same data in another spelling, kept for QR codes and for links that open the client. The window shows a new code with one button, "Copy code", and offers the link only as a QR code |
| Without a secret | A code may leave the secret out. It then says where the party is and which key it has, and admits whoever the party admits anyway: a member, the owner of `[owner] key`, or anybody under the open policy. This is how a party that needs no code is still added with a code, and such a code is not single-use: it is no credential at all |
| Server without a public address | Makes no codes: `CreateJoinCode` is refused, and the window says which setting is missing ([07](07-server-management.md) section 2) |
| Codes of earlier forms | Nothing was released with them, so they are not read: such a text is an invalid code and gets the error any invalid code gets (D-37) |

Redeeming is atomic: two clients presenting the same single-use code cannot
both get in. After redemption the server knows the member by their identity
key; the code is spent and useless.

### 5.3 Accountability

The server records who created each code and who redeemed it. When somebody
joins with a code, the default text channel says so to everybody who reads
it: "Nadia joined with a join code from Sara". The profile card of a member
says the same, and the audit log has both events. Who brought whom is
therefore known to the whole party, not to its moderators only; a party that
wants it otherwise has no setting for that. When a member is kicked or
banned, that member's unused codes are revoked with them, and the moderator
can review who they brought in.

### 5.4 Relation to the other join policies

| Policy | Use |
|---|---|
| Join code | Private communities: every new member is vouched for by someone |
| Password | A shared secret, kept for simple setups; weaker, because it cannot be revoked per person |
| Open | Public servers, with the abuse controls in [04](04-connection-security.md) section 6.3 |
| Approval | Anyone may ask; a moderator decides |

A user who loses their key is a new identity and needs a new code, unless
their account holds a second key (section 6.4).

### 5.5 The form of a code

Implemented in `parties-identity`, module `join::code`, with the tests that
prove what is said here. The form is the owner's decision of 2026-12-16
(D-34): base64url, and a 128-bit hash of the server's key in place of the
key.

**Characters.** Those of base64url (RFC 4648 section 5):
`A-Z a-z 0-9 - _`, six bits each. A code is written in one piece, without
padding and without groups. When one is read, white space and line breaks
anywhere are ignored (programs wrap long words), and so are one or two `=`
at the end, which some tools add; nothing else is forgiven. Upper and lower
case are different characters, and no character is read as another.

**Content.** A string of bytes. The bytes are these bits, most significant
bit first:

| Bits | Field |
|---|---|
| 5 | Version, 2. With the first bit of the kind it makes the first character of every code: `E` for an address, `F` for a host name. A client that meets another version says that the code does not start as one does |
| 2 | Kind of address: 0 IPv4, 1 IPv6, 2 host name; 3 is not used |
| 1 | Whether a secret follows the port |
| 32, 128, or 8 + 6 per character | The address: the four bytes, the sixteen bytes, or the length of the name (1 to 253) and its characters, each as its place in `a-z0-9-.` (lower case) |
| 16 | The port, never 0. It is always there: a code does not depend on a default |
| 50 | The secret, when the flag says so: its ten symbols, five bits each |
| 128 | The hash of the server's key, below |
| 0 to 7 | Zeros, up to a whole byte |
| 24 | The check: three bytes |

A code has one text for what it holds: unused bits that are not zero, a
name that is an address, the unused kind and anything after the end are
refused.

**The key hash.** The first 16 bytes of
`SHA-256("parties-join-key-hash-v1" || 0x00 || key)`, where `key` is the 32
bytes of the server's Ed25519 public key (`parties_identity::KeyHash`).
Written alone, as in a link, it is 22 characters of base64url. The label
keeps it apart from every other hash of a key: the fingerprint, which is
the plain SHA-256 of the key and frozen to what 1.x showed, is not reused,
so that neither form can ever be taken for or computed from the other, and
either can change without the other.

**The key check.** A client that joins with a code connects to the address
and, in the TLS handshake, accepts exactly a server whose key has that
hash; any other is refused before anything was sent, the secret included,
and the user is told that the key of the server is not the key the code
names. Then the whole key is pinned ([04](04-connection-security.md)
section 4), and from then on the pin decides, not the hash. To be accepted
for a code, an impostor needs a key of its own with the same 128 bits: a
second preimage of a truncated SHA-256, about 2^128 work for one code, and
with 2^t codes to aim at about 2^(128 - t). Collisions (2^64 work) are of
no use to anybody but the server that makes the code, which gains nothing
by two keys of its own. The whole key was 52 symbols of the earlier form;
the hash is 128 bits of this one. The answer to the server query names the
key it is signed with ([03](03-protocol-v2.md) section 8), so before the
handshake a code verifies the answer too: the named key must have the
code's hash and the signature must hold under it, and the join dialog then
shows the party's name ([08](08-client-design.md) section 6.4).

**The check.** The last three bytes are a CRC-24, the one of OpenPGP's
ASCII armor (RFC 4880 section 6.1: polynomial `0x864CFB`, start value
`0xB704CE`), over all bytes before them, most significant byte first. The
BCH code of the earlier form was a code over 32 symbols and does not carry
over to bytes.

- Guaranteed: every change that stays within 24 neighbouring bits is
  noticed. That is one wrong character (6 bits), two neighbouring
  characters that changed places (12 bits), and any change within four
  neighbouring characters; the tests go through every place of the longest
  code. A code that lost or gained characters after its third is refused
  for certain too: the first two bytes say how long it is.
- Only probable: of all other mistakes (wrong characters far apart, a
  character lost among the first three) about one in 2^24, 17 million,
  passes.

The client checks before it contacts anyone: a typing mistake is told at
once, as a typing mistake, and the address that the damaged code would have
named is never contacted. A mistake that does pass names another address,
secret or key hash, and joins nothing. The check finds mistakes; it is no
protection against an attacker, and needs to be none: the key hash is.

**Lengths**, in characters.

| Address | With a secret | Without |
|---|---|---|
| IPv4 | 44 | 35 |
| IPv6 | 60 | 51 |
| Host name of 1 character | 40 | 32 |
| Host name of 15 characters | 55 | 47 |
| Host name of 17 characters (`voice.example.org`) | 56 | 48 |
| Host name of 63 characters | 103 | 95 |
| Host name of 253 characters | 292 | 284 |

A host name of n characters with a secret takes ceil((210 + 6n) / 8) + 3
bytes, and b bytes are written in ceil(4b / 3) characters. The shortest
code has 32 characters and the longest 292.

Examples, all for port 7800, the secret `7KQ2M-9X01T` and one test key:

```
192.0.2.7           EcAAAgceeDzuKiegDrAcptcE_4CYxRkqnRqYeycAuyr-
[2001:db8::7]       EyABDbgAAAAAAAAAAAAAAAceeDzuKiegDrAcptcE_4CYxRkqnRqYeycAvx7U
voice.example.org   FRFU4gISURcAw8sSU5EYeeDzuKiegDrAcptcE_4CYxRkqnRqYeycbGZC
```

**The link.** `parties://host:port/j/<secret>#h=<key hash>` holds the same
data and nothing more: the key hash, not the key, so that the two spellings
of a code can be turned into each other without asking anybody. A link
names its key in no other way.

**Earlier forms.** None is read, and none is recognised: the forms of
development (the ten symbols alone, the Base32 codes with the whole key, a
link with the whole key) are invalid input like any other (D-37).

A code is made to be pasted, and the QR code is there for a second device.
What is on the wire did not change: `Authenticate.join_code` carries the
ten symbols of the secret, and the server hashes those;
`CreateJoinCodeResult.code` carries the whole code, at most 292 characters.

## 6. Hardware-backed identity

### 6.1 What it adds

With a software key, anything that can read the user's key store can sign in
as them. With a key held on a YubiKey, the private key cannot be copied off
the device, and each sign-in needs the device present and touched. It is
optional: software keys remain the default.

### 6.2 Proposed mechanism: FIDO2

| Step | What happens |
|---|---|
| Enrol | The client asks the security key for a new credential for a fixed relying-party id (the product's domain, question Q9). The credential's public key becomes an identity key. The fingerprint is a hash over algorithm and key |
| Sign in | The challenge is a hash of the same transcript a software key signs: protocol label, TLS exporter, server identity, identity key. The security key returns an assertion |
| Verify | The server checks that the assertion's challenge is the expected one, that the relying-party hash is the fixed value, that the user-presence flag is set (and user verification, if the server asks for a PIN), and the signature against the stored key |

Why FIDO2 first:

- It works with every current YubiKey and with other vendors' security keys.
- Touch is built in, and operating systems provide the dialogs.
- The binding to the TLS session and the server is unchanged, so a sign-in
  cannot be relayed (finding F1) with a hardware key either.

Platform access, to verify during implementation:

| Platform | Route |
|---|---|
| Windows | The system WebAuthn interface. Direct USB access to security keys needs administrator rights |
| macOS | Direct USB access, or the system authentication interface (which ties the relying-party id to a domain the app is associated with) |
| iOS | The system security-key interface with an associated domain, or NFC and USB-C through the vendor's SDK |

### 6.3 Alternative: the PIV applet

A YubiKey can also hold a signing key in its smart-card (PIV) applet and
return plain signatures. With an Ed25519 key (firmware 5.7 or later, to
verify) the protocol would not change at all. The costs: it is specific to
YubiKeys, it needs smart-card access and in-app PIN handling on every
platform, and older keys only offer other algorithms. It is not proposed as
the first mechanism; question Q10 asks whether it is required.

### 6.4 Accounts with several keys

A hardware key cannot be backed up, so an account must be able to hold more
than one key.

- A member account on a server has a set of keys: for example a YubiKey, a
  spare YubiKey, and a recovery phrase kept on paper.
- `LinkKey` adds a key. It is sent while signed in with an existing key and
  carries a proof made with the new one. `UnlinkKey` removes one; the last
  key cannot be removed.
- For Ed25519 keys the proof is (proposed)
  `Sign(new_key, "parties-link-key-v1" || 0x00 || exporter || server_identity || account_key || new_key)`,
  where `exporter` is the TLS exporter of the connection
  ([03](03-protocol-v2.md) section 4.1) and `account_key` the key that
  connection signed in with. The existing key may sign the same statement as
  an approval that can be shown to others; the server does not need it.
- **A party that may hold a key is on record before it is asked.** The
  answer to `LinkKey` can be lost: the connection breaks after the server
  took the key, or the client ends in that moment. So the client writes the
  party down first (`key_links`, with the time 0 for "asked, no answer") and
  takes it off again only when the server refused the key or the request was
  never sent. Until an answer is known the party counts as one that does not
  hold the key where that is shown, and as one that may hold it where the
  key is removed:
  - "Remove" sends `UnlinkKey` to every party that holds the key or may
    hold it, and refuses while one of them is not connected. A party that is
    being asked at that moment answers first (or its request times out).
    Until the removal ends the row's own "Remove" is dim and does nothing;
  - the next connection asks the party again. "Conflict" then means that
    some account has the key; the client looks with `ListKeys` whether it is
    this one.

  Two cases remain, and in both the key can stay valid at a party that is
  not told. A power cut can take back the last writes of the client database,
  so also a party that was written down a moment before. And a party that
  was removed from the list takes its record with it, until the user joins
  it again and it is asked again.
- Roles, bans and history belong to the account, not to a key.
- There is no global account, so linking is per server. The client keeps the
  list of the user's keys and offers to link the missing ones when it
  connects to a server.

Question Q11 asks which model is wanted: the hardware key replaces the
software key (strongest, needs a spare), or it is required in addition to it.

### 6.5 Protocol and server changes

- `Authenticate` carries the identity key with its algorithm (`ED25519`,
  `WEBAUTHN_ES256`, `WEBAUTHN_ED25519`) and, for the WebAuthn kinds, the
  authenticator data and client data next to the signature.
- The server stores keys per account with a label and the time of last use.
- A role can be flagged "requires a hardware key": members holding it must
  sign in with one. This lets a community demand it of administrators only.
- The signature counter reported by the security key is stored; a counter
  that goes backwards is logged and shown to the user.

### 6.6 Not included

No attestation checks (any FIDO2 key is accepted), no enterprise policies,
and no use of the YubiKey for encrypting data at rest.

### 6.7 As built in the 2.0 client: the key is derived from the security key

Section 6.2 is **not built**. A 2.0 server and the transport refuse the
WebAuthn algorithms at sign-in, the fingerprint of such a key is not defined,
and nothing verifies an assertion. So that "On a hardware key" of the first
run and "Add a hardware key" of the Keys page do what they say today, the
client uses the security key the way section 7.2 uses a passkey, with one
difference: what the key gives is never stored.

| Step | What happens |
|---|---|
| Enrol | The client asks the system for a new credential on an authenticator **apart from the device** (cross-platform attachment: USB or NFC), discoverable, with user verification required and `hmac-secret` (the PRF) requested, for the relying-party id of 7.2 |
| Unlock | Once per start of the client, after the user pressed "Unlock": an assertion with the fixed PRF input of 7.2. The security key verifies its user (its PIN, or a fingerprint on the key), is touched, and returns 32 bytes |
| Derive | Exactly as in 7.2: the same label, the same 16 bytes of entropy, the same Ed25519 key |
| Use | The key signs `Authenticate` like any software key, for every party and every reconnect of that run. It is **held in the memory of the client and nowhere else** (`Keystore::hold` in `parties-store`): not in the OS keystore, not in the database, not in a file. When the client exits it is gone |

What follows, and where this is less than 6.1 promises:

- **The private key exists outside the security key while the client runs.**
  A program that can read the client's memory gets it. What a thief of the
  device, of its disk or of its keystore gets is nothing: without the
  security key and its PIN there is no key. Section 6.2 would keep the key
  inside the security key at all times; this does not.
- **One PIN and one touch per start**, not per sign-in. The system is asked
  only after the user pressed "Unlock"; a client that starts with the system
  shows the step and waits.
- **A server sees an ordinary Ed25519 key.** It does not satisfy a role
  flagged "requires a hardware key" (6.5), which stays for 6.2.
- **No recovery phrase.** The entropy could be written as twelve words, but
  the words would be a copy of the key outside the security key, which is
  what this home is chosen to avoid. The client neither shows nor keeps one:
  "Show recovery phrase" says "A key on a hardware key has no recovery
  phrase. Add a second key as a spare." The spare is a second key of the
  account (6.4): another security key, a passkey, or a key on a device.
- **The same security key is the same identity on any device.** "I already
  have a key", "On a hardware key" asks whichever credential of this
  relying party the key holds, and the identity is there.
- **A second key.** "Add a hardware key" on an identity that has a key makes
  a second key of the account and links it as in 6.4. It is held for the run
  it was added in; a later run can sign in with it only on a device where it
  is the key of the identity.
- **What "apart from the device" includes.** The system decides what it
  offers for the cross-platform attachment; besides USB and NFC keys that
  can be a phone. The structures the client is built against cannot narrow
  it further.
- **Who asks for the PIN.** On Windows a dialog of the system does. Where the
  system has none, on a Mac, the client does it itself, step by step (7.5),
  and sets a PIN on a key that has none: every credential of Parties needs
  one. A key that wants its PIN changed first is not supported. The dialogs
  are built; the part that talks to a key over USB is not there yet, so a
  Mac offers no hardware keys so far.
- **The switch "Always ask for hardware key"** of the Keys page is gone. It
  could not mean what it said: an identity on a hardware key asks for the
  key at each start whatever a setting says, since the key is derived from
  it, and an identity elsewhere has no hardware key to ask for. The page
  says in words when the key is asked for; a switch comes back when section
  6.2 gives it something to switch.

When 6.2 is built, a key made this way stays what it is, an Ed25519 key of
the account; a credential that signs inside the security key is another key,
linked as in 6.4.

## 7. Identity key kept in a passkey

### 7.1 What it adds

A passkey is a FIDO2 credential kept by the operating system or by a password
manager (Windows Hello, iCloud Keychain, Google Password Manager, 1Password
and others). It is unlocked with a face, a fingerprint or a PIN, and most
providers synchronise it between the user's devices. Decision D-28: a user can
keep their identity key in a passkey. That makes three homes for a key:

| Home | Where the private key is | Reaches a new device | A sign-in needs |
|---|---|---|---|
| On this device | OS keystore | Only through the recovery phrase or a key file | Nothing |
| In a passkey | In the passkey provider, and in the OS keystore of each device where it has been unlocked once | By itself, wherever the passkey is synchronised | Nothing; the passkey is asked once per device |
| On a hardware key | Inside the YubiKey; it never leaves | By carrying the key | A touch |

As built in the 2.0 client, the third row reads differently: the key is
derived from the hardware key once per start and held in the client's
memory until it exits (section 6.7).

The purpose is stated by the owner: it is not a security feature, it exists
so that people do not lose their key. A passkey is the copy of the key that
survives a lost or reinstalled device and that reaches a new one without a
recovery phrase. It is optional, and it does not replace hardware keys for
people who want the key to be impossible to copy.

### 7.2 Mechanism: the key is derived from the passkey

A passkey cannot hold an arbitrary key. What it can do, through the PRF
extension of WebAuthn (CTAP `hmac-secret`), is return a secret that depends
only on the passkey and on an input chosen by the application, and only after
it has verified the user.

| Step | What happens |
|---|---|
| Create | The client creates a discoverable passkey for the fixed relying-party id (the same id as for hardware keys, question Q9), with user verification required and the PRF extension requested. The user handle is random; the label is the display name |
| Unlock | The client asks the passkey for an assertion with a fixed PRF input. The provider verifies the user and returns 32 bytes |
| Derive | `HKDF-SHA-256(prf_output, info = "parties/passkey/identity/v1")` without a salt, truncated to the length of the recovery entropy (16 bytes, twelve words). From there the identity key is derived exactly as it is from a recovery phrase (same versioned derivation) |
| Use | The resulting Ed25519 key signs `Authenticate` like any software key. The assertion is not sent anywhere and its signature is not used; only the PRF output is |

What follows from that:

- **Nothing changes on the server or in the protocol.** A passkey-born
  identity is an ordinary identity; it works with every server, 1.5 included.
- **Same passkey, same key, same fingerprint** on every device that has the
  passkey. Memberships, roles and history are simply there on a new device.
- **One unlock covers everything.** All servers and every reconnect use the
  unlocked key; there is no system prompt per connection.
- **The identity still has a recovery phrase.** The derived entropy can be
  shown as the usual words, so a paper backup remains possible. Without it or
  a second key (section 6.4), deleting the passkey deletes the identity.
  This is where 7.2 and 6.7 part: a hardware key has no phrase because its
  home is chosen to keep the key off the device, while a passkey is chosen
  for convenience and is often bound to one device or one provider (a
  Windows Hello passkey does not leave the device, 7.4), so the words are
  the way back when it is lost. The 2.0 client therefore:
  - shows "Save your recovery phrase" right after a passkey identity is
    made, with the words derived from what the passkey just gave, and the
    line "Write these 12 words down in order. They bring this identity back
    if your passkey is ever lost.";
  - shows the words at "Show recovery phrase" only after it asked the
    passkey again (user verification, the PRF of 7.2) and the derived key
    has the fingerprint of the identity. The copy in the OS keystore (7.3)
    signs in, but it never shows the words by itself. While the system
    asks, the window says "Show your recovery phrase", "Windows is asking for
    the passkey of your identity."; a cancel says "Cancelled. The recovery
    phrase was not shown."

### 7.3 Unlocking and what stays on the device

The passkey is unlocked **once per device** (decided, question Q13). After
that first unlock the derived entropy is stored in the OS keystore, exactly
like a software key, so a client that starts with the system and reconnects
on its own never prompts again. The passkey remains the synchronised master
copy and the way onto a new device.

A stricter mode that asks at every start and keeps nothing on the device was
considered and dropped: it would serve protection at rest, which is not what
the passkey is for here.

The client keeps the expected fingerprint next to its passkey record and
refuses a derived key that does not match it, instead of silently becoming a
different identity (see 7.7).

### 7.4 Adding a passkey to an identity that already exists

A passkey cannot take in an existing key, so "Add a passkey" on an identity
that has a software or hardware key creates a **second key of the same
account** and links it as in section 6.4: `LinkKey`, proven with the new key,
on each server as the client connects to it. The client shows which servers
are linked and which are still pending. Once every server is linked the user
may remove the key kept on the device.

Passkey providers that do not synchronise with each other (Windows Hello and
iCloud Keychain, for example) each hold their own passkey, and so their own
linked key. Linking needs a 2.0 server; a 1.x server knows one key per member.

### 7.5 Platform access

To verify during implementation; the version numbers come from vendor
documentation and from secondary reports, not from a test.

| Platform | Interface | PRF available | Relying-party id |
|---|---|---|---|
| Windows | System WebAuthn interface (`webauthn.dll`: make credential, get assertion with hmac-secret salt values) | Security keys with `hmac-secret`; Windows Hello reportedly from Windows 11 25H2 | Passed by the application; whether a desktop application needs an association with the domain is to verify |
| macOS | AuthenticationServices: platform public-key credential provider with the PRF registration and assertion inputs | macOS 15 | The app must be associated with the domain (`webcredentials` associated domain, and a file served by that domain) |
| iOS | Same as macOS | iOS 18; cross-device use reportedly fixed in 18.4 | Same as macOS |

- Third-party providers (password managers) differ in whether they implement
  PRF. Creation reports whether the new passkey supports it; if it does not,
  the client abandons that passkey, says so, and offers the other homes.
- Where the system cannot do it at all, the option is not offered.
- The association file means that `parties.app` must serve one static file
  (D-50; it is the only "service" this needs).

**The relying-party id is `parties.app`**, on every system and for good
(decision D-50). It says whose credential one is: an authenticator that made
a credential under this id shows it and answers with it for this id only. So
the id is part of what an identity in a passkey or on a hardware key is made
of, and another one would find none of them. It is written once, as
`RELYING_PARTY_ID` in `parties_identity::passkey`; what each system makes of
it (the origin in the client data on Windows) is derived from there. There is
no second id to try: what was made under the placeholder of earlier builds
is not found.

**Windows, as built** (`apps/parties-desktop`, `os/windows/webauthn.rs` and
`os/windows/win32/webauthn.rs`; written against `webauthn.h` and compiled,
**never run against a real authenticator by its author**: the owner's first
try is the test):

- **The id is passed by the application.** Windows takes `parties.app` from a
  desktop application without an association with the domain.
- **Nothing is restricted for a passkey.** The attachment is "any", so the
  system's dialog offers what the system has: Windows Hello, a phone over
  the cross-device route, a security key, and each password manager that is
  registered with Windows as a passkey manager and turned on (Windows 11
  from the security update of November 2025: Settings > Accounts > Passkeys
  > Advanced options). For a hardware key the attachment is
  "cross-platform".
- **A password manager that is not registered with Windows is not offered,
  and the client cannot offer it.** One that keeps passkeys through its
  browser extension only works for web pages, not for a desktop application.
  At the time of writing 1Password and Bitwarden are registered; Enpass is
  reported to work through its browser extension only (its users' forum, not
  verified here). A registered manager must also implement the PRF, or the
  client says "This passkey cannot hold your key".
- **A new credential costs two dialogs**: one makes it, one reads its
  secret. The structures of `windows-sys` 0.61 end at version 7 of the
  interface, which cannot evaluate the PRF while it makes a credential (the
  field for that came later), and a CTAP 2.1 security key cannot either. A
  credential that was made and not read (the second dialog closed or timed
  out) is read at the next try, not made again.
- **The library is loaded at the first request**, from the system
  directory, and its functions are found by name: a system without
  `webauthn.dll` starts the client and says "Passkeys are not available
  here".
- **Versions.** `WebAuthNGetApiVersionNumber` decides which version of each
  options structure is passed (`make_options_version`,
  `ask_options_version`). The secret is asked through
  `pHmacSecretSaltValues`, which needs version 4 of the interface; an older
  system is told "Windows needs an update for this". The input of the PRF is
  passed as it is and Windows hashes it into the salt
  (`SHA-256("WebAuthn PRF" || 0x00 || input)`); the vectors of
  `parties-identity` pin that salt. From version 6 the PRF is also asked when
  the credential is made (`bEnablePrf`), and a credential that reports it
  has none is given up without the second dialog.
- **Discoverable, user verified.** Both are required when the credential is
  made, and user verification again at each request: `hmac-secret` gives
  another secret without it. A security key without a PIN is asked by
  Windows to set one.
- **The dialog belongs to the client's window** (its handle is passed), and
  the calls run off the window's thread. "Cancel" in the client ends the
  request (`WebAuthNCancelCurrentOperation`).
- **What Windows does not report.** Its own dialog explains a missing key, a
  wrong PIN and a locked key, and then the call says only that the user
  closed the dialog. The client says "Cancelled" in that case and nothing
  more specific. The codes that are told apart: a missing device, no
  credential of this relying party on what answered, a credential the
  authenticator already holds, a full key, a key that cannot keep a
  discoverable credential or verify its user, a timeout (five minutes), and
  two smart-card codes for a wrong and a locked PIN in case a system
  reports them. Everything else is shown with its code.
- **The log** (INFO) has each step: the version of the interface, the
  attachment and the extensions asked, the versions of the structures, what
  came back (whether `hmac-secret` and the PRF are on, the transport, the
  lengths of the id and of the secret), and a failure with its `HRESULT` and
  the name `WebAuthNGetErrorName` gives it. Never the secret, the id, or
  anything derived from them.

**How the client asks, as built** (`crates/parties-ui`, `live/authenticator.rs`).
What differs between systems is behind one trait, `Authenticator`: `make` a
credential and `ask` one for its secret, on a thread that may block. With each
call comes a `KeyTalk`, the talk with the user while the call runs:

| Direction | What |
|---|---|
| `tell`, to the window | A step (`KeyStep`): plug in, and whether the key was taken out; choose, and how many keys there are; the PIN, with why it is asked (first, wrong, finger failed) and the attempts left; a new PIN, with its least length and whether the one before was refused; take it out and put it back; a finger, and how many tries are left after one that was refused; a touch, and whether it is the second |
| `hear`, to the authenticator | An answer (`KeyReply`): the PIN, a new PIN, "use the PIN instead". Or the end: the user cancelled, or nobody did anything for ten minutes. `hear` waits for a time the authenticator gives, so that it can look after its key meanwhile |

- **An authenticator with dialogs of its own needs none of this.** The one of
  Windows leaves the talk alone and is asked as before: the window shows one
  wait, and Windows shows the rest.
- **One that asks in the window** says so (`asks_in_window`). The dialog of
  the window then follows the steps as they come, whatever their order; what
  follows which is up to the key
  ([hardware-key-on-mac.md](../design/specs/hardware-key-on-mac.md)). The two
  calls of a new credential have one talk, and the second knows that it reads
  what the first made, so the PIN is asked once for the two touches.
- **What the system has not is not offered** (`has`): neither the home of a
  new key, nor the way back in, nor "Add a passkey" on the Keys page.
- **A cancel ends every step**, also while a PIN is waited for, and one
  request runs at a time. The next one waits until the cancelled one has let
  go of the key.
- **Every request has an id** (`KeyRequestId`), and every step, answer and
  failure carries it. What is said of a request that is over changes nothing
  in the window: it was on its way while the user cancelled, and may arrive
  when another key is being asked.
- **A cancel or an answer, and never both.** Before anything of an answer is
  stored the core is asked whether its request is still under way. If not,
  nothing is stored; a credential that was just made is remembered, and the
  next try reads it instead of making another. If it is, "Cancel" does nothing
  for the moment the storing takes. A key that is added ends its request as it
  is stored: the dialog goes on at once, and the parties are linked after that,
  each with a line in "Passkey added".
- **The user's words do not wait in a queue.** An answer and a cancel reach the
  talk from the turn that asks for them. The queue of effects is bounded, and a
  cancel it dropped would leave a key asked that nobody sees. An authenticator
  with a dialog of its own is told to close it from the task that waits for it,
  and again every quarter of a second until it has: the first word may come
  before the dialog is open. Closing the client ends the request too.
- **The numbers of a key are not trusted.** Attempts are shown as 1 to 8, the
  least length as 4 to 63, the keys to choose from as 2 to 99.
- **The PIN** is in the field of the window and nowhere in its state: the
  state says that something is typed, and never what. On "Continue" it leaves
  the field as a `parties_identity::pin::Pin`, which wipes itself and prints
  nothing of itself, and goes to the authenticator in the answer. Hidden, it
  cannot be copied or cut, and lurq's MCP tools see a mark for each character.
  **While it is shown with the eye, they give the PIN itself**, as the text of
  any other field (`src/mcp/tools/inspect.rs` and `semantics.rs` of lurq).
  What is left in memory:
  - lurq's text input holds the text as ordinary strings, with its undo steps,
    and does not wipe them. The client replaces the field each time it is
    emptied, which frees them.
  - A PIN that was shown with the eye was laid out as it is, and lurq keeps
    laid out texts, by their text, for the whole window and not for the field
    (read in lurq 0.88.0: `src/layout/layout_engine/input_layout.rs` asks
    `caret_positions` of `src/app/glyph_engine.rs`). Its text cache
    (`src/app/glyph_engine/text_cache.rs`) looks for unused entries only once
    it holds 1024, and it keeps short texts shaped besides, up to 4 MiB
    (`shaped_texts.rs`, next to it). Such a PIN can stay in memory until the
    client is closed. A hidden one is laid out as its mask.

**A Mac, as built: the steps are there, the USB part is not.** The dialogs, the
texts and the seam are written and tested with an authenticator that a test
speaks for (`ScriptedAuthenticator`). What would talk to a key over USB
(CTAP2) is **not written yet**, so the client gives the core no authenticator
on a Mac, and there it offers neither hardware keys nor passkeys. Nothing of
this has met a real security key, or run on a Mac.

### 7.6 What a server sees, and what a passkey does not give

- To a server a passkey-held key is an ordinary Ed25519 key. The member list
  shows it as a software key, and it does **not** satisfy a role flagged
  "requires a hardware key" (section 6.5).
- The identity is as safe as the passkey provider's account. Someone who
  takes over the user's Apple, Google, Microsoft or password-manager account
  and adds a device gets the passkey, and with it the identity. A hardware
  key has no such path.
- On a device where it has been unlocked, the key is held exactly like a
  software key: in the OS keystore and in the client's memory. A passkey adds
  a copy that cannot be lost with the device; it does not add protection.

### 7.7 Alternatives considered, and risks

| Alternative | Why it was not chosen |
|---|---|
| Sign every login with the passkey itself (a WebAuthn assertion as the proof, as section 6.2 does for hardware keys) | The private key would never leave the provider, but every connection to every server, and every reconnect, would need its own assertion and so its own system prompt. That is acceptable for a deliberately strict hardware key, not for the convenient option. It also needs WebAuthn verification on the server, so 2.0 only. Rejected by the owner (question Q12) |
| Store the existing key inside the passkey (`largeBlob` extension) | It would let an existing identity move without linking, but fewer providers implement it than PRF |
| Wrap the key with a PRF-derived key and keep the ciphertext on the device | Protects the key at rest but does not bring it to a new device, which is the point of a passkey |

| Risk | How it is settled |
|---|---|
| The PRF output differs between devices, providers or transports (Apple had such a defect for cross-device use) | Phase 0 spike: create on one device, unlock on a second and over the cross-device route, compare fingerprints. The fingerprint check in 7.3 turns a mismatch into an error message |
| Windows Hello without PRF on older Windows 11 builds | Detect at run time; offer the option only where a test passkey reports PRF |
| A provider drops or changes PRF behaviour | The recovery phrase and the second-key model (6.4) remain the way back in |

## 8. Protocol additions in one table

| Area | Additions to [03](03-protocol-v2.md) |
|---|---|
| Handshake | `Authenticate`: identity key with algorithm, optional WebAuthn fields, `picture_sha512`, `join_code`. `AuthResult`: `picture_wanted` |
| Profile | `UpdateProfile` (display name, picture hash), `SetNickname` for oneself, stream type for picture upload, bulk request `FetchPicture` |
| Former members | `former_members` beside the ids of people who are no longer members |
| Presence | `SetPresence` (idle, do not disturb), `PresenceUpdated`, `ListMembers` paging |
| Join codes | `CreateJoinCode`, `ListJoinCodes`, `RevokeJoinCode`, `JoinCodeChanged` |
| Keys | `ListKeys`, `LinkKey`, `UnlinkKey` |

Storage: `users` gains the picture hash and last-seen time; new tables
`former_members`,
`pictures` (hash, size, type, reference count), `join_codes`
([06](06-server-design.md) section 7.1) and `user_keys`.

Passkeys (section 7) add nothing to the protocol or to server storage. Adding
one to an existing identity uses `LinkKey` from the row above.

## 9. Further suggestions

Offered for the redesign and the roadmap; none is decided.

| Suggestion | Why |
|---|---|
| Profile card | One place for picture, name, fingerprint words, roles, join date and "joined with a code from …" |
| Sessions and devices | See where you are signed in and sign a session out remotely. Left out of the first version (D-30); keys are listed on their own |
| Status text and scheduled do-not-disturb | Cheap presence detail people expect. Left out of the first version (D-30) |
| Guest membership | A join code whose membership itself expires, for one evening's visitor |
| Join requests | The "approval" policy with a visible queue for moderators |
| Scan to join | A join link as a QR code, scanned by the phone client |
| Move an identity to a new device | Device-to-device transfer by QR code instead of retyping the recovery phrase |
| Key-change notice | Tell members when a server's key or a member's key set changes |
| Private notes on members | Kept on the client only |
| Per-channel notification levels and favourites | Needed once there are many channels |
| Quick switcher | Jump to a server, channel or member from the keyboard |
| Speaking and sharing indicators on pictures | The picture ring shows speaking; a badge shows sharing or camera |
| Owner checklist | First steps after joining a new server with its first join code: name, first channel, join codes, roles |

## 10. What this adds to the redesign

The redesign is drawn in `design.pen` (frames named `Redesign/…`);
[docs/design/README.md](../design/README.md) maps the document. The user
interface calls a server a "party" (decision D-29). The first redesign was
drawn before that decision, so its frame names in the table below still say
"space"; the current Glass frames say "party".

| Screen or element | New or changed | Drawn in |
|---|---|---|
| Member list panel with online and offline groups | New | Desktop · Voice room, Text chat; Mobile · Members |
| Profile card popover | New | Desktop · Profile card, rename and presence; Mobile · Profile sheet |
| Picture: picker, crop, remove | New, in onboarding and in account settings | Desktop · Profile picture · Crop, Settings · Profile, Onboarding · Create identity; Mobile · You |
| In-place rename of your own name | New behaviour on three existing elements | Desktop · Profile card, rename and presence (the hint is also on your own tile in Voice room) |
| "Join a server" flow: one field for a join code or its link, which names the server's key | Changed (replaces the password prompt as the main path) | Desktop · Join · Enter a join code, Join · Verify the space key; Mobile · Join with a code, Verify space key |
| Join codes page: list, create, show once, revoke | New, in server settings | Desktop · Space · Join codes; the quick dialog is on Dialogs and system states |
| Sign-in method: software key or hardware key; enrol, touch prompt, PIN prompt | New, in onboarding and account settings | Desktop · Hardware key · Sign in and add, Onboarding · Create identity; Mobile · Hardware key |
| Keys page (the sessions list is left out, D-30) | New, in account settings | Desktop · Settings · Keys and devices; Mobile · Keys and devices (in the Glass frames: Settings · Keys) |
| Passkey as a home for the key: choose it when creating an identity, restore from it, add one, unlock prompt, linking progress, "not supported here" | New (D-28), drawn in the Glass frames only | Glass · Flow · Create identity, Flow · Restore and back up, Flow · Passkey, Settings · Keys; Glass · iPhone · Passkey, Keys |
| Presence control (online, idle, do not disturb) on the user panel | New | Desktop · Profile card, rename and presence, Settings · Profile; Mobile · You |
| Server settings: roles, permissions, members, bans, audit log, storage | New, from [07](07-server-management.md) | Desktop · Space · Overview, Roles, Members, Join codes, Audit log and bans, Channel permissions (storage is a figure on Overview only; its own page is not drawn yet) |
