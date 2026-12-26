# Phone: a picture at full size

Source: `design/parties-phone.mazok`, section "D · Full pictures and voice states" — frames:

| Frame | Node id |
|---|---|
| D1 A picture (wide) | `ega5nx` |
| D2 One of several (tall, 2 of 4) | `y05kyt` |
| D3 Loading a picture | `rqepf1` |
| D4 Not loaded | `byrdgs` |
| D5 Being saved | `q4dtk7` |
| D6 Smallest phone (360 x 640, a save that broke off) | `utlap9` |
| D7 A picture, turned (844 x 390, a save that is done) | `4l8n48` |

Brief: a tap on a picture of a message opens it at full size over the whole window; the pictures of the same message follow one
another; the picture can be made larger and saved.

It is the viewer of the state, the one of `chat-picture-viewer.md`, with a layout for a phone: the same commands, the same
states and the same texts. Where that spec speaks of the state (limits, one full picture at a time, when it closes by itself)
it holds here. Built on `phone-frame.md`, with the look of the filled stream (`phone-room.md`, section 4).

It takes the place of the phone's own filled image (`phone/chat/image.rs`), which showed only the small copy. That view state
goes: `Navigation::open_image`, `fill_with`, `close_image`, `follow_image`, `OpenImage`.

## Structure

All sizes are logical pixels. `W` and `H` are the window's.

**As built** the ids begin with `phone-viewer` where this spec has `phone-picture` (`phone-viewer-close`, `-from`, `-steps`, …): the page that
crops the user's own picture has `phone-picture`. `phone-viewer-strip` is the list of the pages, and `-zoom` and `-save` lie beside each other without a
row of a name.

```text
phone-picture               Stack, FILL x FILL, behind_video, over the frame and under sheets and notices; under the system's bars too
+- phone-picture-pages      lurq Pager, horizontal, FILL x FILL: one page for each picture of the message
|  +- page                  Stack, W x H; tap = the parts come or go, swipe down = close
|     +- ZoomScroll         content = the picture at its place; 1 to 4 times, double tap 2, no bars
|        +- the picture, or its small copy at the same place
+- phone-picture-loading    or phone-picture-problem: in the middle of the window, only in those states
+- phone-picture-from       chip, left E, top T, 44 high, at most W - 2E - 52 wide
+- phone-picture-close      44 x 44, right E, top T
+- phone-picture-steps      Row, left E, bottom B, 44 high; only with two pictures or more
|  +- phone-picture-previous   44 x 44
|  +- the count                hug
|  +- phone-picture-next       44 x 44
+- phone-picture-actions    Row, right E, bottom B, spacing 8
   +- phone-picture-zoom       44 x 44
   +- phone-picture-save       44 high, 44 wide or as wide as its words
```

E, T and B are those of `over_picture::Edges`: E is 12 more than the larger safe area at the sides, T the larger of 16 and the
safe area's top plus 8, B the larger of 24 and the safe area's bottom plus 8.

| Window | Safe area | E, T, B |
|---|---|---|
| 390 x 844 (D1) | 47 above, 34 below | 12, 55, 42 |
| 360 x 640 (D6) | 24 above | 12, 32, 24 |
| 844 x 390 (D7) | 72 at the sides | 84, 16, 24 |

### The picture

`scale = min(W / picture width, H / picture height, 1)`, in the middle of the window. One pixel of the picture is at most one
**logical** pixel. The desktop counts pixels of the screen; on a phone that has three of them for one logical pixel a
screenshot would be a stamp in the middle. Never cropped, square corners, no line around it, no ground under it but
`behind_video`.

| Window | A picture of 1376 x 768 | One of 1080 x 1920 | One of 96 x 96 |
|---|---|---|---|
| 390 x 844 | 390 x 218 | 390 x 693 | 96 x 96 |
| 360 x 640 | 360 x 201 | 360 x 640 | 96 x 96 |
| 844 x 390 | 699 x 390 | 219 x 390 | 96 x 96 |

