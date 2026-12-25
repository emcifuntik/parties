# Phone: the frame, the parties and a lost connection

Source: `design/parties-phone.mazok`, section "A · Tabs" — frames: A0 Your parties (`2b3fb3`), A1 Party (`n09qgd`),
A9 No room yet (`zlrzby`), A12 Connection lost (`8su0lc`); section "D · Full pictures and voice states" — frames: D10 Going in, on
another page (`okznpf`), D12 Nobody hears you, on another page (`mwb7q0`). Sets: Tab bar, Voice strip, Icon button, Wide button,
Party row, Room row, Person row, Channel row.

Brief: the root of the phone layout, what every page shares (safe area, backdrop, tabs, voice strip, stacked pages,
sheets, notices, sizes of text), and the pages Your parties, Party, No room yet and Connection lost.

The other specs build on this one: `phone-room.md`, `phone-chat.md`, `phone-people-and-you.md`, `phone-picture-viewer.md`. The rules here
hold in all of them and are not repeated there. Decision: D-43. All numbers are logical pixels. "**Not drawn**" marks what
the drawing does not show and this spec adds from the parts that are drawn.

The layout knows no operating system. It asks for the safe area, hears an event "back", and is told what the platform
can do. No name, module, text or condition mentions a system.

## Structure

New code lives in `crates/parties-ui/src/components/phone/`. State is the same `ShellState` through the same
`ShellModel` as on the desktop.

```text
phone-shell                 Stack, fill x fill; what shell.rs does first is done here too: tokens for the light,
|                           without_backdrop_blur, with_motion, with_language, the typography of the phone
+- backdrop()               fill, the existing two washes, under the system's bars too
+- one of, by swapped_as(Enter::View):
|  +- a page of the whole window, while the state asks for one      -> phone-people-and-you.md
|  +- PhoneStream           while model.stream_fullscreen()         -> phone-room.md
|  +- phone-frame           Column, fill
|     +- phone-pages        flex 1: lurq TabOutlet, one StackOutlet for each tab, no bar of lurq's
|     +- phone-bottom       Column, fill x hug, spacing 8, padding 0 12 B 12
|        +- phone-voice-strip | phone-controls | nothing
|        +- phone-tabs      fill x 60
+- phone-picture            while model.picture_viewer() is some, over the frame -> phone-picture-viewer.md
+- phone-sheets             one lurq Sheet at a time (section "Sheets")
+- phone-notices            Column, fill, top = safe area top + 8, side margin 12, spacing 8, hit_test ContentOnly
```

- **Side margins**: 12, plus the safe area of that side.
- **Top**: a page starts at the safe area's top; where that is 0, at 8. Nothing is drawn in the drawing's "Status".
- **B**, the space under the tabs: the larger of 12 and the safe area's bottom less 4 (34 gives the drawn 30).
- **Keyboard up** (`safe_area.keyboard > 0`): `phone-bottom` is not laid out; the page ends 8 above the keyboard.
- `phone-bottom` holds the strip while `me.can_leave()`, in a voice room and on the way into one, on every page except the root page of
  Room while that shows the user's own room or the one they are going into: it has the controls in the same place (`phone-room.md`). When the user talks in a room of another party, or
  the page shows no room, the strip stays: muting and leaving are always one tap away. Outside a room it holds the tabs
  alone.

### A page

```text
Column, fill
+- phone-head               Row, fill x 60, padding 0 12, spacing 12, align Center
|  +- back                  icon button 44 x 44, icon Previous, only on a page with one under it
|  +- Column                flex 1, spacing 0: title (HeadingPage), line under it (Caption); both one line, ellipsis
|  +- action                icon button 44 x 44, or nothing
+- content                  flex 1
```

The root pages Your parties and You have no back: their title is `Display`, no line under it, padding 0 20.
A page without `back` that has a line under its title (Room) has padding 0 12 0 20.

A **panel** is a Column with the reading glass, radius `RADIUS_PANEL`, in `content` with the margin 4 12 8 12.
Whatever may grow scrolls: one `ScrollVertical` a page, inside its panel when the page has a single one, else around all
of them. There is never a list that scrolls inside a page that scrolls. The bar of a page is seen only while it scrolls
and for a moment after: 3 wide, `text_faint`, 3 inside the edge and 20 clear of the ends; a sheet has none.

