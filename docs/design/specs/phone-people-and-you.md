# Phone: joining, keys, people and You

Source: `design/parties-phone.mazok`, section "A · Tabs" — frames: A4 Join a party (`ko8500`), A5 Check the key (`bau5t4`),
A13 The key changed (`2fpejl`), A16 First start (`jhx01p`), A6 Members (`z0nuuj`), A7 A member (`8rspo3`), A8 You (`vlrbr8`),
A14 Keys (`qls6kq`), A15 Voice and audio (`jvrdmd`); section "D · Full pictures and voice states" — frames: D8 A member who
shares music (`0eedaf`), D13 Voice and audio, with noise (`na7dg2`). Sets: Member row, Setting row, Slider, Switch, Wide button.

Brief: how somebody gets into the application and into a party, whom they meet there, and their own page with the
settings a phone has.

Built on `phone-frame.md`: page, head, tokens, sizes of text, states of buttons, sheets, back and the table of places hold
here. "**Not drawn**" marks what this spec adds, "**As built**" where the code had to differ and why. Several things in these nine frames cannot be built as drawn, because the
client works otherwise; each is marked "**Differs**" and listed under Open questions.

## Structure

### Shared parts

**A page of the whole window** (A4, A5, A13, A16): no strip, no tabs. Column, fill:

```text
+- Row 60                   back 44 x 44, padding 0 12 (not on First start, which has nothing to go back to)
+- ScrollVertical, flex 1
|  +- title                 Display, wraps, padding 0 20
|  +- hint                  Body, text_secondary, wraps, padding 8 20 12 20
|  +- panel                 margin 4 12 8 12, padding 16, spacing 12
+- foot                     Column, fill, spacing 8, padding 8 12 F 12: a line (Detail, text_muted, centred, wraps), wide buttons
```

F is the larger of 12 and the safe area's bottom plus 4 (34 gives the drawn 38). With the keyboard up the foot stays 8 over it
and its line goes.

**As built**: `phone/whole.rs` says which of these pages the state asks for, and has the one order: a picture that is adjusted, the
first start, a question about a key, a join code. What waits under another page is not seen, and "back" does nothing to it: a link
that is opened during the first start waits until it is over. A sheet is over such a page and is left before it. A page comes in with
`Enter::Page` in the place of the tabs and the strip, and what was under it, kept as it was with its scroll, is there again by
`Enter::Fade`. It is no page of a tab, so it does not follow a finger from the edge; let go of far enough, that finger leads back.

**Wide button**: fill x 52, `RADIUS_CONTROL`, label `LabelStrong` centred, an icon of 20 before it with spacing 8. Accent: `send`,
`on_accent`. Plain: `control`, `text`. Danger: `control_danger`, `danger_label`.

**Field**: a label `Control` `text_secondary`, 6 over a box fill x 52, `field`, `RADIUS_CONTROL`, padding 0 14, text `Body`.

**Setting row**: Row, fill x 52, spacing 12: icon 20 `text_secondary`, name `Label` `text` flex 1, value `Control` `text_muted` (gives way
first), `Next` 16 `text_muted`. A hairline between rows. A **switch row** has the switch at the end: 52 x 32, `RADIUS` half of it,
`switch_track` / `accent`, knob 24 `switch_knob`; a line under the name `Detail` `text_muted` makes the row grow to fit it. The
whole row is the target.

**Slider**: Row title: name `Label` flex 1, value `Control` `text_muted`; under it 44 high: track 4 `switch_track`, the part before the knob
`accent`, knob 22 `slider_thumb`. The finger may land anywhere on the 44.

### 1. Join a party (A4)

Open while `join` is some. Title "Join a party", hint `phone-join-hint`. Panel:

1. field "Join code", placeholder "Paste a join code". It takes the focus only when the page was opened by the user, not by
   a link. Under it the line of section "What the code holds" below. **As built**: the keyboard is the one for links
   (`KeyboardKind::Url`, `ContentKind::None`). lurq 0.85.0 has no word for "do not correct": its iOS side corrects and begins with
   a capital only for `Text` and `Search`, which was read in its source and not tried on a device.
2. field "Your name in this party", filled with the user's name by the state.

Foot: wide button accent "Join". **Differs**: the drawing says "Next, you check the key of the party." and "Continue". A join code
names the key of its party, the client checks it by itself, and nobody is asked: "Join" leads straight into the party. The
line is not shown.

