# Features: test builds in the settings

Source: **no frame in `design.pen`**. Pencil was not running on 2026-12-23, and
starting it would have opened a window. This spec was made from the components
of `crates/parties-ui` alone, and corrected on the same day after the built window
was looked at in pictures. The places that changed say so with "**built:**".

Brief: a button "Features" in the "Updates" card, drawn only while Ctrl
(Command on a Mac) is held, and the dialog it opens: a list of test builds, of
which the client can follow one. The card also says which feature is followed,
that one was removed, and that a build cannot open the user's data.

Words used here: the **ordinary channel** is Stable or Beta, the last one the
user chose. A **feature** is any other channel. At most one feature is
followed, and it goes before the ordinary channel, which is kept underneath
(`parties_update::channel::Follows`).

## Structure

### 1. The card

`updates()` in `components/settings_app.rs` stays as it is: the title, the
"Channel" row (`TALL_ROW`, 44) with the two `channel_choice`s, the hairline, the
version row (`ROW`, 36). Three things change: the button over it, the line under
"Channel", and one more sentence in the version row.

```text
+--------------------------------------------------------------+
|  Updates                                        [ Features ] |  <- only while the key is held
|                                                              |
|  Channel                               (o) Stable   ( ) Beta |
|  Beta gets features earlier.                                 |
|  ----------------------------------------------------------  |
|  Version 2.0.4                                 [ Check now ] |
|  This is the newest version.                                 |
+--------------------------------------------------------------+
```

The button lies **over** the card and takes no room in it. The right end of the
title line is empty in this card, and it is where other cards have their button
("Test microphone").

```text
settings-updates           Stack, what settings_card() returns, unchanged
+- (title, rows)
+- app-features-place      Row, last child, key "app-features-place"
   |                       absolute(0, 21, FILL, 34), padding_horizontal CARD_PADDING (28),
   |                       justify End, hit_test ContentOnly, keeps_leaving()
   +- app-features         plain_button(tokens, "app-features", "Features"), height 34
                           hug width; mounted only while the key is held
```

- 21 = 28 (padding of the card) + 10 (middle of the 20 px title line) - 17 (half
  of the button). The button ends at 55 and the first row starts at 67, so it
  never touches the two choices, at any width.
- **Do not** give the button to `card()` as its `action`: that makes the title
  line 34 high and the gap under it 32, and the page would jump with the key.
- `app-features-place` is always mounted. Only the button comes and goes.
- The button has no icon: no icon of the client means this, and the label says it.

### 2. The dialog

Built like the camera menu (`components/camera_menu.rs`), in a file of its own,
`components/features_dialog.rs`, with `size()` and `content()` for the dialog
layer. Id `features-dialog`, `Height::AtLeast`, width 440.

```text
features-dialog            glass of the dialog layer, 440 wide
+- Column                  fill, padding 24
   +- Row 24 high          text HeadingPage "Features"             id features-title
   +- Spacer 6
   +- sentence(34, ...)    paragraph Detail, text_secondary        id features-hint
   +- Spacer 16
   +- Column features-list   fill, height L (table below)
   |  +- the rows, or ScrollVertical around them from 7 rows on,
   |     or the box of a state (section 3)
   +- Spacer 20
   +- Row 36 high (BUTTON) fill, spacing 8, justify End
      +- features-close      plain_button "Close"
      +- features-try-again  primary_button "Try again", only after a failure
```

| What the list shows | L | Height of the dialog (184 + L) |
|---|---|---|
| The box of a state | 92 | 276 |
| 1 row | 52 | 236 |
| n rows, up to 6 | n x 52 + (n - 1) x 6 | 184 + L |
| 7 rows or more | 342, the list scrolls | 526 |

Six rows is the constant `VISIBLE_ROWS` of the list. At the smallest window,
1020 x 640, a dialog has 556 px (`dialog::room`), so 526 fits there with
one more line of text in another language. Only the list scrolls; the title, the
sentence and "Close" stay. No other layout is needed for 1280 x 672 or
1020 x 640. (Lower than that the dialog layer scrolls the whole dialog, as it does
for every other one. The window cannot be made that low.)

