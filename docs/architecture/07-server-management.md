# 07 — Server management from the client

> Status: Draft — 2026-11-10.

## 1. Principle

The client is the admin console. Everything an operator needs after the
server process is running — settings, channels, roles, members, moderation,
join codes, audit — is a request on the same authenticated connection every
member uses, gated by the permissions in
[05](05-permissions-and-roles.md). There is no separate admin port, admin
password or web panel to secure.

`partiesctl` is a command-line client for the same requests, for scripts and
headless hosts. Because both go through one gate, there is nothing the CLI
can do that the permission system does not cover.

## 2. First run and ownership

Today the owner is whoever's fingerprint is listed in a config file. In 2.0
the first person who joins becomes the owner, with the join code the server
prints at its first start (owner's decision of 2026-12-16, D-34). There is
one way in for everybody, a join code, and no claim token beside it:

```mermaid
sequenceDiagram
    participant Op as Operator
    participant S as Server
    participant C as Client

    Op->>S: writes the public address into server.toml, starts for the first time
    S->>Op: prints a join code (console, first-join-code.txt)
    Op->>C: pastes the code into "Join a party" (Home, "Join with a code")
    Note over C: The code carries the address and the server key, so first contact is pinned
    C->>S: connect, authenticate with the secret of the code
    S->>C: you are the owner
    Note over S: the code is spent, first-join-code.txt removed
    C->>Op: first-run wizard: name, preset, join codes for the others
```

| Situation | Path |
|---|---|
| Normal first run | The join code from the console or `first-join-code.txt` |
| Unattended deployment | `[owner] key` in `server.toml` (or `PARTIES_OWNER_KEY=<identity key>`) pre-assigns the owner, as `root_fingerprints` does today. It is the whole public key, never a fingerprint. It names the owner once (see "The owner key of the configuration" below). Such a server makes no first join code: at its first start it prints a code without a secret, which says where the server is and which key it has and admits nobody but the owner and members |
| Owner lost their identity | `parties-server owner reset`, run locally against the data directory while the server is stopped (it takes `server.lock`), removes the owner, records it in the audit log, and makes and prints a new first join code (also written to `first-join-code.txt`). An owner key the configuration names is set aside by it. It needs file access to the server, which is the correct bar. `parties-server owner show` prints the owner, what decides the next one, what the next start will say about the owner key, whether a first join code is open, and the public address |
| Handing over | On the host only: run `parties-server owner reset`, and give the new owner the join code it prints, or set `[owner] key` in `server.toml` to the new owner's identity key before the next start. Changing `[owner] key` alone hands nothing over: the recorded owner stands until the reset. No request transfers ownership (D-27) |
| Removing the server | On the host only: stop the process and delete the data directory. No request deletes a server (D-27) |

**The owner key of the configuration.** `[owner] key` names the owner once.

| Rule | What it means |
|---|---|
| It adopts, it does not appoint | The key decides only while the server has no owner: at the start when an account already holds the key, otherwise at that key's first sign-in. The server then records the account as the owner |
| The recorded owner stands | From then on the record decides, until `owner reset`. A line that later names another key, or a key that no account holds, changes nothing; the start says so in one line of the log, and `owner show` says the same. A typing mistake in the line unmakes nobody |
| The key cannot be unlinked | `UnlinkKey` of the key the configuration names is refused with `FAILED_PRECONDITION` and a message that names `key` under `[owner]` and `PARTIES_OWNER_KEY`: remove or change the line first. Otherwise the owner could remove the key and the configuration would make an owner of whoever enrols it next |
| `owner reset` sets the key aside | The reset records the configured key as set aside. While the configuration names that same key, it names nobody: every start says so in one line, the first join code decides, and the holder of the key is a member like any other. So the next start cannot silently undo the reset. The reset learns the key from the configuration it is run with or, run without it, from what the last start recorded |
| What ends the setting aside | The line naming another key (a new decision of the host, in effect at once), or an owner being recorded again (then the record decides anyway). Removing the line does not end it: putting the same key back later still names nobody |

**The public address.** A join code holds the address people reach the server
at, and only the operator knows it: `address` under `[public]` in
`server.toml` (or `PARTIES_PUBLIC_ADDRESS`), an IPv4 address, an IPv6
address or a host name, and `port` beside it (`PARTIES_PUBLIC_PORT`) when the
port people use is not the one the server listens on. A server without a
public address makes no join codes at all. It does not guess one from its
interfaces: a guessed address is wrong behind every router, and a code with a
wrong address is a code that silently does not work. At a start without an
owner it says so on the console and in the log and makes no first code;
`CreateJoinCode` is refused with `FAILED_PRECONDITION` and a message that
names the setting.

**The first join code.** It is a join code like any other
([13](13-profiles-access-and-hardware-keys.md) section 5), with these
differences:

| Property | Value |
|---|---|
| What it grants | Its bearer becomes a member and the owner, whatever the join policy. Once: the secret is spent with the login that used it, and a second login with it is one without a credential |
| Lifetime | None. It is valid until it is used, until the server gets an owner another way (`[owner] key`), or until `owner reset` makes a new one. A code that expired on its own would leave a server that nobody can enter without the host |
| Where it is printed | On standard output only, which the systemd unit discards and a Windows service does not have ([06](06-server-design.md) section 10); in a container it is the container's log. The log gets one line per start at the default level (`info`) that says that the server has no owner and names the file the code is in, and never the code. Every start prints it again, the same code, for as long as it is unused and the server has no owner. Once it was used no start prints it, and the audit log has the entry `owner changed` with `by: first join code` |
| Where it is kept | Its secret hashed in the database, as every join code's. The code itself in `first-join-code.txt` in the data directory, written with the permissions of the server's database (the account of the server only; made so before a byte of it is written) so that the next start can print the same code. If those permissions cannot be set the file is not written, and the next start makes and prints a new code, which ends the old one |
| A changed address or key | The code is made anew: one that names another address or another key than the server has now is of no use |

The log does not get the code: logs are shipped, kept and read where the
file is not, and whoever reads the code first owns the server. On a headless
host the operator reads `first-join-code.txt`, which the line in the log
names.

## 3. Management surface

| Area | Operations | Permission |
|---|---|---|
| Overview | Name, description, icon, default channel | `ManageServer` |
| Access | Join policy, password, minimum identity level, new-member restrictions, member and session limits, server-query visibility | `ManageServer` |
| Channels | Create, rename, reorder, move between categories, delete; topic, user limit, bitrate, slow mode; overwrites; sync with category | `ManageChannels`; overwrites need `ManageRoles` in the channel |
| Roles | Create, rename, colour, reorder, permissions, limits, delete; assign and revoke | `ManageRoles`, hierarchy rules H2–H4 |
| Members | List and search, view roles and join date, nickname, kick, ban, timeout, approve join requests | The matching moderation permission, rule H5 |
| Voice moderation | Server mute and deafen, move, disconnect, grant speak in moderated channels | `MuteMembers`, `DeafenMembers`, `MoveMembers`, `DisconnectMembers` |
| Join codes | Create (single use by default) with expiry, use limit and roles granted; list; revoke | `CreateJoinCodes`; `ManageJoinCodes` for others' |
| Bans | List, add (member, expiry, reason; never an address, D-37), remove | `BanMembers` |
| Content | Delete messages, pin, manage emoji and soundboard clips | `ManageMessages`, `PinMessages`, `ManageExpressions` |
| Storage | Usage by channel and by member, file size limits, quotas, file and message retention | `ManageServer` |
| Audit log | Browse and filter by actor, action, target, time | `ViewAuditLog` |
| Statistics | Connections, voice rooms, bandwidth, per-session link quality | `ManageServer` |

Ownership and the existence of the server are not in this table: both are
decided on the host (section 8), so the settings view has no "danger zone".

## 4. Client experience

Server settings open as a dedicated view with these sections. Controls a
member is not allowed to use are hidden; controls blocked by the hierarchy
are shown disabled with the reason.

| Section | Notes |
|---|---|
| Overview | Includes the server's picture ([13](13-profiles-access-and-hardware-keys.md) section 3.5), its six-word identity for out-of-band verification, and its address as a copyable join link |
| Roles | Ordered list with drag-to-reorder. The editor groups permissions as in [05](05-permissions-and-roles.md) section 3 with a one-line explanation each. Bits the actor does not hold are locked (rule H4). "View server as this role" previews the channel list and controls using `parties-perm` locally (not built: the window draws no such control until it is) |
| Members | Search, filter by role, bulk role assignment. A member's page shows roles, moderation state and recent audit entries about them |
| Channels | Tree editor. The permission tab shows one row per role or member overwrite with three-state toggles (inherit, allow, deny) and a computed "effective for…" checker: pick a member, see the result and which rule decided it |
| Join codes | Table with label, creator, status and expiry; creating one shows the code once, with a link and a QR code |
| Safety | Join policy, identity level, new-member restrictions, bans |
| Storage and retention | Usage bars and the retention settings |
| Audit log | Reverse-chronological, filterable |
| Statistics | Live values from `FetchServerStats` and `ListSessions` |

The "effective for…" checker matters: the most common support question with
Discord-style permissions is "why can't this person do that". The resolver
returns its decision trace, so the UI can answer directly.

Everyday moderation is also reachable in place: on a member and on a message
(delete, pin), each shown only when permitted. The right button on a member
opens their card wherever the window draws them
([08](08-client-design.md) section 6.2), with server mute, kick and ban; the
menu of their row in the Members section has their roles and their name in
the party as well. Moving somebody and a timeout are not in the client yet.

On iOS the same sections exist in a stacked layout. Role reordering and
overwrite editing are included; nothing is desktop-only by design.

## 5. Consistency

- Roles, channels and settings carry a `revision`. An update names the
  revision it was based on; if another administrator changed the object
  first, the server answers `CONFLICT` with the current value and the client
  shows the difference instead of overwriting.
- Every open client receives the resulting events, so two administrators see
  each other's changes live.
- Reordering roles or channels is one atomic request carrying the full new
  order of the affected siblings.
- Each administrative request may carry a free-text reason, stored in the
  audit log.

## 6. Audit log

| Field | Content |
|---|---|
| `id`, `created_at` | Time-sortable id |
| `actor` | User id, or `system` for automatic actions such as timeout expiry |
| `action` | Enumerated: role created, overwrite changed, member banned, setting changed, and so on |
| `target` | Kind, id, and the name the target had at that moment: of a member the nickname, or the display name without one |
| `changes` | List of `{field, before, after}`; secrets are recorded as "changed", never by value. An action of a local session (section 7.1) has `{origin, "", local}` as its first change: the entry names the member the session signed in as, and this tells it apart from what that member does otherwise. It is a change and not a field of its own because the wire entry has none for it |
| `reason` | Optional |

The log is append-only through the API: no request edits or deletes entries.
Retention is a server setting with a floor of 30 days.

An entry names its actor by id. When the actor, or the member the entry is
about, is no longer a member, their last name comes with the page
([03](03-protocol-v2.md) section 5.6), so an entry goes on saying who did it.
The tables of `partiesctl` show it too; its JSON has ids only.

## 7. `partiesctl`

```
partiesctl --server <join code | parties://host:7800#h=<key hash>> --identity admin.key <command>
partiesctl --local [--server-data <data_dir>] --identity admin.key <command>

  status                              server and connection summary
  settings get | set <key> <value> | password | new-members | caps
  settings picture show [--out <file>] | set <file> | remove
  channel list | show | create | update | rename | move | order | delete | sync
  channel overwrite list | set | delete
  role list | show | create | update | order | delete | assign | revoke
  member list | show | nickname | kick | ban | unban | timeout
         | mute | deafen | move | disconnect | remove-picture
  ban list | add | remove
  joincode create | list | revoke
  audit tail [--follow]
  message delete | pin | unpin
  stats
  permissions                         the names the options take for permissions
  identity new | show                 make a key file; show its public key
```

- It authenticates with an identity like any client, so its power is exactly
  that identity's roles. A dedicated low-privilege identity can be used for
  automation. `--identity` names a key file (the 32-byte key, 64 hex digits,
  or a 2.0 recovery phrase) that only its owner may read; `--client-data
  <dir>` signs in as the desktop client of that data directory.
- `--server` takes a join code or its link. The key they name is the trust
  anchor: a code and a link name it by its hash
  ([13](13-profiles-access-and-hardware-keys.md) section 5.5). A server with another key
  is refused before anything is sent (`not_the_named_key` in the JSON
  output). Without it (`--server host:port`) the server must be on
  record from an earlier run with `--trust-on-first-use` (a file of known
  servers, as SSH keeps one); otherwise the six words of the key are printed
  and nothing is sent.
- A join code and the join password are read from standard input or from the
  environment (`--join-code-stdin`, `PARTIESCTL_JOIN_CODE`), so they need not
  appear in the process list. A join code names its server, so `--server`
  can be left out with it; when both are given, `--server` says where to
  connect and the two must name the same key. A code of an earlier form is
  an invalid code like any other (D-37). On a server without an owner,
  the first join code of section 2 makes the identity the owner: there is
  no `owner claim` command any more. Every administrative command takes
  `--reason`.
- `settings picture` is the picture of the server
  ([13](13-profiles-access-and-hardware-keys.md) section 3.5) as the
  Overview of the window has it. `show` says whether there is one, with
  its SHA-512, its format and its size, and waits (at most 20 seconds) for
  the server to send the bytes, so the answer is what members see; `--out`
  writes the file and never replaces one that exists. `set` takes a file
  as the window's crop makes it (256 by 256 pixels, JPEG or PNG, at most
  128 KiB) and checks it before anything is sent: another file is a
  mistake of the command line (exit 2). `set` and `remove` need
  `ManageServer`. They go through the same request as the window, which
  carries no reason: `--reason` is not recorded for them.