### Tabs

`phone-tabs`: Row, height 60, padding 4, reading glass, `RADIUS_PANEL`. Four `phone-tab-*`, each flex 1 x fill (52 high,
at least 78 wide at 360): Column centred, spacing 2, icon 20, label `Micro`. Chosen: `control_lit` with `RADIUS_MENU`,
icon and label `accent`. Others: no fill, `text_muted`.

Order: Parties, Room, Chat, You. Each has a router of its own in lurq's `Tabs`: a tab that is not shown keeps its pages
and its scroll. Chat shows a badge over its icon when a channel of the party in front has mentions: the sum, "99+" from
100, `MicroStrong` in `on_accent` on `accent`, height 16, at least 16 wide, half of its height as radius, 8 right and
4 up of the icon's corner (**not drawn**). Unread without a mention: a dot of 8 in the same place.

### Voice strip

`phone-voice-strip`: Row, fill x 60, padding 0 8 0 12, spacing 12, align Center, reading glass, `RADIUS_PANEL`.

| Part | Size | Content |
|---|---|---|
| picture | 36, round | `me.avatar`; a ring of 2 in `accent` while the user speaks (`follows_state`) |
| words | flex 1 | `me.name` `BodyStrong` `text`; under it one line `Caption`, from the table below |
| `phone-strip-mic` | 44 x 44 | icon button, `Mic` or `MicOff` |
| `phone-strip-leave` | 44 x 44 | icon button danger, `Leave` |

Drawn while `me.can_leave()`, except over its controls (above): the strip comes the moment a room was tapped, and Leave with it, at the place it
keeps once the user is in. Picture and words together are one press target (fill x 60): it opens Room.

The second line, the first that holds:

| When | Line | Colour |
|---|---|---|
| the connection is lost | `phone-trying-again` | `idle` |
| `me.going_into` (D10) | `phone-going-in`: "Going into General"; for a room of another party `phone-going-in-party`; `phone-going-in-room` when the state cannot say which | `text_muted` |
| nobody hears the user, and they did not choose that (D12) | `voice-unheard` "Nobody hears you yet" | `idle` |
| in a room | "In General" or, for a room of another party, "In General · Night Shift" | `text_muted` |

`me.place()` has the last two. It says nothing of a join yet, and somebody who changes rooms would read the old one: `going_into` comes before it.

### Stacked pages

| Tab | Root page | Pages over it |
|---|---|---|
| Parties | Your parties (A0) | Party (A1), then Members (A6); Join (A4), Check the key (A5, A13) |
| Room | Room (A2), or No room yet (A9), or Connection lost (A12) | Members (A6) |
| Chat | the list of channels | the channel (A3), then Members (A6) |
| You | You (A8) | Name and picture, Voice and audio (A15), Keys (A14), the other settings pages |

Join and Check the key take the whole window: no tabs and no strip (a voice room goes on; its strip is back with the page
before).

### Sheets

One host, `phone-sheets`, one lurq `Sheet` in it. A sheet is bound to state that already exists, never opened by a flag
beside it:

| Sheet | Open while | Detents |
|---|---|---|
| A member | `profile_card` is some | Content, at most Large; scrolls when higher |
| A message | `chat.menu` is some | Content |
| Emoji for a message | `emoji_target()` is `Reaction` | Large |
| A party of the list | `home_menu` is some | Content |
| The menu of the party in front (`phone-party-menu.md`) | `party_menu_open` | Content |
| A new join code, and the list of a choice for it | `prompt` is `JoinCode` that is not made yet; its `open_list` is some | Content, scrolls when higher |
| A join code that was made | `prompt` is `JoinCode` with its code | Content, scrolls when higher; only its button closes it |
| The recovery phrase | `key_dialog` is some | Content, at most Large |
| A question (`Prompt::Confirm`) | `prompt` is some | Content, over any other sheet |

The question replaces the sheet it came from: one sheet stands at a time, and the state of the first is kept until the
question is answered. Any sheet that takes the place of another comes up when that one is down; with less motion the two
fade through each other. The list of a choice is no sheet of its own: it is shown in the one it was opened from.