**Differs**: "Scan a QR code" is not built: there is no function that reads one. A QR code of Parties holds a link; the camera of
the phone opens it, and the link opens this page with the code in the field.

| What the code holds (`join.holds`, `join.server`) | Line under the field, `Detail` |
|---|---|
| Nothing | none (the hint above says it) |
| Unfinished | `join-unfinished`, `text_muted` |
| Invalid | its reason, `danger_label` |
| Party | `join-leads-to`, and `join-key-line`; for a code that admits nobody `join-address-only` |
| … NotAsked | `join-nothing-sent` |
| … Looking | dot `idle`, `join-looking` |
| … Answers | dot `idle`, `join-answers` |
| … Found | a Row 48 on `card`: the party's name `BodyStrong`, `home-online-count` `Caption`; `join-needs-code` when it asks for one |
| … Unreachable | dot `do_not_disturb`, `join-unreachable` and `join-ask-for-new` |
| `join.error` | that sentence in place of all of it, `Warning` 16, `danger_label` |

**As built**: the lines without a colour above are `text_secondary`. Of a found party the count and `join-needs-code` share one line
under its name, which ends in an ellipsis when it is long. "While it connects" is a state of its own, `JoinServer::Joining`: the state
said "Looking" both for a look at the party, which holds nobody up, and for the join. Then the fields are deaf and the button
says `join-looking`; the line under the field says nothing more.

### 2. Check the key (A5)

Open while `trust.kind` is `FirstContact`. This happens when a party of the list is connected to whose key this phone has not
kept; never after a join code. Title `trust-title`, hint `phone-trust-hint`.

Panel: "Key of the party" `Control` `text_secondary`; the key in a box, fill, at least 64 high, `field`, `RADIUS_CONTROL`, padding 12 14:
`CodeLarge` `text`, centred, wraps between words (**differs**: the drawing has groups of digits; the client gives the key of a party
as six words, and the text of the state is shown as it is); then, only when `matches_link` is true, a Row spacing 8: `CheckCircle` 20 `online`,
`trust-matches-link` `Control`; then `phone-trust-remember` `Detail` `text_secondary`.

Foot: "Trust and join" accent, "Cancel" plain. The desktop's switch "Remember this key" is not here: the drawing says that it is
remembered, and `remember` is true from the start.

**As built**: for the first 600 ms after a key is on show "Trust and join" does nothing, and neither do "Trust the new key" (section 3)
and "Restore this key" (section 4), by a finger or by a keyboard. These pages come when an answer does, and the second tap of two
would agree to a key that nobody saw. It is not drawn: a button that lights up would ask for a second look every time.

**As built**: no page hears a tap for the first 400 ms after it took the place of another, where one of the two is a page of the
whole window (`phone/just_came.rs`): "Cancel" stands where "Join" of the page under it does, "Save picture" where "Continue" of the
first start does, and the foot where the tabs and the controls of a room are. The same holds when a question gives way to another
question, and a link to another link, on the same page. Nothing of it is drawn, and "back" of the system is heard at once. The keyboard
that came with the page stays: a tap in that time does not take the focus from its field.

### 3. The key changed (A13)

One page for both other kinds of `trust`; the panel has the border of `control_danger`, spacing 14, the keys as in section 2:

| | `KeyChanged` | `NewKeyInCode` |
|---|---|---|
| Comes when | the party answers with another key than the kept one | a join code names another key than the kept one |
| Title | `phone-key-changed` | `trust-new-title` |
| Hint | `phone-key-changed-hint` | `trust-new-body` |
| First key, `text` | `phone-key-known`, `known`; `trust-known-since` `Caption` | `trust-trusted-key`, `known` |
| Second key, `danger_label` | `phone-key-now`, `presented` | `trust-in-code`, `named` |
| Line in the panel | `phone-key-way-back` | `trust-new-warning` |
| Buttons | "Stay out" accent | "Stay out" accent, "Trust the new key" danger |

**Differs**: the drawing offers "Trust the new key" when the server shows another key. The client refuses that on purpose
(`docs/architecture/04-connection-security.md`, section 4): a new join code from the owner is the way back. The button stands only
where it can be done.

### 4. First start (A16)

`model.onboarding()` decides the step.

