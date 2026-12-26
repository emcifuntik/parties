# 14. Review for decisions that conflict

The owner asked on 2026-12-16 for "a full review of the app, the code and the
features for decisions that conflict", with one example: a hardware key and a
recovery phrase that cannot be used together. This is that review: two
passes, one over documents `01` to `13`, one over the code of the workspace,
both read-only, on commit `7242fad` of `feature/rust-rewrite`.

A finding here is two rules, features or statements that cannot both hold,
or that together leave a user or an operator in a dead end, lose something
of theirs without saying so, or open a hole. Style, wording and missing
polish are not findings.

How to read an entry:

- **Where** names the places, as `path:line` at the reviewed commit.
- **Checked** says who read the decisive lines: `reviewer` (the reviewing
  pass, once), `twice` (the pass and its lead), `here` (also re-read while
  this document was written).
- **Decision** is `owner` where the answer is a product or security choice
  only the owner can make; the proposal is then a recommendation. Everything
  else is decided as written and is to be built.
- **State** is `open` until the fix is merged.

Three decisions of 2026-12-16 were being built while the review ran and are
not judged here as missing: the base64url join code with a 128-bit hash of
the server's key, the encrypted picture cache, and the preview pictures of
streams. Where one of them conflicts with an older rule, it is listed.

## 1. Questions for the owner

| # | Question | Recommendation |
| --- | --- | --- |
| Q-A | What is a recovery phrase to an account that signs in with a hardware key? (C-1) | The phrase key is the root of every account. Hardware keys and passkeys are sign-in keys linked under it, on each server at first sign-in, by a statement the root signed. A linked key cannot remove the root; the root can remove a linked key, visibly and after a delay. |
| Q-B | Which join policies exist, now that a party is added by join code only? (C-9) | Two: "Join code" (single use, with a secret) and "Open" (a code without a secret that any member can copy from a running party). "Password" and "Approval" go. |
| Q-C | May a server have more than one public address? (C-13) | Yes, up to three in `[public]` and in a code, tried in order. A code grows by the length of each address. |
| Q-D | Hardware keys and passkeys are offered in onboarding, restore and Settings and nothing is behind them (C-2). Hide them until the signer is built, or build the signer next? | Hide now; build after Q-A is answered, as its own step. |

## 2. Identity and keys

### C-1. A hardware key and a recovery phrase are not one identity

- **Where:** `12-decisions.md` D-26 and Q11; `13-profiles-access-and-hardware-keys.md` §6.4; `crates/parties-server/src/world/session.rs:155-232` (any signed-in key links any key and unlinks any other but the last, with no audit entry); `session.rs:27-41` (WebAuthn keys refused); `world/roles.rs:44-46` (the role flag "requires a hardware key" refused).
- **Conflict:** document 13 wants "a YubiKey, a spare YubiKey, and a recovery phrase on paper". A hardware key has no phrase and the phrase gives another key; the only bridge is `LinkKey`, per server, while signed in there. A server joined later, or offline at that time, does not know the second key: a lost YubiKey loses the account there. And as built, whoever holds the phrase links a key of their own and unlinks the hardware key, and nobody is told: hardware key plus phrase is as strong as the phrase alone.
- **Checked:** twice. **Decision:** owner (Q-A). **State:** open.

### C-2. The window offers hardware keys and passkeys; nothing is behind them

- **Where:** `crates/parties-ui/src/model/onboarding.rs:40-68,138-160`; `live/route/mod.rs:879-901,1378-1397,1601`; `model/key_dialog.rs:125-160`; `components/settings_account.rs:460-469,495`; `crates/parties-core/src/session/link.rs:293-296`.
- **Conflict:** onboarding calls the hardware key "Strongest" and the passkey "Recommended"; both open a dialog that says "No security key found. Plug it in… then try again". "Restore" with either chosen does nothing. "Always ask for a hardware key on this device" is saved and read by nothing: sign-in uses the software key. "A new key is linked to each party the next time you connect" is not true: nothing sends `LinkKey`. "Remove" on a key routes to nothing.
- **Checked:** twice. **Decision:** owner (Q-D). **State:** open.