- `--json` output for scripts: one object per line, identifiers as strings.
  The exit code tells the failures apart: 2 bad arguments, 3 could not
  connect or not admitted, 4 server key not trusted, 5 refused by the server
  (the status and the missing permissions are printed), 6 no answer.
- On the server host, `partiesctl --local` connects over the loopback address
  using a short-lived token read from the data directory, for operators who
  have shell access but no identity that is a member with rights. It gets
  owner rights; the bar is, again, file access to the server. Section 7.1
  says how, and what the token grants.

### 7.1 `--local` and the local token

**State (2026-11-15).** Built end to end. The token travels as the join
credential `local_token` of `Authenticate` ([03](03-protocol-v2.md) section
4); `partiesctl --local` reads it from the data directory and signs in with
it, and every command works from there as with `--server`.

```
partiesctl identity new admin.key
partiesctl --local --identity admin.key status
partiesctl --local --identity admin.key role create Admin --permissions Administrator
partiesctl --local --identity admin.key role assign <role id> <own member id>
```

The last line is the usual use: the local session gives the operator's own
identity a role, and from then on the identity manages the server from
anywhere, with `--server`. A local session makes nobody the owner: on a
server without an owner, `partiesctl --identity admin.key --join-code-stdin
status`, given the first join code of section 2, does.

