# The viewer of chat pictures

Source: `design/chat-picture-viewer.mazok`, section "Viewer", frames:

| Frame | Node id |
|---|---|
| Chat, menu of a picture | `fhvcg3` |
| Viewer, wide picture | `xhnj5y` |
| Viewer, tall picture, several | `wjjt3j` |
| Viewer, small picture | `yecbo5` |
| Viewer, loading over the preview | `pnnlya` |
| Viewer, loading a tall picture | `s422o0` |
| Viewer, not loaded | `mzr6ae` |
| Viewer, menu | `yda571` |
| Viewer, smallest window (1020 by 640) | `q0lei5` |
| Parts and states | `ccs7sp` |

Brief: a press on a picture of a message opens it over the whole window; the right button on it offers Open and Save.

The chat behind the viewer is drawn in outline only. It is no design of the chat: nothing in the chat changes but what is
said here.

## Structure

All sizes are logical pixels. `W` and `H` are the window's. The layer is a view of its own, mounted by the shell between
`ProfileCardLayer` and `Notices`, kept mounted through `layer_host` as its neighbours are. Notices ("File saved") and
dialogs so lie over it.

```text
picture-viewer             Stack, absolute(0, 0, FILL, FILL), hit_test ContentOnly
+- viewer-title-scrim      Rect, absolute(0, 0, W, 52), fill scrim, pointer_events_none
+- viewer-scrim            Rect, absolute(0, 52, W, H - 52), fill viewer_scrim; a press closes
+- viewer-picture          the picture, centred in the stage
+- viewer-loading          or viewer-problem, centred in the stage; only in those states
+- viewer-close            icon button 34, absolute(W - 46, 64)
+- viewer-previous         icon button 34, absolute(12, middle of the stage)     only with two pictures or more
+- viewer-next             icon button 34, absolute(W - 46, middle of the stage) only with two pictures or more
+- viewer-bar              Row, absolute(12, H - 58, W - 24, 46)
```

**The title bar** (52, `TITLE_BAR_HEIGHT`) is darkened by the scrim of the dialogs and keeps working, as under a
dialog: its ground is dark, its tabs and buttons stay bright, and the window can still be moved, minimised and closed. This is why the cross of the viewer stands under it and
not in the corner, where the cross of the window is.

**The stage** is the room a picture has: x from 58 to `W - 58`, y from 64 to `H - 70`.

| Window | Stage | A picture of 1376 by 768 | A picture of 1472 by 3149 | One of 96 by 96 |
|---|---|---|---|---|
| 1280 by 800 | 1164 by 666 | 1164 by 650 | 311 by 666 | 96 by 96 |
| 1020 by 640 | 904 by 506 | 904 by 505 | 237 by 506 | 96 by 96 |

58 = 12 + 34 + 12: a button and its margins, so no button ever lies on the picture. The stage is the same with one
picture and with ten. 70 = 12 + 46 + 12: the bar and its margins.

**The picture**: `scale = min(1, stage width / picture width, stage height / picture height)`, both sides rounded, in the
middle of the stage. One pixel of the picture is at most one pixel of the screen, whatever the
screen is scaled to: at 150% a picture of 1200 by 600 is at most 800 by 400 here. Never cropped, so its corners are square.
Around it, outside, a line of 1 px in `image_border` (`BorderPlacement::Outside`), so that a dark picture has an edge.
Under a picture with transparency lies `card.fill`, as in the chat.

**The bar**: the look of `stream-bar` (`overlay_panel`, radius `RADIUS_BLOCK`), padding left 10 and right 6, spacing 14,
centred.

```text
viewer-bar
+- Row, flex 1, spacing 10, centred
|  +- avatar of who sent it, 28
|  +- Column, flex 1, spacing 0
|     +- Row, spacing 8: file_name(Label, text) id viewer-name, then the detail (Caption, text_muted) id viewer-detail
|     +- "IceTroll · Today, 18:41"           (Caption, text_secondary)
+- "2 of 5"                                  (Caption, text_secondary, fixed), only with two pictures or more
+- viewer-save                               height 34, width at least 84
```

The name gives way first and keeps its extension (`file_name`); the detail, the count and the button never do. The
detail is the string the chat has under the picture: size, then what became of the save.

**The save button**: `control` surface, radius `RADIUS_CONTROL`, sign 16, spacing 8, label (Label), padding 14, content in the
middle. The least width of 84 keeps it still when its word changes.

**Loading**: 200 wide, padding 12, spacing 10, `overlay_panel`. A row with "Loading" (Label, text) and "42%" (Caption,
text_secondary, fixed) at its ends; under it a line 3 high, radius 1.5, `switch_track` with the part that is here in `accent`.

**Not loaded**: 340 wide, height by its content, padding 20, spacing 14, everything in the middle, `overlay_panel`. The
warning sign 20 in `danger_icon`; the head (LabelStrong, text); 4 under it the reason (Detail, text_muted), both wrapped; the
button, 34 high.