### 3. A row

The row of the camera menu (`camera_row`) with two lines in place of one. The
two lines are those of `mode_card`: a label and a caption. There is no row
with both today; it is a composition of the two, not a new look.

```text
feature-<name>             control(tokens) as Button, surfaced!, fill, 52 high,
|                          padding_horizontal 12, spacing 10, align Center, RADIUS_CONTROL
+- Column                  flex 1, spacing 2
|  +- text Label, text                  "video"                    id feature-<name>-name
|  +- Row                  fill
|     +- excerpt Caption, text_secondary  "2.1.0-video.3"          id feature-<name>-version
|     +- fixed Caption, text_secondary    " · 3 hours ago"         id feature-<name>-when
+- icon Check 14, accent   only in the row that is followed
```

- **built:** the second line is `text_secondary`, not the `text_muted` of `mode_card`:
  on the lit and on the hovered row `text_muted` had a contrast of 4.44 to 4.49 in
  Smoke and Honey, under the 4.5 the client keeps.
- The rows are a `Column` with spacing 6 and `.arrows()`.
- When room is short the version gives way and ends in an ellipsis; the time
  stays whole. The card shows the whole version once the feature is chosen.
- The time is `live::text::ago`: "just now", "5 min ago", "3 hours ago",
  "yesterday", "3 days ago", and after 30 days the date, "14 Nov 2026". It is
  the user's local time and is worked out when the list arrives.
- **Order:** the followed feature first, then the newest first; equal times by
  name. The order does not change while the dialog is open.
- A feature without a build for this system is not listed: the client could not
  install it, and the card would claim to have "the newest version".

The box of a state is `camera-empty` of the camera menu: `Column`, fill, 92 high,
spacing 4, centred both ways, `tokens.well` with `RADIUS_CONTROL`; an icon of 20 in
`text_muted`, a spacer of 4, a line in Label `text`, and under it a line in
Caption `text_muted` where there is one.

## Tokens

Night is given as the example; every light has its own accent.

| Token | Value | Where |
|---|---|---|
| `control` | fill white 8 %, border white 12 %, radius 12 | The buttons "Features" and "Close"; a row |
| `control_hover.fill` | white 12 % | The same under the pointer |
| `control_lit` | accent 15 %, border accent 40 %, radius 12 | The row that is followed |
| `accent` | `#8FDCFF` | The check mark; "Try again" |
| `on_accent` | `#0A0A0C` | The label of "Try again", and its focus ring |
| `focus_ring` | `#A9E4FF` | The ring of every other control: 2 px, inside the edge |
| `well` | black 35 %, border white 10 %, drawn with radius 12 | The box of a state |
| `text`, `text_secondary`, `text_muted` | `#F4F4F6`, `#CDCDD0`, `#A8A8AD` | Texts |
| `menu` with `RADIUS_PANEL` 20, `scrim`, `scrollbar_thumb` | as in every dialog | The dialog layer |
| `RADIUS_CONTROL`, `CARD_PADDING`, `BUTTON`, `DIALOG_MARGIN`, `TITLE_BAR_HEIGHT` | 12, 28, 36, 16, 52 | Sizes |

Text roles: `HeadingPage` (title), `Detail` (the sentence), `Label` (names, buttons,
the first line of a box), `LabelStrong` ("Try again"), `Caption` (the rest).

## Texts

All in `l10n/en/ui/settings.ftl`, but for those marked as existing.

| Key | Text |
|---|---|
| `features-open` | Features |
| `features-title` | Features |
| `features-hint` | Each one is a test build of something new. To go back later, choose Stable or Beta. |
| `features-looking` | Looking for features |
| `features-none` | There are no features to try right now. |
| `features-none-hint` | When there is one, you find it here. |
| `features-failed` | The features could not be loaded. |
| `features-failed-hint` | Check your connection and try again. |
| `features-row-when` | ` · { $when }` |
| `features-row-name` (for a screen reader) | { $feature }, version { $version }, published { $when } |
| `app-update-channel-feature` | You get the feature { $feature } instead of Stable or Beta. Choose either of them to go back. |
| `app-update-channel-removed` | The feature { $feature } was removed. You get { $channel } again. |
| `update-data-too-new` | Version { $version } cannot open your data, because a newer version has changed it. It is not installed, and Parties stays as it is. |
| `common-close`, `common-try-again` (exist) | Close; Try again |
| `app-update-channel-hint` (exists) | Beta gets features earlier. |