**The token and its file.**

| | |
|---|---|
| What | 32 bytes from the operating system's generator, made at every start of the server once it listens. The server keeps a hash of it in memory and stores nothing: after a restart the token of the run before matches nothing |
| Where | `<data_dir>/local-token.txt`, text: `address = <loopback address and port>`, `server_key = <the server's identity key>`, `token = <64 hex digits>`. It is written whole under another name and moved into place |
| Who may read it | The account the server runs as, as the database: mode `0600` on Unix; on Windows an access list of its own for that account, `SYSTEM` and `Administrators`, nothing inherited. Restricted before the token is written. **If the restriction cannot be applied, the file is not written**, the server accepts no local token, and its log says "local access is off" and why |
| When it goes | At a clean stop, first of all. After a stop that was not clean, at the next start, before anything else |
| When there is none | The server listens on no address a client on the host reaches over loopback (a loopback address, or `0.0.0.0` or `::`), or the file could not be written. The server runs without local access and says so |
| Never | Printed, logged, in the metrics, in an argument or in an environment variable. The log names the file, not its content |

**What the server does with it.** A login that presents a local token is a
local session or is refused; it is never admitted as the ordinary member its
key belongs to.

| Rule | |
|---|---|
| From loopback only | `127.0.0.0/8`, `::1`, or the first as an IPv4-mapped address. The token from any other address is refused like a wrong one |
| Compared in constant time | Two hashes; how long the answer takes says nothing about what was presented |
| A wrong one is counted | As a wrong join credential of the address it came from: the same window, limit, lockout and audit entry as a wrong join code ([04](04-connection-security.md) section 6.1), and per address only, never for everyone. A connection that uses up its three attempts on wrong tokens is a failed authentication: closed with `AUTH_FAILED`, and the address is delayed before its next attempt. A locked-out address is refused without the token being looked at. Consequence: a local user who floods wrong tokens locks `--local` out for the lockout's time; they get nothing else |
| One answer | `JOIN_REQUIRED`, whatever was wrong: the token, its length (it is exactly 32 bytes), the address, a lockout, a server without local access |