The parts lie over the picture, as they do over a stream. The place is reckoned from the size in the state (`pixels`), and a
picture that says none stands at the size of its small copy until it is decoded.

The content given to `ZoomScroll` is the picture at its place and not the window: then a finger moves an enlarged picture as
far as its own edge, and never into the black beside it.

### The parts

Every part is `overlay_chip` with `RADIUS_CONTROL`, icons 20 in `text`.

| Part | Look |
|---|---|
| `phone-picture-from` | padding 0 14 0 8, spacing 8: picture of the author 28, round; Column: name `Control` `text`, one line, ellipsis; under it `phone-picture-when` `Micro` `text_secondary` |
| `phone-picture-close` | `Close` |
| `phone-picture-steps` | one surface: `Previous`, `picture-count` `Control` `text`, `Next`. At the first or the last picture that button is at 0.4 and deaf, and keeps its place |
| `phone-picture-zoom` | `ZoomIn` while the picture is at size 1, else `ZoomOut` |
| `phone-picture-save` | see States |

The name of the file and its size are not drawn: on 360 there is no room for them beside the count, and names of photos say
nothing. They are in the names that are read out.

**Loading** (`phone-picture-loading`): 200 wide, `overlay_chip` with `RADIUS_BLOCK`, padding 12, spacing 10: a Row with
`picture-loading` `Control` `text` and `common-percent` `Control` `text_secondary` at its ends; under it a line of 3,
`switch_track`, the part that is here in `accent`.

**Not loaded** (`phone-picture-problem`): `min(340, W - 2E)` wide, as high as its content, `menu` opaque with its border and `RADIUS_BLOCK`,
padding 20, spacing 16: a Row, spacing 14, align Start: `Warning` 20 `danger_icon`; a Column, spacing 2: the head `Title` `text`, the reason
`Detail` `text_secondary`, both wrap; then a wide button plain (`phone-people-and-you.md`, Shared parts). **As built** a finger on the card is the
picture's, but for one on its button: it closes and turns the page as beside the card.

## Tokens

All exist.

| In the design | In the client | Value | Used for |
|---|---|---|---|
| `color/behind-video` | `behind_video` | 000000 | the ground |
| `color/over-video` | `overlay_chip` | 0B0E13 at CC, border FFFFFF1F | the parts, Loading |
| `color/sheet`, `color/line` | `menu` opaque | 12171F | Not loaded |
| `color/line` | `switch_track` | FFFFFF29 | the line of Loading |
| `color/accent` | `accent` | 8FDCFF (Night) | the line, the ring, the check |
| `color/danger` | `danger_label`, `danger_icon` | FF938D, FF7A73 | a save that broke off, the warning |
| `color/control` | `control` | FFFFFF14, border FFFFFF1F | "Try again" |
| `color/text`, `text-secondary` | the same | F4F4F6, CDCDD0 | |
| `radius/control`, `radius/block` | `RADIUS_CONTROL`, `RADIUS_BLOCK` | 12, 14 | |

Text roles: `Control`, `Micro`, `Title`, `Detail`, `LabelStrong`. No other.

## States

**The picture in the chat.** A tap opens it in every state of a save, and also when it has no small copy yet; it no longer waits
for one, and it never saves, stops or repeats a save. With images off it stays the file card with "Show image". A long press
opens the sheet of the message, where each file has its row `Download`.

**The picture in the viewer** (`PictureViewer::full`)

| State | What is drawn |
|---|---|
| `Ready` | the picture |
| `Coming(percent)` | the small copy at the place of the picture, whole, as it is: the drawing's blur is only how a small copy looks when it is enlarged, no effect is put on it. Loading over it, 200 ms after the picture came into view (the desktop's `LOADING_AFTER`) |
| … without a small copy | the black ground and Loading |
| `Failed` | the small copy at 0.4; "The picture did not load", "Try again" with `Retry`. No zoom button |
| `NotShown` | the same with "This picture cannot be shown here", its reason, and "Save" with `Download` in place of "Try again", which would not help. No zoom button; the save button at the lower edge is not drawn: the card has it |
| Connection lost | nothing closes. What is here stays; what is on its way goes on when the party is back, or fails |