### C-3. `[owner] key` makes an owner of a key its owner removed, and unmakes the owner on a typing mistake

- **Where:** `crates/parties-server/src/world/admission.rs:243-248`; `world/session.rs:203-221`; `world/mod.rs:356-387`; `apps/parties-serverd/src/serve.rs:177-180`; `apps/parties-serverd/src/owner.rs:136-138`.
- **Conflict:** (a) the owner links a new key and unlinks the configured one because it leaked: whoever holds the old key signs in and is the owner, and after a restart the real owner is none. (b) Setting `[owner] key` to a key that has not signed in yet removes the current owner at the next start, and removing the line does not bring them back. (c) `owner reset` run without the same `--config` passes its guard and is undone at the next start.
- **Decision:** the configuration names the owner once: at first adoption the server records the account, and from then on the recorded owner stands until `owner reset`. Unlinking the key the configuration names is refused, with the setting named. A configured key that no account holds changes nothing and is said at start.
- **Checked:** twice. **State:** fixed.

### C-4. Restoring from a phrase accepts any twelve list words

- **Where:** `crates/parties-identity/src/phrase.rs:696-711` (here); `crates/parties-ui/src/live/driver.rs:1887-1897`; `crates/parties-store/src/identity.rs:664` (`remove_identity` has no caller).
- **Conflict:** a 2.0 phrase with two words swapped fails its checksum and is then read as a 1.x phrase: another key, stored and reported as "restored". The window takes the first reading and cannot remove or replace an identity.
- **Decision:** after parsing, the window shows the fingerprint and which kind of phrase it was read as, and asks; with two readings it asks which. Settings gets "Use another identity".
- **Checked:** here. **State:** fixed. The second reading is withdrawn by D-37: a 1.x phrase is no longer read, so a 2.0 phrase with two words swapped is refused by its checksum, except for the one swap in sixteen the checksum lets through. "Restore" therefore shows the fingerprint of the key the words make and stores it only on a second press; Settings, Keys has "Use another identity", which asks first and says what is lost.

### C-5. An identity whose secret is missing from the keystore is a dead end

- **Where:** `crates/parties-core/src/session/link.rs:288-296`; `crates/parties-ui/src/live/text.rs:119-121,183-185`; `live/view.rs:587`; `crates/parties-store/src/identity.rs:748` (`restore_secret` has no caller).
- **Conflict:** the data directory is copied to another computer, or the system credential is gone: every connect fails with "Your key could not be read from this device's keystore", "Show recovery phrase" says there is none, and no screen takes the phrase again.
- **Decision:** a missing secret opens "Enter your recovery phrase", which calls `restore_secret`; "Use another identity" (C-4) is beside it.
- **Checked:** twice. **State:** fixed. The step opens at the start when the keystore has no entry for the key on record; the phrase of another key is refused and the step says so.

### C-6. One key on every device, and no way to shut one device out

- **Where:** `12-decisions.md` D-30; `09-feature-parity.md` (device keys "Soon"); `10-migration-plan.md:204`; `world/session.rs` (unlink closes the sessions of a key).
- **Conflict:** restore puts the same key on every device, so a stolen laptop cannot be shut out without abandoning the identity everywhere.
- **Decision:** follows Q-A: with a root key and linked sign-in keys, each device has its own linked key. Until then the documents say that a lost device means a new identity.
- **Checked:** reviewer. **State:** open.

## 3. Servers, trust and the way in

### C-7. A server whose key changed cannot be reached again

