# Phone: the menu of a party and a join code

Source: `design/parties-phone.mazok`, section "A · Tabs" — frames: A1 Party (`n09qgd`, new in it: button More `63ochl`),
A17 Party menu (`j1z58v`), A18 Join code, before (`blfavl`), A19 Join code, made (`1h8nnn`). Sets: Icon button, Setting
row, Wide button; new in Icon two: `copy` (`v3xt25`).

Brief: how somebody on a phone invites a person to a party, copies its address, and leaves it.

Built on `phone-frame.md`: page, head, sheets, sizes of text, notices, motion. This spec answers its open question 2 and
adds one action to the head of A1. "**Not drawn**" marks what this spec adds. The settings of a party are not on the
phone in version one: there is no row for them.

**Needed first: copying a text.** Every row and button here that copies does nothing, and says nothing, until the client is
given a clipboard (`LiveOptions::clipboard`). Until then they are not drawn, and neither is "Create a join code": a code
that cannot be copied is of no use. "Leave party" does not wait for it. With no row left, More is not drawn either.

## Structure

```text
phone-head of A1            back, title (flex 1, ellipsis), Members, More
+- phone-party-more         icon button 44 x 44, icon More, after Members, spacing 12

phone-sheets                the one host; three contents more
+- phone-party-menu         while party_menu_open
|  +- Row                   spacing 12, align Center: picture 48 (as in a party row), name HeadingLarge flex 1, one line
|  +- group                 "Create a join code" (Ticket, Next at the end), hairline, "Copy address" (Copy)
|  +- group                 "Leave party" (Leave), icon and label in danger_label
+- phone-code-draft         while prompt is JoinCode and not is_made()
|  +- Column                spacing 6: "New join code" HeadingLarge; hint Body text_secondary, wraps
|  +- field "Note"          label Control text_secondary, 6 over the box: fill x 52, padding 0 14, Body
|  +- group                 "Role" with its value, hairline, "Expires in" with its value; both with Next, no icon
|  +- Column                spacing 8: "Create code" accent, "Cancel" plain
+- phone-code-made          while prompt is JoinCode and is_made()
   +- "Join code"           HeadingLarge
   +- Row                   spacing 12, align Start: Warning 22 idle; "You see this code only now…" Body
   |                        text_secondary, flex 1, wraps
   +- phone-code            Column, fill x hug, padding 16 12, align Center: one CodeBody line for each lines()
   +- validity              Detail text_muted, centred, wraps
   +- Column                spacing 8: "Copy code" accent with Copy; "Copy link" plain with Copy; "Close" plain
```

- A **group** is a Column, fill, `control` with its border, `RADIUS_BLOCK`, padding 0 16. Its rows are setting rows: fill x
  52, spacing 12, icon 20 `text_secondary`, name `Label` `text` flex 1, value `Control` `text_muted`, `Next` 16.
- All three sheets have the look, the padding 24 16 S 16 and the spacing 16 of `phone-frame.md`, detent Content, at most
  Large, and scroll when higher. The made code has no grabber, because it cannot be dragged away.
- `lines()` cuts a code into lines of nearly the same length, at most 30 characters; a code has at most 292, so 10 lines.
  It is drawn whole and never shortened. It is no text field and takes no focus.

**The list of a choice (not drawn).** A tap on "Role" or "Expires in" opens the list of the desktop (`open_list`), shown in
the same sheet in place of the draft: head Row with an icon button `Previous` 44 and the name of the choice
`HeadingLarge`; under it a group with one row of 52 for each option, `Label`, `Check` 20 `accent` at the end of the chosen
one. The draft keeps its note meanwhile.

**The choices**, as the client offers them (`live/lists.rs`):

| Choice | Options | At first |
|---|---|---|
| Note | free, at most 64 characters, may stay empty | empty |
| Role | every role of the party but the owner's, highest first | `everyone` |
| Expires in | 1 hour, 24 hours, 7 days, 30 days, as far as the party allows, and the party's own maximum | 7 days, where allowed |

