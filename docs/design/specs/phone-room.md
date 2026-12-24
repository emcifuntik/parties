# Phone: the room and watching

Source: `design/parties-phone.mazok`, section "A · Tabs" — frames: A2 Room (`rp1io2`), A10 Watching, turned (`5eyfpn`),
and the controls of A12 Connection lost (`8su0lc`); section "D · Full pictures and voice states" — frames: D9 Going into a room
(`jht9sn`), D11 Nobody hears you (`ntw10m`). Sets: Stream, Person tile, Talk button, Controls, Icon button.

Brief: the page of the voice room the user is in: streams, people, the row of controls; and a stream that fills the phone.

Built on `phone-frame.md`: page, head, bottom, tokens, sizes of text, states of buttons, sheets, back, haptics and the
table of places hold here. "**Not drawn**" marks what this spec adds.

## Structure

```text
phone-room                  page; root of the tab Room while me.room, or the room the user is going into, is one of the party in front
+- phone-head               no back; title = the room's name; line = party and people: "Night Shift, 5 people"; action Members
+- ScrollVertical           flex 1
   +- Column                fill, padding 4 12 12 12, spacing 12
      +- phone-stage        the streams, section 1; absent without a stream
      +- phone-people       the tiles, section 2
phone-bottom                (of the frame) phone-voice-notice or phone-held, then phone-controls in the place of the strip, then the tabs
```

The people are laid out in the drawing under the stream, on the backdrop: there is no panel around them.

### 1. Streams

Shown is `voice_rooms[own].streams` of the sources Screen and Camera; Music has a tile of its own (section 2). Streams of the user
themselves, which another device of theirs may send, are neither on the stage nor among the stills: nobody watches their own.

**The stage** is one box, fill x (width x 9 / 16) (366 x 206 at 390), `RADIUS_BLOCK`, clipped, on `well`. In it:

| Part | Place | Look |
|---|---|---|
| picture | fill | not watched: `RoomStream.preview`, fills the box and is cut (`cover`). Watched: the live picture, whole (`contain`) |
| `phone-stream-owner` | left 8, bottom 8 | chip of height 28, padding 0 10, spacing 6, `overlay_chip` with `RADIUS_CHIP`: `Sharing` 16 (or `Camera` 16) `text`, the owner's name `Caption` `text`; one line, at most the box less 68 |
| `phone-stream-fill` | right 8, bottom 8, 44 x 44 | `overlay_chip` with `RADIUS_CONTROL`, `Fullscreen` 20; only while the stream is watched |
| `phone-stream-watch` | centre, 44 high | `overlay_chip` with `RADIUS_CONTROL`, padding 0 16, `Play` 18 and "Watch" `Control`; only while it is not watched (**not drawn**) |
| `phone-stream-close` | right 8, top 8, 44 x 44 | `overlay_chip` with `RADIUS_CONTROL`, `Close` 20; only while it is watched (**not drawn**) |

The whole box is the press target of "Watch" while it is not watched. A stream is never watched without a tap: it costs
battery and mobile data.

**The number of watchers** of the drawing (a name and "3 watching") is shown only where `watching` is known. A party tells it to
the one who shares and to nobody else, so on the phone the chip has the name alone.

**Which stream is on the stage**: the watched one (`stream_view`); else the first screen, else the first camera, in the
order of `streams`. **Several streams** (**not drawn**): under the stage a row that scrolls sideways, height 76, spacing 8,
one still for each other screen, 120 x 68, `RADIUS_CONTROL`, with the chip of its owner (name `Micro`, height 20, 4 from
the corner). A tap watches that one, which takes the stage. Cameras are not in the row: each is on the tile of its person (section 2), so
that nothing is seen twice. One picture is live at a time: `ShellState` has one
`stream_view`, and stills of the others are not renewed while one is watched.