- **Where:** `04-connection-security.md:165-180`; `12-decisions.md` Q17; `crates/parties-core/src/connect.rs:245-254`; `crates/parties-store/src/parties.rs:588` (`repin_party` has no caller; here); `crates/parties-ui/src/components/trust_dialog.rs:5-8,371-385`; `apps/parties-serverd/src/data_dir.rs:247-252` (a missing `identity.key` is replaced by a new one, also beside an existing database).
- **Conflict:** the operator restores a backup onto a new disk: the backup holds the database only, the server makes itself a new key without a word, and every member is locked out for good. A new join code is refused ("names another key than the one you trust"), the dialog has one button, "Disconnect", and the card cannot be removed (C-10).
- **Decision:** the server refuses to start with a database and no key file unless a flag says so, and the backup holds the key. A join code pasted on purpose whose key differs from the pinned one offers "Trust the new key" after showing both fingerprints; a plain reconnect never does. This closes Q17.
- **Checked:** here. **State:** fixed. The server's half is replaced by D-38: the key is in the database, so a backup holds it and a restore cannot lose it, and the refusal and `--new-identity` are gone. The client's half is built: a pasted join code whose key differs from the pin shows both and offers "Trust the new key"; the pin is replaced once the server proved the code's key (`ServerRef::replacing_pin`). A reconnect never offers it, and its dialog says that a new join code from the owner is the way back.

### C-8. A join code outlives the rights of whoever made it

- **Where:** `crates/parties-server/src/world/admission.rs:326-329` (here); `world/server.rs:362-376`; `world/moderation.rs:237-252,333-346`; `crates/parties-ui/src/live/route/mod.rs:690-696`.
- **Conflict:** roles are checked when a code is made and never again. A demoted admin's "Moderator" codes keep working. A kick revokes nothing, a ban only with a flag the window never sends: a banned member comes back with a code of their own and a new identity.
- **Decision:** a kick and a ban always revoke the member's unused codes. At redemption the roles the creator can no longer assign are dropped, and a code whose creator is gone is refused.
- **Checked:** here. **State:** fixed.

### C-9. Three of the four join policies cannot work

- **Where:** `crates/parties-ui/src/live/lists.rs:62-67`; `model/party_admin.rs:148-170`; `crates/parties-server/src/world/admission.rs:311-324`; `crates/parties-core/src/connect.rs:140` (`with_password` is called by `partiesctl` only; here); `crates/parties-server/src/import_v1/mapping.rs:668-680`; `03-protocol.md` §5.4 (no approve request).
- **Conflict:** "Approval" records no request and has nobody to approve it: a newcomer reads "A moderator has to let you in. Try again later." for ever. "Password": the window has no field for it; an imported 1.x server with a password can be joined by `partiesctl` only. "Open": the code without a secret is printed once at the first start and handed out by nothing else; "Copy address" in the party menu gives what the join dialog refuses.
- **Checked:** here. **Decision:** owner (Q-B). **State:** open.

### C-10. "Leave party" only forgets the party on this computer

- **Where:** `crates/parties-ui/src/live/route/mod.rs:766-777`; `live/driver.rs:2013-2046`; `crates/parties-server/src/world/admission.rs:273-276`; `components/home.rs:296-375`; `07-server-management.md:355`; `09-feature-parity.md:105`.
- **Conflict:** the text says "You will need a new join code to come back"; the member stays on the server with roles and name, and is let back in without a credential. A party that cannot be connected (banned, gone, key changed) stays on Home for ever, and an owner can never remove their card. "Delete their account" is a launch feature with no request.
- **Decision:** a `LeaveServer` request ends the membership as a kick does (messages stay). Every card on Home, connected or not, has "Remove from this device". "Export their messages" moves to "Soon".
- **Checked:** twice. **State:** fixed. `LeaveServer` ends the membership as a kick does (roles, seats, sessions and unused join codes go; messages stay; audited as `MEMBER_LEFT` with the reason of the request); the owner cannot leave. Every card on Home has "Remove from this device". "Export their messages" is "Soon" in `09`.

### C-11. The owner's join code is written to the log

- **Where:** `04-connection-security.md:403` ("Logs never contain keys, tokens, join codes"); `07-server-management.md:69-75`; `apps/parties-serverd/src/main.rs:17-25` (here).
- **Decision:** the rule of 04 stands: the code goes to the console and to `first-join-code.txt`; the log says only where it is.
- **Checked:** here. **State:** fixed.

### C-12. Parties imported from 1.x have no key to pin

