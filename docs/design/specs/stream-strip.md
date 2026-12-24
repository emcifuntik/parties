# The strip under a stream

Source: `design/stream-strip.mazok`, section "Strip", frames:

| Frame | Node id |
|---|---|
| Three streams / 1440 (the second one under the pointer) | `mjby3h` |
| After a switch / 1440 | `lvuel8` |
| One stream / 1440 | `9c2ipu` |
| In its own window / 1440 | `90j0af` |
| Many / 960, at the start | `m6agzw` |
| Many / 1280, in the middle | `c49x3u` |
| Many / 1440, at the start | `z6e96v` |
| Many / 1920, where the streams end and the people begin | `efofor` |
| Parts and states | `00599r` |
| Streams come and go | `ytqoo8` |

Components: sets "Strip stream", "Strip person", "Strip arrow". What is called "Behind / ..." is the window as it is, in
outline, and no design of it.

Brief: whoever watches a stream sees below it which other streams the room has, and switches with one press.

Only the strip changes. The stream above it, its bar and its chip stay as they are. In full screen there is no strip,
as today.

## What stands in the strip

A **picture stream** is a `RoomStream` whose source is a screen or a camera. Music is none.

| Picture streams in the room | The strip |
|---|---|
| One, which is the one on show | People only, without its owner: as today |
| Two or more | A tile for every picture stream, the one on show too; then a tile for every person who has none |

- **Streams** stand in the order of `room.streams` with the music left out: by who shares, a screen before a camera. It is
  the order of the tiles of the room. A member with a screen and a camera has two tiles side by side.
- **People** follow in the order of the room (`room.members`). Whoever has a stream tile has no person tile.
- Nobody moves because somebody speaks, and nothing moves because one switches.
- Your own streams stand there like the others, and can be watched as in the room.

## Structure

Sizes are logical pixels. The strip keeps its height (`STRIP`, 116) and its gap (`GAP`, 12), so the stream loses nothing.

```text
stream-strip                Stack, width FILL, height 116, clipped with RADIUS_MENU
+- strip-scroll             ScrollHorizontal: fill_width, wheel_across, ScrollBarStyle::hidden, its ScrollState kept
|  +- Row, height FILL, spacing 12
|     +- strip-streams      Row, spacing 12, one stop of the keyboard     only with two picture streams or more
|     |  +- strip-stream-{owner}-{source}      206 by 116, fixed: never grows, never shrinks
|     +- strip-person-{id}  flex 1, least width 176
+- strip-back               28 by 44, absolute(8, 36)                     only with more to the left
+- strip-more               28 by 44, absolute(width - 36, 36)            only with more to the right
```

The people share what the streams leave. With streams and no people the rest of the strip stays empty: the
tiles of streams keep their size and stand at the left, so none of them moves when another comes on their right.

**The tile of a stream** (206 by 116 is 16:9), radius `RADIUS_MENU`, content clipped to it:

```text
strip-stream                Button without padding, Stack
+- well.fill                the ground; all there is while there is no picture
+- the still                PictureFit::Cover over the whole tile
+- scrim                    fill scrim                                 on show, under the pointer, with the keyboard
+- chips                    Row, absolute(8, 8), spacing 6
|  +- a screen: chip "Live", then a chip with Icon::Screen 13 in text_secondary
|  +- a camera: chip "Camera" with the dot in accent
+- middle                   centred in the tile, pointer_events_none   "Watch" or "Watching", see States
+- plate                    Row, absolute(8, 82), height 26, width by its content, at most 190
|  +- avatar 18 / name (Label, text) / "you" (Caption, text_muted) / sign 14
+- the edge                 1 px inside, block.border
```

- The chips are `badge()` of `room_stage.rs`: 22 high, padding 8, spacing 5, `RADIUS_CHIP`, CaptionStrong. "Live" is `accent`
  with `on_accent`; the others are `overlay_chip`. No quality, no count of who watches and no sign of sound: there is
  no room, and the tiles of the room and the bar of the stream say it.
- The plate: `overlay_chip`, `RADIUS_CHIP`, padding 4 at the left and 8 at the right, spacing 6. The name gives way with an
  ellipsis; the avatar, "you" and the sign never do.
