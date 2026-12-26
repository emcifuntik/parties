# Sounds and notifications, set apart

Source: `design/notification-settings.mazok`, section "Settings", frames:

| Frame | Node id |
|---|---|
| A new client / 1440 | `h16hz8` |
| A new client / 1020 | `mhb0e1` |
| The whole page / two columns | `kmyeh2` |
| The whole page / one column | `2i6pvg` |
| The sound is off | `ap2rkf` |
| Do not disturb | `1sbrso` |
| A setting in each state | `ntq5hv` |

Components: sets "Setting switch", "Sounds", "Notifications". What is called "As today / ..." or "Behind / ..." is the client as it is, and
no design of it: only the places of those cards change.

Brief: on the page App and notifications of Settings the card "Notifications" becomes two cards, "Sounds" and "Notifications", each with
switches of its own. A new client has the three sounds on and the four notifications off.

## Structure

Sizes are logical pixels. Everything is made of what `settings_app.rs` has: `described_settings_card`, `switch_setting`, `list_setting`,
`setting`, `slider` with `percent_behind`.

```text
settings-app
+- settings-sounds                    described_settings_card, "Sounds"
|  +- app-sound-mentions              switch, 36 high
|  +- app-sound-room                  switch, 36
|  +- app-sound-streams               switch, 36
|  +- app-sound                       list, 200 by 44, Icon::Speaker, as today
|  +- app-sound-volume-row            slider and percent in 200, 36 high, as today
+- settings-notifications             described_settings_card, "Notifications"
   +- app-notice-mentions             switch, 36
   +- app-notice-room                 switch, 36
   +- app-notice-streams              switch, 36
   +- app-notice-own-stream           switch, 36
```

- Both cards **always** have the line under their title. So the first three rows of the two are level, and an event is read across: heard on
  the left, shown on the right.
- Heights: Sounds 432, Notifications 356, with their lines on one line each.
- The ids are a proposal, except those that exist today (`settings-notifications`, `app-sound`, `app-sound-volume`,
  `app-sound-volume-row`, `app-sound-volume-value`), which stay.

### Order of the cards

Two columns, from a window of 1360 (`TWO_COLUMNS_FROM`), each `flex 1`, 12 between the cards and between the columns:

| First column | Height | Second column | Height |
|---|---|---|---|
| Sounds | 432 | Notifications | 356 |
| Language, only with several languages | 139 | Updates, only with an updater | 207 |
| Diagnostics | 367 | Start-up and window | 267 |

In a window of 1440 by 900 the columns are 811 and 854 high (962 and 854 with Language). Sounds begins at (288, 160), Notifications at (864, 160), both
564 wide.

One column, below 1360: Sounds, Notifications, Language, Updates, Start-up and window, Diagnostics.

`split` alone does not give that order: it puts the second column under the first, and Diagnostics would part Sounds from Notifications. So the
page makes the cards once and places them by `tokens.fit.narrow`: all in one column, or in the two above.

**The page scrolls at 1440 by 900 now**, by 126. The cards the owner asked for and Updates are whole on show without scrolling.
Nothing of the page fits without it: today's cards with an updater take 630 and 646 of 728, and the new card needs 356.

At 1020 by 640 the cards are 720 wide and Sounds is whole on show (160 to 592). Notifications begins at 604, so that its title is cut by the edge of the
window and says that there is more.

## Tokens

No new token and no new text role.

| What | In the client |
|---|---|
| Card | `panel_reading`, `CARD_PADDING` 28 |
| Title, the line under it | `HeadingPage` in `text`, `Detail` in `text_muted` |
| Name of a setting, the line about it | `Label` in `text`, `Caption` in `text_muted` |
| Line between settings | `hairline`, `DIVIDER_GAP` |
| Switch | `accent` and `on_accent`, or `switch_track` and `switch_knob` |
| List, slider | `field`; `switch_track`, `accent`, `slider_thumb` |
| Ring of the keyboard | `focus_ring` |
| A control without effect | `UNAVAILABLE`, 0.45 (`settings_voice.rs`) |

## States

### A setting with a switch

| State | What changes |
|---|---|
| Hover | The pointer is a hand. Nothing else, as today |
| Pressed | All of the row dims to 0.72 (`pressable`) |
| Focused | The ring inside the edge of the row, as today |
| On, off | The knob slides and the track blends, as today |
| Without effect | Only in the card Sounds, see below |

### The card Sounds

| State | The line under the title | The rows |
|---|---|---|
| A sound is chosen | `app-sounds-hint` | All work |
| The sound is "Off" | `app-sounds-off` | The three switches and the volume are without effect |
| Do not disturb is on | `app-sounds-do-not-disturb` | All work, and keep what they are set to |
| Both | `app-sounds-off` | As with "Off": nothing plays at all, which is the stronger of the two |

**Without effect** is what the page Voice and audio does without a microphone: opacity `UNAVAILABLE`, class `inert`, `inert(true)`,
`pointer_events_none()`. It lies on the whole row, name and line included; the lines between the rows keep their colour. The
switches go on showing what they are set to, and that comes back when a sound is chosen. The row "Sound" itself always works: it is the way back.

"Off" comes from `AppSettings::sounds`. At a volume of 0 nothing plays either, but the rows do **not** dim: the slider says 0% beside them, and rows that dim
under a drag would flicker.

### The card Notifications

| State | The line under the title | The rows |
|---|---|---|
| Otherwise | `app-notifications-hint` | All work |
| Do not disturb is on | `app-notifications-do-not-disturb` | All work, and keep what they are set to |