**The save button** (`PictureViewer::download`)

| `Transfer` | What is drawn |
|---|---|
| `Idle` | `Download`, 44 x 44 |
| `Running(percent)` | as wide as its content, padding 0 7 0 14, spacing 8: `common-percent` `Control` `text`, and the ring of the chat's files: 30, line 2, `accent` over `switch_track`, with `Close` 16 in it. The whole part is the target: it stops the save |
| `Done` | `phone-picture-saved` `Control` `text` and `Check` 20 `accent`, padding 0 11 0 14, for 3 s; then `Download` again, which saves once more |
| `Failed` | `phone-picture-not-saved` `Control` and `Retry` 20, both `danger_label`, padding 0 11 0 14. The whole part saves again. It stays |

**As built** the wide button of `NotShown` says the same: the percent with `Close`, "Saved" with `Check`, "Not saved" with `Retry`. While
"Saved" stands a press does nothing.

A picture that was saved before the viewer opened starts with `Download`. While the connection is lost `Download` and `Retry` are at
0.4 and deaf, and so is "Try again" of a picture that did not load; stopping works.

**Buttons**: pressed 72 %, focused `focus_ring`, off 0.4 and deaf, as over a stream. No hover.

| Count | What changes |
|---|---|
| One picture | no `phone-picture-steps`; the finger turns nothing |
| Two or more | as D2 |
| Ten | "10 of 10" is 52 wide. At 360 the row is then: steps 148, 8, zoom 44, 8, "Not saved" 118: 326 of 336 |

## Behaviour

**Opening.** A tap. The keyboard goes; the draft stays.

**Closing.** The cross; back (`phone-frame.md`, Back: `Layer::PictureViewer` counts while the page of the channel is in front); Escape; a
swipe down with one finger while the picture is at size 1. It closes by itself when the message is deleted and when the phone leaves the
channel. The chat is where it was scrolled to.

**Another picture.** A swipe to the side turns one page. An enlarged picture moves under the finger first; a swipe that begins at its
edge turns the page. The buttons and the arrow keys do the same as the finger. Nothing goes round and nothing leaves the message.

- The page that is dragged in shows its small copy. The full picture is asked for when the page is at rest: `Pager::on_index_change` sends
  one `StepPicture`. A step the state took (a button, a key) goes to the pager through its `index` signal, and is not told back.
- Its own arrow keys are switched off (`keys(false)`), or a press would step twice.
- **As built** the pages are a list of their own (`phone/viewer/strip.rs`) that a finger moves as it does a `Pager`. lurq 0.85.0's `Pager` loses an
  index it is given while a thrown page still glides, and page and state stayed apart. All pages are built, at most ten; a mouse wheel turns none.
- **As built** a key counts from the page a finger threw to, and the pages travel on once that one is at rest. A step the state does not answer
  within two seconds is given up, and the page goes back to the picture of the state.
- **As built** a tap on "previous" or "next" while a thrown page still glides only stops the pages: that is how the toolkit's lists take a finger.
- **As built** the list the pages are in is replaced by a new one, at the same place, where the next swipe would not begin at the picture that is
  seen (`Begins` in `strip.rs`). lurq (0.85.0 and 0.87.0) keeps the page a list glided to when a finger stopped it, in pixels, until a finger scrolls again, and
  the next gesture begins there. It does not tell of the stop, so three things after a glide count: the pages come to rest on another page than they
  first glided to, a turn of the phone or a removal lays them out anew, or a key or a button sends them to another page. All elements in a new list
  are new. So it waits while a finger is on the viewer, whose pinch or pan would end, and the full picture does not fade in once more. A swipe and a
  pull that goes back keep the elements.