- **Where:** `08-client-design.md:503-513,1885-1897`; `10-migration-plan.md:206`; `crates/parties-core/src/connect.rs` (`TrustNeeded`).
- **Decision:** an imported entry is shown as "needs a join code" and never connects unpinned.
- **Checked:** reviewer. **State:** withdrawn by D-37: nothing of 1.x is imported, so there is no imported entry.

### C-13. One public address, and no other way in

- **Where:** `07-server-management.md:49-59`; `crates/parties-server/src/world/server.rs:503-513`.
- **Conflict:** a home server reached by a public name from outside and by a private address from inside (no NAT loopback) can be joined from one side only: the owner at home cannot use their own first code. A changed address strands the codes already handed out.
- **Checked:** reviewer. **Decision:** owner (Q-C). **State:** open.

### C-14. `server.toml` is read only with `--config`

- **Where:** `apps/parties-serverd/src/cli.rs:290-299`; `serve.rs:231-235`.
- **Conflict:** every notice says "set it in server.toml"; without `--config` the configuration is empty.
- **Decision:** `server.toml` in the data directory is read by default.
- **Checked:** reviewer. **State:** fixed.

### C-15. The 1.x importer picks the wrong owner and describes a flow that is gone

- **Where:** `crates/parties-server/src/import_v1/mapping.rs:424-427,455-466`; `import_v1/mod.rs:509-529`.
- **Conflict:** the lowest-numbered Owner wins even when `root_fingerprints` names somebody else; the closing steps say "claim ownership" and "send a join link" and do not mention `[public] address`, without which no code can be made.
- **Decision:** the member matched by the root key wins; with several the importer stops and asks. The steps are rewritten around `[public] address` and the first join code.
- **Checked:** reviewer. **State:** withdrawn by D-37: the importer is removed.

## 4. Moderation and limits on the server

### C-16. "Ban members" can lock everybody out for good

- **Where:** `crates/parties-server/src/gate.rs:291-298` (here: a ban without a user needs no rank); `model.rs:373-398` (here: prefix length 0 is accepted); `world/moderation.rs:418-427`; `net/mod.rs:859`; `net/admission.rs:269-271`; `world/admission.rs:254-261`.
- **Conflict:** a moderator bans `0.0.0.0/0` and `::/0`. A banned address is dropped in the accept loop before any key is known, so the rule "the owner and the local console are never refused for a ban" is never reached. Nobody connects again, `partiesctl --local` included, and unbanning needs a connection.
- **Decision:** a range ban needs the owner's rank and a least prefix length (`/16` for IPv4, `/32` for IPv6). Address bans never apply to loopback, and the key is looked at before the address for the owner. `parties-serverd` gets an offline `ban list` and `ban remove`.
- **Checked:** here. **State:** withdrawn by D-37: there are no bans by address, and the owner cannot be banned and can lift any ban, so the offline commands went too.

### C-17. The session cap refuses the owner and the local console

- **Where:** `crates/parties-server/src/world/admission.rs:263-270`.
- **Decision:** one seat above the cap is kept for the owner and for a local session.
- **Checked:** twice. **State:** fixed.

### C-18. A local session "stands where the owner stands" and can be kicked

- **Where:** `07-server-management.md:248-254,285-286`; `crates/parties-server/src/world/moderation.rs` (`moderated()`).
- **Decision:** the member of a live local session is protected as the owner is.
- **Checked:** reviewer. **State:** fixed.

### C-19. The file quota deletes other people's oldest attachments

- **Where:** `crates/parties-server/src/world/chat.rs:608-612,890-913` (here), `546-557,962-969`; `apps/parties-serverd/src/config.rs:105`; `apps/partiesctl/src/settings.rs:143-144`.
- **Conflict:** announcing an upload trims the store to make room and persists the deletions before it may still refuse. A member with only "Attach files" announces uploads, sends nothing, and removes old files of others, with no audit entry. With the setting at 0 ("keeps them") the host ceiling of 50 GB is the quota: an imported server with 80 GB loses its oldest 30 GB after the first start.
- **Decision:** a full store refuses the upload. Only an explicit retention setting deletes, with an audit entry.
- **Checked:** here. **State:** fixed.