**What the token grants, exactly.**

1. The login is admitted, whatever the join policy, the minimum identity
   level, the member limit or a ban say: its key becomes a member if it is
   none, as the key of `[owner] key` does. Whoever can read the token could
   change all of those on the host. The cap on sessions still holds, with
   the one seat above it that is kept for the owner and for a local session
   ([06](06-server-design.md) section 3).
2. While that session lasts, its member stands where the owner stands: every
   permission, role limit and hierarchy rule is answered for it as for the
   owner, and its state snapshot shows every channel. It is protected as
   the owner is, too: no kick, ban, timeout, mute, deafen, move, rename,
   removal of its picture or disconnect of that member while the session
   lasts, from a moderator, from the owner or from the host's own calls
   (`PERMISSION_DENIED`). Standing where the owner stands would be worth
   little to whoever could be thrown out meanwhile.

And no more:

- It makes nobody the owner. The owner the server records stays, the
  snapshot names that owner, and a server without an owner still gets one
  only through its first join code or `[owner] key` (D-27, D-34).
- Rule H1 holds: no kick, ban, timeout, mute, deafen, move or rename of the
  recorded owner, from a local session either. (The owner's roles and
  overwrites can be changed, as the owner can change them.)
- Nothing lasts. No role is given; when the session ends, the member is what
  its roles make it, and a restart knows no local session.