**The camera of the one who shares**: when `stream_view.camera` is some, it is an inset of 27 % of the width, 16 : 9,
`RADIUS_CONTROL`, in the corner the inset names. It is never lower than 44, so that a finger gets hold of it. It keeps 8 to the left and
the upper edge, 60 to the right and 44 to the lower one: `Close`, `Fullscreen` and the chip stay free in every corner. Upright it is only on
the stage. It can be dragged to another corner by a finger, as on the desktop. A long press on it hides it; the chip then has a button
`Camera` 44 x 44 beside it that brings it back. The same button stands beside the chip of a filled picture.

### 2. People

`phone-people`: three equal columns, spacing 12 both ways; the last row is not stretched. In a wide window the columns are
as many as fit at 112 or more.

**A tile**: 112 high, `RADIUS_BLOCK`, Column centred, spacing 8, on `control`:

- picture 56, round;
- a Row, spacing 4: name `Control` `text_body`, one line, and one sign of 16.

| `RoomActivity` | Sign | Tile |
|---|---|---|
| Speaking | `Speaking` `accent` | `block_lit`, name `text` |
| SharingScreen | `Sharing` `accent` | — |
| Muted | `MicOff` `text_muted` | — |
| Deafened | `SpeakerOff` `text_muted` | — |
| Listening | none | — |

The user's own tile comes first and says "You". The others keep the order of `members`: nobody's place changes because
they speak.

**Camera pictures.** A person whose camera is on has its still as the tile, unless the stage shows it, as its picture or as the inset on
the screen they share; then the tile has the round picture. The still fills the tile and
is cut, name and sign lie on it in a chip `overlay_chip`, height 24, 6 from the bottom left (**not drawn**). It is a
still, not a live picture (see "Several streams"). A tap watches the camera. A person without a still yet keeps the
round picture with `Camera` as the sign.

**Music** (**not drawn**): a Row over the people, fill x 56, `control`, `RADIUS_BLOCK`, padding 0 4 0 12, spacing 12: `Music`
20 `accent`, "{name}" `Label` with "Sharing music" `Caption` under it, and an icon button `Speaker` or `SpeakerOff` that mutes
it for the user. Music of the user themselves has no button: they do not hear it.

### 3. The controls

`phone-controls`: Row, fill x 60, spacing 8, in `phone-bottom`; every button flex 1. A **talk button**: 60 high, `control`,
`RADIUS_CONTROL`, Column centred, spacing 4, icon 20, label `Micro`.

| Button | Icon, label | On | Off |
|---|---|---|---|
| `phone-mic` | `Mic` / `MicOff`, "Mic" | `control_lit`, `accent` | `control_danger`, `danger_label` |
| `phone-sound` | `Headphones` / `SpeakerOff`, "Sound" | `control`, `text` | `control_danger`, `danger_label` |
| `phone-camera` | `Camera`, "Camera" | see below | see below |
| `phone-leave` | `Leave`, "Leave" | `control_danger`, `danger_label` | — |

**What version one shows: three buttons, Mic, Sound, Leave**, each a third of the row. The phone cannot send its screen in
version one, and its camera comes later (`docs/architecture/18-ios-client.md`, question 3). A control that does nothing is
not drawn, so:

- the button "Stream your screen" (48 high, over the controls in A2) is not built;
- the button Camera is not built. When the phone can send its camera, it takes the third place, before Leave, and the row
  is as drawn: off is `control`, live is `control_lit`.

Whether the camera can be sent is something the platform is asked for once at the start, not a condition on its name.

**The line over the controls** (D9, D11). `phone-voice-notice`: Row, fill x 44, 8 over the controls, `panel_reading` with `RADIUS_CONTROL`, padding
0 14, spacing 10, its content in the middle: an icon of 18 and one line `Control` `text`, which ends in an ellipsis. It is no press target. One
stands at a time, the first that holds:

