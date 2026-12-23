# Design

Designs are made in Mazok, one `.mazok` file per subject in `design/` in the
repository root (decided by the owner, 2026-12-23). What was designed before is
in `design.pen` in the repository root, a Pencil document, kept for reference.
This folder holds pictures that go with the design, and the specs the client is
built from.

| Folder | Contents |
|---|---|
| `specs/` | What the implementer builds from, one file per feature |
| `glass-2026-11/` | The design: Chat in the eight lights (`eight-lights.png` shows them side by side), Home, Settings and the voice block states; `pages/`: the other desktop frames; `iphone/`: the iPhone screens at 2×, with `iphone-sheet-1..4.png` as overviews; `resize/`: one settings page at smaller window sizes (see "Smaller windows") |
| `implementation-2026-11/` | Captures of the real window, built in `crates/parties-ui` from fixture data |

The pictures inside `design.pen` (avatars, party covers, attachments) are files
in the repository's `images/` folder, where Pencil writes what it generates.

**Vocabulary.** The user interface calls a server a "party" (plural
"parties"); documents about the protocol and the server keep saying "server".

## Capturing the window

```bash
cargo run -p parties-ui --example glass_shell -- --capture <file>
```

| Option | What it takes |
|---|---|
| `--view` | `home`, `settings`, `party`, `room`, `stream`, `join`, `trust`, `key-changed`, `notices`, `share`, `streams`, `stream-previews`, `welcome`, `restore`, `backup` |
| `--page`, `--party-page` | A page of Settings, a page of the settings of a party |
| `--open` | A menu or a dialog: `party-menu`, `channel-menu`, `profile`, `create-room`, `create-channel`, `rename`, `join-code`, `kick`, `crop`, `phrase`, `list`, `pick-holder`, `pick-roles`, `nickname`, `message-menu`, `pinned`, `search`, `reply`, `qr`, and `key-unlock`, `key-intro`, `key-linked`, `key-problem`, `key-touch`, `key-pin`, `key-name`, `key-no-key` |
| `--menu` | `stream`, `presence` |
| `--light`, `--size WxH` | One of the lights below, a window size |
| `--position <x>,<y>` | Keeps the window off the monitor someone is using |

The window takes the pointer like any other: keep it away while a capture
runs, or a row under it is drawn hovered. A capture in
`implementation-2026-11/` has the name of its view, page or dialog; compare it
with the frame of the same subject in `glass-2026-11/`.

## Where the window departs from the frames on purpose

- A settings card is as tall as its content.
- The frames are drawn in other typefaces: the window has Inter for titles and
  text (decision D-46).
- The dialog of a changed key has no "Trust the new key": the security design
  forbids it on the connect path (question Q17 in
  [../architecture/12-decisions.md](../architecture/12-decisions.md)).
- The role editor and the channel overrides list every permission of the
  catalogue, where the frames draw a sample; the page scrolls and the bar of
  unsaved changes stays in view.
- A row of the join codes has no copy button: the party keeps a code only
  hashed.
- "Bans" and "Audit log" are both in the navigation; "Bans" shows the bans
  alone.
- The party menu has no "Notifications" until there is something behind it,
  and no "Leave party" for the owner, who cannot leave (rule H10 of the
  permission design). The menu of a channel has "Rename" and "Channel
  settings" where the frame has "Edit channel" and "Permissions", and no
  "Mute channel".
- Kick, ban, leaving, and deleting a role or a channel ask first: the
  question, what follows from it, Cancel, and the way through in red.
- The banner of a reconnect and the notices stand in a column under the title
  bar, in the middle; a notice of a failure has the dark base of the others
  under its red border.
- The card of a member has "Ban" where the frame has "Move", and takes the
  place of the separate member menu.
- The order of roles and channels changes with arrows and menu rows, one place
  at a time, until dragging is built.
- In "Adjust your picture" the round button next to the slider puts the whole
  picture back. The "Upload states" of the frame are not drawn yet, and the
  picture of a party has no dialog.

## Map of `design.pen`