**Create** — title `phone-name-title`, padding 72 20 0 20 (24 in a window lower than 700), hint `phone-name-hint`. Panel, spacing 14:
picture 64 round, `control`, `Plus` 20, or the chosen picture; the field "Your name", 52. Foot: `phone-key-made-here`, "Continue"
accent; under it `onboarding-have-key` as a plain button (**not drawn**). The key is kept on the device (`KeyHome::Device`, the state's own
start); the other places are not offered in version one. **As built**: where the state starts with another place the phone sends
`SetKeyHome(Device)` before it makes the key. While the key is made both buttons are deaf (`CreateIdentity::making`). That it could
not be made is a notice, as on the desktop: the state has no sentence for the page.

**Backup** (**not drawn**, and the state always has it after Create) — title `backup-title`, hint `backup-only-way`. Panel: twelve words in two
columns of six, each a Row 40: number `Control` `text_muted`, 24 wide, word `CodeBody` `text`; then `Warning` 20 `idle` with `backup-anyone`
`Detail`. Foot: a check row 52 "I wrote it down", "Continue" accent, 0.4 and deaf until it is checked. No "Copy" and no "Save as file":
both need what the platform cannot do yet. **As built**: the space over the title is 24 in every window, as the words need the room. The
words are read down the first column and then down the second.

**Restore** (**not drawn**) — back leads to Create. Title `restore-title-phrase`, hint `phone-restore-hint` (`restore-line-phrase` when the key of a known
identity is missing). Panel: one field of three lines for the twelve words, `CodeBody`, no corrections by the keyboard, under it
`restore-progress`; when all are there the fingerprint `Code` with `restore-key-of-phrase` and `restore-check-fingerprint`. Foot: "Restore this key" accent.
Only the way "Recovery phrase" is offered; an identity whose key is in a passkey or a hardware key cannot be unlocked on a phone in
version one, and is not made there.

**As built**: the button is "Restore" until the words were read, and "Restore this key" once the fingerprint is there, as on the
desktop. Return has the words read and never stores a key; on words that are not all there it sends the keyboard away. An error
takes the place of `restore-progress`, with `Warning` 16 in `danger_label`. A known identity whose key is missing or in a passkey
takes its phrase in one step, for its fingerprint is known already; one in a hardware key has no phrase and no field here. The
keyboard is the one for addresses (`KeyboardKind::Email`, `ContentKind::None`), the one of those without corrections that has a space
(read in the source of lurq, not tried). The words live in one signal of the view model, which is emptied when the step is left
(`view_model/first_run.rs`), whoever leaves it.

### 5. Members (A6)

Head: back, "Members", line `phone-room-line` with the party and its number of people. Panel, padding 8, scrolls:

- search: a field 48 high, `RADIUS_BLOCK`, `Search` 18 `text_muted` before it, `Close` 44 x 44 once it holds a text;
- for each group: title and count `Control` `text_muted`, padding 6 10; its rows.

**Member row**: fill x 56, padding 0 10, spacing 12: picture 40 with the presence, a dot of 13 at the lower right with a ring of 2 in `presence_ring`
(ring in `accent` around the picture while speaking); Column flex 1: name `BodyStrong`, `status` `Caption` `text_muted`. Offline: 0.6.
At the end, when `members.hidden` is not 0: `members-show-more` as a line of text, not as a button.

**As built**: the search scrolls away with the list. Members come, leave and change their state all the time, and who is scrolled past the
search keeps the rows in view where they are; at the top somebody who arrives is seen, and a search begins at the top. A long press does
what a tap does.

### 6. A member (A7)

A sheet, detent Content (`phone-frame.md`), padding 8 16 S 16 under the grabber, spacing 16:

| Part | What | When |
|---|---|---|
| Head | Row spacing 16: picture 72, a ring of 3 `accent` while speaking; name `HeadingLarge`, under it role and `status`: "Moderator, in General" `Control` `text_secondary` | always |
| Volume | slider "Volume for you", 0 to 200 %, value `common-percent` | not oneself |
| Mute for me | wide button plain, `SpeakerOff`; while on: `control_danger`, "Muted for me", and the slider at 0.4 and deaf | not oneself |
| Music (D8) | see below | not oneself, and `hears_music_of(user)` |
| Moderation | Column on `control`, `RADIUS_BLOCK`, padding 0 16, hairlines | `actions.mute` or `actions.kick` |
| … Server mute | Row 56, `MicOff` 20, `Label`, switch | `actions.mute` |
| … Kick | Row 56, `Kick` 20, `Label`, both `danger_label` | `actions.kick` |
| Key | Row: `member-key` `Control` `text_muted`, the fingerprint `Code` `text_secondary` | `fingerprint` is not empty |