Look: `SheetStyle` with background `menu.opaque()`, `glass: None`, `corner_radius` 28 (`RADIUS_SHEET`, new), backdrop
`scrim` (its alpha is in the token: `dim` 1), grabber 40 x 4 in `text_muted`, 8 under the top edge. Content:
padding 24 16 S 16, spacing 16; S is the larger of 16 and the safe area's bottom (34, where 30 is drawn: lurq keeps every
sheet clear of the whole of it, `sheet.rs` l. 714). `max_width` 560.

A question: title `HeadingLarge` (wraps), body `Body` `text_secondary` (wraps), then wide buttons under each other,
spacing 8: first `accept` in danger where it takes something away, then "Cancel" plain.

### Your parties (A0)

```text
phone-parties               page, title "Your parties"
+- panel                    padding 8, spacing 2: one party row for each home.parties, in their order
+- panel                    padding 16, spacing 12: "Add a party" (Heading), hint (Detail, text_secondary, wraps),
                            wide button accent, icon Ticket: "Join with a code"
```

A **party row**: Column, fill, radius `RADIUS_BLOCK`; its line is a Row of 72, padding 0 12, spacing 12, align Center:
picture 48 (`RADIUS_BLOCK`, the party's picture or its sign on `tile`), a Column flex 1 (name `Heading`, one line; under it
a dot of 8 and the state `Caption`), `Next` 18 `text_muted`. A private party has `Lock` 16 `text_muted` after its
name.

The connected party has `block_lit`, padding 0 0 8 0, its picture on `tile_party`, and up to three lines of its rooms with
people: Row 32, padding 0 12, spacing 8, `Speaker` 16 `text_muted`, room name `Control`, pictures 24, at most 5, then
"+3" `Control` `text_muted`.

| `PartyLink` | Dot | Line |
|---|---|---|
| Connected | `online` | `home-members-online` |
| Reachable | `online` | `home-online-count`, or `home-party-online` without a number |
| Offline | `text_faint` | `home-last-seen`; `home-party-offline` when it was never seen |
| OtherServer | `do_not_disturb` | `home-another-key` |
| Reconnecting | `idle` | `home-reconnecting`; `phone-connecting` for a party that was not lost: the state gives both the same link, and they differ by `reconnecting.party_id`, `switcher.connected` and the number of the attempt |

### Party (A1)

Head: back, party name, "12 of 64 online" (`channels-online`), then `Members` (opens Members) and `More` (the menu,
`phone-party-menu.md`; not there when the menu would have no row). One panel, padding 8, that scrolls and is as high as
the page:

- "Voice rooms": group title `Control` `text_muted`, padding 6 10.
- Each room: a **room row**, fill x 48, padding 0 12, spacing 12: `Speaker` 20 `text_secondary`, name `Label`, number of
  people `Control` `text_muted` (nothing at 0).
- The room the user is in: the row and its people in one block, `block_lit`, `RADIUS_BLOCK`, padding 0 0 6 0; icon and
  name in `accent`. Other rooms with people show them the same way without the lit block.