| Where on the canvas | What |
|---|---|
| x −44…2616, y 0…2684 | The earlier "Screen v3" frames, unchanged |
| x −44, y 3100 | "Current app · Nov 2026" — version 0.1, for reference; its pictures are only in the history |
| x 4200, y 0 | `Redesign/Components` — tokens in use and the reusable components |
| x 6200…, y 0 | Core pages: Voice room (the reference screen), Home, Text chat, Stream focus, Streams grid, Share picker |
| x 6200…, y 1040 | Your settings: Voice and audio, Video and sharing, Profile, Keys and devices, Hotkeys, App and notifications |
| x 6200…, y 2080 | Space settings: Overview, Roles, Members, Join codes, Audit log and bans, Channel permissions |
| x 6200…, y 3120 | Onboarding, joining with a code, verifying the space key, hardware keys, profile card with rename and presence, picture crop, dialogs and system states |
| x 6200…, y 4160 | iPhone: Spaces, Channels, Voice room, Stream, Chat, Members, Profile sheet, Join with a code, Verify space key, Hardware key, You, Keys and devices |
| x 6200…, y 5360…11180 | Design directions, round 1: one row per direction (A to E), each with Home, Chat, Settings and a style card. Frames are named `Directions/<letter> <name> · <window>` and use raw colour values, not the `r-` variables |
| x 6200…, y 11700 | Glass, second pass: the chat window in the eight lights (`Glass 2/Chat · <Light>`) |
| x 6200…, y 12860 | Glass, second pass: Home, Settings · Voice and audio, Settings · Appearance (the light picker), the voice block states |
| x 4200, y 11700 | `Glass 2/Components`: the shared title bar and voice block. Pages hold instances of them, so a change here reaches every page |
| x 6200…, y 14020 | Glass, inside a party: Voice room, Stream focus, Streams grid, Share picker, Party menu (where "Create a join code" lives), Profile card with rename and presence |
| x 6200…, y 15180 | Glass, user settings: Profile, Keys, Video and sharing, Hotkeys, App and notifications |
| x 6200…, y 16340 | Glass, party settings: Overview, Roles, Members, Join codes, Audit log and bans, Channel permissions |
| x 6200…, y 17500 | Glass, flows: Create identity, Restore and back up, Enter a join code, Verify the party key, Hardware key, Picture crop, Dialogs, menus and system states, Passkey |
| x 6200…, y 18660 | Glass, iPhone: thirteen screens (the last one is Passkey) |
| x 6200…, y 19820 | Glass, smaller windows (`Glass/Resize · …`): Settings · App and notifications at 1020 × 640 and at 720 × 450 |

## Glass lights

The chosen direction is dark floating glass panels over a soft coloured
backdrop. The colour is a user setting (Settings, Appearance): one of eight
lights. A light is a base colour, two radial washes and one accent; panels,
text and state colours are the same in every light.

| Light | Base | Wash 1 (top left) | Wash 1 at 45% | Wash 2 (bottom right) | Accent |
|---|---|---|---|---|---|
| Night (default) | `#090B0F` | `#17607F` | `#0F435C` | `#0F4A46` | `#8FDCFF` |
| Ember | `#0C0A0C` | `#7A2436` | `#5A1A2B` | `#4A2140` | `#FFB38F` |
| Smoke | `#0B0C0D` | `#444B57` | `#2E333C` | `#2C322D` | `#C8F169` |
| Ocean | `#090A10` | `#1F4596` | `#16316E` | `#123A5E` | `#A3BCFF` |
| Dusk | `#0B0A10` | `#51308A` | `#3A2266` | `#2A2460` | `#C9B0FF` |
| Rose | `#0D0A0C` | `#86245F` | `#5F1A45` | `#47205A` | `#FFA3CF` |
| Honey | `#0C0B09` | `#71501A` | `#523A12` | `#4E2C16` | `#FFD27A` |
| Moss | `#090C0A` | `#1E5E43` | `#154533` | `#3B4A1E` | `#86E8AE` |

The top-left wash has a second, darker stop at 45% of its radius, at 60%
opacity, and then fades to nothing; the bottom-right wash fades straight out.
The values in code are in `crates/parties-ui/src/theme/lights.rs`.