| When | Icon | Text | Border |
|---|---|---|---|
| `me.joining`, for longer than 300 ms | a ring of 18 that turns, line 2, `accent` over `switch_track`: lurq's `Spinner`, decorative, sized by its `Indicator`. It turns with less motion too (lurq's own rule): standing still it would say nothing | `phone-going-in` "Going into General" | `divider` |
| `unheard`, and the user is not muted, deafened or held | `Warning` `idle` | `voice-unheard` "Nobody hears you yet" | `idle_line` |

The moderator's line (States) stays as it is and never meets the second one: who is held does not read it. In a low window the line stands over
the row of controls and tabs, as the moderator's does, 32 high.

### 4. A stream that fills the phone (A10)

`PhoneStream` replaces the whole frame while `model.stream_fullscreen()`. A Stack, fill, on black (`backdrop.base` is not
black: the new token `behind_video` 000000), under the system's bars too.

| Part | Place | Look |
|---|---|---|
| picture | fill | live, `contain`, centred: whole, never cut, never stretched |
| `phone-stream-owner` | left E, top T | 44 high, padding 0 14, spacing 8, `overlay_chip` with `RADIUS_CONTROL`; `Sharing` 18, name `Control` |
| `phone-stream-shrink` | right E, top T, 44 x 44 | `FullscreenExit` 20 |
| `phone-stream-speaker` | left E, bottom B, 44 high | padding 0 14 0 8, spacing 8; picture 28, name `Control`, `Speaking` 16 `accent`; only while somebody speaks |
| `phone-stream-mic`, `-sound` | right E, bottom B, 44 x 44 each, spacing 8 | `Mic` `accent` / `MicOff` `danger_label`; `Headphones` `text` / `SpeakerOff` `danger_label` |

E is 12 more than the larger of the two safe areas at the sides, the same left and right. T is the larger of 16 and the
safe area's top plus 8. B is the larger of 24 and the safe area's bottom plus 8. For the drawn 844 x 390 with 72 at the
sides that is the drawn 84, 16 and 24.

While nobody hears the user, `phone-stream-speaker`'s place holds `voice-unheard` in the same chip: `Warning` 18 `idle`, the text `Control` `text`, padding
0 14 0 12, border `idle_line`. It does not leave with the other parts, and the speaker gives way to it (**not drawn**).

The speaker shown is the last one in `members` with `Speaking` other than the user; the name stays for 1 s after they
stop, so that it does not flicker.

The camera inset lies over the picture as on the stage, 22 % of the width and no lower than 44, and keeps clear of the parts: E to the
sides, T and B with the 44 of a part and 8 more to the upper and the lower edge. It stays there when the parts have gone.

## Tokens

All from `phone-frame.md`, and:

| Token | Value | Used for |
|---|---|---|
| `overlay_chip` | 0B0E13 at CC, border FFFFFF1F | everything over a picture (`color/over-video`); 44 high parts take `RADIUS_CONTROL` |
| `well` | 000000 at 59, border FFFFFF1A, radius 14 | the stage without a picture |
| `block_lit` | accent at 14 / 33 | the tile of who speaks (drawn with 26 / 66: use the token) |
| `behind_video` | 000000, **new** | behind a stream that fills the phone (`color/behind-video`) |

## States

| Element | Default | Pressed | Focused | Disabled |
|---|---|---|---|---|
| Talk button | table above | 72 % | `focus_ring` | 0.4, deaf |
| Tile, stage, still | as above | 72 % | ring | — |
| Button over a picture | `overlay_chip` | 72 % | ring | — |

**Held by a moderator**: `server_muted` puts Mic to its off look at 0.4 and deaf, `server_deafened` does it to Sound. A line
`voice-held-*` stands over the controls: `Caption` `text_secondary`, centred, 8 above them (**not drawn**).