### C-20. `min_identity_level` is enforced and no client can meet it

- **Where:** `crates/parties-server/src/world/admission.rs:296-299`; `crates/parties-core/src/session/link.rs:368-369`.
- **Decision:** the server refuses a value above zero until a client computes and keeps a counter.
- **Checked:** twice. **State:** fixed. The rewrite of a stored value above zero at the start is withdrawn by D-37: no request stores one, and no import or earlier build is read.

### C-21. After a dropped connection a member is refused their own seat

- **Where:** `crates/parties-server/src/world/voice.rs:90-96`; `crates/parties-core/src/session/task.rs:1343-1347`.
- **Conflict:** the room limit counts sessions; the dead one lives up to 30 s, the client is back after 0.5 s, is refused once and gives up.
- **Decision:** `JoinVoice` ends the same member's older session in that room instead of counting it.
- **Checked:** twice. **State:** fixed.

### C-22. "Full" counts as a failed sign-in and shuts out the whole address

- **Where:** `crates/parties-transport/src/handshake/server.rs:309-311`; `crates/parties-server/src/net/admission.rs:345-351`; `crates/parties-core/src/reconnect.rs:291-294`.
- **Conflict:** one client waiting for a seat doubles the per-address delay each time, and everybody behind the same address sees "nothing answers".
- **Decision:** only bad signatures, bans and wrong credentials count toward the delay.
- **Checked:** twice. **State:** fixed.

### C-23. Permissions that do not mean what they say, or mean nothing

- **Where:** `05-permissions-and-roles.md:74-75,82,114`; `crates/parties-server/src/gate.rs:379`; `crates/parties-perm/src/permissions.rs:123-149`; `crates/parties-ui/src/model/permission_copy.rs:117-266`.
- **Conflict:** `CreateJoinCodes` is documented per channel and checked for the server. Seven bits (`MANAGE_EXPRESSIONS`, `APPROVE_MEMBERS`, `EMBED_LINKS`, `USE_VOICE_ACTIVITY`, `PRIORITY_SPEAKER`, `REQUEST_TO_SPEAK`, `SET_CHANNEL_STATUS`) and the AFK settings are saved, shown as changed and read by nothing: an admin denies "Use voice activity" to force push to talk and nothing changes.
- **Decision:** `CreateJoinCodes` is of the server in the catalogue. The seven bits are hidden in the editors and the AFK settings answer "unsupported" until each is built; `09` marks them "Soon". `SET_CHANNEL_STATUS` stays reserved for D-35.
- **Checked:** twice. **State:** fixed. `CreateJoinCodes` is of the server. `UseVoiceActivity` (bit 34) is removed and reserved, as nothing could enforce it; the AFK settings are removed from the protocol, the server, the window and `partiesctl`. The other six bits are hidden from the editors (`Permissions::PLANNED`) and kept in a role; `09` marks their features "Soon". `SetChannelStatus` is one of them.

### C-24. "Private channel" is public first

- **Where:** `crates/parties-ui/src/live/route/settle.rs:176-208`; `crates/parties-server/src/gate.rs:205,207`.
- **Conflict:** the channel is created, then hidden by a second request under another permission. With "Manage channels" only, or a connection lost between the two, it stays public; a creator who is no administrator hides it from themself.
- **Decision:** `CreateChannel` carries the overwrites: one transaction, one permission, the creator's own role allowed.
- **Checked:** twice. **State:** fixed. `CreateChannel` carries the overwrites; the window sends the private channel's in it.

## 5. The client

### C-25. With two parties connected the voice controls act on the wrong one

- **Where:** `crates/parties-ui/src/live/route/mod.rs:68-74` (here), `337-343`, `997-1059`; `live/route/video.rs:391-398`; `crates/parties-core/src/engine.rs:112-124`; `apps/parties-desktop/src/shell.rs:614-643,1224-1225`.
- **Conflict:** in a room of party A the user clicks party B. The voice block shows "not in a room"; mute, by button, hotkey or tray, sets B's flag while A keeps hearing the user; A's share cannot be stopped and "Leave" does nothing.
- **Decision:** the voice block, the hotkeys and the tray follow the session that has the microphone, whichever party is in front.
- **Checked:** here. **State:** fixed.