Do not disturb dims nothing: it is chosen elsewhere and for a while, and what is set here counts again after it. "Off" is chosen in the card itself and stays.
The sound "Off" changes nothing in this card.

### A new client

Sounds: all three on, "Soft chime", 100%. Notifications: all four off.

There is no empty, loading or failed state: the settings are there from the first frame. The card Notifications does not say whether the system lets Parties show any
(see "Open questions").

## Behaviour

- A press anywhere on a row turns its switch. It counts from the next event on, with no button to save.
- Each of the seven switches works alone. None turns another one.
- The user's own actions, connecting and disconnecting keep their sounds whatever the three switches say. Only "Off" or a volume of 0 silences them.
- Keys: Tab goes through the first column from top to bottom, then the second; in one column from top to bottom. Space and Enter turn a switch. With the
  sound "Off" Tab goes from the navigation to the list "Sound" and from there to the next card.
- Choosing "Off" from the list leaves the keyboard on the field, as today.
- Dimming and its end are at once, as on the page Voice and audio.
- Nothing moves when a state changes: in English every line under a title is one line high at every width from 1020. In a language where one wraps, the card
  grows as every card does.

**Names for a screen reader.** Two pairs of rows have the same title, so each switch is `called` by its title and what it is about: "Mentions, sound" and
"Mentions, notification".

## Texts

All in `l10n/en/ui/settings.ftl`.

| Key | English | |
|---|---|---|
| `app-sounds` | Sounds | new, title |
| `app-sounds-hint` | What you hear when others do something. | new |
| `app-sounds-off` | The sound is off, so nothing plays. Choose one below. | new |
| `app-sounds-do-not-disturb` | Do not disturb is on: you hear only what you do yourself. | new |
| `app-notifications` | Notifications | stays |
| `app-notifications-hint` | Your system shows these while Parties is in the background. | new |
| `app-notifications-do-not-disturb` | Do not disturb is on: no notifications are shown. | new |
| `app-event-mentions` | Mentions | new, in both cards |
| `app-event-streams` | A stream started | new, in both cards |
| `app-event-streams-hint` | Someone in your room shares a screen or a camera. | new, in both cards |
| `app-sound-mentions-hint` | When someone @mentions you in a chat you are not looking at. | new |
| `app-sound-room` | Someone joins or leaves your room | new |
| `app-sound-room-hint` | One sound for joining, another for leaving. | new |
| `app-notice-mentions-hint` | When someone @mentions you. | new |
| `app-notice-room` | Someone joins your room | new |
| `app-notice-room-hint` | Says who it is and which room. | new |
| `app-notice-own-stream` | Your own stream lags | new |
| `app-notice-own-stream-hint` | When your computer can't keep up, for example in a game. | new |
| `app-sound` | Sound | stays |
| `app-sound-hint` | Also plays when you mute or join a room. | changed |
| `app-sound-volume`, `app-sound-volume-hint` | Sound volume; How loud the sounds play. | stay |
| `app-switch-of-sound` | { $event }, sound | new, for a screen reader |
| `app-switch-of-notification` | { $event }, notification | new, for a screen reader |

**On a Mac** every text is the same: "Your system" stands for Windows and macOS alike, and none of them names a place on the screen.

## What of the present page goes

- The card "Notifications" as it is, with sounds and notifications under one switch.
- The keys `app-do-not-disturb`, `app-notify-mentions`, `app-notify-joins`, `app-notify-streams` and the three `-hint` of them.
- `AppSwitch::NotifyMentions`, `NotifyRoomJoins`, `NotifyStreams` with their slugs. In their place are seven switches; `AppSwitch::ALL` is in the order of the
  page: the three sounds, the four notifications, then the others as today.
- The line of document 08 that App and notifications has 31 pixels left at the height the design is drawn at: it scrolls now. That Storage is a page of its own stays.

Updates, Language, Start-up and window and Diagnostics change nothing but their place. The button "Features" goes with the card Updates.

## Commands

| What the user does | Command |
|---|---|
| Turns one of the seven switches | `SetAppSwitch(AppSwitch, bool)`, as today |
| Opens the list of sounds, chooses one | as today (`ListField::NotificationSound`) |
| Moves the slider | the signal of the volume, as today |

Which line is under a title, and what is dimmed, follows from `AppSettings` (`sounds`, `do_not_disturb`) and is no state of its own.

## Assets

`Icon::Speaker` and `Icon::CaretDown`, which are there.

The sound of a mention is made by `sounds/generate.py`. For its author: as short as the others and told apart from someone joining, since the two may come
within a second of each other.

## Needs new lurq component

None.

## Decided

- Two cards side by side, not one card with two switches in a row: no new widget, and each card has room for its own line.
- The two cards share titles where the event is the same. "Joins or leaves" stands only at the sound, for a notification of someone leaving does not exist.
- Diagnostics goes under Sounds, and Updates under Notifications: so the columns differ by 43, and Updates stays on show without scrolling.
- With "Off" the rows dim and cannot be pressed, and the title line says why and what to do. With Do not disturb they stay as they are.
- "Sound" stays under the three switches, although it rules over them: above them the rows of the two cards would not be level.
- The own stream is the last of the four, under the three events that both cards have.

## Open questions

None that holds up the work. Two for later:

- If the user forbade the notifications of Parties in Windows or macOS, a switch here is on and nothing shows. The card does not know it. Saying so would need
  a question to the system that the client does not ask today.
- The ring of the keyboard touches the first letter of a setting, for a row has no space at its sides and the ring lies inside its edge. This is read from the
  code of today (`ringed`, `laid_out`), not seen in a running client, and is not changed here.