| The page | What it shows |
|---|---|
| alone in the room | one tile, "You"; under it `phone-alone` `Body` `text_muted`, centred |
| 2 to 9 people | up to three rows |
| more | the page scrolls; over 60 tiles the grid is virtualized; the controls never move |
| no stream | no stage: the people start at the top |
| own microphone not allowed | the notice of the existing error; Mic is off |
| going into a room (D9) | the head with the room's name; the tiles of `members` as the party tells them, without the user's own; "Going into …" over the controls; section "Going into a room" |
| nobody hears the user (D11) | the page as it is; the line over the controls; Mic in its plain look, `control` and `text`, not lit: a lit microphone says "you are heard" |
| no room | No room yet, `phone-frame.md` |
| lost connection | Connection lost, `phone-frame.md`: the panel takes the place of the stage; tiles at 0.5 and deaf; Mic and Sound 0.4 and deaf, Leave works |

| The stage | What it shows |
|---|---|
| no still yet | `well`, `Sharing` 28 `text_faint` in the middle, "Watch" under it |
| watched, no picture yet | the last still at 0.5, and `phone-stream-starting` `Caption` in the middle |
| `stream_view.problem` | that sentence, `Detail` `text`, centred, at most 280 wide, on `overlay_panel`; the picture that was last there stays behind it |
| the stream ends | the stage goes by `Exit::Fade` and the people move up; a filled phone goes back to the room; a notice of the engine says it where there is one |

## Behaviour

**Watching.** Tap on a stage or a still: it is watched, in place. `Fullscreen`, or the phone turned sideways: it fills the phone.
`Close`, or back: it is not watched any more. The room keeps its tiles while a stream is watched, unlike the desktop,
where the stream takes their place: the state is the same, only the drawing differs.

**The sound of a stream** goes on when the user goes to another tab, and its pictures are not fetched then. That is the
existing rule of `wanted_stream` and follows from the table of places. It ends with `CloseStream`, with the stream, or with
the room.

**A party that is lost** has nothing to watch: the stage is not drawn, "back" does not close it, and a stream that filled the phone goes
back to the room (`SetStreamFullscreen(false)`). It does not fill the phone again by itself when the party is back. Nor does "back" close a
stream whose owner has left the room, in the moment before the state lets go of it.

**Turning.** The window is told of it (`AppEvent::Rotated`, and its size). One rule: *when the window becomes wider than high
while the tab Room is shown and a stream is watched, the stream fills the phone; when it becomes higher than wide, it goes
back.* It is sent once on the change, never held:

- filled by the button while upright: it stays filled upright (the picture small in the middle, the parts at the edges) and
  still when the phone is turned; turning back upright ends it;
- shrunk by the button while sideways: the room is shown sideways, and is not filled again before the phone was turned
  upright and sideways once more;
- turned sideways without a watched stream: nothing is filled; the page is laid out low (`phone-frame.md`), with the stage
  at most 60 % of the width at the left and the people beside it;
- the system's lock of turning is respected by itself: the window is not told then, and the button is the way.

The change of size is the system's animation. The parts over the picture fade in (`Enter::Fade`) when it is over; nothing
else moves.

The state answers a little later than it is asked. A phone that is turned again before that goes by what was asked for last, so that it
ends as it is held.

**The page behind it** is kept while a stream fills the phone, not drawn: the room is where it was scrolled to when it is seen again. The
upright and the low page have a scroll of their own each.

**The parts over a filled picture** stand for 3 s (`FULLSCREEN_BAR_LINGER`), then leave by `Exit::Linger`. A tap on the picture
brings them, or sends them away. While a microphone is off, `phone-stream-mic` stays: nobody should talk to a room that does
not hear them. A press on a part starts the 3 s anew. They stay while the keyboard is in one of them, and the 3 s begin when it leaves; Tab
brings them where they are gone, and goes to the first.