- **Known gap** a closer picture stops short where a flick on the ground above or below it follows a stopped page within half a second: the new list
  takes the picture's way with it. The page and the count stay right.
- A picture that leaves the view goes back to size 1.

**Larger.**

| How | What it does |
|---|---|
| two fingers | 1 to 4 times, about the point between them |
| a double tap | to 2 at that point; from any larger size back to 1 |
| the zoom button | to 2 at the middle; from any larger size back to 1. This is the way without a gesture |
| one finger | moves an enlarged picture |
| `+`, `-` on a connected keyboard | not built in version one |

The full picture that arrives over its small copy keeps size and place.

**The parts** stand for 3 s (`FULLSCREEN_BAR_LINGER`) and leave by `Exit::Linger`; a tap on the picture or beside it brings them or
sends them away; Tab brings them and goes to the first. That is `Parts`, as over a stream. They **stay** while the picture is on its way,
not loaded or cannot be shown, while it is being saved, after a save that broke off, and while the keyboard's focus is in one of them. A new
picture starts the 3 s anew. A tap counts once it is sure that it is not the first of a double tap (lurq holds the click back by
itself where a double tap is listened for). **As built** a new picture, and a reason to stay that begins, also bring the parts where they
are gone: a save that broke off would not be seen.

**A long press** does nothing. The menu of the desktop (`OpenPictureMenu`) has nothing here that the two buttons have not.

**Keyboard** (connected): Left, Right step; Escape closes. **Focus order**: close, previous, next, zoom, save; it does not leave the viewer.
When a step turns off the button that has the focus, the focus goes to the other one. After closing it is on the picture the viewer was
opened from. **As built** only after a key: lurq 0.85.0 scrolls what takes the focus into view, and after a finger a chat whose picture is
half out of view would move. With `Coming` and no small copy, zoom is at 0.4 and deaf.

**Motion** (`theme::motion`; less motion follows from the names)

| What | In | Out |
|---|---|---|
| the viewer | `Enter::Layer` | `Exit::Layer` |
| the picture as it opens and closes | `Enter::Dialog` | `Exit::Dialog` |
| the full picture over its small copy; Loading; Not loaded | `Enter::Fade` | none; `Exit::Fade` for the two cards |
| another picture | the pager's own movement | the same |
| the parts | `Enter::Fade` | `Exit::Linger` |
| the word in the save button | none: the part takes its new width at once, from its right edge |

**Turning.** The place follows the window at once, the size goes back to 1. The viewer never turns the phone and is never opened by turning it.
**As built** a turn of the phone while a finger drags or has thrown a page ends the turn of the page: the picture that was looked at stays, and
nothing is sent. It is at its place once the pages rest. A picture of the message that goes meanwhile does the same.

**Haptics**: `Selection` when another picture is at rest; `Light` when a save is done.

**What gives way**: the name of the author by ellipsis. Buttons, count and words of the save never.

**What a screen reader is told.** lurq 0.85.0 gives the systems of phones no tree of names (see below), so none of this is heard today. It
is set all the same (`called`, `role`), since tests and the MCP interface read it.

| Element | Name |
|---|---|
| the picture in the chat | `control-open-picture` with the file's name |
| the viewer | a dialog with the name of the file |
| the picture | its file's name and `picture-sent`; with several also `picture-count` |
| close, previous, next | `common-close`, `control-previous-picture`, `control-next-picture` |
| zoom | `control-zoom-in`, `control-zoom-out` |
| save | `control-download`; while it runs `control-stop-download` |
| Loading | a status: `picture-loading` and the percent; to be said once as it appears, not at each percent |
| Not loaded; Not saved | an alert: head and reason; the word |

The parts must not leave by themselves while a screen reader is on. lurq does not tell whether one is.

## Commands