**The menus**: `glass(tokens.menu)`, 200 wide, `MENU_PADDING`, rows of `MENU_ROW`, `menu_row` unchanged. Height: 80 with two rows,
46 with one. They stand at the pointer (`Popup::at`), kept inside the window. Opened by a key: in the chat under the
picture, from its left edge, 4 below; in the viewer at the upper left corner of the picture, 12 inside.

## Tokens

| In the design | In the client | Value |
|---|---|---|
| `color/viewer_scrim` | **new**: `viewer_scrim` | `#05070AE6`, the scrim at 90% |
| `color/scrim` | `scrim` | `#05070A99` |
| `color/overlay_panel`, `color/overlay_line` | `overlay_panel` with `RADIUS_BLOCK` | `#0B0E13EB`, `#FFFFFF1F` |
| `color/control`, `color/overlay_line` | `control` | `#FFFFFF14`, `#FFFFFF1F` |
| `color/control_hover`, `color/control_hover_line` | `control_hover` | `#FFFFFF1F`, `#FFFFFF29` |
| `color/overlay_line` | `image_border` | `#FFFFFF1F` |
| `color/card` | `card.fill` | `#FFFFFF0F` |
| `color/menu`, `color/menu_line`, `color/sheen_*`, `shadow/menu` | `menu` | the glass of every menu |
| `color/menu_row_current` | `menu_row_current` | `#FFFFFF14` |
| `color/switch_track`, `color/accent` | the same | `#FFFFFF29`, accent of the light |
| `color/text`, `text_secondary`, `text_muted` | the same | `#F4F4F6`, `#CDCDD0`, `#A8A8AD` |
| `color/danger_icon` | `danger_icon` | `#FF7A73` |
| `shadow/focus` | `ringed` (`focus_ring`, 2 px, 2 inside) | accent, lighter |

`viewer_scrim` is new because the scrim of a dialog (60%) leaves the chat readable beside the picture. The tokens `ground`,
`ground_menu`, `clear`, `black`, `base`, `wash_*`, `panel*` are for the drawing only.

Text roles: Label, LabelStrong, Detail, Caption. No other.

## States

**The picture in the chat**

| State | What it is |
|---|---|
| Default, hover, pressed, focused | As today: hand cursor, `pressable`, the ring inside the frame |
| Any state of the save | A press opens. It no longer saves, stops or repeats a save, and it is a control also after the save is done |
| Being saved, saved, broken off | The caption under it says so as today: "1.4 MB · 34%", "· on this device", "· not saved" |
| Preview not there yet | The frame is empty as today; a press opens the viewer, which shows how far the picture is |

Its name (tooltip and semantic name) is "Open scoreboard-final.png".

**The picture in the viewer**

| State | What is drawn |
|---|---|
| Full picture there | The picture |
| On its way, preview there | The place of the picture at its final size, filled `overlay_panel`, and in it the preview, whole, as large as fits, in the middle. The preview is the middle part of the picture, so it stands where that part will be, and the rest appears around it |
| On its way, no preview | The same place, empty |
| On its way, size not stated | The place is the preview at its own pixels, never larger; it takes the real size once decoded |
| Failed | The preview stays; "Not loaded" over it, "Try again" |
| Cannot be shown | The preview stays if there is one; the card says so and has the save button in place of "Try again", which would not help |

- The place is computed from the size the record states, which is a hint. The decoded size wins.
- "Loading" comes 200 ms after the viewer opened or went to a picture, so that a picture the engine still holds shows no
  flash of it.
