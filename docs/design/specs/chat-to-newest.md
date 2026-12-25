# The button to the newest messages

Source: `design/chat-to-newest.mazok`, section "Chat", frames:

| Frame | Node id |
|---|---|
| New messages came / 864 | `jtxthf` |
| Nothing new, a panel up / 864 | `r5s98i` |
| At the end / 864 | `qab9fg` |
| Narrow, list of names / 412 | `casyj4` |
| Narrow, typing, reply and files / 412 | `h08av9` |
| Narrow, emoji / 412 | `iy9kg6` |
| Parts and states | `lcf82c` |

Component: set "To the newest". What is called "Behind / ..." is the chat as it is, in outline, and no design of it. The widths
are those of the middle panel.

Brief: the chat no longer scrolls by itself while one reads further up. A small round button in the corner of the messages
says how many came, and a press goes to the newest.

## When it is there

**The end is in view** while at most `END_NEAR` = 24 px of the messages lie below the lower edge of the list. The same measure
decides whether the chat follows a new message, so that there is no place where it neither follows nor counts.

| Where the user is | Something new | The button |
|---|---|---|
| The end is in view | - | None: new messages follow by themselves |
| Above the end | Nothing | None, until the end is one height of the list away; then the quiet one |
| Above the end, however little | Yes | The one with the count, at once |
| In a part of the chat that does not reach the newest message (`has_newer`) | Nothing | The quiet one |
| The same | Yes | The one with a dot |

- Once it is there it stays until the end is in view. It does not come and go at the height of one panel.
- It goes when the end comes into view, whether by a press, by scrolling, or because the user sent a message, which leads to the
  end as today.
- A chat that is shorter than its panel never has it. A chat that is opened starts at its end, without it.

**What counts as new**: messages of others that came since the end was last in view. Not the user's own, not the lines of the party
("Nadia joined"), and not a message that was deleted meanwhile. A message that was changed or got a reaction is not new. Messages loaded
with "Load older messages" are not new either.

**The number**: 1 to 99, then "99+", the rule of the list of channels (`TextChannel::MAX_COUNTED_MENTIONS`).

**The dot**: the window of a chat holds 400 messages at most. Who paged far back or jumped to an old message has a
window without the newest ones, and the engine then says only that something came, not how many. The button says as much.

## Structure

Sizes are logical pixels. The messages get a Stack around them; nothing else in the panel changes.

```text
chat
+- chat-header
+- Stack, FILL, flex 1                           new: around what message_list gives
|  +- the messages, as today
|  +- chat-to-newest                             Stack, 32 by 44, absolute: 20 from the right, 8 from the bottom
|     +- disc                                    button 32 by 32 at (0, 12), glass(tokens.menu), RADIUS_MENU: a circle
|     |  +- Icon::ArrowDown 16, centred
|     +- the count or the dot                    pointer_events_none, centred over the upper edge of the disc
|        count: Row, height 18, least width 18, padding 5, radius 9, fill accent; MicroStrong, on_accent; at y 0
|        dot:   8 by 8, radius 4, fill accent; at y 8
+- typing line                                   only while somebody types
+- composer
```

- The whole of it, count and disc, is one control: a press on the count is a press on the button.
- The count is the `mention-badge` of a channel row, same size, colours and role. "99+" is 32 wide, as wide as the disc.

### Why it stands there

It belongs to the messages and not to the composer. The typing line, the reply bar, the chips of files and a field of six lines all
take their room from the messages, so the button goes up with the lower edge of the messages and never lies on one of them.

| What | Its place | Room to the button |
|---|---|---|
| Newest lines | shown only at the end, where the button is not | - |
| List of names, 320 wide from 16 | at 412: up to 336 | the button begins at 360: 24 |
| Emoji picker, 332 wide | ends 62 from the right edge of the panel, at any width | the button begins 52 from it: 10 |
| Scroll bar | at the right edge | the button ends 20 from it |
| Lists of the header (pins, search) | over the messages and the composer | they cover the button, as they cover the messages |
| Menus of a message, of a picture | popups | they lie above the button |

The words begin at the left, so the corner at the right is where the least is read. What it can cover is the end of the last lines of a
long message; a turn of the wheel frees them. It keeps its place at any width: at 412 and at 864 alike 20 from the right.

The list of names would touch it in a panel under 388. The narrowest one is 444 (a window of 1020 with both side panels).

## Tokens

| In the design | In the client | Value |
|---|---|---|
| `color/menu`, `color/menu_line`, `shadow/menu` | `menu` | the glass of every menu |
| `color/menu_hover` | `control_hover.fill` over `menu` | `#FFFFFF1F` over the glass |
| `color/accent`, `color/on_accent` | the same | `#8FDCFF`, `#0A0A0C` in the light Night |
| `color/text`, `color/text_muted` | the same | `#F4F4F6`, `#A8A8AD` |
| `shadow/focus` | `ringed` (`focus_ring`, 2 px, 2 inside) | accent, lighter |
| `radius/menu` | `RADIUS_MENU` | 16 |