### C-26. A share ends without a word; a server mute is invisible

- **Where:** `crates/parties-core/src/session/video.rs:2368-2378`; `crates/parties-ui/src/live/text.rs:403-411`; `live/project/party.rs:364-365`; `crates/parties-core/src/voice/gating.rs:53-55`.
- **Conflict:** a moderator's move, joining voice in a second party, or a deleted room end every share as if the user had left, with no notice. A server-muted user sees the microphone "on".
- **Decision:** `LeftRoom` says who caused it; a move by somebody else and a deleted room give a notice. The voice block shows the server's mute and deafen, with the button disabled and a line that says so.
- **Checked:** twice. **State:** fixed.

### C-27. Notifications, cues and "Do not disturb"

- **Where:** `apps/parties-desktop/src/shell.rs:752-770`; `crates/parties-ui/src/model/settings.rs:341-342`; `live/route/mod.rs:854-869`.
- **Conflict:** the three switches gate the toast, not the sound their text names; the sound list never opens and the cue volume has no control. "Do not disturb" is sent once to the sessions connected at that moment, not kept, and silences nothing.
- **Decision:** the switches gate both; cues get a volume and an off; "Do not disturb" is a stored state of the client that silences both and is sent again on connect. Since 2026-12-26 a sound and its notification have a switch each ([08](08-client-design.md), section 7).
- **Checked:** twice. **State:** fixed.

### C-28. A shortcut capture never ends

- **Where:** `apps/parties-desktop/src/hotkeys.rs:596-618`; `crates/parties-ui/src/live/route/mod.rs:1346-1349`.
- **Conflict:** click a shortcut field, then elsewhere: push to talk and every toggle are dead, and the next key pressed anywhere is saved as that shortcut.
- **Decision:** a capture ends on a change of page or view, on loss of focus and after ten seconds.
- **Checked:** twice. **State:** fixed.

### C-29. A new join code is made twice

- **Where:** `crates/parties-ui/src/live/route/settle.rs:143-167`; `live/route/admin.rs:637-643`; `crates/parties-server/src/world/server.rs:378-390`.
- **Conflict:** a code is made with defaults at once; choosing a role or a lifetime makes a second and revokes the first, which may already be copied. With a cap of one code, a code with a role can never be made.
- **Decision:** role, lifetime and note are asked first; one `CreateJoinCode`.
- **Checked:** twice. **State:** fixed. The dialog and the Join codes page ask role, lifetime and note, and "Create code" sends one `CreateJoinCode`; nothing is revoked. The lifetime list follows the server's maximum.

### C-30. "Default channel" lists voice rooms and is a text channel

- **Where:** `crates/parties-ui/src/live/lists.rs:298-309`; `crates/parties-server/src/world/mod.rs:1413-1418`.
- **Decision:** the list shows text channels, and the setting reads "Where the party says who joined".
- **Checked:** twice. **State:** fixed.

### C-31. Party settings show every page and action to every member

- **Where:** `crates/parties-ui/src/components/party_settings.rs:425-427`; `live/route/settle.rs:496-505`; `live/project/party.rs:397-404`.
- **Conflict:** a member opens Bans or Audit log and reads "nothing", as if there were none. A moderator without "Ban" sees "Ban" on every card and is refused after confirming.
- **Decision:** pages and buttons follow the permission and rank the session mirrors; a refused list says "You may not see this".
- **Checked:** twice. **State:** fixed. Pages, menu rows and buttons follow the mirrored permissions and rank (no action on the owner, oneself, or an equal or higher rank); a list the party refused says "You may not see this".

### C-32. "Screen sharing defaults" changes the share that is running