**Music volume** (`phone-member-music`, D8): the part "Slider" (Shared parts) with a button beside its track. Column, fill; the title "Music volume"
(`member-music-volume`) `Label` with its value `common-percent` `Control` `text_muted`, 20 high; under it a Row, spacing 16, align Center: the
track, flex 1 x 44, 0 to 200 %; `phone-member-music-mute`, an icon button plain 44 x 44, `Speaker` 20.

| State | What changes |
|---|---|
| music muted for the user (`MusicHeard::muted`) | the button is `SpeakerOff` on `control_danger`, `danger_icon`; the track is at 0.4 and deaf and keeps its value; the value is `text_faint` |
| the member is "Muted for me" | the music keeps its own slider and its own button: a voice and its music are two things, as on the desktop |
| the member shares music into another room, or the user is in no room of the party in front | no row: `hears_music_of` decides, the phone asks nothing of its own |
| the music ends while the sheet is up | the row goes by `Exit::Fade` and the sheet gets lower; a finger that is on the slider sets nothing any more |
| it begins | the row comes by `Enter::Fade` in its place, over the moderation: the head, the volume and the mute do not move in the sheet |

There is no line of words for the mute, unlike "Mute for me": two wide buttons with almost the same words would be mixed up. The sheet of D8, with all rows,
is 522 high at 390 and scrolls where the window is lower.

**As built**: the title is 22 high, as that of every slider of the phone: it is the line of `Label`. With it, and with the key as the sheet had it
before, the sheet with all rows is 549 high at 390. Music that begins again while its row still fades gets a row and a slider of its own, so a finger
that is still down goes on with neither.

**Differs**: "Move to another room" is not built: there is no command for it.
**As built**: role and state are one line of the list's own form, "Moderator, Online, in General". The sheet belongs to one member: another
who comes to the same place in the list never takes it over. When the connection is lost the sheet goes once, with every other layer over
the party; it can be opened again from the list, which stays, and has the moderation at 0.4 and deaf then. The haptic at 100 % is asked for
once for each time the slider comes to it; no test covers that, for the toolkit gives a test no way to see a haptic. Each sheet has a
volume of its own: a finger that is still on the slider when the sheet goes, or when the state names somebody else, sets nobody's volume any
more, and the next sheet has its knob at rest. A sheet on its way out hears nothing.

In the drawing "Key" always stands; a party of today's protocol does not tell a member's key, so the row is mostly absent.

### 7. You (A8)

Head "You" (`Display`). It scrolls:

- panel, padding 16, spacing 16: Row spacing 14 (picture 64; name `HeadingLarge` and `phone-name-and-picture` `Control` `text_muted`; `Edit` in an icon button
  44), whole row one target; then the presence: three segments of flex 1 x 44, spacing 8, `control`, `RADIUS_CONTROL`, spacing 6, dot 8 or
  `DoNotDisturb` 14, label `Control`; chosen: `control_lit`, label `text`;
- panel, padding 4 16: the setting rows.

| Row | Value | Leads to |
|---|---|---|
| `Mic` "Voice and audio" | none (**differs**, section 9) | A15 |
| `Key` "Keys" | `phone-keys-count` | A14 |
| `Bell` "Notifications" | "Mentions" when that switch is on, else "On" when one of the other two is, else "Off" | section 10; drawn once the phone can notify |
| `Palette` "Appearance" | the name of the light | section 10 |
| `Storage` "Storage" (**not drawn**) | what is in use | section 10 |
| `Info` "About" | — | section 10 |

At 360 wide "Do not disturb" wraps to two lines `Caption`; the three segments stay equal and grow to 52.

**As built**: a name of a row is never cut, its value ends in an ellipsis first.

### 8. Keys (A14)

Head: back, "Keys". Hint `phone-keys-hint` `Body`, padding 8 20 12. Panel, padding 4 16: for this phone's own key a Row of at least 64: `Fingerprint` 20,
Column: `phone-this-phone` `Label`, fingerprint `Code` `text_muted` and `phone-used-now` `Caption`. Then one row for each `keys.keys`: sign of its
kind, name, detail, and an icon button `Trash` 44.

Under it a wide button plain "Show recovery phrase" (**not drawn**): it opens the words in a sheet (as Backup, with "Close").