- "Watch": 28 high, padding 12, spacing 8, `RADIUS_CHIP`, `accent`; `Icon::Screen` 14 and the word in LabelStrong,
  `on_accent`. It is no button of its own: the whole tile is the control.
- "Watching": 28 high, padding 10, spacing 6, `RADIUS_CHIP`, `overlay_chip.fill` with the edge of `control_lit`; `Icon::Watching`
  14 in `accent`, the word in Label, `accent_text`.

**The tile of a person** is `strip_tile` as it is, with two additions: the least width of 176, and the music (see States).

**The arrow**: `overlay_panel.fill` and border, `RADIUS_CHIP`, `Icon::CaretLeft` or `Icon::CaretRight` 14 in `text`, centred.

### Widths

| Window | Strip, members open | Strip, members closed | Seen of many, members open |
|---|---|---|---|
| 960 | 352 | 628 | one stream and most of the next |
| 1020 (the smallest window) | 412 | 688 | one stream and nearly the next |
| 1280 | 672 | 948 | three streams and a piece |
| 1440 | 832 | 1108 | three streams and most of the next |
| 1920 | 1312 | 1588 | six streams |

Eight streams and twenty people are 5,492 wide. Three streams and one person fit at 1440 to the pixel: 642 + 12 + 178.

The window cannot be 960 wide (`WINDOW_MIN` is 1020 by 640). The frame shows that the strip would hold there too.

## Tokens

| In the design | In the client | Value |
|---|---|---|
| `color/well`, `color/block_line` | `well.fill`, `block.border` | `#00000059`, `#FFFFFF1A` |
| `color/scrim` | `scrim` | `#05070A99` |
| `color/overlay_chip`, `color/overlay_line` | `overlay_chip` with `RADIUS_CHIP` | `#0B0E13CC`, `#FFFFFF1F` |
| `color/overlay_panel`, `color/overlay_line` | `overlay_panel` | `#0B0E13EB`, `#FFFFFF1F` |
| `color/control_hover_line` | `control_hover.border` | `#FFFFFF29` |
| `color/control_hover` | `control_hover.fill` over `overlay_panel.fill` | `#FFFFFF1F` over `#0B0E13EB` |
| `color/control_lit_line` | `control_lit.border` | accent at 40% |
| `color/block`, `color/block_line` | `block` | `#FFFFFF0A`, `#FFFFFF1A` |
| `color/block_lit`, `color/block_lit_line` | `block_lit` | accent at 8% and 20% |
| `color/accent`, `accent_text`, `on_accent` | the same | `#8FDCFF`, `#A9E4FF`, `#0A0A0C` in the light Night |
| `color/text`, `text_secondary`, `text_muted` | the same | `#F4F4F6`, `#CDCDD0`, `#A8A8AD` |
| `shadow/focus` | `ringed` (`focus_ring`, 2 px, 2 inside) | accent, lighter |
| `radius/menu`, `radius/chip` | `RADIUS_MENU`, `RADIUS_CHIP` | 16, 8 |

No new token. `color/ground`, `color/panel*`, `color/wash_*`, `color/base` and `color/black` are only in the drawing.
Text roles: Label, LabelStrong, Caption, CaptionStrong, Title.

## States

### The tile of a stream

| State | What it looks like |
|---|---|
| Default | The still, chips, plate, edge `block.border` |
| Hover | `scrim` over the still, "Watch" in the middle, edge `control_hover.border`, the pointer is a hand |
| Focused (keyboard) | As hover, and the ring of 2 px inside the edge |
| Pressed | The whole tile dims, as every `pressable` |
| Disabled | Does not exist: what stands there can be watched |
| On show | `scrim`, "Watching" in the middle, edge `control_lit.border`. No hover, the usual pointer; a press does nothing |
| On show, focused | The same with the ring |
| On show, in its own window | As on show, with `Icon::PopOut` and "In its own window" in place of the eye and "Watching" |
| No picture yet | Only `well.fill` under the chips and the plate. No sign of loading: it may take a minute, or never come |