Labels on the accent are near-black (`#0A0A0C`). Leaving a call and errors stay
red (`#FF5A52` family) in every light; presence stays green and amber.
Typefaces: Inter for titles and text, Geist Mono for codes and fingerprints;
both are built into the client. Radii: 20 panels, 14 blocks inside a panel, 12
controls, 8 chips.

There is no floating bar at the bottom of the window. The voice state is a
block at the bottom of the left panel, so the panels run to the bottom edge.
The block is also the mini profile: your picture with the presence dot, your
name, and under it the room you are in ("In General"; your presence when you
are in no room), with the latency on the right. Clicking the picture or the
name opens the presence menu upwards (Online, Idle, Do not disturb, Change
picture). That menu is the one place on the desktop where presence is
changed: it is deliberately not a settings page, so it stays one click away.
On the iPhone the same three options are on the You tab. Who is speaking is not repeated here; the channel list and the
member list already show it. Under the profile line sits a row of three
labelled buttons (Mic, Sound, Leave) and, under it, one full-width Stream
button. Stream opens a list upwards with Screen, Camera and Music; each can be
on by itself or together, and a source that is on is marked "Live" in the list.
While anything is live the button is lit in the accent and names it ("Screen is
live", "Camera is live", "2 streams live"). `voice-block-states.png` shows the
states. On the iPhone voice room the same two rows sit above the tab bar.
"Create a join code" is in the party menu, not in the left panel.

The title bar carries the brand, the switcher, the update chip when there is
one, and the window buttons; no search field and no profile chip (the profile
is in the voice block, and on Home in the card on the right). The
switcher is Home, Settings, a divider, then the parties and "+". The view you
are on is the wide item with its label. The party you are connected to stays
lit in the accent (tinted fill and ring) on every view, including Settings, and
clicking it is how you go back: Settings has no Close button.

### Removed because the first version does not build it

Decision D-30 in [../architecture/12-decisions.md](../architecture/12-decisions.md).
These were drawn and then deleted from the Glass frames, so a frame shows what
is built:

- the "Signed-in devices" card (desktop and iPhone). Its page was called
  "Keys and devices" and is now "Keys";
- the "Global shortcuts" card on Hotkeys (shortcuts simply work in the
  background, with no setting);
- the "Message" action in the profile card, the member menu and the iPhone
  profile sheet (no direct messages);
- status text, the "Invisible" presence and "Show as idle after 10 minutes
  away": presence is Online, Idle or Do not disturb, chosen by hand.

### Where the key lives

A key has three possible homes, offered when an identity is created and
listed on the Keys page: in a passkey (recommended), on this device, on a
hardware key. The passkey is presented as the copy that cannot be lost, not as
a security feature: it is asked for once per device and never at every start.
An account can hold several keys; a new one is linked to each party as the
client connects, and the pages show that progress. `pages/flow-passkey.png`
has the dialogs (unlock, save in a passkey, linking, not supported here);
the technical design is in
[../architecture/13-profiles-access-and-hardware-keys.md](../architecture/13-profiles-access-and-hardware-keys.md)
section 7.

### Smaller windows

An exploration, not yet agreed. The desktop frames are drawn at 1440 × 900;
`resize/` shows how one settings page gives way as the window shrinks:

| Window | What changes |
|---|---|
| 1020 × 640 (half the area) | The two columns of cards become one column that scrolls. The left panel, with the profile and voice block, is unchanged |
| 720 × 450 (half of each side) | The left panel becomes a rail of icons, the page subtitle is dropped and cards get tighter padding. The voice block shrinks to your picture, Mic and Leave; clicking the picture opens the full block as a popover |

A page that scrolls runs to the bottom edge of the window and is cut by the
edge itself, with no fade (a fade into the backdrop was tried at two heights
and rejected). Only the panels keep the 12 px margin from the bottom edge;
scrolling content is never cut off above it.

At 450 px of height the rail is
exactly full (seven section icons plus the picture, Mic and Leave), so this
layout cannot go lower without scrolling the rail.

The features of the profile, access and hardware keys are specified in
[../architecture/13-profiles-access-and-hardware-keys.md](../architecture/13-profiles-access-and-hardware-keys.md);
its last section lists which frame draws each of them.