How often a code works is not asked: the client always makes a code for one person. The hint says so.

## Tokens

All from `phone-frame.md`; nothing new in the theme.

| Token | Value (Night) | Used for |
|---|---|---|
| `menu` opaque, `scrim`, `RADIUS_SHEET` | 12171F, 05070A99, 28 | the sheets |
| `control` and its border, `RADIUS_BLOCK`, `RADIUS_CONTROL` | FFFFFF14, FFFFFF1F, 14, 12 | groups; box of the code |
| `field`, `hairline` | as in `phone-people-and-you.md`; FFFFFF at 14 | box of the note; between two rows |
| `danger_label` | FF938D | "Leave party" |
| `idle` | FFC533 | the sign beside "You see this code only now" |
| `send`, `on_accent` | accent | "Create code", "Copy code" |

The drawing's new token `font/code` (Geist Mono) is the family that `CodeBody` has already.

## States

| Element | Default | Pressed | Focused by keyboard | Disabled |
|---|---|---|---|---|
| More | icon button plain | 72 % | ring | never |
| Row of a group | no fill | `row_hover` behind the row | ring | 0.4, deaf |
| Note | placeholder `text_muted` | — | border `accent`, caret | never; takes nothing past 64 characters |
| Wide button | as named | 72 % | ring | 0.4, deaf |

| Situation | What is drawn |
|---|---|
| Without the right to make codes (`party.access.create_codes`) | the row "Create a join code" is left out, with its hairline |
| The user owns the party (`party.owned`) | "Leave party" is left out with its group: an owner cannot leave |
| Connection lost, menu open | "Create a join code" 0.4 and deaf; the other two work |
| Connection lost, draft open | the draft stays and can be filled in; "Create code" 0.4 and deaf until the connection is back |
| Connection lost, code made | everything stays: the code is on this device |
| The code is being made | today: no sheet, until the answer opens A19. See Open question 3 |
| Only `everyone` to choose | the row "Role" is left out |
| Many roles | the list scrolls in the sheet |

## Behaviour

**Opening.** More opens the menu. "Create a join code" and "Leave party" close it and open the next sheet: one goes down,
the other comes up, never two at once. "Copy address" closes the menu, and the notice "Address copied" says it is done.

**The draft** takes no focus by itself, so the keyboard does not cover it at once. With the keyboard up the sheet ends at
its upper edge and scrolls until the note is seen; the keyboard's own button for "done" puts the keyboard away and sends
nothing. A finger that drags the sheet down, or a tap beside it, is "Cancel".

**The made code goes away only by "Close".** A tap beside it, a drag and back do nothing (`WayOut::Stays`;
`dismissable(false)`): the code cannot be shown again. After copying, the sheet stays, so that the link can be copied too.
The notices stand over the sheet.

**Leaving** asks first, with the question that exists (`Prompt::Confirm`). Without a connection the question is the other
one: "Remove from this device". When it is accepted, Parties goes back to Your parties.

**When making the code fails**, a notice says "Could not create a join code." with the reason. The draft is gone, with the
note (Open question 3).

**When the connection is lost in between**: the client says it could not make the code, but the party may have made it. Nobody
has seen that code; it runs out by itself, counts among the open codes of its maker until then, and can be taken back
only on the desktop, in the settings of the party. If the party ends the session for good, a made code that is still
shown disappears with the page (Open question 4).

**Back**, one step for one press, in the order of `phone-frame.md`:

1. keyboard up: it goes away;
2. an open list of a choice: back to the draft, nothing changed;
3. the draft: `CancelPrompt`; the menu does not come back;
4. a made code: takes the event and stays;
5. the menu: it closes;
6. the page Party: Your parties.

**Keyboard and focus order**: each sheet from top to bottom; focus stays in it and goes back to More. Enter in the note is
"Create code", as on the desktop, where there is a keyboard of its own. More is named `control-party-menu`.

**Sizes**