- Nothing for another connection. While a member has a local session it has
  no other: its sessions that did not present the token are closed with
  `SESSION_REPLACED` when the local one begins, and a login of its key
  without the token is refused with `SESSION_LIMIT` until the local session
  has ended. A stolen identity key gains nothing from its owner's local
  session. Use a key of its own for `--local` if that is a nuisance.
  A command returns only after its session has left the server: it
  finishes its control stream and waits for the server's end of it,
  which the server writes once it has ended the session
  ([03](03-protocol-v2.md) section 10). A command of the same key
  without the token that follows is therefore not refused for the local
  one. (Until 2026-11-16 a command closed its connection and went, and
  the server ended the session when it noticed the close; a command
  right after could arrive first and be refused with `SESSION_LIMIT`.
  That is the likely cause of a failure of
  `apps/partiesctl/tests/local.rs` under load, whose message was not
  kept: many such pairs at once repeat the refusal, and a delay in the
  server's handling of a closed connection repeats it every time.) A server from before the answer costs each
  command up to a second (`LEAVE_TIMEOUT`) and leaves the old race.
- A local session is a member like any other to everyone else: the owner or
  a moderator can remove it.

Every administrative request of a local session is in the audit log under
the member it signed in as, marked as a local action (section 6). The local
login itself writes no entry: the schema has no action for it.

**What `partiesctl` does.**

| Step | |
|---|---|
| The data directory | `--server-data DIR`; otherwise `PARTIES_DATA_DIR`, the variable the server reads; otherwise the server's default (`%ProgramData%\Parties`, `/var/lib/parties`). It does not read `server.toml`: a server whose configuration file names another directory is found with `--server-data` |
| The identity | `--identity` or `--client-data`, as for every command. The identity needs no membership and no rights: it becomes a member with the local login. There is no identity made on the fly: the audit log should name a key someone keeps |
| The file | Read from the data directory and nowhere else. On Unix a file that others can read or write is not used. An address in it that is not a loopback address is refused: the token is for a connection that never leaves the host |
| The key | The key the file names is the trust anchor of the connection, as the key of a link is: the server on that address must present it, inside the TLS handshake, before anything is sent. Another key is the trust refusal, exit code 4, and the token is not sent. The file of known servers is neither read nor written |
| No other credential | `--local` takes no join code and no password; one in the environment is not used |
| The session | Does not reconnect. The token dies with the server's run and is not kept after the sign-in, so when the connection ends the session is over, with the reason another session would have retried on (`audit tail --follow` ends then). With `--client-data`, the desktop client's database gets the server as a party at its loopback address, as it does for `--server` |
| The audit log | `audit tail` tells local actions apart: a `LOCAL` column in the table, `"local": true` in JSON. The mark stays in `changes` in JSON, as the server sent it |
| Exit codes | 0 when the command was carried out; 3 when no server offers local access in the directory, when nothing answers, and when the server refused the token (`JOIN_REQUIRED`: a token of an earlier run, a server without local access, a lockout; the server does not say which); 4 for another key; 5 when the server refused the request; 1 for a file that cannot be used |

`identity new` restricts the key file it writes as the server restricts its
database (the same code): mode `0600`, or the access list above. A file that
cannot be restricted is not written.

## 8. What stays local, and why

| Setting | Why it is not editable from the client |
|---|---|
| Listen addresses and port | A mistake disconnects the administrator with no way back |
| Data directory, TLS certificate files | They are host facts, not community settings |
| Hard ceilings (`[ceilings]`) | They protect the host from its own administrators |
| Restore from backup, owner reset, binary upgrade | They need the process stopped or file access |
| Who the owner is, and removing the server | The server is self-hosted: whoever controls the host decides who owns it and whether it exists. A stolen owner session must not be able to take the server over or destroy it (D-27) |

The client shows these values read-only in the statistics section so an
administrator knows what the host is configured to do.

## 9. Safety rails

- Destructive actions (delete channel with history, delete role in use, ban)
  need explicit confirmation; the irreversible ones need the name typed.
- The server validates every setting against its ceiling and against the
  other settings. An invalid combination is refused with a message naming the
  field.
- A change that would lock out its author (removing one's own
  `ManageRoles`, denying oneself `ViewChannel`) asks for confirmation in the
  client; the server allows it, because the owner can always repair it.
- Administrative requests have their own rate class.

## 10. Delivery order

Management lands in two steps, matching "later in the client":

| Step | Phase | Content |
|---|---|---|
| A | With the server core (Phase 1) | All management requests implemented and tested; `partiesctl`; the first join code makes the owner (D-34) |
| B | Management UI (Phase 5) | The settings view in the desktop client, then iOS |

Until step B ships, operators manage with `partiesctl`. The requests and
permission checks are final from step A, so the UI is purely additive.

## 11. Backup, export and import

| Operation | How |
|---|---|
| Scheduled backup | A task of the server writes a consistent database copy (SQLite's online backup) to `backups/scheduled-<ms>.db` every `[backup] interval_hours` of `server.toml` (default 24, 0 turns it off) and keeps the newest `[backup] keep` (default 7). The schedule is a host setting, not a runtime setting: it decides what is written to the host's disk |
| Backup on demand | `parties-server backup` writes `backups/manual-<ms>.db`, also while the server runs; manual and pre-migration copies are never removed by the server |
| What a backup holds | The database and nothing else. The server's identity key is in it (D-38), so a backup cannot be separated from the key members know the server by. `backups/` is owner-only, as the database is, and as secret as the key |
| Restore | Stop the server, move `parties.db`, `-wal` and `-shm` aside, copy a backup to `parties.db`, start. The key comes back with the database. An older backup is migrated as any old database is |
| Moving a server | Stop it and copy the data directory, or at least `parties.db` (with `files/` for the attachments), to the new host; the key moves with the database. A data directory without a database is a new server with a new key, which every member needs a new join code to find. The offline commands never make a key or a database: they look for it over a read-only connection first |
| Full export | `parties-server export <dir>` locally: database copy plus the file store |
| Import from 1.4 | None: nothing of a 1.x server is imported (D-37). A 2.0 server is started new and its members join it with join codes |
| Member data request | A member can export their own messages and delete their account from the client; deletion removes the identity mapping and anonymises authored messages |