**Differs**: "Add a key" and the hardware key held to the phone are not built. Keys of these kinds come to the phone after the
first version (`docs/architecture/18-ios-client.md`, section 4).

**As built**: the row "This phone" is there unless the identity is in a hardware key, which is among the others. "Show recovery phrase" is
drawn only for a key that is kept on the phone (`KeyStorage::Device`): that of a passkey would need the dialogs that are not built. The sheet
with the words is there only over this page; a dialog about a key that the phone does not draw is given up as soon as the state has it, so
that "back" is never taken by something nobody sees. Any page of the whole window that comes while the words are on show (a link, a question
about a key) puts the sheet away, and the words are gone from the state: after it the user asks for them again.

### 9. Voice and audio (A15)

Head: back, "Voice and audio".

- Panel, padding 16, spacing 16: slider "Sensitivity" -60 to 0 dB, value `common-decibels`, under it the level as a bar of 4 on the same scale
  (`accent` over the threshold, `text_muted` under it; **not drawn**: without it nobody can find the right place) and
  `voice-sensitivity-hint` `Detail`; slider "Output volume", value `common-percent`.
- Panel, padding 4 16, a hairline between its rows (D13):
  - the switch row `phone-noise`: `Noise` 20 `text_secondary`, `voice-noise-suppression` `Label`, under it `voice-noise-suppression-hint` `Detail` `text_muted`, which
    wraps; the switch at the end. The row is as high as its words with 8 over and under them;
  - row `Play` "Test microphone"; while it runs `Mic` "Stop test" in `accent`, with `voice-test-headphones` under it.

**Differs**: the row "Input mode" is not built. The other mode is "Push to talk", which holds a key, and a phone has none: the row would
offer one choice. On a phone the mode is voice activity.

**As built**: without a microphone, or without the right to it, the row "Test microphone" is deaf as the slider is. "Leaving the page" is
also a page of the whole window over it (a link that was opened, a question about a key): the state is told the tab's first page until it is
gone, and the page and its level come back after it. On the way to "You" the state is told the page before the view: it remembers the page
of the settings that was open last, and with "Voice and audio" there the microphone would be opened for a moment. A window nobody sees ends
both too, where its host says so: a phone application has to call `LiveCore::set_shown(false)` when it goes to the background and
`set_shown(true)` when it comes back.

**Noise suppression** has its switch on the phone as on the desktop (D-47): it is done by Parties itself, not by the phone, and it can cut whispers and
music. It shows `voice.noise_suppression`, acts at once, also during a running test, so that the difference can be heard, and stays alive without a microphone: it is
a setting. The switches for echo and gain are not on the phone: the phone does both by itself. Neither is the choice of devices.

### 10. The other pages (**not drawn**, made of the parts above)

| Page | What is on it | `settings_page` |
|---|---|---|
| Name and picture | picture 96 with "Change picture" and "Remove"; field "Display name"; `profile-picture-hint` | `Profile` |
| Notifications | switch rows Mentions, Someone joins your room, A stream started, all three off in a new client; under them `phone-notify-hint`; while Do not disturb is on, `app-notifications-do-not-disturb` over them | `AppAndNotifications` |
| Appearance | the eight lights as circles of 44, four in a row, the chosen one ringed, its name under them; switch rows "Reduce transparency", "Reduce motion", "Show images in chat" | `Appearance` |
| Storage | "In use" with its value, button "Clear" plain | `Storage` |
| About | "Version", "Build", and the language once there is more than one | none: view state |

**As built**: Appearance and Storage are over two panels each, the lights and what is in use in the first. About and the first page of the tab
are told to the state as `Profile`: neither needs anything of it. What needs a file from the device ("Change picture", "Choose another", the
picture of First start, attaching in the chat) is drawn only where the platform can choose one (`ShellModel::picks_files`), and
"Notifications" only where it shows them (`ShellModel::notifies`). A picture can be removed without either. The name and the picture
typed on First start are there again after "I already have a key" and back.

**Notifications** has what a phone can do, of the two cards of the desktop (`notification-settings.md`). A phone plays none of the interface
sounds, so there is no switch of a sound, no list of sounds and no "Sound volume". It shares nothing, so there is no "Your own stream lags".
The names of the three are those of the desktop: `app-event-mentions`, `app-notice-room`, `app-event-streams`; a screen reader says
`app-switch-of-notification`.