| Window | What changes |
|---|---|
| 390 x 844 | as drawn: menu 295 high, draft 457, made code 454, each with 30 at the bottom |
| 360 x 640 | all three fit without scrolling; the title in the head has 168 and ends in an ellipsis; a line of 30 characters needs 270 and has 304 |
| 360 x 640, keyboard up | the draft scrolls; the note stays in view |
| 430 x 932 | widths follow |
| Lower than 480, **not drawn** | at most 560 wide, in the middle, at most as high as the window less 8; the content scrolls, the buttons with it |

The heights are the drawing's; 360 x 640 was worked out from them and not drawn.

## Commands

All exist, and nothing here is view state only. Missing: one that hands a link to the system's sharing (Open question 2).

| What the user does | Sent |
|---|---|
| More; puts the menu away | `TogglePartyMenu`; `CloseMenus` |
| "Create a join code" | `CloseMenus`, `CreatePartyJoinCode` |
| "Copy address" | `CloseMenus`, `Admin(CopyPartyAddress)` |
| "Leave party" | `CloseMenus`, `AskLeaveParty`; then `AcceptPrompt` or `CancelPrompt` |
| Types the note | the signal `prompt_name_signal()`, as on the desktop |
| "Role", "Expires in" | `OpenList(ListField::PromptCodeRole)`, `OpenList(ListField::PromptCodeExpires)` |
| Picks an option | `ChooseListOption(index)` |
| "Create code"; "Cancel" | `AcceptPrompt`; `CancelPrompt` |
| "Copy code"; "Copy link"; "Close" | `Admin(CopyNewJoinCode)`; `Admin(CopyJoinLink)`; `CancelPrompt` |

**Texts that exist**: `control-party-menu`, `party-menu-create-join-code`, `party-menu-copy-address`, `party-menu-leave`,
`prompt-code-new`, `prompt-code-note`, `prompt-code-note-placeholder`, `prompt-code-role`, `prompt-code-expires`,
`prompt-code-make`, `prompt-code`, `prompt-code-copy`, `prompt-qr-copy-link`, `common-cancel`, `common-close`, `copied-address`,
`copied-join-code`, `copied-join-link`, `failed-create-code`, and those of `Confirm::leave`. The validity is
`NewJoinCode::validity`.

**New texts** in `l10n/en/ui/phone.ftl`:

| Key | Text |
|---|---|
| `phone-code-hint` | One new person can join { $party } with it, once. |
| `phone-code-only-now` | You see this code only now. Copy it before you close this. |

## Assets

Icons that exist: `More`, `Ticket`, `Copy`, `Leave`, `Warning`, `Check`. `Next` and `Previous` come with `phone-frame.md`.

## Needs new lurq component

None. `Sheet` with `dismissable(false)` was read in lurq 0.85.0, not tried. Covering the window in the picture of the
application switcher (Open question 1) may need something new from lurq.

## Open questions

1. **A code can be seen by others.** Whoever has it can join once. The client does nothing about it today: the code is in
   the picture that the application switcher takes, it can be photographed from the screen, and the copied text stays on
   the clipboard like any other. Proposed: the code is covered while the application is not in front
   (`AppEvent::Inactive`, `Background`; whether that comes before the picture is taken must be tried), and copying marks
   the text as sensitive where the platform can, as document 04 plans for the recovery phrase.
2. **Sending instead of copying.** On a phone a link is usually sent straight to a person. lurq has `Ctx::share`; the
   client has no command for it. Proposed: "Send link" as the first button once there is one; "Copy code" stays.
3. **Waiting and failing.** The draft goes away at "Create code"; the answer opens a new sheet, and would replace another
   question opened meanwhile. Proposed: the draft stays with "Create code" deaf until the answer, and stays with its note
   on failure.
4. **A made code when the session ends.** Proposed: A19 stays until "Close", whatever happens to the session.
5. **A QR code** is on the desktop only for the page of join codes: `ShowJoinQr` does not know the code of this sheet, and
   showing it would take the code away. Left out here. Wanted on the phone, to be scanned from its screen?