**Two fingers** on a filled picture make it larger, 1 to 4 times, and move it; a double tap goes to 2 at that point and back
(lurq `ZoomScroll`). One finger moves a larger picture. A new stream or shrinking sets it to 1. (**Not drawn**: text on a
computer's screen cannot be read at this size otherwise.) Nothing is copied for it: `ZoomScroll` lays the picture out once and draws it
with a transform (lurq `components/zoom.rs`), and the picture on the graphics card is handed on as it is (`QuadContent::Video` in
`layout/layout_engine.rs`).

**A swipe down** on a filled picture at size 1 shrinks it. Back does the same.

**The screen stays on** while a stream is watched. The shell does that; the layout only says that one is watched.

**Mic and Sound** act at once; the look follows the state. Unmuting while the sound is off turns the sound on as well (the
existing rule). **Leave** asks nothing: the page becomes No room yet by `Enter::View`, and joining again is one tap.

**Going into a room** (D9). The tab Room opens at once with the head, the tiles that are known and the controls: nothing of the page waits for the
answer of the party.

- **Leave** is there from the first moment, with its look, its name and its place, and gives the join up (`GiveUpRoom`). It is not called "Stop":
  the word would change under the finger at the moment the join goes through.
- The line over the controls comes after 300 ms, so that a join that is quick shows nothing of itself.
- **Mic and Sound** work: who mutes now goes in muted. Mic is in its plain look until the user is in.
- No sign says that somebody speaks: the user hears nobody yet. The other signs stand as the party tells them. A tile leads to the sheet as always;
  a stream is a still without "Watch".
- **In**: the line goes by `Exit::Fade`, Mic lights up, the own tile comes by `Enter::Tile` at its first place, `Haptic::Light`.
- **Given up, or it failed**: No room yet by `Enter::View`; a failure also says why, by the notice of the existing error.
- **From one room into another**: the new room is shown from the tap on. Giving up leaves both: there is one voice room, and one Leave.
- **A room of another party**: the strip says it (`phone-frame.md`); this page is about the party in front.

The state has to say which room it is. `SelfState::joining` is only yes or no: wanted is the room beside it (id, name, party, as in `RoomRef`), kept from the
moment `JoinRoom` is sent until the engine answers. **Without it** the page stays No room yet with the strip under it, whose Leave ends the
join: nothing is lost but the name. The name is not kept as the phone's own view state, for a join can also come from somewhere else.

**Nobody hears you** (D11). The party has no microphone of the user, and for longer than a join takes (`RoomRef::unheard`). The line comes and goes by
itself: the engine goes on asking, and there is nothing to press. It is left out while the user is muted, deafened or held by a moderator, by the rule of
`SelfState::place`. Nobody else is told that the user speaks, so their own tile has no light then.

**Motion**: the line over the controls comes by `Enter::Fade` and goes by `Exit::Fade`, and the page over it takes its new height at once. A person or a stream comes by `Enter::Tile` and leaves by `Exit::Fade`; the light of a speaker is `glow`. Filling and
shrinking by the button is a fade of `duration::BASE`.

**Focus order**: Members, stage with its buttons, stills, tiles, controls, tabs. In a filled stream: shrink, mic, sound. The
line over the controls takes no focus. When the join ends, the focus stays on the button it is on.

**What a screen reader is told** (names are set, nothing is heard yet: `phone-frame.md`): the line over the controls is a status, to be said once when it
comes: "Going into General", "Nobody hears you yet". Mic is a switch called `voice-mic`, on unless muted, also while nobody hears the user. Leave is
called `voice-leave`, also during a join.

**Sizes**: 360 x 640: stage 336 x 189, tiles 104 wide, one row of people is seen without scrolling. 390 x 844: as drawn.
430 x 932: stage 406 x 228. In a low window of 844 x 390 with 47 at the sides the controls are 114 wide each and the tabs
88, with 59 they are 110 and 85; at 640 x 360 with 47 they are 80 and 62, with nothing at the sides 96 and 75. The people give way first,
then the stage: in a low window it is as high as the page leaves it with the stills under it, and never lower than 112, which its two
buttons need over each other. The controls never.

## Commands

| What the user does | Sent |
|---|---|
| Watch a stream or a camera | `WatchStream(owner, source)` |
| Close the watched stream | `CloseStream` |
| Fill, shrink, turn | `SetStreamFullscreen(true)`, `SetStreamFullscreen(false)` |
| Hide, show, move the camera inset | `SetStreamCameraShown(bool)`, `MoveStreamCamera(corner)` |
| Tap a person's tile, long press on a camera's tile | `ToggleProfileCard(user)` |
| Tap one's own tile | nothing: it is no press target |
| Mute the music of somebody | `SetMusicMuted(user, bool)` |
| Mic, Sound, Leave | `ToggleMute`, `ToggleDeafen`, `GiveUpRoom`; the same three on the way into a room, where Leave ends the join |
| Camera, once it is there | `ToggleStream(StreamSource::Camera)`; choosing between front and back has no command yet |
| Members | view only |
| Parts over the picture, zoom | view only |

`SetStreamFullscreen(true)` also asks the shell for the whole screen (`LiveOptions::full_screen`); on a phone the shell
hides the system's bars for it, if it can.

**State shown**: `voice_rooms` (the one of `me.room`), `stream_view`, `stream_surface(owner, source)`, `me` (`muted`, `deafened`,
`server_*`, `joining`, `room.unheard`), `music_heard(owner)`, `reconnecting`.

**Texts that exist**: `voice-mic`, `voice-sound`, `voice-leave`, `stream-camera`, `voice-held-mute`, `voice-held-deafen`,
`voice-held-both`, `voice-unheard`, `room-watch`, `room-sharing-music`, `home-people`, `control-fullscreen`, `control-leave-fullscreen`,
`control-show-camera`, `control-stream-camera`, `control-mute-music`, `control-members`, `common-close`,
`microphone-not-allowed`.

**New texts** in `l10n/en/ui/phone.ftl`:

| Key | Text |
|---|---|
| `phone-you` | You (the user's own tile) |
| `phone-room-line` | { $party }, { $people } — `$people` is `home-people` |
| `phone-alone` | Nobody else is here yet. |
| `phone-stream-starting` | The picture is on its way. |

`phone-going-in`, `phone-going-in-party` and `phone-going-in-room` are in `phone-frame.md`.

## Assets

Icons that exist: `Sharing`, `Camera`, `Music`, `Fullscreen`, `FullscreenExit`, `Close`, `Play`, `Mic`, `MicOff`, `Headphones`,
`Speaker`, `SpeakerOff`, `Speaking`, `Leave`, `Members`, `Warning`. No pictures: the one in the drawing is a sample.

## Needs new lurq component

None. `ZoomScroll`, `on_swipe` and `on_long_press` of lurq 0.85.0 are used and tried in headless tests: the picture that is drawn larger
is the one the window was given, with a transform. Not tried: the same with a picture of a real decoder on a phone. A turned phone is
noticed by the size of the window, so `AppEvent::Rotated` is not needed.

lurq has no call that turns the window by itself (`with_orientations` is set before it runs), so the button upright gives an
upright filled picture, as described.

## Open questions

1. **"Watch" as a tap of its own**: the drawing shows a live picture at once. This spec asks for a tap, as on the desktop, for
   the sake of battery and mobile data. Say if a room with one stream should show it by itself.
2. **Front or back camera** has no command and no drawing: needed with the camera, after the first test build.
3. **The volume of a stream** and its mute are not on the phone's page: the drawing has none, and the phone's own keys turn
   everything at once, voices too. `SetStreamMuted` and `stream_volume_signal` exist; a place for them would have to be drawn.
4. **Several live pictures at once** are named in step 7 of `docs/architecture/18-ios-client.md`; `ShellState` has one
   `stream_view`. Version one shows one live picture and stills.
5. **The room the user is going into** is not in the state (Behaviour, "Going into a room"). With it the page is D9; without it, No room yet
   with the strip.