- The full picture is held to the limits the previews have today, in `live/limits.rs`: `MAX_PREVIEW_FILE_BYTES` (8 MiB, the
  engine's `MAX_INLINE_LEN`), `MAX_PREVIEW_SIDE` (8192), `MAX_PREVIEW_DECODE_BYTES` (128 MiB). What is over the last two, or is no
  picture by its bytes, is "cannot be shown". One full picture is held at a time, in at most `MAX_FULL_PICTURE_BYTES`
  (128 MiB): a larger one is shown from a copy at half its size, or at half of that. "Save" gives the file as it is.
- A lost connection does not close the viewer: the picture goes on once the client is connected again, or it is "Not
  loaded". When the session is over, the viewer closes with the chat.

**The save button and the row "Save" of both menus**

| `Transfer` | Button | Row | Detail in the bar |
|---|---|---|---|
| `Idle` | `Download`, "Save" | `Download`, "Save" | "1.4 MB" |
| `Running` | `Close`, "Stop" | `Close`, "Stop saving" | "1.4 MB · 34%" |
| `Done` | `Download`, "Save": saves it again | the same | "1.4 MB · on this device" |
| `Failed` | `Retry` in `danger_icon`, "Save" | `Download`, "Save" | "1.4 MB · not saved" |

The route of `DownloadAttachment` already asks again for a file whose earlier save is `Done`.

**Buttons**: default `control`; hover `control_hover`; pressed dims (`pressable`); focused has the ring inside; the arrow that has
nowhere to go is `off()` at opacity 0.45 and keeps its place. The menu rows are as in every menu.

## Behaviour

**Opening.** A press, Enter or Space on the picture, or "Open" of its menu. The composer keeps its text.

**Closing.** Escape, the cross, or a press on the scrim beside the picture. A press on the picture or on the bar does
nothing. It also closes when its message is deleted, and when the window leaves the chat (another channel, another
party, Settings, Home).

**Layers** (`model::layer`). A new `Layer::PictureViewer` under the dialogs and over `ProfileCard`; way out
`Command::ClosePicture`. The menu of a picture is a new `Popup::PictureMenu`, over it: the first Escape closes the menu, the second
the viewer. A press beside an open menu closes only the menu.

**Keyboard.**

| Key | What it does |
|---|---|
| Left, Right | The picture before, the next one, wherever the keyboard is in the viewer. Nothing at the ends, nothing across messages |
| Tab | Close, previous, next, save, and round; it does not leave the viewer |
| Escape | Closes |
| Menu key, Shift+F10 | The menu |

Opened by a key, the focus is visible on the cross; opened by the mouse, the viewer takes the keyboard and shows no ring
until the first Tab. When an arrow button that has the focus turns off, the focus goes to the other one. After closing,
the keyboard is on the picture the viewer was opened from, also when another one was in view at the end.

**The right button.** On the picture in the chat it opens the menu of the picture and not the one of the message
(`has_menu` stops the event). The menu of the message is reached on everything else of the message: its text, its
author, the avatar, the line under the picture and the free space beside it; by the keyboard with the message
focused and not the picture. On the scrim, the bar and the buttons of the viewer the right button does nothing.

**Motion**, with the names `theme::motion` has; reduced motion follows from them.

| What | In | Out |
|---|---|---|
| Both scrims, the bar, the buttons | `Enter::Layer` | `Exit::Layer` |
| The picture, as the viewer opens and closes | `Enter::Dialog` | `Exit::Dialog` |
| Another picture of the message; the full picture over its preview | `Enter::Fade` | none: it is gone at once |
| Loading, not loaded | `Enter::Fade` | `Exit::Fade` |
| The menus | `Enter::MenuBelow` | `Exit::MenuBelow` |

**Resizing.** The stage follows the window; nothing else changes. The smallest window is 1020 by 640.

## Texts

| Key | English | |
|---|---|---|
| `picture-menu-open` | Open | new |
| `common-save` | Save | exists |
| `picture-menu-stop` | Stop saving | new |
| `picture-stop` | Stop | new, the button; tight |
| `picture-loading` | Loading | new |
| `picture-not-loaded` | The picture did not load | new |
| `picture-not-loaded-why` | Check your connection, then try again. | new |
| `common-try-again` | Try again | exists |
| `picture-not-shown` | This picture cannot be shown here | new |
| `picture-not-shown-why` | Save it and open it in another app. | new |
| `picture-count` | { $number } of { $count } | new |
| `picture-sent` | { $author } · { $day }, { $time } | new; the day as the rule of the chat writes it |
| `control-open-picture` | Open { $name } | new, name of the picture in the chat |
| `common-close` | Close | exists, name of the cross |
| `control-previous-picture`, `control-next-picture` | Previous picture, Next picture | new |

`common-percent`, `chat-file-here` and `chat-file-not-saved` are used as they are. The save button is called
`control-download` or `control-stop-download`, which name the file.

## Commands

| Action | Command |
|---|---|
| Open the viewer | **new** `OpenPicture(attachment)` |
| Close it | **new** `ClosePicture` |
| Previous, next | **new** `StepPicture` with a direction |
| Try again | **new** `RetryPicture`, for the picture in view |
| Open the menu of a picture, in either place | **new** `OpenPictureMenu(attachment)`; the point it stands at is the view's, not the command's |
| Save, save again | `DownloadAttachment(attachment)` |
| Stop | `CancelDownload(attachment)` |
| Close the menu | `CloseMenus`, as every menu |

## Assets

Phosphor regular, as every icon: `Close`, `Download`, `Retry`, `Warning`, `Fullscreen` (for "Open") exist. **New** in
`components/icon.rs`: `CaretLeft` (`CARET_LEFT`) and `CaretRight` (`CARET_RIGHT`).

## Needs new lurq component

Nothing. `Popup::at` is in the version the lock file names today and keeps the menus inside the window near its edges.

## Decided

1. The cross stands under the title bar, and the title bar keeps working. A viewer over the title bar too would leave a
   window that cannot be moved or minimised while a picture is open.
2. After a save the button saves again.
3. The size of a picture is limited by the pixels of the screen and not by the logical ones, so that it is sharp on a
   scaled screen.