The chips and the plate lie above the scrim in every state, so who it is and what it is can always be read.

What the owner does, on the plate:

| Activity | Avatar | Sign after the name |
|---|---|---|
| Speaking | ring in `accent`, 2 px outside | `Icon::Speaking`, `accent` |
| Muted | - | `Icon::MicOff`, `text_muted` |
| Deafened | - | `Icon::SpeakerOff`, `text_muted` |
| Anything else | - | none |

Speech never changes the edge of the tile: the edge says which stream is on show, and the two would be mistaken.
With two tiles of one member both show it.

### The tile of a person

As today: listening, speaking, muted, deafened. New is **somebody who shares only music**:

- A sign `Icon::Music`, 14, `text_secondary`, after the name (and after "you"), 6 apart. It stays whatever they do.
- The line says "Sharing music" where it would say "Listening". "Speaking", "Muted" and "Deafened" win, with their signs
  at the right end as today.
- When the tile is narrow the name gets the ellipsis; the music sign stays.
- No "Live", no picture, no hover, no press: music is heard, and there is nothing to switch to. Its volume is in the
  card of the member, behind the right button.

Whoever shares music **and** a picture has only the tile of the stream, which says nothing of the music.

### The arrow

| State | What it looks like |
|---|---|
| Default | `overlay_panel` |
| Hover | `control_hover` over it, the usual pointer of a button |
| Pressed | dims, as every `pressable` |
| Focused | Does not exist: it is no stop of the keyboard |
| Disabled | Does not exist: with nothing more on its side it is not there |

### The strip

| State | What it shows |
|---|---|
| Nobody else in the room, one stream | Nothing, as today |
| All fits | The tiles over the whole width, no arrows |
| More than fits | The tile at the edge is cut, and an arrow lies over it: at the start the right one, in the middle both, at the end the left one |

There is no scroll bar: it would lie on the plates. There is no fading edge: the panel is translucent and has no colour to
fade into. At 1440 four streams miss the room by 28 px, so a cut tile alone is easily taken for a whole one: this is what
the arrow is for.

## Behaviour

**Pointer**

- Left button on a stream: it is on show, at once. The strip does not move and does not change its order.
- Left button on a person: nothing, as today.
- Right button on any tile, and the menu key on a focused stream: the card of the member (`opens_card`,
  `CardSide::Tile`), as today. On the tile of a stream it is the card of its owner.
- The wheel over the strip scrolls it sideways (`wheel_across`); so does a sideways gesture.
- An arrow scrolls by the width of the strip less one tile (218), and by 218 at least. It stops at the ends.
- The arrow lies above the tiles: a press on it never reaches the tile under it.

**Keyboard**

| Key | What it does |
|---|---|
| Tab | The streams are one stop, after the controls of the stream. It enters at the one on show |
| Left, Right | The previous and the next stream; does not go round |
| Home, End | The first and the last stream |
| Enter, Space | Puts the focused stream on show; the focus stays on its tile |
| Menu key, Shift+F10 | The card of its owner |

A focused tile is scrolled into view, whole. People are no stops of the keyboard, as today: each has a row under the room
in the left panel.

**Names for a screen reader** (`called`, without a tooltip): the tile of a stream is a tab, chosen when it is on show. "Screen of
ivan", "Camera of ivan"; your own "Your screen", "Your camera". The arrows: "Scroll left", "Scroll right".

**Scrolling by itself**: when the strip appears and when another stream comes on show, its tile is scrolled into view by the shortest way. In
every other case the strip stays where the user left it.

**The pictures are stills**, also of the stream on show: a second moving picture of what plays above costs and distracts. They are
as old as the stills of the room, up to about a minute. The tile of your own stream shows the still your client makes for
the others, not the live picture of the capture: you see there what they see. Until the first one is made, and where none
can be made, it has only `well.fill`.

**A stream starts.** Its tile enters at its place in the order, which may be between two others; the person tile of its owner
goes. When it is the second one, the tile of the stream on show enters with it.

**Another stream ends.** Its tile goes and its owner is a person again, at their place in the room. When one stream is
left, the strip holds only people. If the keyboard was on the tile that goes, it goes to the stream on show.