Not on the phone: Hotkeys, Video and sharing (until the phone sends its camera), start with the system, minimised, tray, the overlay,
the logs folder, and everything about updates: an application store does that.

**Adjusting a picture** (`crop`): a page of the whole window: the picture in a square of the width less 24, round mask, moved by one finger
and made larger by two; slider "Zoom"; foot "Save picture" accent, "Choose another" plain. **As built**: in a low window the square is
smaller, down to 200, so that the slider is in the window with it: a finger on the picture moves the picture and scrolls nothing.

## Tokens

From `phone-frame.md`, and `field` (FFFFFF0F / 1A), `card`, `switch_track` (FFFFFF29), `switch_knob`, `slider_thumb`, `presence_ring`
(the drawing's 12171D), `tile_party`. No new ones.

## States

| Element | Default | Pressed | Focused | Disabled |
|---|---|---|---|---|
| Field | border of `field`, placeholder `text_muted` | — | border `accent`, caret `accent`; also by touch | 0.4 while "Looking" after Join |
| Setting, member, switch row | no fill | `row_hover` | `focus_ring` | 0.4, deaf |
| Switch, segment | off / on | 72 % | ring | 0.4 |
| Slider | — | knob 26 (`motion::state_fill`) | ring around the knob | 0.4, deaf |
| Join | needs a whole code: 0.4 and deaf before | 72 % | ring | while it connects: `join-looking` as its label |

| Page | Empty | Loading | Failed |
|---|---|---|---|
| Join | nothing typed | "Looking for the party…" | the sentence of the state; the fields keep their text |
| Members | the search finds nobody: `prompt-no-such-name` `Body` `text_muted`, centred | the list is there with the party | Connection lost: the list stays, rows open, moderation 0.4 |
| Keys | only this phone | — | the notice of the existing error |
| Voice and audio | no microphone: `voice-no-microphone`; not allowed: `voice-microphone-not-allowed` in `danger_label` over the slider, which is deaf | — | — |
| First start | no name: "Continue" is 0.4 and deaf | making the key: "Continue" deaf | the sentence of the state in `danger_label` over the button |

One member, many: a party of 5000 members scrolls in a virtualized list with its group titles. Long names end in an ellipsis; a key
never does, it wraps. A sheet higher than the window scrolls in itself.

## Behaviour

- **Join** opens over the page the user is on, as a page, and closes by back (`CancelJoin`). When the join goes through, the state
  shows the party: Parties has Your parties and the party under each other, and the page of Join is gone. **As built**: that is so from
  every tab, but only for a join that was sent here and not given up since. Back and a second link give it
  up: whatever its answer says is dropped, and never taken for the answer of the next join. A party that lets the user in all
  the same is not left again: the session stays, and the party stands connected in Your parties, where it can be opened or left. The
  phone stays on its page and says nothing. A question about the key of another party may come over Join while it connects; neither
  answer to it is one about the join, which goes on. It may also end meanwhile: the question stays, and once nothing is asked the
  party that was joined is shown, or the page of Join with its error. A join that ended because the key of its party changed says so in
  place of the other question and shows no party.
- **Return** on the join code goes to the name; on the name it joins; on "Your name" it continues; on "Display name" it saves
  and puts the keyboard away. Leaving that field saves too.
- **Paste**: a long press in a field brings the system's own menu.
- **Check the key** has no default: Return does nothing, and back means Cancel. A tap beside does not exist, it is a page.
  **As built**: a press trusts the key that was on show when it was made. When another question has taken its place by then, the press
  does nothing and the new question stays.
- **First start**: back on Create leaves the application to the system; on Backup it does nothing; on Restore it leads to Create.
  **As built**: "I wrote it down" stands where "Continue" of Create was: the second tap of two ticks nothing (section 2).
- **The sheet of a member** follows the state: when the member leaves the party it goes down. Its slider acts at once, each
  step of 1 %, with `Haptic::Selection` at 100 %. Dragging the slider does not drag the sheet.
- **Kick** asks first: the question of the state is a sheet in its place.
- **Presence** acts at once.
- **A swipe on a member's row** does nothing; a long press does what a tap does.
- **The second tap of two** does nothing, on a page that opened over the one with its row and on a sheet as on a page of the whole window:
  what has just come hears no tap for 400 ms. **As built** (`phone/just_came.rs`): a sheet that takes the place of another counts from the
  moment it is brought up, and what is under it hears nothing while it waits. A page that a sheet was put away from counts as one that has
  just come: the second tap on "Cancel" or "Close" must not press a row. A finger that landed in that time presses nothing when it lifts
  later. A scroll or a swipe goes through on a page, with three exceptions that the toolkit makes. While it carries a page or a sheet it
  gives the window to nobody, so with motion a page is scrolled once it stands, about 370 ms after the tap; with less motion at once. A
  page whose text field has the focus stays covered, for making it deaf would take the focus and the keyboard from the field; so does one
  that was reached by a key. A sheet stays covered too: it is a layer of the toolkit's own.
- **Motion**: pages and sheets as in `phone-frame.md`; First start changes its step by `Enter::Page`; a line under the join code by `Enter::Fade`.
  **As built**: a line that goes does so at once.
- **Focus order**: back, fields, buttons from top to bottom; in the sheet: slider, mute, the slider of the music, its mute, moderation. On Voice and audio:
  back, sensitivity, output volume, noise suppression, test.
- **The slider of the music** behaves as the one over it: each step of 1 % is heard at once, `Haptic::Selection` at 100 %, and dragging it does not
  drag the sheet. Muting has `Haptic::Selection`.
- **What a screen reader is told** (names are set, nothing is heard yet: `phone-frame.md`): the slider of the music is called `control-music-volume` and
  says its percent; its button is a switch called `control-mute-music`, on while muted; noise suppression is one switch called by its name, with
  its hint after it.
- **Sizes**: at 360 x 640 with the keyboard up, Join shows the field that is written in and the button; the rest scrolls. Sideways the whole
  window pages are a column of at most 480 in the middle, and the foot scrolls with the content when less than 200 are left over it.
  What gives way first: the top padding of First start, the line in the foot, then the content scrolls.

## Commands

| What the user does | Sent |
|---|---|
| Write the code, the name | the signals `join_code_dialog_signal()`, `join_name_signal()` |
| Join; back | `ContinueJoin`; `CancelJoin` |
| Trust and join, Trust the new key | `TrustParty(key)`: the six words, or the hash of the code, as the page shows them |
| Cancel, Stay out, back | `CancelTrust` |
| First start: picture, continue | `ChangePicture`, `CreateIdentity`; the name is `onboarding_name_signal()` |
| … I wrote it down, continue | `SetPhraseWritten(bool)`, `FinishBackup` |
| … I already have a key, restore, back | `ShowRestore`, `SetRestoreMethod(RestoreMethod::Phrase)`, `RestoreIdentity`, `BackToCreate` |
| Search members | `member_search_signal()` |
| A member; put the sheet away | `ToggleProfileCard(user)`; `CloseMenus` |
| Volume for you; mute for me | `card_volume_signal()`; `SetMutedForMe(bool)` |
| Music volume; mute the music | `music_volume_signal(user)` with `SetMusicVolume(user, percent)`; `SetMusicMuted(user, bool)` |
| Server mute; kick | `Admin(SetServerMute(user, bool))`; `Admin(KickMember(user))`, then `AcceptPrompt` or `CancelPrompt` |
| **Move to another room** | **no command exists** |
| **Scan a QR code** | **no command exists** |
| Presence | `SetPresence(presence)` |
| A row of You | `ShowSettingsPage(page)`, before `ShowView(Settings)` where the view changes too; the page itself is view state |
| Name, picture | `CommitDisplayName`, `ChangePicture`, `RemovePicture`; `SaveCrop`, `CancelCrop`, `ChooseAnotherPicture` |
| Keys | `ShowRecoveryPhrase`, `KeyDialogCancel`, `RemoveKey(id)` (asks first) |
| Voice | `sensitivity_signal()`, `output_volume_signal()`, `SetNoiseSuppression(bool)`, `TestMicrophone` |
| Notifications | `SetAppSwitch(switch, bool)` with `NoticeMentions`, `NoticeRoom`, `NoticeStreams` |
| Appearance | `SetLight(id)`, `SetBackdropBlur(bool)`, `SetReduceMotion(bool)`, `SetShowChatImages(bool)` |
| Storage | `ClearPictureCache` |

The level of the microphone is measured only while `switcher.view` is `Settings` and `settings_page` is `VoiceAndAudio`, and the size of the
cache only on `Storage`: that is why You sends both (`phone-frame.md`, places). Leaving the page ends a running test.

**State shown**: `join`, `trust`, `onboarding`, `members`, `profile_card`, `music_heard(user)`, `me`, `profile`, `home.identity`, `keys`, `voice`, `app`, `storage`, `crop`, `key_dialog`, `prompt`.

**Texts that exist**: all `join-*`, `trust-*`, `backup-*`, `restore-*`, `member-*`, `voice-*`, `app-*`, `settings-*`, `storage-*`, `crop-*` keys named above; `presence-*`,
`profile-change-picture`, `profile-display-name`, `profile-picture-hint`, `profile-name-placeholder`, `common-cancel`, `common-continue`, `common-remove`, `common-close`,
`members-search`, `control-members`, `prompt-no-such-name`, `kick-title`, `kick-body`, `kick-accept`, `keys-show-phrase`, `settings-page-*`, `light-*`, `control-zoom`, `control-music-volume`, `control-mute-music`.
Texts with "computer", "Windows Hello" or "Esc" in them are not used on the phone.

**New texts** in `l10n/en/ui/phone.ftl`:

| Key | Text |
|---|---|
| `phone-join-hint` | Paste the join code or the link you were sent. It carries the address too. |
| `phone-trust-hint` | This phone has not been in this party yet. Compare the key with the one a member shows you. |
| `phone-trust-key` | Key of the party |
| `phone-trust-remember` | Parties remembers this key. If the party ever shows another one, you are warned before anything is sent. |
| `phone-key-changed` | { $party } has another key |
| `phone-key-changed-hint` | You are not connected and nothing was sent. Ask the owner whether they moved the party. |
| `phone-key-known`, `phone-key-now` | The key you trusted; The key it shows now |
| `phone-key-way-back` | If the key is meant to be new, the owner can give you a new join code. It brings you back. |
| `phone-stay-out` | Stay out |
| `phone-name-title` | What do your friends call you? |
| `phone-name-hint` | Others see this name and picture. You can change both later. |
| `phone-key-made-here` | A key for you is made on this phone and stays on it. |
| `phone-restore-hint` | Type the twelve words you wrote down, in their order. |
| `phone-name-and-picture` | Name and picture |
| `phone-notifications`, `phone-about` | Notifications; About |
| `phone-on`, `phone-off` | On; Off |
| `phone-keys-count` | 1 key / { $count } keys |
| `phone-keys-hint` | A key is how a party knows that it is you. There is no password and no account. |
| `phone-this-phone`, `phone-used-now` | This phone; Used now |
| `phone-notify-hint` | Notices come while you are in a voice room. |
| `phone-version` | Version |
| `phone-pictures-not-kept`, `phone-clear-search` | Pictures are not kept on this phone.; Clear the search (as built) |

## Assets

Icons that exist: `Ticket`, `CheckCircle`, `Warning`, `Search`, `Close`, `SpeakerOff`, `MicOff`, `Kick`, `Edit`, `DoNotDisturb`, `Mic`, `Key`, `Bell`, `Palette`, `Storage`, `Info`,
`Fingerprint`, `Trash`, `Play`, `Plus`, `Check`. `Speaker`. `Next` and `Previous` from `phone-frame.md`. To add from the same
family (Phosphor, regular): `Noise` = `WAVEFORM_SLASH`. No pictures.

## Needs new lurq component

None. The system's own choice of a photo is in lurq 0.85.0 (read, not tried). A reader of QR codes would need the camera and is not part of this.

## Open questions

1. **Check the key (A5)** never follows a join code: the code itself carries the key. Is the page wanted only for the rare case that
   is left, as written here, or should a first join show the key once, for information? The second needs a new state.
2. **The key changed (A13)**: written without "Trust the new key" where the client refuses it. The drawing should lose the button for that
   case; to be confirmed.
3. **Move to another room**: needs a command, and a permission that the party checks. Left out of version one.
4. **Scan a QR code**: left out; the camera of the phone does it by the link. Its own reader could come with the camera.
5. **Ban** exists as a command (`Admin(BanMember)`) and is not in the drawing. Left out.
6. **Recovery phrase**: the drawing of First start has neither the twelve words nor the way back in for somebody who has a key. The
   steps here use the desktop's texts and no drawing. Should the phone ask for them at the first start, or later from Keys?
   The state always asks at the first start.
7. **"Use another identity"** and the names in each party (`EditPartyName`) are not on the phone in version one.
8. **Reporting and blocking**: see `phone-chat.md`.
