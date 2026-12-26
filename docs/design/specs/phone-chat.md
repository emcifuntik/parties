# Phone: the chat

Source: `design/parties-phone.mazok`, section "A · Tabs" — frames: A3 Chat (`rf08i0`), A11 Writing (`i6ct4m`); section "D · Full pictures
and voice states" — frame: D14 Files on their way (`dqvumw`). Sets: Message, Composer, Channel row.

Brief: the tab Chat: the list of channels, a channel with its messages, writing with the keyboard up, what a long press on
a message offers, files.

Built on `phone-frame.md`: page, head, bottom, tokens, sizes of text, states of buttons, sheets, back and the table of
places hold here. "**Not drawn**" marks what this spec adds, "**As built**" where the code had to differ and why.

## Structure

### 1. The list of channels (root page of Chat, **not drawn**)

`selected_channel` always names a channel, so "none is chosen" is the phone's own view state: the page of the channel is
not on the stack of the tab. The root page is then a list, made of the parts of A1:

```text
phone-channels              page; title "Chat", line = the party's name; no back; no action
+- panel                    padding 8, scrolls: a channel row (phone-frame.md) for each text_channels, in their order
```

### 2. A channel (A3)

```text
phone-chat                  page over the list
+- phone-head               back; title = channel name; line = party name; action Members
+- panel                    flex 1, padding 0, clipped at RADIUS_PANEL
   +- phone-messages        flex 1, virtualized list, content at the bottom, padding 12 8 0 8, spacing 18
   +- phone-typing          Row 20, padding 0 8, Caption text_muted, one line; only while somebody types
   +- phone-reply           Row 44, only while the composer answers or edits (section 4)
   +- phone-uploads         Row 56 that scrolls sideways, only with files or while chosen ones are on their way (section 5)
   +- phone-mentions        over the messages, only while a name is written (section 4)
   +- phone-composer        margin 8
phone-bottom                strip (in a voice room) and tabs; both away while the keyboard is up
```

**A message**: Row, fill, spacing 12, padding 0 4: picture 36, round; a Column flex 1, spacing 2:

- Row, spacing 8: author `BodyStrong` `text` (one line, gives way), time `Micro` `text_muted` (`fixed`); then the marks
  `edited` `Micro` `text_muted` and `Pin` 14 `text_muted` where they hold;
- the text, `Body` `text_body`, wraps; mentions and links as the desktop's message draws them;
- images, files, reactions, the line of a failure.

Messages of one author that follow each other within the desktop's rule are drawn as the desktop does it. The gap between messages
is 18. **As built**: the desktop has no such rule and the model says nothing of the kind, so every message has its picture and
its name on both. Mentions and links are part of the text in the model: they are read and not tapped.

| Other rows | Look |
|---|---|
| Day | hairline, the day `Caption` `text_muted` in the middle, hairline; 24 high |
| New messages | the same in `accent`, `chat-new-messages` |
| System line | `Detail` `text_muted`, from the left edge of the texts (48) |
| Load older | plain button, 44 high, centred, `chat-load-older`; first in the list while `has_older` |

**Answer to a message**, over the text: Row 24, a bar of 2 `accent_line`, author `CaptionStrong`, excerpt `Caption` `text_muted`,
one line. A tap goes to that message.