| What the user does | Sent |
|---|---|
| Tap a picture | `OpenPicture(attachment)` |
| Cross, back, swipe down | `ClosePicture` |
| Swipe to the side, previous, next | `StepPicture(PictureStep::Next)`, `StepPicture(PictureStep::Previous)`: one for each page |
| Try again | `RetryPicture` |
| Save, save again | `DownloadAttachment(attachment)` |
| Stop the save | `CancelDownload(attachment)` |
| Size, parts, which page is dragged | view only |

`OpenPictureMenu` is not sent by the phone. **State shown**: `PictureViewer`, `reconnecting`. **As built** the small copies and the sizes of
the neighbours are in the viewer (`PictureViewer::pages`), in the order it steps through: the chat may draw one of them as a file card.

## Texts

Exist: `picture-loading`, `picture-not-loaded`, `picture-not-loaded-why`, `picture-not-shown`, `picture-not-shown-why`, `picture-count`,
`picture-sent`, `common-try-again`, `common-save`, `common-close`, `common-percent`, `control-open-picture`, `control-previous-picture`,
`control-next-picture`, `control-zoom-in`, `control-zoom-out`, `control-download`, `control-stop-download`.

New in `l10n/en/ui/phone.ftl`:

| Key | Text |
|---|---|
| `phone-picture-when` | { $day }, { $time } |
| `phone-picture-saved` | Saved |
| `phone-picture-not-saved` | Not saved |

## Assets

Icons that exist: `Close`, `Previous`, `Next`, `Download`, `Check`, `Retry`, `Warning`. To add from the same family (Phosphor, regular):
`ZoomIn` = `MAGNIFYING_GLASS_PLUS`, `ZoomOut` = `MAGNIFYING_GLASS_MINUS`. The pictures in the frames are samples.

## Needs new lurq component

None for the layout. Read in the source of lurq 0.85.0, not tried:

- `Pager` (`components/pager.rs`) turns one page for a gesture, builds the page shown and the one at each side, and tells the index once it is
  at rest.
- A `ZoomScroll` in a `Pager` shares the finger as wanted: a gesture belongs to the innermost list that has room to move that way
  (`Tree::touch_scroll_begin`, `app/runtime/touch.rs`). At size 1 the picture has none, so the pager takes it; enlarged, the picture takes it until
  its edge, and the next gesture turns the page.
- `on_swipe` is told beside a scroll (`touch_pointer.rs`): at least 50 far, 300 a second fast and twice as far down as aside. A picture at size 1
  gives a little under a finger that goes down (the pull past an end) and springs back after a slower one.
- `ZoomScroll::zoom` takes a size from outside and keeps the middle of the view: the zoom button needs no more.

**lurq's own `Lightbox`** (`ui/lightbox.rs`) has a form for phones, and is not used. It has its counter in the middle of a top row, keeps saving in a
menu behind "More" and dots under the picture, and has no place for a save that runs or broke off, for the state's `Coming` and `NotShown`, or for
buttons that step without a gesture. It is worth reading: its stage is the same `ZoomScroll` in pages that turn.

What lurq 0.85.0 does not do:

- **Grow out of the picture in the chat** and go back into it: a search of the source found nothing that is shared between two places. The viewer
  fades in.
- **Speak to a screen reader.** `a11y_role` and the names go to its own semantic tree, which its tools read; a search of the source found no bridge
  to the screen reader of a phone, no call that says a sentence aloud, and nothing that tells whether one is on.

To check early on a phone: a pinch that begins while a page is dragged, and the swipe down on a picture that is as high as the window.

## Open questions

1. **A picture that follows the finger down** before it closes is possible: `Lightbox::phone_stage` does it with `on_pan`, takes the finger with
   `prevent_default`, and closes past 120 or faster than 900 a second while the ground gets lighter. This spec has the plain swipe, so that a
   picture and a filled stream close alike. If the drag is wanted, it is for both. The layout stays.
2. **The size of a small picture** (one of its pixels is at most one logical pixel) is this spec's choice; the desktop's rule would show it a third
   as large.