- **Where:** `crates/parties-ui/src/live/route/video.rs:147-195`.
- **Conflict:** flipping "Share audio by default" during a share without sound puts the computer's sound on air.
- **Decision:** defaults apply to the next share. A live share is changed by its own controls.
- **Checked:** twice. **State:** fixed.

### C-33. The Updates card says "up to date"; there is no updater

- **Where:** `apps/parties-desktop/src/services.rs:254-265`.
- **Decision:** the card says that updates are not built into this version and shows no controls, until the updater exists. Since 2026-12-22 it exists (D-17): the card shows its real state, and a build without an updater has no card at all.
- **Checked:** twice. **State:** fixed.

### C-34. Smaller ones

Each read once by the reviewing pass; all decided as written.

- A popped-out stream closes when another party is clicked, against `live/mod.rs:289-292` (`live/view.rs:696-705`): it stays.
- The draft, the reply and attached files are dropped on a party switch (`live/view.rs:671-683`): kept per channel.
- The share dialog draws the first six sources only (`components/share_picker.rs:45,213`): the grid scrolls.
- Share settings offer 120 fps and 20 Mbit/s where the role allows 60 and 8, clamped silently (`crates/parties-perm/src/limits.rs:127-135`): choices above the limit are marked.
- A party description is cut at 240 characters by the window and 1024 by the server (`model/party_admin.rs:116`): one number, from `parties-proto`.
- The lifetime list of a code ignores the server's maximum (`live/lists.rs:45-50`).
- "Preferred codec": Automatic and AV1 are the same, and the hint is wrong (`live/route/video.rs:98-104`).
- The reason of a kick or ban is never shown to the removed member (`live/text.rs:150-160`).
- The client's own behaviour exceeds rate limits: picture fetches, ten attachments against five `BeginUpload`. Since 2026-12-23 a request the server refuses for its rate is made again (`08` section 2, "Requests the server puts off"), and the budgets are larger (`03` section 9).
- "Manage server" alone lowers limits that bind higher roles; the audit log names channels hidden from its reader; slow mode resets by deleting one's last message; `MoveMember` ignores the room limit.
- `partiesctl --identity` reads 2.0 phrases only. No longer a finding: since D-37 nothing reads 1.x phrases.
- A shortcut cannot be unset, and two actions can share a chord.
- Timeout, server deafen, and a ban with a reason or a duration have no control in the window. Moving a member has one since 2026-12-25 (`08` section 6.1, "Moving a member").

Fixed in the client: the description limit is `MAX_DESCRIPTION_CHARS` of `parties-proto` (1024); the lifetime list of a code follows the server's maximum; the reason of a kick or ban is shown to the member removed; the popped-out stream stays; the draft, the answer and the mentions are kept per channel, the attached files while the engine keeps the chat open (eight chats); the share grid lists every source and scrolls; frame rates above the limit are marked in their lists and the bitrate says the limit; a shortcut can be unset, and a chord another action has is asked about; a request over the rate is not lost. The rest is open.

## 6. The decisions of 2026-12-16 against older rules

### C-35. Previews show a screen to people who did not choose to watch

- **Where:** `08-client-design.md:383-387,416-420`; `05-permissions-and-roles.md` §3, §7.2, §7.5; `crates/parties-server/src/gate.rs:249`.
- **Conflict:** "Watching is the user's choice", and the sharer's list of viewers shows nobody while every member has a picture of the screen each minute. No permission says who "may watch".
- **Decision:** the audience of a preview is who holds `ViewChannel` and `Connect` on the channel. It is dropped when the stream ends and for a member who loses either. The share dialog and the camera menu say that a still picture is shown to the members of the room's channel.
- **Checked:** reviewer. **State:** open. The line of the share dialog and of the camera menu is built; the audience on the server is not.

### C-36. Previews and D-35 against "end-to-end encryption can be added later"