**The stream on show ends.** As today: the tiles of the room come back. The next stream does not start by itself, for its
sound would come unasked.

**The stream is in a window of its own.** The strip stays under "This stream is in its own window". A press on another tile
shows that stream in the same window of its own, and the words "In its own window" go to its tile. "Bring it back"
stays the way back.

**Motion**

| What | Enter | Leave |
|---|---|---|
| Scrim, "Watch", "Watching" | `Enter::Fade` | `Exit::Fade` |
| A tile that comes or goes | `Enter::Tile` | `Exit::Fade` |
| An arrow | `Enter::Fade` | `Exit::Fade` |

Tiles that stay do not glide. With reduced motion everything changes at once, as elsewhere.

**Small window**: at 1020 by 640 with both panels the strip is 412 wide and the stream above it 412 by 364.

## Texts

| Key | English | |
|---|---|---|
| `common-live` | Live | exists |
| `room-camera` | Camera | exists |
| `room-watch` | Watch | exists |
| `room-sharing-music` | Sharing music | exists |
| `room-your-camera` | Your camera | exists |
| `strip-watching` | Watching | new |
| `strip-own-window` | In its own window | new |
| `control-strip-screen` | Screen of { $member } | new |
| `control-strip-camera` | Camera of { $member } | new |
| `control-strip-your-screen` | Your screen | new |
| `control-strip-back` | Scroll left | new |
| `control-strip-more` | Scroll right | new |

## Commands

| What the user does | Command |
|---|---|
| Puts a stream on show | `WatchStream { owner, source }`, which exists. It keeps the window of its own |
| Opens the card of a member | as `opens_card` does today |

Only the view changes: how far the strip is scrolled, what is under the pointer, the keyboard focus. No new command.

## What the engine has to be asked

`wanted_stills` in `live/route/video.rs` asks for no still while a stream is on show, and never for the one that is watched. With
the strip it has to: **while a stream is on show and the room has two picture streams or more, it asks for the stills of
all picture streams of others, the watched one included**, within the bound it has (32). With one stream, in full screen, and
when the window is hidden, it asks for none, as today. Its test
(`stills_are_wanted_for_the_tiles_of_others_and_only_while_they_are_drawn`) and the paragraph on stills in document 08 say the old rule
and change with it. So does what document 08 says of the strip and of the tiles as stops of the keyboard.

The stills of your own streams are not asked for and not fetched: the engine keeps the last one it made of each share in the row of
that stream (`VideoStream::preview`), also when it did not reach the server.

`shown_streams` in `live/route/video.rs` does not change for the strip, and `MAX_SHOWN_STREAMS` stays 2: the stream on show and the
camera in its corner, or your own shares on the tiles of the room while no stream is on show. The strip draws no live picture.

`stream_picture` returns the live picture where there is a surface; the strip must not use it, neither for the streams of others nor
for your own.

## Assets

Icons of `icon.rs`, all there: `Screen`, `Watching`, `PopOut`, `Speaking`, `MicOff`, `SpeakerOff`, `Music`, `CaretLeft`,
`CaretRight`. The pictures and faces in the design are examples.

## Needs new lurq component

None. `ScrollHorizontal` of lurq 0.85 has the wheel across, the filled width, the hidden bar and a readable `ScrollState`.

- Its `scroll_by` jumps, and no public call that glides was found: a press on an arrow then moves the strip at once.
- That "Watch" appears while the pointer is on the tile needs a small component with a signal, as `stream_view.rs` has for its
  bar. There is no shared helper for it.

## Decided

- The height stays 116: a picture of 206 by 116 is large enough to tell a game from a desk, and the stream loses nothing.
- The stream on show stays in the strip, dim and named, instead of leaving it: otherwise every switch would move the tiles.
- With one stream its owner is not repeated: there is nothing to switch to.
- Tiles of streams have a fixed size and people give way: a picture keeps its shape, and its place under the pointer.
- "Watching" is said in words, not only by the edge of the tile: a colour alone does not say it.

## Open questions

None that changes the layout.