`$channel` is the label of the ordinary channel: "Stable" or "Beta". A name of a
feature is shown as it is, with no quotation marks and no capital letter.
`features-row-when` begins with a space, which Fluent drops unless it is written
as `{ " " }`; joining the two parts in the code is as good.

## States

### The button "Features"

| State | Look |
|---|---|
| Key not held | Not there: no fill, no stop of Tab, no place for the pointer, nothing for a screen reader |
| Key held | `control`, label in `text` |
| Hover | Fill `control_hover.fill` |
| Pressed | 72 % opacity (`pressable`) |
| Focused by the keyboard | Ring `focus_ring` |
| Disabled | Does not exist. The dialog can always be opened, also during a check or a download |

### The card

The line under "Channel" is the hint of `setting()`: Caption, `text_muted`, and it
wraps. The card grows when a sentence needs more lines. That happens when a
state changes, never when the key does.

| State | The two choices | The line under "Channel" |
|---|---|---|
| Ordinary | Stable or Beta marked, as today | Beta gets features earlier. |
| A feature is followed | **Neither** is marked: both have the `card` surface and an empty ring | You get the feature video instead of Stable or Beta. Choose either of them to go back. |
| A followed feature was removed | The ordinary channel is marked again | The feature video was removed. You get Stable again. |

A client that was built for a feature and never chose anything follows that
feature: the second line of the table, with no choice made.

**Said once.** The sentence about a removed feature stands from the first time
the card is on show after the removal until the user leaves this page, chooses a
channel or a feature, or the client ends. After that the ordinary hint is back
and stays. If the card was not on show when it happened, it waits, also across
a restart. No notice and no dialog says it a second time.

The version row keeps its sentences and its button. With a feature:

| What happens | Sentence | Button |
|---|---|---|
| A feature was just chosen | Looking for updates. | Check now |
| Its build is on the way | Downloading version 2.1.0-video.3. | Check now |
| It is on the disk | Version 2.1.0-video.3 is ready. Parties restarts to install it. | Restart to update |
| It runs and nothing is newer | This is the newest version. | Check now |
| The check failed | Updates could not be checked. Parties tries again later. | Check now |
| **New:** the build cannot open the data | Version 2.0.9 cannot open your data, because a newer version has changed it. It is not installed, and Parties stays as it is. | Check now |

- The new sentence is a state of its own in `UpdateState`, with the version. It is
  no `Failed`: nothing is tried again by itself, and nothing is offered: no
  "Restart to update" and no chip in the title bar.
- It can come from a feature and also from Stable or Beta, when the user goes back
  to an older version. The choice stays as the user made it, so the next build
  that can open the data is offered in the ordinary way.
- A lower version is offered with the same sentence as a higher one.

### The dialog

| State | In the place of the list | Buttons |
|---|---|---|
| Loading | Box: icon `Refresh` (it stands still), "Looking for features" | Close |
| None | Box: icon `Info`, "There are no features to try right now.", "When there is one, you find it here." | Close |
| Failed | Box: icon `Warning`, "The features could not be loaded.", "Check your connection and try again." | Close, **Try again** |
| One | One row, 52 high | Close |
| Two to six | The rows, no scrollbar | Close |
| Seven or more | Six rows in view, `ScrollVertical` with `scrollbar(tokens)` | Close |

- The list is asked for each time the dialog opens, and it opens at once in
  "Loading". No answer has to end in "Failed": the box may not stay in "Loading"
  for good.
- "Try again" goes back to "Loading".
- An answer that comes after the dialog was closed changes nothing.
- When the answer comes the dialog takes its new height in one step, as the camera
  menu does.