- **Where:** `03-protocol.md` §6.5; `09-feature-parity.md:57,107,146`; `06-server-design.md` §1; `12-decisions.md` D-11, D-35.
- **Conflict:** with end-to-end encryption on, the server would still get a readable still of every screen, and a plugin on the host could decode nothing. D-35 also gives a transcript at an outside service while recording waits on consent.
- **Decision:** `03` §6.5 says that with end-to-end encryption previews are encrypted with the media key, and that plugins which hear a channel run only in channels without it. D-35 is put under the gate of recording: a switch of the channel by the owner, shown to everybody who joins. Nothing of D-35 is built.
- **Checked:** reviewer. **State:** fixed in the documents (`03` section 6.5, D-35 "The gate"); nothing of D-35 is built.

### C-37. The encrypted cache undoes two promises of the cache

- **Where:** `08-client-design.md:197-268`; `13-profiles-access-and-hardware-keys.md:109-112`.
- **Conflict:** "with or without a connection" and "one file serves every party" do not hold with a key that lives in memory and a folder per server.
- **Decision:** the decision stands; both promises are struck, and the documents say that pictures appear after sign-in and are kept once per server.
- **Checked:** reviewer. **State:** fixed: `08` and `13` were rewritten with the cache, and D-36 records the two withdrawn promises.

### C-38. Who invited whom

- **Where:** `13-profiles-access-and-hardware-keys.md:200-203` ("Moderators see"); `03-protocol.md:344`; `crates/parties-server/src/world/admission.rs` (`MemberJoined`).
- **Decision:** the notice stays as built, for everybody in the default channel: it was on the screenshots the owner reviewed on 2026-12-16 and he did not object to it (an inference, not his word). Document 13 is corrected.
- **Checked:** reviewer. **State:** fixed: `13` section 5.3 says what is built.

## 7. Statements an owner's decision has overtaken

To be corrected with the fixes above; no decision is needed. **State** says
whether the place was corrected; line numbers are those after the
correction.

| Place | Says | Overtaken by | State |
| --- | --- | --- | --- |
| `05-permissions-and-roles.md:532` | "Owner, claimed with a one-time token" | D-34 | corrected |
| `07-server-management.md:361` | step A "ownership claim" | D-34 | corrected |
| `10-migration-plan.md` | "the claim flow is skipped when an owner was imported" | D-34; the line went with the import (D-37) | corrected: the line is gone |
| `13-profiles-access-and-hardware-keys.md:583,600` | "after claiming a server"; "address or link, join code, trust the server's key" | D-34 | corrected |
| `08-client-design.md` section 6.4 and the Glass frames of section 6 | an address typed by the user; the ten boxes of the join code; an unverified answer | D-34 | corrected |
| `08-client-design.md:1354` | "screens, windows and cameras in tabs" | the camera is its own stream | open |
| `README.md:151,157`; `09-feature-parity.md:26` | "join links"; "the server remembers its fingerprint" | D-34 | corrected |
| `04-connection-security.md:197` | a moved server "keeps its identity" | D-34 | corrected: it does, through a join code with the new address |
| `06-server-design.md:489`; `07-server-management.md:124` | statistics from `ListSessions` | D-30 | open |
| `06-server-design.md:333` | `join_requests` among the tables | not built (C-9) | open |
| `02-target-architecture.md:227` | the bootstrap file holds three settings | D-34 | open |
| `crates/parties-ui/src/live/mod.rs` (the module documentation) | the ownership claim; an address field | D-34 | corrected |
## 8. What the review did not cover

- No signer for hardware keys or passkeys exists and no PIN is asked anywhere, so "losing the hardware key" and "forgetting the PIN" were judged from the server's key rules and the stubs only. `apps/parties-desktop/src/keystore_file.rs` and `parties-identity/src/passkey.rs` were not read.
- Not followed hop by hop: the server handlers behind chat requests, role grants and nicknames; the "Effective for" line of the Channels page; the figures of the Overview tiles.
- Texts were checked where a control or a dialog was followed, not as a sweep of every string.
- `net/police.rs`, `net/rate.rs` and the bodies of the role and channel editors were not read.
- Not checked: admin dialogs whose subject somebody else deletes; the pop-out during a reconnect; the network side of the local token; `partiesctl`'s trust on first use.
- Nothing was run: the findings that depend on timing (C-21, C-22, the rate limits) are from reading the numbers.