No new token, no new text role. The other colours of the file draw the chat behind.

## States

| State | Disc | Arrow | Above it |
|---|---|---|---|
| Quiet | glass of a menu | `text_muted` | nothing |
| With new messages | the same | `text` | the count |
| New ones, number not known | the same | `text` | the dot |
| Hover, of each | `control_hover.fill` over the glass; the pointer is a hand | as it was | as it was |
| Pressed | all of it dims, as every `pressable` | | |
| Focused (keyboard) | the ring inside the edge of the disc | as it was | as it was |
| Disabled | does not exist | | |
| Waiting for the newest messages (`has_newer`, after a press) | stays as it is; a second press does nothing | | |

**A new message that mentions the user** does not change the button. The message is tinted where it stands, the press leads
to the end past it, and the row of the channel counts mentions as long as they are not read (see below).

## Behaviour

**A press** shows the end of the chat at once. Where the window lacks the newest messages they are fetched first; the button
stays until they are there, then the list jumps. If that fails, the notice says what `failed_go_newest` says today,
and the button stays.

**The keyboard goes to the composer** after a press, by pointer or by key, as after everything else in the chat after
which one goes on writing. What was written there, and the caret, stay. If the button goes for another reason while it has the
keyboard, the keyboard goes to the composer too.

**Keys**

| Key | What it does |
|---|---|
| Tab | From the messages to the button, then to the paperclip. Shift+Tab from the paperclip comes to it |
| Enter, Space | A press |
| End, in the messages | As today: the newest message. The button goes, for the end is in view |

**Its name**, as a tooltip and for a screen reader (`named`): "Go to the newest messages"; with a count "3 new messages. Go to
the newest"; with the dot "New messages. Go to the newest". Past 99 it says "More than 99 new messages. Go to the newest". New
messages are not read aloud by the button.

**Motion**

| What | How |
|---|---|
| It comes | `Enter::Fade` |
| It goes | `Exit::Fade`; while it fades it takes no press |
| The count or the dot comes | `Enter::Fade` |
| The number changes | at once: no bounce and no counting up |
| Another channel | none: it is there or not from the first frame |

With reduced motion the same fades, as `Motion::Reduced` has them. The list itself jumps in every case.

**Around it, in the list**

- At the end, the chat follows a new message, and stays at its end when the room for the messages changes: the typing line, the
  reply bar, chips, a field that grows, another size of the window.
- Above the end nothing moves the messages: neither a new message nor any of these. The upper edge of what one reads stays.

**What is read.** Today a chat on show counts as read up to its newest message at once, because it always followed it. That does not
hold any more: a message below the view was not seen. So the chat is read up to the newest message when the window is
looked at **and the end is in view**. Until then the channel keeps its dot, or its number of mentions, in the list. The rule "New
messages" stays where it is today.

## Texts

| Key | English | |
|---|---|---|
| `control-chat-newest` | Go to the newest messages | new |
| `control-chat-newest-count` | { $count -> [one] 1 new message. Go to it *[other] { $count } new messages. Go to the newest } | new |
| `control-chat-newest-many` | More than { $count } new messages. Go to the newest | new |
| `control-chat-newest-some` | New messages. Go to the newest | new |

The number on the button is `99+` past 99, made as `TextChannel::mention_badge` makes it.

## Commands

| What happens | Command |
|---|---|
| A press | **new**: `ShowNewestMessages`. Where the window has newer messages it does what a press on the selected channel does (`reselected`: `ChatCall::JumpToLatest`); in every case the panel goes to the end |
| The end comes into view, or leaves it | has to reach the owner of the state, which decides what is read (`chat_upkeep`). Sent when it changes, not with every scroll |

Only the view of the panel changes: how far it is scrolled, and since which message it counts.

Document 08 says in "Read is on show" that the window is not told how far the list is scrolled and that the panel follows the newest
message. Both change with this.

## Assets

`Icon::ArrowDown`, which is there.

## Needs new lurq component

None. `ScrollState` of lurq 0.85 says where the list is (`scroll_y`, `content_height`, `viewport_height`), keeps it at its end
(`set_sticks_to_end`, `stick_to_bottom_if_near_end`) and goes there (`scroll_to_bottom_pending`). No public call that glides was found:
the list jumps.

## Decided

- A round button with a count, not a bar with words: it covers least, has one size with 1 and with 99+, and stays clear of
  the list of names at 412. The words are in its tooltip.
- Quiet from one height of the list: nearer than that the wheel is as quick.
- The accent only for what is new, so that the quiet button does not ask for attention.
- The dot instead of a guess where the number is not known.

## Open questions

None that changes the layout.