- The list is the feed's word: names that `FeatureName::parse` refuses and
  versions that do not parse are left out, and the number of entries has a named
  bound.

### A row

| State | Look |
|---|---|
| Normal | `control` |
| Hover | Fill `control_hover.fill`, 140 ms |
| Pressed | 72 % opacity |
| Focused by the keyboard | Ring `focus_ring`, inside the edge |
| Followed | `control_lit`, `Check` at the end, class `current`; no hover fill |
| Followed and focused | Both: the lit surface and the ring |
| Disabled | Does not exist |

## Behaviour

### The held key

- Ctrl on Windows, Command on a Mac (`ON_A_MAC`); left and right alike. Other keys
  that are down with it change nothing.
- It counts while the App and notifications page is on show and this client has an
  updater. Without one there is no card, and the key does nothing.
- The button comes with `Enter::Fade` (220 ms) and goes with `Exit::Fade` (140 ms).
  It takes the pointer and the keyboard from its first frame, and stops taking
  them the moment the key goes up.
- It goes when the key goes up **and when the window loses the keyboard**. The
  key can come up over another program, and the window may then hear of no
  release.
- What the window knows of the key is view state, like the pointer being over a
  row: a signal of `ShellModel`, no `Command`, nothing stored. The root of the window
  (`Shell`) has the handlers for keys and is the place to follow it, **before** the
  check for global shortcuts in `layer_key`, which ends the way of a key early.
- Read in the source of lurq 0.85, not tried: a press of the key itself comes as
  `KeyboardEvent::key` "Control", and Command as "Super" from the window but "Meta"
  from the MCP tools. The flags `ctrl` and `meta` of that very press may still be
  false, because the system reports them apart. The flags of every later key and
  mouse event say whether it is still down, which is a good correction.

### Choosing

- A press on a row follows that feature **and closes the dialog**, like the dialog
  that picks one person. The card then says what goes on. There is no question
  before it: nothing is installed until the user presses "Restart to update".
- A press on the row that is followed already closes the dialog and changes
  nothing else.
- What another channel had ready to install is not offered any more: the card says
  "Looking for updates." at once, and the chip in the title bar goes.
- A press on Stable or Beta leaves the feature, **also when it is the ordinary
  channel that is kept underneath**: neither of them is marked, so a press on
  either must do something.

### Closing

The dialog stays when the key goes up. It closes with "Close", Escape and a press on
the scrim beside it, by the rule in `model::layer`: a new `Dialog::Features` whose way
out is the command that closes it. None of them changes what is followed.

### Keyboard

| Where | Key | What it does |
|---|---|---|
| The page, key held | **Ctrl + F** (Cmd + F on a Mac) | Presses "Features", wherever the focus is on the page but in a text field |
| The page, key held | Tab, then Space or Enter | Reaches the button too. It is the last stop of the card, after "Check now" |
| The dialog | Up, Down, Home, End, Page Up, Page Down | Through the rows; a row that gets the focus scrolls into view |
| | Enter, Space | Chooses the row |
| | Tab, Shift+Tab | The list is one stop, then "Close", then "Try again" if it is there; round, never out of the dialog |
| | Escape | Closes |
| | Enter with no control focused | "Try again" after a failure (`default_action`); nothing in the other states |

- **Why Ctrl + F.** On a Mac, Cmd + Tab and Cmd + Space belong to the system, so
  Tab and Space cannot reach the button there while Command is held. Both systems
  get the same way in. "F" goes by the place of the key in a layout that is not
  Latin, as `model::hotkeys::KeyName::of` does it. A global shortcut that the user
  put on the same keys goes first.
- The dialog opened by a key starts on the followed row, or on the first one. While
  it loads, only "Close" can have the focus; when the rows arrive the focus moves to
  the list, and after a failure to "Try again". **built:** the dialog moves the focus
  itself when the state changes. The dialog layer does it only as it opens: when the
  rows arrived the focus stayed on "Close".
