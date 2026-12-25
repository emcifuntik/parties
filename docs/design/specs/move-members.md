# Moving a member to another voice room

Source: `design/move-members.mazok`, section "Move members", frames:

| Frame | Node id |
|---|---|
| Held over an empty room / 1440 (from the rooms on the left) | `hcef1a` |
| Held from the members panel / 1020 (over the user's own room) | `neifiu` |
| The rooms, step by step | `c5j5b8` |
| Parts and states | `87ft4c` |
| Move from the card / 1440 | `w4pyvh` |
| Move from the card / 1020 | `b3i8k5` |

Components: sets "Rooms", "Room row", "Room member", "Panel member", "Held member", "Card button", "Room choice", "Notice".
What is called "Behind / ..." is the window as it is, in outline, and no design of it.

Brief: whoever may move members drags one onto another voice room, or picks the room in the member's card. The left button
does nothing else in the members panel.

One rule carries the whole picture: **while a member is held, an outline means "let go here"**. What takes them has one, what
does not is dim and has none, and the room under the pointer lights up and says "Move here".

## Structure

Sizes are logical pixels. No row changes its height or its place while a member is held: the target under the pointer must
not run away from it.

### A row under a room, left panel (`room-{room}-member-{user}`, `own-room-row`)

As it is: 28 high in its slot, padding 32 at the left. New is the grip, only on a row that can be held:

```text
row                         as today
+- grip                     Icon::Drag 14, text_muted, absolute(11, 7), pointer_events_none
+- avatar 20 / name / marks as today
```

It lies in the empty indent before the avatar and takes no room.

### A row of the members panel (`member-{user}`)

As it is: 44 high in a slot of 46, padding 8, spacing 10. New is the grip at its right end, `Icon::Drag` 14 in `text_muted`,
after the column of words, which keeps `flex 1`. Its 14 px are always kept on a row that can be held, so the name does not
jump when the grip appears.

### The block of a room (`room-{room}` with its members)

```text
room block                  Column, width FILL, radius RADIUS_BLOCK      new for the rooms the user is not in: the surface
+- room row                 32 high, as today
|  +- icon 16 / name (Label, flex 1) / count (Control)  or  the word (CaptionStrong or Caption)
+- member rows              as today
```

Today only the user's own room has a block with a surface. While a member is held every room gets one, behind its rows and
without padding of its own: an empty room is then a block of 248 by 32. The surface is drawn inside the edges of the block.

### What follows the pointer (`held-member`)

One layer in the shell, above the panels, the card and the notices, `pointer_events_none`:

```text
held-member                 Column, width by its content, at most 240, overlay_panel with RADIUS_CONTROL, no shadow
+- who                      Row, height 32, padding 6 left and 12 right, spacing 8
|  +- avatar 20, without presence
|  +- name                  Label, text, one line, ellipsis
+- why                      Row, height 22 with 6 under it, only over something that refuses
   +- Icon::Ban 14          text_secondary, centred under the avatar
   +- reason                Caption, text_secondary, one line
```

- 32 high, and 54 with a reason.
- Its top left corner is 10 to the right of and 16 below the tip of the pointer: the name of the room pointed at stays free.
- It stays 8 inside the window. At the right edge it goes to the left of the pointer, at the bottom above it.

### The card of a member (`profile-card`)

The moderation group gets one line. What the user may not do leaves no hole, as today.

```text
Server mute                 full width, 36                                 as today
Move to another room        full width, 36, id profile-card-move           new
Kick | Ban                  halves, 36                                     as today
```

- The new button is `action()` of the card: `control`, `Icon::ArrowRight` 14, Label. `Icon::CaretDown` 12 in `text_muted` lies
  12 from its right edge, absolute, so the words stay in the middle.
- Height of the card: 439, and 508 with the music. The most it may have at 1020 by 640 is 576.
- `MemberActions` gets `moves`, and `moderates()` counts it: whoever may only move members sees the group with this one line.

**The list** is `ListLayer` with a new `ListField`: `menu` glass, padding 6, rows of 32, 8 rows and then it scrolls, 4 under
the button. Two differences:

- It is exactly as wide as the button (278). A long name gets an ellipsis. Today a list grows with its longest choice, which
  here would run out of the window.
- No choice is in use, so no row has the mark and none keeps room for it.

Under the button there is often no place (`b3i8k5`): the popup then flips above it, as it does today.

## Tokens

| In the design | In the client | Value (light Night) |
|---|---|---|
| `color/block`, `color/block_line` | `block` | `#FFFFFF0A`, `#FFFFFF1A` |
| `color/block_lit`, `color/block_lit_line` | `block_lit` | accent at 8% and 20% |
| `color/control_lit`, `color/control_lit_line` | `control_lit` (with `RADIUS_BLOCK` on a block) | accent at 15% and 40% |
| `color/control`, `color/control_line` | `control` | `#FFFFFF14`, `#FFFFFF1F` |
| `color/control_hover` | `control_hover.fill` | `#FFFFFF1F` |
| `color/row_hover` | `row_hover.fill` | `#FFFFFF0D` |
| `color/overlay_panel`, `color/overlay_line` | `overlay_panel` | `#0B0E13EB`, `#FFFFFF1F` |
| `color/menu` | `menu` | the glass of every menu |
| `color/accent`, `color/accent_text` | the same | `#8FDCFF`, `#A9E4FF` |
| `color/text`, `text_secondary`, `text_muted` | the same | `#F4F4F6`, `#CDCDD0`, `#A8A8AD` |
| `color/control_danger_line`, `danger_label`, `danger_icon` | `control_danger.border`, the same | `#FF5A524D`, `#FF938D`, `#FF7A73` |
| `shadow/focus` | `ringed` (`focus_ring`) | as everywhere |
| `radius/control`, `block`, `menu`, `chip` | `RADIUS_*` | 12, 14, 16, 8 |
| opacity 0.45 | the opacity of what is off | 0.45 |

No new token. `color/ground`, `color/panel*`, `color/field*`, `color/wash_*`, `color/base` and the slider are only in the drawing.
Text roles: Label, Control, Caption, CaptionStrong, Detail, Body (rows of the list).

## States

### A row that can be held

| State | Left panel | Members panel |
|---|---|---|
| Default | as today | as today |
| Hover | `row_hover` and the grip | `row_hover` and the grip |
| Pointer | as today: a hand, on one's own row the arrow | **the arrow** |
| Pressed | as today | **no change**: no dim, no fill |
| Focused (keyboard) | as today, without the grip | as today, without the grip |
| Held | fill `control`, all it holds at 0.45 (in their own room, which is dimmed as a whole, once: as light as the rows beside it), no grip | the same, always at 0.45 |
| Let go, not answered yet | stays as held; cannot be held again | the same |

- A member is held once: their rows in **both** panels look held.
- A row of the members panel that cannot be held has `row_hover` under the pointer and nothing else: there the right button works.
  The grip is the one sign that a row can be held.
- No open or closed hand. On Windows the window library shows the four-way arrow for them, which means "move this window",
  and the toolkit keeps the pointer of the press for the whole drag.
- On a phone there is no grip and nothing is held; a tap opens the card.

### Rooms and channels while a member is held

| What | Looks like | Words at the end of the row |
|---|---|---|
| A room that takes them | `block`; the user's own room keeps `block_lit` | the count, as today |
| The same, under the pointer | `control_lit`, icon in `accent`, name in `text` | "Move here", CaptionStrong, `accent_text` |
| The same, one's own row is held | the same | "Join" |
| The room they are in | the block at 0.45, no new outline | the count |
| A room that refuses | the block at 0.45, no outline | the count |
| The text channels, with their header | the group at 0.45 | as today |

The header "Voice rooms", the voice block, the middle and the members panel do not change.

The whole block is one target: the room row, the rows of its people and the 2 px between them.

### Over what does not take them

What follows the pointer gets its second line; nothing lights up, and nothing turns red.

| Over | Reason |
|---|---|
| The room they are in | Already in this room |
| A room the member may not enter | They cannot enter this room |
| A room the user may not enter | You cannot enter this room |
| A full room, one's own row, without "Bypass user limit" | This room is full |
| A text channel | Not a voice room |
| Anything else | no reason, only the name |

If several apply, the first in this table counts. A **full room takes a member somebody else moves**: the server does not
count the limit for a move. It counts for one's own row, which joins like a click.

If the client cannot tell whether the member may enter, the room counts as one that takes them, and the party decides.

### The button in the card

| State | Looks like |
|---|---|
| Default, hover, pressed, focused | as "Server mute" |
| The list is open | as hover |
| On its way | at 0.45, "Moving to { room }", no caret, takes no press |
| Not there | nobody to move: the member is in no voice room, the user may not move them, no room would take them, or it is one's own card |

### The list of rooms

| State | What it shows |
|---|---|
| One room | one row |
| Many | 8 rows, then it scrolls |
| Full | rooms that are full are in it, for the reason above |
| None | does not exist: the button is not there |

The rooms stand in the order of the left panel. Neither the room they are in nor one that refuses is in the list, so no row is
ever off. (In the drawing it has more rooms than the panel behind it, to show it scroll.)

## Behaviour

### Pointer

- **Members panel, desktop**: the left button does nothing but hold. The right button opens the card, as today. The whole row
  can be held, not only the grip.
- **Rows under the rooms**: a left click still opens the card; on one's own row a double click still renames.
- **It begins** when the pointer is more than 4 px away from where it was pressed. That is the number up to which the toolkit still
  counts a release as a click, so nothing is ever both or neither.
- **Who can be held** in one sentence: a member in a voice room whom the user may move out of it (`MoveMembers` there, and the
  rank), and always one's own row under a room and in the members panel.
- **It ends with a move** when the button is let go over a room that takes them. The rule that lights a room up and the rule
  that takes the drop are the same one: what is lit when the button goes up is where they go.
- **It ends with nothing**: let go anywhere else, Escape, the right button, the window loses the focus, the member leaves the room or
  the party, the room under the pointer disappears (then nothing is under it), the connection is lost. Escape and the right button do
  nothing else in that case: no menu opens and no card closes.
- Letting go over a room that refuses because of who may enter, or because it is full, also says so in a notice: whoever let
  go there meant it. Over the room they are in, a text channel or nothing there is no notice.

### The list of rooms scrolls by itself

Within 24 px of the upper and lower edge of the visible list, as the toolkit does it, faster nearer the edge. It must also
work when the member is held from the members panel. What is under the pointer is worked out again on every step, for the
rooms move under a pointer that stands still. A room is a target only where it is visible: not under the header, not under the
voice block.

### On its way

1. Let go: what follows the pointer fades out, all rooms go back to what they were.
2. The row stays where it is, looking held. The room they go to keeps `block` as its outline.
3. After 300 ms without an answer that room says "Moving" (Caption, `text_muted`) in place of its count. Before that nothing is
   said: most moves are faster, and a word that flashes only disturbs.
4. **Moved**: the row leaves the old room and enters the new one as any member who changes the room. No notice: one sees it.
5. **Refused**: the row is whole again, and a notice says why.
6. **Connection lost**: the row is whole again; the banner of the connection says the rest.

One member is on the way at most once. Another member can be held meanwhile.

### Keyboard

| Key | What it does |
|---|---|
| Enter, menu key, Shift+F10 on a row | the card, as today in both panels |
| Tab, arrows in the card | "Move to another room" is one of the moderation buttons, after "Server mute" |
| Enter, Space on it | opens the list; the focus goes to its first room |
| Up, Down, Home, End, typing the start of a name | as in every list of the client |
| Enter in the list | moves them; the list closes, the focus is on the button |
| Escape in the list | closes the list, the card stays |

The card stays open during the move and after it: its line "In { room }" then says the new room, and the list starts anew
from there. If the member leaves voice while the list is open, the list closes and the button goes.

Two rooms may have the same name, and rooms may come and go while the list is open: a row stands for the id of its room, not for
its name or place.

For a screen reader the button is called "Move to another room", with a list that opens. The grip has no name.

### Motion

| What | Motion |
|---|---|
| Grip | `Enter::Fade`, `Exit::Fade` |
| What follows the pointer | `Enter::Fade`; follows without delay; `Exit::Fade` where it was let go |
| Its reason | the panel changes its height at once, the line fades in |
| Row held or whole again, rooms dim or not | `dim`, 140 ms |
| Outline and fill of a room | `state_fill`, `state_stroke`, 140 ms |
| "Move here" and "Moving" in place of the count | at once |
| Row to its new room | `Exit::Row`, `Enter::Row`, as today |

It does not fly back when it ends without a move: the row never left its place. Nothing grows and nothing shakes.

Reduced motion: as elsewhere, fades of 140 ms stay, rows come and go at once. Following the pointer and scrolling at the
edge stay, for the user makes them.

### The narrow window

At 1020 by 640 both side panels keep 264. The way from the members panel to the rooms is then 480 px over the middle. The list of
rooms shows about 360 px: this is where the scrolling at the edge matters. With the members panel closed, and where the way
is too far, there is the card.

## Notices

| When | Kind | Text |
|---|---|---|
| To the one who was moved | new kind: `overlay_panel`, `Icon::ArrowRight` 17 in `accent`, text in `text` | "You were moved to Late night." |
| The same, and a share of theirs ended with it | `Failed`, as today | the sentence and what ended, as today |
| The party refused, or a drop on a room that refuses | `Failed` | "Could not move Maks." and the reason |
| The mover, when it worked | none | |

- Today the first is a red `Failed` notice. Nothing failed and nothing is to be done, so it becomes a quiet one.
- The server does not tell who moved them (the event carries no actor), so the notice says only where to.
- Reasons that exist stay (`error-permission`, `error-rank`, `error-gone`, ...). For a move the two cases the server answers with "failed
  precondition" need words of their own: that they may not be in that room, and that they are in no voice room any more.

## Texts

| Key | English | |
|---|---|---|
| `room-move-here` | Move here | new |
| `room-moving` | Moving | new |
| `channel-menu-join` | Join | exists |
| `move-already-here` | Already in this room | new |
| `move-they-cannot` | They cannot enter this room | new |
| `move-you-cannot` | You cannot enter this room | new |
| `move-full` | This room is full | new |
| `move-not-voice` | Not a voice room | new |
| `member-move` | Move to another room | new |
| `member-moving-to` | Moving to { $room } | new |
| `failed-move-member` | Could not move { $name }. | new |
| `move-refused-they` | They cannot enter that room. | new |
| `move-refused-you` | You cannot enter that room. | new |
| `move-refused-left` | They are no longer in a voice room. | new |
| `left-moved-to`, `left-moved` | You were moved to { $room }. / You were moved to another room. | exist |

A drop of one's own row on a room that refuses says what a click on that room says today.

## Commands

| What the user does | Command |
|---|---|
| Lets a member go over a room | new: `AdminCommand::MoveMember { user, room }` |
| Picks a room in the card | the same, behind the `ChooseListOption` of the list |
| Lets one's own row go over a room | `JoinRoom(room)`, which exists |
| Opens the list, closes it | `OpenList(field)`, the signal of the list, as every list |

Only the view changes: who is held, where the pointer is, which room is under it, how far the list is scrolled. None of it is a
command, and nothing is sent before the button is let go. That a move is on its way is state of the window, so that the
rows, the card and a test read the same.

## Assets

Icons of `icon.rs`, all there: `Drag`, `Ban`, `ArrowRight`, `CaretDown`, `Speaker`, `Warning`. The pictures, faces and the
two pointers in the design are examples.

## Needs new lurq component

None. lurq 0.85 has what is needed in `on_drag_start`, `on_drag_move`, `on_drag_end`. Read in its source, not tried:

- `on_drag_start` fires on the press. The 4 px are ours to count.
- While something is dragged only its source hears the pointer: a target gets neither hover nor "dragged over" (`drag_over` and
  `ui::DropZone` are for files from outside). The room under the pointer is worked out from the bounds of the blocks, cut to
  the visible part of the list.
- A drag cannot be cancelled from the application. After Escape and the like our own state is empty, and what the toolkit still
  reports until the button goes up is ignored. The right button still reaches what is under it, so the card must
  not open while somebody is held.
- `drag_autoscroll` scrolls only the container the dragged row lies in. From the members panel it would scroll that panel: there it
  has to be off, and the list of rooms scrolled through its own `ScrollState`. One way for both sources is simpler.
- `Draggable` moves the element itself, which is not wanted here.

## Decided

- The grip on hover shows which rows can be held. A pointer cannot do it (see States), and a sign that is always there would
  put one on every row.
- Rooms that take a member are outlined, the rest is dim. Dimming alone does not tell where an empty room of 32 px begins, and
  outlines alone make one read them all.
- "Move here" stands in the row of the room and not at the pointer: the eye is on the target.
- The reason for a refusal stands at the pointer, before the button is let go, and is not red: nothing has gone wrong yet.
- Nothing grows, opens or makes room for the member under the pointer.
- "Moving" comes only after 300 ms, and a move that worked says nothing to the one who made it.
- "You were moved" is no longer a red notice.
- In the card the button stands between "Server mute" and what sends members away. It is no danger, so it is not red, and there is no
  question before it: it can be undone by moving them back.
- A full room takes a moved member, because the server does. Document 14 lists it as open; if the server begins to
  count, such a room becomes one that refuses, with "This room is full".

## Open questions

None that changes the layout.