**An image**: at most the width of the text column and 240 high, its own shape, `RADIUS_CONTROL`, on `well`. Without a picture yet
the frame stands empty in 248 x 140 (at 360 wide: the column's width), and does not change size when the picture comes, as
on the desktop. With images off (`can_show`) it is a file card with "Show image". **As built**: the frame is 248 x 140 with a
picture too, which is shown whole in it: a frame of the picture's own shape would change its size when the picture comes.

The frame is a press target also while it is empty: the tap opens the picture at full size (`phone-picture-viewer.md`), whatever a save of the
file is doing.

**A file**: Row, fill x 56, `card`, `RADIUS_CONTROL`, padding 0 0 0 12, spacing 12: sign of the kind 20 `text_secondary`; name
`Control` `text`, one line, and size `Caption` `text_muted`; a button 44 x 44: `Download`, a ring with the percent and
`Close` while it runs, `Check` when it is here, `Retry` after a failure.

**Reactions**: a Row that wraps, spacing 6; a chip 32 high in a target of 44, `RADIUS_CHIP`, padding 0 10: emoji `Control`, number
`Caption`; `chip_mine` when the user is among them.

### 3. The composer

`phone-composer`: Row, fill, at least 52 high, `composer` surface with `RADIUS_MENU`, padding 0 4, spacing 8, align End:

- `phone-attach` 44 x 44, `Attach` 20 `text_secondary`;
- the field, flex 1, `Body`, several lines: grows line by line to 6 (4 in a window lower than 700, 2 below 480), then scrolls;
  padding 11 0 11 0; placeholder `phone-write-in` `text_muted`;
- `phone-send` 44 x 44, `send` surface, `Send` 20 `on_accent`.

### 4. Answering, editing, mentions

- **phone-reply** (**not drawn**): Row 44 over the composer with a hairline over it, padding 0 0 0 12, spacing 8: `Reply` or
  `Edit` 18 `accent`, `chat-replying-to` or `chat-editing` `Caption` `text_secondary` one line, `Close` 44 x 44.
- **phone-mentions** (**not drawn**): over the lower end of the messages, margin 0 8, glass `menu`, `RADIUS_MENU`, padding 4; the rows
  of `mention`, each 44 high: picture 28 or `Members` 20 in the role's colour, name `Label`, second name `Caption`
  `text_muted`. At most 4 are seen, 2 below 700 high; the rest scrolls.

### 5. Files before sending (the cards of files **not drawn**)

**Files on their way** (D14, `phone-uploads-coming`). A phone hands chosen photos over one after another, and one that is not on the device is fetched first:
between the choice and the first card may be seconds or minutes. As long as that lasts, one card stands in `phone-uploads`, after the cards that are
there already: 44 high, as wide as its content, `card`, `RADIUS_CONTROL`, padding 0 14 0 10, spacing 8:

- a box of 28 with lurq's `Spinner` of 20 in it, line 2, `accent` over `switch_track`;
- a Column, spacing 0: `phone-files-coming` `Caption` `text`, `phone-files-coming-hint` `Micro` `text_secondary`; both one line.

It has no percent and no `Close`: the choice tells neither how far it is nor lets itself be stopped. It is no press target.

`phone-uploads`: cards of 44 x at most 220, spacing 8, `card`, `RADIUS_CONTROL`, padding 0 0 0 10: picture or sign 28, name `Caption`,
size or "not sent" `Micro` (`danger_label` after a failure), a line of 2 along the lower edge for the progress, `Close` in a
target of 44.

### 6. The sheet of a message (**not drawn**)

Opens on a long press, detent Content (`phone-frame.md`, Sheets):

```text
+- Row                      spacing 4, six emoji of 44 x 44: the last used ones, filled up with thumbs up and fire first,
|                           then a button 44 x 44 with Emoji: all of them
+- message, shortened       Row: author CaptionStrong, two lines of its text Caption text_muted
+- rows                     each fill x 52, padding 0 12, spacing 12, icon 20 text_secondary, Label text
```

| Row | When |
|---|---|
| `Reply` "Reply" | `may_write` |
| `Copy` "Copy text" | once the platform can copy (see Open questions), and the message has text |
| `Edit` "Edit" | `mine` and `may_write` |
| `Pin` "Pin" / "Unpin" | `can_moderate` |
| `Download` "Download" for each file | has files (the button on the card does the same) |
| `Trash` "Delete message" in `danger_label` | `mine` or `can_moderate`; last |

A message that was not sent has only "Try again", "Copy text", "Delete message". All emoji are the existing picker, in a sheet of
detent Large: search field 48, groups in a Row that scrolls, cells 44 x 44.

### 7. Search and pinned (**not drawn**)

The desktop's header has them; A3 shows only Members. They are not on the phone in version one (Open questions).

## Tokens

All from `phone-frame.md`, and:

| Token | Value | Used for |
|---|---|---|
| `composer` | FFFFFF0F, border FFFFFF24 | the composer, with `RADIUS_MENU` (16) as drawn, not the token's own 12 |
| `send` | accent | send |
| `card` | FFFFFF0F, border FFFFFF1A, radius 12 | files |
| `chip`, `chip_mine` | FFFFFF0F / 1A; accent at 1F / 66 | reactions |
| `accent_line` | accent at 66 | the bar of an answer |
| tint of a message that names the user, tint of a found message | the desktop's | whole row, `RADIUS_CONTROL`, reaching 4 to each side |

## States

| Element | Default | Pressed | Focused | Disabled |
|---|---|---|---|---|
| Message | no fill | after 150 ms of rest `row_hover` behind it, until the finger lifts or scrolls | ring | — |
| Composer | placeholder | — | border `accent_line`, caret `accent` | see "No right to write" |
| Send | `send` | 72 % | ring | nothing to send, or a file with a card is not sent up yet: 0.45, deaf. Chosen files that have no card yet do not hold it (Behaviour, Files) |
| Attach | plain, no surface | 72 % | ring | 10 files, or chosen files are on their way: 0.4, deaf |
| Message being sent | 0.6 | — | — | — |
| Message not sent | line under it: `Warning` 16, `chat-not-sent-why` `Caption` `danger_label`, wraps, and "Try again" 44 high | 72 % | ring | — |

| The page | What it shows |
|---|---|
| No party in front | `phone-no-party` (`phone-frame.md`) |
| Party without text channels | `phone-no-channels` in place of the panel |
| Channel, no message yet | once the state tells it from loading: at the bottom, over the composer, centred: `phone-chat-empty` `Heading`, `phone-chat-empty-hint` `Body` `text_muted` |
| Channel, no message listed but `has_older` | only "Load older messages", at the bottom, over the composer: that nobody wrote would be untrue |
| One message | at the bottom, over the composer; the room over it stays empty |
| Very many | the list is virtualized; older ones come in pages by the button |
| Loading | see below |
| Older ones could not be loaded | the notice of the existing error; the button stays |
| Connection lost | the panel of A12 over the messages; they stay readable and scroll; the composer is 0.4 and deaf, the text in it stays. The card "Getting your files" stays too: it is the phone that is busy |
| No right to write | see below |

**Loading**: `Chat.loading` says that the first messages are still coming: `Chat.items` is empty then and when nobody wrote. While it
loads, `phone-chat-loading` `Body` `text_muted` in the middle, only after 600 ms; then the messages, or the empty text. A first
page that did not come leaves it loading: `phone-chat-empty` could be untrue.

**No right to write**: `Chat.may_write` says it, as far as the client knows. The composer gives its place to one sentence in the same
box, higher where it takes two lines: `Lock` 18, `phone-may-not-write` `Detail` `text_muted`. A draft stays for when the right
is back. What the client does not know, a timeout or the slow mode, the party answers: the message stays as "not sent" with
`chat-error-channel`, `chat-error-timeout` or `chat-error-slow-mode`.

## Behaviour

**Opening.** A tap on a channel pushes its page (`phone-frame.md`, Pages). A chat opens at its newest message. While the
user is at the end, new messages keep it at the end; further up the list stands still, and a round button
44 x 44 (`overlay_panel`, `ArrowDown` 20, a dot `accent` once something new came) stands 8 over the composer at the right
(**not drawn**). It leads to the end. In an older part of the chat (`Chat.has_newer`: an answer led far up, or so many older ones
came that the newest were let go) it stands there wherever the list is, also at its end: what comes does not show in that part.

What is new is what comes after the last line the party had listed. An own message on its way or not sent stays last without
hiding that, and the answer of the party to one is not new. A line that somebody joined sets no news dot, and does not stop
the list from staying at its end: a list at its end stays there with such a line too.

Further up, what is in view keeps its place in every frame while rows over it come and go: older messages, a deleted one, a
day, the oldest that a full chat lets go for a new one. The first row in view that is still there is the one that stays.

**Read** is what arrives while this page is in front, and only then (`phone-frame.md`, "Tab and view stay in step").

**Back** leads to the list of channels, always: also when the channel was opened from the party's page. It is a page of
the tab Chat, and Parties still shows the party when the user goes there.

**Writing (A11).** A tap on the field brings the keyboard. In one motion with it (the window tells the new safe area; no
motion of its own runs against it):

- strip and tabs go; the panel ends 8 over the keyboard;
- the messages move up with the panel: the last one stays over the composer when the user was at the end;
- in a voice room the line under the title becomes `phone-in-voice` ("In voice: General") in `accent`, and Members gives its
  place to the microphone (`Mic` / `MicOff`, looks of the strip's button): talking has to be possible to stop while writing.
  Outside a room nothing changes. On the way into a room the line is `phone-going-in` in `text_muted`, and while nobody hears the user it is
  `voice-unheard` in `idle`, both with the microphone beside them: the strip that says so elsewhere is away here (`phone-frame.md`, Voice strip).

The keyboard goes by a scroll of the messages downward by a finger, by a tap on the messages, or by back. The draft stays.
In a window lower than 480 the head goes too while the keyboard is up, and the composer is 44 high.

**Return** starts a new line: the keyboard of a phone has no other key for it. Sending is the button. With a keyboard that is
connected, Enter sends and Shift + Enter starts a line, as on the desktop.

**After sending** the field is empty and keeps the keyboard; the list goes to the end; `Haptic::Light`.

**A long press on a message** (half a second, `Haptic::Medium`) puts the keyboard away and opens its sheet. It works on the
whole row, also on an image. Text is not selected on the phone. A tap on a message does nothing, except on what is in it:

| Tap on | Does |
|---|---|
| picture or name of the author | their sheet (A7) |
| a mention | the sheet of that member |
| a link | opens it as the desktop does |
| an image | opens it at full size: `phone-picture-viewer.md` |
| a reaction | adds or takes back one's own |
| the bar of an answer | goes to that message and lights it |

**A picture at full size** has a spec of its own, `phone-picture-viewer.md`: the state's viewer (`OpenPicture`) in the look of A10. It is no view state of
the phone any more, and it brings the full picture, not the small copy.

**Swipe.** A row is not swiped: the way back from the edge and the long press are enough, and one hidden gesture less.

**Files.** Attach opens the system's own choice of a file or a photo. How the choice is offered is the platform's; the layout knows
one button. Up to 10 files wait over the composer; the message goes once all of them are there.

Between the choice and the cards (D14):

- The card "Getting your files" comes when that has lasted 300 ms, by `Enter::Fade`, and the cards of the files take its place at once. When
  nothing was chosen, it never comes.
- It belongs to the channel the files were chosen for. In another channel it is not seen, and Attach is off there all the same: one choice is open at a time, and
  a second one would be answered with nothing.
- **Send stays alive** for a text and for files that have their card. The files still on their way go with the next message. If Send waited for
  them, somebody whose photo comes from far away could write nothing for minutes, without a way to stop it.
- A file that does not come leaves no card. Where the platform tells it, a notice says so, as for other files that cannot be read.

The state has to say that chosen files are on their way, and for which channel: set when the choice was made, not when the choice opens, and taken
back when `ChooseFiles` answers, with files or without. What the platform cannot tell apart (whether the user still chooses) is no reason to show
the card: then it shows once the choice is off the screen.

**Drafts** belong to their channel as the state keeps them. Going to another tab and back keeps text, keyboard down.

**Motion**: a new message by `Enter::Row`, the lines over the composer by `Enter::Fade` and `Exit::Fade` with the layout at once; mentions by
`Enter::MenuAbove`. On opening nothing moves in: `Arrivals` as on the desktop.

**Focus order**: back, title, Members or Mic, messages from the newest upward, attach, field, send, strip, tabs.

**What a screen reader is told** (names are set, nothing is heard yet: `phone-frame.md`): an image is a button called `control-open-picture` with the
file's name; the card "Getting your files" is a status with both of its lines, to be said once when it comes; Attach keeps its name while it is off.

**Sizes**: 360 x 640 with the keyboard up (about 260) leaves 5 lines of messages over the composer; that is why the composer
grows to 4 lines there. 390 x 844 and 430 x 932 as drawn, texts wrap later. Sideways with the keyboard up: 2 lines of the
composer and what is left of the messages. What gives way first: the messages; then the lines over the composer (typing,
then uploads, which scrolls); the composer never.

**As built**: the lines over the composer come by `Enter::Fade` and go at once, without `Exit::Fade`. The keyboard goes by a scroll of
the messages in either direction. The Members of a channel are a page of the tab Chat of their own, so that back leads to the
channel and not to the tab Parties. The keyboard's focus goes through the messages in the order they stand in, with the arrows.

## Commands

| What the user does | Sent |
|---|---|
| Tap a channel | `SelectChannel(id)`; the page is view state |
| Back to the list | view only |
| Write | the draft is a signal, `draft_signal()`; `SetMentionQuery`, `PickMention(Some(i))`, `CloseMentions` |
| Send | `SendDraft` |
| Attach, take away | `AttachFile`, `RemoveUpload(id)` |
| Long press on a message | `OpenMessageMenu(id)`; put away: `CloseMenus` |
| Reply, edit, and leave them | `ReplyTo(id)`, `EditMessage(id)`, `CancelReply`, `CancelEdit` |
| React from the row of six | `React { message, emoji }`; then `EmojiUsed(emoji)` as the picker does |
| All emoji | `model.open_reaction_picker(id)`, as on the desktop |
| Tap a reaction | `ToggleReaction { message, index }` |
| Copy, pin, delete, try again | `CopyMessage`, `TogglePin`, `AskDeleteMessage` (its question is a sheet), `RetryMessage` |
| Load older ones | `LoadOlderMessages` |
| The bar of an answer | `JumpToMessage(id)` |
| Files and images | `DownloadAttachment(id)`, `CancelDownload(id)`, `ShowImage(id)` with images off |
| Author, mention | `ToggleProfileCard(user)` |
| Mic in the head | `ToggleMute` |
| Tap an image | `OpenPicture(attachment)`; the rest in `phone-picture-viewer.md` |
| Scroll, keyboard | view only |

**State shown**: `text_channels`, `chat`, `me`, `mention`, `recent_emoji`, `reconnecting`, that chosen files are on their way (new), the signals of the draft and the picker.

**Texts that exist**: `control-chat`, `chat-new-messages`, `chat-load-older`, `chat-edited`, `chat-not-sent`, `chat-not-sent-why`,
`common-try-again`, `chat-show-image`, `chat-replying-to`, `chat-editing`, `chat-file-not-sent`, `chat-file-here`,
`chat-file-not-saved`, `chat-typing-one`, `-two`, `-many`, `message-menu-reply`, `-copy`, `-edit`, `-pin`, `-unpin`, `-delete`,
`-react`, `emoji-*`, `control-attach-file`, `control-send`, `control-remove-upload`, `control-download`, `control-stop-download`,
`control-members`, `control-open-picture`, `common-close`, `voice-unheard`, `delete-message-title`, `delete-message-body`, `chat-error-*`.

**New texts** in `l10n/en/ui/phone.ftl`:

| Key | Text |
|---|---|
| `phone-write-in` | Message { $channel } |
| `phone-in-voice` | In voice: { $room } |
| `phone-chat-loading` | The messages are on their way. |
| `phone-chat-empty` | Nothing here yet |
| `phone-chat-empty-hint` | Write the first message. |
| `phone-to-newest` | To the newest message (name of the round button) |
| `phone-may-not-write` | You may read this channel, but not write in it. |
| `phone-files-coming` | Getting your files |
| `phone-files-coming-hint` | Photos can take a while |

## Assets

Icons that exist: `Hash`, `Attach`, `Send`, `Reply`, `Edit`, `Copy`, `Pin`, `Trash`, `Emoji`, `Download`, `Check`, `Retry`, `Close`,
`Warning`, `Lock`, `ArrowDown`, `Members`, `Mic`, `MicOff`, `File*`. No pictures.

## Needs new lurq component

None. From lurq 0.85.0: the virtualized list, `Sheet`, `TextInput` (several lines), the choice of files and photos,
`on_long_press`, `safe_area().keyboard`. Read, not tried.

To check early: that a list which stands at its end stays there while the keyboard comes up, and that a long press on a text
with links opens the sheet and not the link.

## Open questions

1. **Loading** and **no right to write** are in the state since this was built (`Chat::loading`, `Chat::may_write`); the desktop does not
   use them yet.
2. **Copying a text**: `docs/architecture/18-ios-client.md` expects `CopyMessage` to fail on a phone until step 8. Until it works the row
   "Copy text" is not drawn.
3. **Search and pinned messages** have commands (`ToggleSearch`, `TogglePinned`) and no place in the drawing. Version one leaves them
   out; they need a drawing.
4. **Emoji in a message**: the desktop's composer has a button for them, the drawing has none. The keyboard of a phone has its own, so
   it is left out.
5. **Reporting a message or blocking somebody** exists nowhere in Parties, and app stores ask for it. It is a function
   first, then a row in the sheet of a message and of a member.
6. **Send while chosen files are on their way** stays alive, and those files go with the next message. The other way (Send waits) keeps text and
   photos together, but needs a way to give the files up, which the choice of a phone does not have.