- The dialog opened by the mouse shows no ring; the first Tab brings the focus to the
  same place (section 6.7 of document 08).
- As a dialog that a key opened closes, the focus goes back to "Features" if the
  button is there, else to the button of the version row ("Check now" or "Restart to
  update"). The same goes for the key that goes up while "Features" has the focus.
  It must not be lost to the start of the page.

### Screen reader

| Element | Role | Name | State |
|---|---|---|---|
| "Features" | button | Features | |
| A row | option (`Role::Choice`) | "video, version 2.1.0-video.3, published 3 hours ago" | selected, for the followed one (`chosen`) |
| Stable, Beta | radio | as today | checked: false for both while a feature is followed |
| "Close", "Try again" | button | their labels | |

What should be spoken without moving the focus: the dialog's title as it opens;
"Looking for features"; then the first line of the box, or nothing when the focus
goes to a row; the sentence about a removed feature when the card shows it. lurq cannot
do this yet (see below). No other sign of the state is by colour alone: the followed row
has a check mark, and the card says it in words.

### Motion

Nothing new: `Enter::Dialog` and `Exit::Dialog` of the layer, `Enter::Fade` and
`Exit::Fade` for the button. With "Reduce motion" the same fades in 140 ms.

### Long names

A version of a feature has the feature's name in it, so it can be about 45 letters
long ("2.1.0-" + 32 letters + ".12"). Three places that exist were made for
"2.0.1" and have to hold it, at 1020 x 640 and at 1360 px, where the card is narrowest:

- **Build** in the Diagnostics card is `fixed`, one line that never gives way:
  "Parties <version> · protocol 2.0" would push its label out. The value has to give
  way: it wraps (`paragraph`, still `TextRole::Code`) and is not cut, because a bug
  report quotes it whole. With an ordinary version it stays on one line, as today.
  **built:** the value is at most 250 px wide; without a bound it squeezed its label.
- **The chip in the title bar**, "Update <version> is ready": the text may be cut, the
  button "Restart to update" and the window's buttons may not. **built:** 8 px stay free
  in front of the chip, which touched the switcher otherwise.
- **"Version <version>"** in the card is one line and gives way already.
- **Stable and Beta** (**built:**) have the 104 px of today as their least width, not as
  their width: a longer word in another language was cut.

## Commands

| Action | Command | |
|---|---|---|
| Press "Features", Ctrl + F | `OpenFeatures` (new) | Opens the dialog and asks for the list. It works without the held key, for tests and the MCP interface |
| "Try again" | `LoadFeatures` (new) | Asks again |
| Choose a row | `FollowFeature(FeatureName)` (new) | Stored; the updater checks at once; the dialog closes |
| "Close", Escape, the scrim | `CloseFeatures` (new) | View only |
| Stable, Beta | `SetUpdateChannel` (exists) | Also ends the feature |
| "Check now", "Restart to update" | as today | |
| Hold the key | none | View state |

## Assets

Icons that exist in `components/icon.rs`: `Check`, `Refresh`, `Info`, `Warning`; in the
version row `Refresh` and `Update` as today. No new icon and no picture.

## What to look at when it is built

- The page with and without the key, one over the other: nothing but the button may
  differ. At 1020 x 640, 1280 x 672, 1360 x 768 and 1440 x 900.
- Fixtures: the card with a feature, with a removed one, with the data sentence; the
  dialog in Loading, None and Failed, with 1, 6, 7 and 100 features, with one followed
  that is not the newest, and with a name of 32 letters.
- The key that goes up while the button has the focus; the window that loses the
  keyboard while the key is down.

## Needs new lurq component

Nothing for the look. One gap that is not of this feature: lurq has no way to have
a change spoken (a live region), and in this client names and roles are only in a
build with the feature `mcp` (document 08, section 6.7). The names and roles above can
be set today; the announcements cannot.

## Answered questions

1. The list says for each feature which systems it has a build for, and the dialog shows
   only those with one for this system.
2. Ctrl + F, and Cmd + F on a Mac, open the dialog from the page with the Updates card,
   while no text field has the focus.