- A **person row**: fill x 44 (drawn 40: a target needs 44), padding 0 12, spacing 12: picture 28, name `Label` `text_body`
  ("(you)" after one's own), sign 18 on the right: `Speaking` accent, `Sharing` accent, `MicOff` / `SpeakerOff`
  `text_muted`, nothing when listening.
- "Text channels", then **channel rows**, fill x 48, padding 0 12, spacing 12: `Hash` 20 `text_muted`, name `Label`
  (`text_secondary`, `text` when unread), at the end the badge of mentions, else a dot of 8 `accent` when unread.

### No room yet (A9)

Root page of Room while `me.room` is none, nothing is being rejoined and the user is on no way into a room (`me.going_into`). Head: "Room", under it the party's name. Then
"You are in no voice room" `HeadingLarge`, padding 28 20 0, "Tap a room to go in." `Body` `text_secondary`, padding 0 20
20. A panel, padding 4: a room row for each `voice_rooms`, its number written out ("4 people", "Nobody yet"), hairline
between rows. The panel is as high as its rows; when the page has less room, it scrolls. Who talks in a room of another
party is not told that they are in none: the two lines are left out.

### Connection lost (A12)

A panel at the top of the content, border `idle_line` in place of the panel's own, padding 16, spacing 14, align Center:
`Warning` 24 `idle`; a Column flex 1, spacing 2: "Connection lost" `Title`, sentence `Detail` `text_secondary`, wraps.
Under it the page as it was at 0.5 opacity and deaf to presses.

It shows on the pages of the party `reconnecting.party_id` names: Party, Room and the channel. Two parties may have the
same name. On the other pages the strip says it (below). The head of a page stays as it is: it leads on. On Room there is
nothing under the panel while the user is brought back to a room.

## Tokens

Colours come from `Tokens` for the chosen light; the values are Night's. The drawing's token is in brackets.

| Token | Value | Used for |
|---|---|---|
| `panel_reading` | 0B0E13 at D9 | panels, tabs, strip (`color/panel`) |
| `divider`, `hairline` | FFFFFF at 24, at 14 | borders, lines between rows (`color/line`) |
| `control` | FFFFFF14, border FFFFFF1F, radius 12 | icon buttons, plain buttons (`color/control`) |
| `control_lit`, `block_lit` | accent at 26 / 66; at 14 / 33 | chosen tab; the lit block (`accent-soft`, `accent-line`) |
| `send` | accent, radius 12 | accent button, label `on_accent` |
| `control_danger`, `danger_label` | FF5A52 at 24 / 4D; FF938D | leave, danger buttons (`danger-soft`, `-line`, `danger`) |
| `accent`, `online`, `idle`, `do_not_disturb` | 8FDCFF, 59D499, FFC533, FF5A52 | states |
| `text`, `text_body`, `text_secondary`, `text_muted` | F4F4F6, E6E6E9, CDCDD0, A8A8AD | text |
| `menu` opaque | 12171F | sheets (`color/sheet`, drawn 161D26: use the token) |
| `scrim` | 05070A99 | behind a sheet |
| `RADIUS_PANEL` / `BLOCK` / `CONTROL` / `MENU` / `CHIP` | 20 / 14 / 12 / 16 / 8 | as named; `RADIUS_MENU` is the drawing's `radius/tab` |

New in `theme/tokens.rs`: `RADIUS_SHEET` = 28, and `idle_line` = `idle` at alpha 66 (`color/idle-line`). Where the drawing's
colour differs a little from the token (its glass is 141A21), the token wins.

### Sizes of text on the phone

One table beside the desktop's in `theme/typography.rs`, chosen once at the start by `install`. Components name a role
and set no size. Families stay as they are.

| Role | Phone: size / weight / line | Desktop | What it is on the phone |
|---|---|---|---|
| `Hero` | 30 / 700 / 36 | 38 / 700 / 48 | not used |
| `Display` | 26 / 600 / 32 | 30 / 700 / 36 | title of a root page, of Join, Check the key, First start |
| `HeadingLarge` | 22 / 600 / 28 | 24 / 600 / 30 | a name in a sheet, a question, "You are in no voice room" |
| `HeadingPage` | 20 / 600 / 24 | 17 / 600 / 20 | title in the head of a page |
| `Heading`, `HeadingSmall` | 17 / 600 / 22 | 15 / 700 / 18, 14 / 600 / 17 | name of a party, title of a card |
| `Title` | 16 / 600 / 22 | 15 / 600 / 20 | title of a notice |
| `Lead`, `Body` | 16 / 400 / 22 | 15 / 400 / 20, 14 / 400 / 20 | messages, hints under a title, text in fields |
| `BodyStrong` | 15 / 600 / 20 | 14 / 600 / 18 | author of a message, a member, the strip's name |
| `Label` | 16 / 500 / 22 | 13 / 500 / 17 | rows: rooms, channels, settings, people |
| `LabelStrong` | 16 / 600 / 22 | 13 / 600 / 17 | wide buttons |
| `Detail` | 14 / 400 / 20 | 13 / 400 / 17 | explanations |
| `Control` | 14 / 500 / 20 | 12 / 500 / 16 | group titles, field labels, counts, values, tile names |
| `Caption`, `CaptionStrong` | 13 / 500 / 16, 13 / 600 / 16 | 12 / 400 / 16, 12 / 600 / 16 | the line under a title or a name, chips |
| `Micro`, `MicroStrong` | 12 / 500 / 16, 12 / 600 / 16 | 11 / 400 / 14, 11 / 600 / 14 | tabs, controls, times; badges |
| `Code`, `CodeBody` | 14 / 400 / 20, 15 / 400 / 20 | 12 / 400 / 16, 13 / 400 / 17 | short keys; recovery words |
| `CodeLarge` | 18 / 600 / 24, spacing 1 | 17 / 500 / 22, spacing 1 | the key of a party |

Two sizes of the drawing were joined to a role: 15 / 500 (a person in a room, titles of sliders) is `Label`, and the key
at 20 (A5) is 18 as in A13. The sizes do not follow the system's own text size yet (Open questions).

## States

Touch has no hover. Every press target is at least 44 x 44; where the drawn part is smaller, the target around it is not.

| Element | Default | Pressed | Focused by keyboard | Disabled |
|---|---|---|---|---|
| Icon button, wide button, tab | as above | 72 % (`pressable`, `motion::dim`) | `focus_ring` | 0.4, deaf |
| Row (party, room, person, channel) | no fill | `row_hover` fill behind the whole row | `focus_ring` | — |
| Strip mic, on | `control`, `Mic` `text` | 72 % | ring | while the connection is lost: 0.4 |
| Strip mic, muted | `control_danger`, `MicOff` `danger_icon` | 72 % | ring | muted by a moderator: 0.4, deaf |
| Party row while it connects for the first time | the line says `phone-connecting`, dot `idle` | — | ring | deaf until it answers |
| Party row while it is reached again | the line says `home-reconnecting`, dot `idle` | `row_hover` | ring | — |

| Panel | Empty | Loading | Failed |
|---|---|---|---|
| Your parties | no first panel; "No parties yet" `HeadingLarge` + hint `Body` over "Add a party" | the list comes from this device: there is no loading | the row says it; tapping tries again |
| Party | a group without rows is left out; without both: `phone-no-channels` `Body` `text_muted`, centred | connecting shows on the party's row, the page opens when it is there | Connection lost |
| No room yet | party without voice rooms: `phone-no-rooms` in place of the panel | — | Connection lost |
| Room or Chat with no party in front | `phone-no-party`, hint, plain wide button "Your parties" | — | — |

- **One and many**: one party gives a panel of one row. 40 parties, 200 rooms or 500 people in a room scroll; of a list
  over 50 rows only those in view and 256 above and below it are built (`phone/long_list.rs`). It is not lurq's
  virtualized list: that one scrolls by itself, while here one scroll goes around two panels, and it draws each row
  alone, while the lit block lies whole under its rows. The heights of all rows are known. Names never wrap.
- **Strip during a lost connection**: the second line is `phone-trying-again` in `idle`; the microphone is off (0.4),
  Leave works, or the user would be in the room again with the microphone on once the party is back.
- **Strip on the way into a room** (D10): microphone and Leave work as in a room. The microphone has its plain look: who mutes themselves now goes
  in muted. No ring around the picture. A join that fails takes the strip away and says why by the notice of the existing error.
- **Strip while nobody hears the user** (D12): only the second line and its colour change. The microphone stays as it is: its switch is not
  what is wrong, and the engine goes on asking by itself. Who is muted, deafened or held by a moderator does not read it.
- **Notices** (`toasts`): `overlay_panel` with `RADIUS_BLOCK`, fill, padding 12 14, spacing 12, icon 20 (`Check` in
  `online`, a picture of 24, `Warning` in `danger_label`), text `Detail` in `text`, wraps to 4 lines. At most one is
  drawn below 480 high, three otherwise; the newest on top. They stand over an open sheet and its scrim, too, and are
  pressed there.

## Behaviour

**What the phone keeps itself** (view state, never sent or stored): the chosen tab, the pages of each tab, the scroll of
each page, whether the keyboard is up. Everything else is `ShellState`.

**Tab and view stay in step.** Existing rules ask what the window shows: `switcher.view` and `center` decide which
stream is fetched, which pictures are loaded, when the level of the microphone is measured, whether what arrives in a chat
has been read, and what `layers()` lists. So one module (`phone/places.rs`) owns the table below, and no page sends these
commands on its own:

| The phone shows | `switcher.view` | `center` |
|---|---|---|
| Your parties | `Home` | `Lists` |
| Party, Members from it | `Party(id)` | `Lists` (a party's list must not keep a stream coming) |
| Room and its pages | `Party(id)` | `Room`; `Lists` while the user is in no room of the party |
| Channels, Members from a channel | `Party(id)` | `Lists` |
| A channel | `Party(id)` | `Chat` |
| You and its pages | `Settings`, with `settings_page` | `Lists` |

- `center` is `Chat` only while the page of the channel is in front. On every other page what arrives in the selected
  channel stays unread, and its pictures are not fetched. `ShowLists` says so; the desktop never sends it. It is sent before
  `ShowView`, and `ShowRoom` or `ShowChat` after it, so that no step passes through a view with the chat in it. Who leaves a
  room, or gets another party to the front, gets the lists and not the chat.
- `id` is `switcher.connected`, the party in front. `ShowRoom` is sent only when `center` is not `Room` yet: sent twice it
  closes the watched stream.
- It works the other way too: when `switcher.view` becomes `Party(id)` without a change of tab (a party that was tapped
  has connected, or a join went through), Parties shows that party's page. So it does when the party takes the front from
  another one while a page of that one is shown, of whichever tab, and the pages of the other party are gone from every
  tab. Only when the phone asked for it, to open the voice room the user is in, it stays on Room.
- With no party in front, Room and Chat say that none is open. The first party that connects while one of them is shown
  fills that page: the tab stays, and Parties then has the page of that party over its root.
- Every tap on a tab says the table again: the state may have moved by itself, and in step nothing is sent.

**A tap on a tab**: another tab is shown with its pages as they were. The chosen tab again: back to its root page; on its
root page: scroll to the top.

**Pages** use lurq's `StackOutlet`: a page comes in from the right over `duration::SLOW` (320) with `easing::SPRING`, the
page under it gives way by 0.3 of the width and dims by 0.1. Back is the reverse. A finger from the left edge drags the
page; let go past half of the width or faster than 500 a second it goes back. Tabs change by `Enter::Fade` (220): lurq puts
the other tab there at once, and what comes fades in.

**Sheets** use lurq's `Sheet`: up in `SLOW` with its spring; a finger drags it by any part that does not scroll, or by the
list in it once that is at its top. It goes down when dragged past half of its height or thrown, by a tap beside it, or by
back. Putting it away sends the way out of the layer (`way_out`), so state and sheet never differ. A question
(`Prompt::Confirm`) can be put away the same way: it means "Cancel".

New names in `theme::motion`: `Enter::Sheet`, `Exit::Sheet`, `Enter::StackedPage`, and `Motion::carried` and
`Motion::stacked`, the times given to `SheetStyle.duration` and `StackMotion`. With `Motion::Reduced` a sheet and a page
are a fade of 140 in place, in and out, with one exception. A page that goes back **is gone at once when only the user's
switch in this application asks for less motion**: lurq fades a page out only when the system asks
(`window.system.reduce_motion`, `stack_outlet.rs` l. 1022), a component cannot set that, and the page is moved out of the
window before an exit of its own could play. That is why there is no `Exit::StackedPage`.

**Back** is one event of the shell (the system's own way back, Escape, or a finger from the edge). In this order:

1. keyboard up: it goes away;
2. a sheet is up: what it shows is left, the open list of a choice before the sheet it is in. Under a question an open
   menu waits. Without a sheet a page of the whole window is left (`phone-people-and-you.md`), and nothing under it. Without
   that: `ShellState::layers()` has a layer that can be left. One layer for one press; a layer that
   `Stays` takes the event and stays. Layers of a page that is not in front are skipped, or back would do something
   nobody sees: `Mentions`, `ChatDrawer`, `Editing`, `Replying`, `PictureViewer` count only on the channel's page, `Stream` only on the
   root page of Room;
3. the tab has a page over its root: the top page goes;
4. another tab than Parties: Parties;
5. nothing left: the event is not taken, and the system does what it does.

**Swipes and long presses.** Long press (half a second, `Haptic::Medium`) on a party row opens its sheet: "Try again" when
not connected, "Remove from this device". On a person row it does what a tap does. No row is swiped sideways, so that the
way back from the edge stays certain. Pull to refresh is not used: state comes by itself. A press on a notice or a swipe
up sends it away; notices come by `Enter::MenuBelow` and go by `Exit::MenuBelow`: the keyframes of `Enter::Notice` have the
fixed heights of the desktop's notices, and here a notice is as high as its text.

**Haptics**: `Selection` on a change of tab, on microphone and sound; `Light` on joining and leaving a room.

**Keyboard and focus order**: head from left to right, content top down, strip, tabs. An open sheet keeps the focus in it
and gives it back. Icon buttons have their `control-*` name.

**What a screen reader is told.** lurq 0.85.0 hands nothing to the screen reader of a phone and cannot have a sentence said (looked for in its source;
`docs/architecture/18-ios-client.md` has the gap). The names are set all the same, and tests read them. The strip's words are one button, called by
the name and the second line together. Its second line is a status, to be said once when it becomes "Going into …" or "Nobody hears you yet"; the
latter is what somebody who sees no colour needs most, so it must be words, never the colour alone.

**Sizes**

| Window | What changes |
|---|---|
| 390 x 844 | as drawn |
| 360 x 640, 430 x 932 | widths follow; content scrolls; no part gets lower, smaller or larger |
| Lower than 480 (turned sideways), **not drawn** | `phone-bottom` is one Row, spacing 8, height 60: strip or controls flex 1, tabs flex 1; the head is 48. **As built**: the strip has no picture there, and in a row narrower than 600 the strip or the controls take 1.25 to the 1 of the tabs, or "Nobody hears you yet" would end in an ellipsis. The tabs stay 55 wide at 640 x 360 with 47 at the sides. Panels keep to the middle, at most 640 wide |

What gives way first, in this order: the space between parts, the pictures of a party row, the line under a title, then
names by ellipsis. Buttons, badges and signs never.

The window lets itself be turned every way except upside down. Only a watched stream has a layout of its own for it
(`phone-room.md`). **A link** that opens the application (`AppEvent::OpenUrl`) goes to `link_from_outside`, as on the
desktop; Join opens over the page the user is on, and the party is in front on Parties once it is joined.

## Commands

| What the user does | Sent |
|---|---|
| Tap a party that is connected or reachable | `ShowView(View::Party(id))`; it connects first when it has to |
| Tap a party that was lost and is reached again (`reconnecting.party_id` or `switcher.connected` names it) | `ShowView(View::Party(id))`: its page says that the connection is lost |
| Tap a party that is offline or answers with another key | `RetryParty(id)` |
| Long press on a party | `ToggleHomeMenu(id)`; in the sheet `RetryParty`, `AskForgetParty` |
| "Join with a code" | `JoinWithCode` |
| Tap a room the user is not in (A1, A9) | `JoinRoom(id)`, then the tab Room |
| Tap the room the user is in; tap the strip | the tab Room, `ShowRoom` as in the table of places |
| Tap a person in a room | `ToggleProfileCard(user)` |
| Tap a text channel (A1) | `SelectChannel(id)`, then the tab Chat with that channel; back leads to the list |
| Members | view only: the page opens |
| More | `TogglePartyMenu`; its rows are in `phone-party-menu.md` |
| Strip: microphone, leave | `ToggleMute`, `GiveUpRoom`: leaves the room, ends a join that is under way, and while the connection is lost also stops the coming back to it |
| A question: accept, cancel | `AcceptPrompt`, `CancelPrompt` |
| A notice | `DismissToast(id)` |
| Tab, page, back, sheet | view only, with the commands of the table of places and of `way_out` |

**Texts that exist**: `home-title`, `home-members-online`, `home-online-count`, `home-party-online`, `home-party-offline`,
`home-another-key`, `home-reconnecting`, `home-add-party`, `home-join-with-code`, `home-no-parties`, `home-no-parties-hint`,
`home-people`, `home-forget`, `home-private` (name of the lock), `channels-online`, `channels-voice-rooms`,
`channels-text-channels`, `common-you`, `common-cancel`, `common-back`, `common-try-again`, `control-members`, `control-chat`,
`settings-group-you`, `voice-mic`, `voice-leave`, `voice-in-room`, `voice-in-room-of-party`, `voice-unheard`.

**New texts**, in a new file `l10n/en/ui/phone.ftl`:

| Key | Text |
|---|---|
| `phone-tab-parties`, `phone-tab-room` | Parties; Room (also the head of A9) |
| `phone-add-party-hint` | Ask somebody in the party for a join code. Each code works once. |
| `phone-connecting` | Connecting |
| `phone-no-room`, `phone-no-room-hint` | You are in no voice room; Tap a room to go in. |
| `phone-room-empty` | Nobody yet |
| `phone-no-rooms` | This party has no voice rooms yet. |
| `phone-no-channels` | There is nothing here that you may see yet. |
| `phone-no-party`, `phone-no-party-hint` | No party is open; Open one of your parties first. |
| `phone-connection-lost`, `phone-trying-again` | Connection lost; Connection lost, trying again |
| `phone-coming-back-to` | Trying again. You come back to { $room } by yourself. |
| `phone-coming-back` | Trying again. There is nothing you have to do. (without `reconnecting.rejoin`) |
| `phone-going-in` | Going into { $room } |
| `phone-going-in-party` | Going into { $room } · { $party } |
| `phone-going-in-room` | Going into the room |

## Assets

No pictures. Icons of `components/icon.rs`: `Speaker`, `Chat`, `Profile` (tab You), `Members`, `Mic`, `MicOff`, `SpeakerOff`,
`Leave`, `Hash`, `Speaking`, `Sharing`, `Ticket`, `Lock`, `Warning`, `Check`, `Retry`, `Trash`.

To add from the same icon family (Phosphor, regular): `Parties` = `SQUARES_FOUR` (the tab), `Next` = `CARET_RIGHT` (the end
of a row that opens a page), `Previous` = `CARET_LEFT` (back). The existing `Back` and `ArrowRight` are arrows with a shaft
and are not what is drawn.

## Needs new lurq component

None. Used from lurq 0.85.0: `Tabs`, `TabOutlet`, `StackOutlet` with `StackMotion`, `Sheet` with `SheetProps` and
`SheetStyle`, `Ctx::safe_area`, `AppEvent`, `Haptic`, `on_long_press`, `App::emulate` with `Device::phone().with_safe_area`.
They were read in the source, not tried. To check early, and to report to lurq if it is so: lurq 0.85.0 has no `AppEvent`
for a system's own "back". It has the command `on_history_back` (a key, a swipe from the edge); the shell may have to
turn the system's event into it.

What building it showed (lurq 0.85.0; read in the source, and seen in headless tests, not on a device):

- A finger from the edge works only on a page that calls `ctx.navigation_item` (`stack_outlet.rs` l. 1250), so every page
  does, also without a bar of lurq's.
- The curve of a sheet and of a page is lurq's own spring; only its time can be set (`sheet.rs` l. 657, `stack_outlet.rs`
  l. 1112). It stands for `easing::SPRING` above.
- The dimming by 0.1 is multiplied with the opacity lurq's theme gives the shade (`stack_outlet.rs` l. 138).
- A stacked page has no ground of its own: each brings a copy of the backdrop, or the page under it would show through.
- A stack drops a page that left after the time the stack was made with (`stack_outlet.rs` l. 954): `phone/pages.rs` makes
  it anew when that time gets longer, as when the user wants motion again.
- "Back" is `on_history_back`, innermost first: each page has the handler and so has the root. "Forward" is swallowed.

## Open questions

1. **The room of another party**: answered. `RoomRef` and `Reconnecting` carry the `PartyId`, and the strip opens the room
   in its party.
2. **The menu of a party**: answered by the button "More" in the head of A1 and `phone-party-menu.md`.
3. **Leave while the connection is lost**: answered. It works, by `GiveUpRoom`, on the strip and in the room.
4. **Text size of the system**: should the sizes follow it in version one? lurq has `set_text_scale`; the drawings were
   made at 1.0 only.
5. **Sideways, apart from a stream and a picture**, was not drawn. The rule above is the smallest that works; a drawing may follow.
6. **Which room is being gone into**: answered by `SelfState::going_into`. `phone-going-in-room` is the line for a room that was taken out of the party
   on the way there.
