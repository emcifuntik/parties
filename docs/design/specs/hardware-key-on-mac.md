# A hardware key on a Mac

Source: `design/hardware-key-on-mac.mazok`, section "Hardware key", frames:

| Frame | Node id |
|---|---|
| 1 Plug in the key | `lh8kzi` |
| 2 Several keys plugged in | `ktp2pi` |
| 3 Enter the PIN | `cx8bts` |
| 4 Wrong PIN | `6c6c5w` |
| 5 Take the key out and put it back | `y4rtei` |
| 6 The key is locked | `jpdpy9` |
| 7 A key without a PIN | `6ix4eb` |
| 8 Touch the key | `spkgp2` |
| 9 A key with a fingerprint reader | `4r3ha6` |
| 10 Done, name the key | `k4knsn` |
| 11 Smallest window, the tallest dialog (1020 by 640) | `gue0wa` |
| 12 Other states | `h9mlb0` |

Brief: on macOS no dialog of the system asks for a security key, so the key dialog of the client says what to do and asks
for the PIN. It is the existing dialog (`components/key_dialog.rs`) with more steps, not a new one. On Windows nothing
changes. The window behind the dialogs is drawn in outline only and is no design of it.

## Structure

Everything is in the `key-dialog` of the dialog layer: 440 wide, padding 24, glass of `menu` with `RADIUS_PANEL`, placed by
`layer()` as today. Heights are those in English (`Height::AtLeast`). The pieces are the functions that exist.

**A wait** (frames 1, 2, 8, 9; `waiting`, unchanged, 294 high)

```text
Column, fill
+- emblem 104: Icon::Plug (1), Icon::Key (2, 8), Icon::Fingerprint (9)
+- 20, heading, centred (HeadingPage, 24)
+- 6, line, centred (Body, 20)
+- 6, note, centred (Caption, 16)
+- 14, buttons 36, at the right: [Use the PIN instead] Cancel
```

New: the glyph follows the step and not only the kind of key, and the line can be a refusal (`danger_label`).

**The PIN** (frames 3, 4; `pin_entry`, 336 high as today)

```text
Column, fill
+- heading (24), 4, line (Detail, 20)
+- 14, field_label "PIN" (16), 6, key-pin (44, fill)
+- 8, the row under the field (16): sign 13, spacing 7, words (Caption)     id key-pin-attempts
+- 16, card (62): Icon::Lock 14, spacing 12, two lines (Detail)
+- 22, buttons 36: Cancel, Continue
```

The row under the field is always there, so the dialog never changes its height.

**Setting a PIN** (frame 7; new content `key-set-pin`, 414 high, made of the same pieces)

```text
Column, fill
+- heading (24), 4, line (Detail, 20)
+- 14, field_label "New PIN" (16), 6, key-new-pin (44, fill)
+- 12, field_label "The same PIN again" (16), 6, key-new-pin-again (44, fill)
+- 8, the row under the fields (16)                                          id key-new-pin-rule
+- 16, card (62): Icon::Key 14, two lines (Detail)
+- 22, buttons 36: Cancel, Set PIN
```

Both fields are the field of `pin_entry` with an eye each; `pin_entry` and this share one function for it.

**A problem** (frames 5, 6; `trouble`, 332 high): unchanged but for the glyphs of the disc (`Icon::Plug` in 5, `Icon::Lock` in 6)
and the buttons. Frame 5 has one button only.

**The name** (frame 10): `name_hardware_key`, unchanged.

At 1020 by 640 the tallest dialog (414) fits without scrolling; it stands at y 93.

## Tokens

Nothing new. All are fields of `Tokens`.

| In the design | In the client | Value |
|---|---|---|
| `color/menu`, `menu_line`, `sheen_*`, `shadow/menu`, `radius/panel` | `menu` with `RADIUS_PANEL` | the glass of every dialog |
| `color/scrim` | `scrim` | `#05070A99` |
| `color/text`, `text_secondary`, `text_muted` | the same | `#F4F4F6`, `#CDCDD0`, `#A8A8AD` |
| `color/accent`, `on_accent` | the same | accent of the light, `#0A0A0C` |
| `color/control_lit`, `control_lit_line` | `control_lit` (disc of a wait) | accent at 15% and 40% |
| `color/control_danger`, `control_danger_line` | `control_danger` (disc of a problem) | `#FF5A5224`, `#FF5A524D` |
| `color/danger_label`, `danger_icon` | the same | `#FF938D`, `#FF7A73` |
| `color/control*`, `field*`, `card*`, `hairline`, `row_hover`, `positive` | `control`, `control_hover`, `field`, `card`, `hairline`, `row_hover`, `positive.border` | as they are |
| `radius/control`, `radius/chip` | `RADIUS_CONTROL`, `RADIUS_CHIP` | 12, 8 |
| `shadow/focus`, `focus_on_accent` | `ringed` | 2 px, inside |

`ground`, `base`, `wash_*` and `panel` are for the drawing only. Text roles: HeadingPage, Body, Detail, Label, LabelStrong,
Control, Caption, CaptionStrong.

## States

### Which one follows which

```text
start -> no key plugged in ----------> 1 Plug in
      -> one key --------------------> its check
      -> several keys ---------------> 2 Touch the one you want -> its check
1     -> a key is plugged in --------> its check
check -> the key has a working finger reader with a finger on it -> 9
      -> the key has a PIN ----------> 3
      -> no PIN, task Create or Add -> 7
      -> no PIN, task Restore or Unlock -> the problem "No identity on this security key" (NoCredential, exists):
                                        a key of Parties always has a PIN, so this one has none of ours
3     -> right PIN -> 8              -> wrong -> 4
4     -> right -> 8   -> wrong -> 4  -> three wrong in a row -> 5   -> none left -> 6
5     -> the key was taken out -> 1 -> it is back -> 3, with the attempts that are left
7     -> the PIN is set -> 8, without asking for it again
9     -> recognised -> as after 8    -> not recognised -> 9 with the count   -> none left, or the button -> 3
8     -> touched: Restore, Unlock -> done;  Create, Add -> 8 "Touch it once more" -> done
any   -> the key is taken out -> 1 "The key was taken out"   -> Cancel -> closed
```

- **Done**: with Add the dialog becomes "Add a hardware key" at its step 3 (frame 10). With Create, Restore and Unlock the
  dialog closes and the window behind it goes on, as today. There is no dialog that only says that it worked.
- The PIN is asked **once** for the two touches of a new key. A key that insists gets step 3 again.
- The dialog goes on by itself when a key is plugged in, taken out or touched. No button says "I have done it".
- Several keys: the choice holds until the dialog closes. If the chosen key is taken out, step 1 or 2 comes again.
- A key that is plugged in beside the chosen one changes nothing.

### Every state of every step

| Step | State | What differs |
|---|---|---|
| 1 | First | Line "Put it into a USB port of your Mac.", note by task (Texts) |
| 1 | No key seen for 15 s | The note becomes "Already in? Take it out and put it in again." |
| 1 | The key was taken out in the middle | Line "The key was taken out. Put it in again." |
| 3 | Nothing typed | Continue disabled (45%) |
| 3 | Typed | Continue on |
| 3 | Shown | Characters as typed, the eye crossed out (`Icon::Hidden`) |
| 3 | The key is checking | Field and eye disabled (45%), the button says "Checking" and is disabled; Cancel works |
| 3 | Row under the field, all attempts there | `Icon::Info`, `text_muted`: "You touch the key after this." |
| 3 | Row, fewer than 8 left from an earlier time | `Icon::Info`, `text_muted`: "5 attempts left" |
| 4 | Row, just refused | `Icon::Warning` `danger_icon`, `danger_label`: "Wrong PIN. 6 attempts left." The field is empty and has the caret |
| 4 | Row, one left | The same colours: "Wrong PIN. 1 attempt left, then the key locks for good." |
| 3 | After the finger failed | Line "The fingerprint did not work. The PIN of the key does." |
| 3 | The key typed a code itself | Row in the colours of a refusal, the field emptied, nothing sent to the key (Behaviour) |
| 7 | Nothing typed | Row `Icon::Info`: the rule. Set PIN disabled |
| 7 | Too short | Once the first field is left: `Icon::Warning`, "Too short: at least 4 characters." Set PIN disabled |
| 7 | Not the same | Once the second has as many characters as the first, or is left: "The two PINs are not the same." Set PIN disabled |
| 7 | Ready | Row is the rule again; Set PIN on |
| 7 | The key is setting it | Both fields disabled, "Checking", as in 3 |
| 7 | The key refuses it | Both fields emptied, caret in the first: "The key does not take this PIN. Choose another." |
| 9 | Not recognised | Line in `danger_label`: "Not recognised. 2 attempts left."; note "Lift the finger, then put it down flat." |
| 8 | Second touch | Title "Touch it once more" |
| 8, 9, 2 | The key gave up waiting | The problem "The request ran out of time" (Timeout, exists) with the texts below |

Too short and not the same: too short is said first. The number 4 comes from the key where it asks for more (`6`, for
example); never less than 4. Characters are counted, not bytes; what is over the longest PIN a key takes (63 bytes) is not
taken by the field.

Buttons, eye and field have the states they have in the client: default, hover, focused (ring), pressed, disabled.

## Behaviour

**Focus.** The caret is in the PIN field as steps 3, 4 and 7 come (`has_field`: add `key-set-pin`), and stays there after
a wrong PIN. While the key checks the field is disabled; the caret comes back with the answer. Tab order in 3: field, eye,
Cancel, Continue; in 7: first field, its eye, second field, its eye, Cancel, Set PIN. The eyes show and hide both fields
together. In a wait the only stops are its buttons, and nothing has the focus first unless the keyboard opened it.

**Keys.**

| Key | What it does |
|---|---|
| Enter | 3: Continue. 7: from the first field to the second; in the second, Set PIN. 6: Use another key. Nothing where the button is disabled. 1, 2, 5, 8, 9: nothing |
| Escape, a press beside the dialog | Cancel, in every step |

**The PIN field.** Hidden from the start, at every opening, also when it was shown the time before. Copy and cut do
nothing while it is hidden. Paste works. The field is emptied when Continue is pressed and the key has the PIN, at every wrong PIN and as the
dialog closes. Its text is never in the state the MCP interface reads, in the log or in an error; the interface sees that the
field is there and whether it is empty.

**A key that types.** A YubiKey as sold types a code of 44 letters and Enter when it is touched while nothing waits for it.
In step 3 that would be sent as a wrong PIN and cost an attempt. So a text of 44 characters, all of them of `cbdefghijklnrtuv`,
that ends with Enter is not sent: the field is emptied and the row says so. The same in 7.

**Semantics.** The row under the field and a changed line of a wait are announced as they change. The fields are named by
their labels, the eyes "Show the PIN" and "Hide the PIN".

**Motion.** From one kind of content to another (`name` changes): as between two dialogs today. A wait that becomes another
wait changes its glyph and words in place, without moving. No animation of the emblem.

**Longer languages.** Lines wrap and the dialog grows at its lower edge, as today.

## Commands

| Action | Command | What it asks of the core |
|---|---|---|
| Unlock, Restore, Add a hardware key, Create | As today | Start: look for keys, and tell the dialog each step as it changes |
| Continue (3, 4) | `KeyDialogAccept` | Give the typed PIN to the key that was chosen, wipe it |
| Set PIN (7) | `KeyDialogAccept` | Set the PIN of the key, then go on with it, wipe both |
| Use the PIN instead (9) | `KeyDialogAlternative` | Stop waiting for the finger; step 3 of the same key |
| Use another key (6) | `KeyDialogAccept` | The same task from the start |
| Left button of 6 (its text by task) | `KeyDialogAlternative` | The way around, as today |
| Cancel, Escape, beside | `KeyDialogCancel` | End the request, also in 3, 4, 5 and 7, where today only a wait ends one; wipe what was typed; the notice of today ("Cancelled. ...") |
| The eye | `SetPinShown` | Only the view |
| Typing | The text of the field | Only the view |
| Add key (10) | `KeyDialogAccept` | As today |

The core must not do any of this by itself at a start: a key is asked only after the user pressed a button.

What the core has to tell the dialog: the step; how many keys are plugged in; the attempts left; why the PIN is asked
(first, wrong, finger failed); the least length of a PIN; whether a touch is the second. The count and the length come from
the key: they are shown only within 1 to 8 and 4 to 63.

## Texts

New ones, for the way without a dialog of the system. Existing ones are named.

| Where | Text |
|---|---|
| 1 title | Plug in your security key |
| 1 line | Put it into a USB port of your Mac. |
| 1 note: Unlock | Needed each time Parties starts. (`key-wait-each-start`) |
| 1 note: Add | It becomes one more key of your identity. (`key-wait-one-more-key`) |
| 1 note: Create | It will hold your identity. |
| 1 note: Restore | Use the key you made the identity with. (`key-try-key-made-with`) |
| 1 note, 15 s | Already in? Take it out and put it in again. |
| 1 line, taken out; its note | The key was taken out. Put it in again. / Parties goes on by itself. |
| 2 title; line; note | Touch the key you want to use / { $count } security keys are plugged in. / Parties goes on with the one you touch. |
| 3 title; label | `key-pin-title`, `key-pin-label` |
| 3 line | It is the PIN of the key, not the password of your Mac. |
| 3 line, finger failed | The fingerprint did not work. The PIN of the key does. |
| 3 row | You touch the key after this. / `key-pin-attempts` |
| 4 row | Wrong PIN. { $count } attempts left. |
| 4 row, one left | Wrong PIN. 1 attempt left, then the key locks for good. |
| 3 row, a code | That was a touch of the key, not a PIN. Type the PIN first. |
| 3 card | Only the key checks the PIN. Parties passes it on and does not keep it. |
| 3, 7 button | `common-continue`; Set PIN; while the key works: Checking |
| 5 title; line | Take the key out and put it back / After 3 wrong PINs in a row it asks for that. |
| 5 points (Refresh, Warning, Info) | Parties goes on by itself once the key is back. / { $count } attempts are left before the key locks for good. (one: 1 attempt is left ...) / Not sure of the PIN? Look it up first. |
| 6 title; line | `key-fault-pin-locked`, `key-fault-pin-locked-line` |
| 6 points (Key, Warning, Lifebuoy) | Only the program of its maker can reset it. / A reset erases your key for Parties from it. / `key-try-spare` |
| 6 points 2 and 3 with Create and Add | A reset erases everything that is on it. / `key-try-unchanged` |
| 6 buttons | The way around by task (`key-around-*`, `common-close`), then `key-use-another` |
| 7 title; line | Set a PIN for your key / Your key has none yet, and Parties needs one. |
| 7 labels | New PIN / The same PIN again |
| 7 row | At least { $count } characters: digits, letters or both. / Too short: at least { $count } characters. / The two PINs are not the same. / The key does not take this PIN. Choose another. |
| 7 card | Other apps and websites will ask for this PIN too. If you forget it, the key has to be reset. |
| 8 title; line; note | `key-wait-touch` / Press its button or metal part with a finger. / Most keys blink while they wait. |
| 8 second touch | Touch it once more / The key is set up. This touch reads it. |
| 9 title; line; note | Put your finger on your key / Its reader checks that it is you. / Most keys blink while they wait. |
| 9 not recognised | Not recognised. { $count } attempts left. / Lift the finger, then put it down flat. |
| 9 button | Use the PIN instead |

`key-pin-private` ("Neither the app nor the party ever sees it") must not be shown here: on this way the app does see the PIN.
`key-pin-asked` does not fit either: no party asks.

Problems that exist and name Windows or its dialog, on a Mac, for a hardware key:

| Existing | On a Mac |
|---|---|
| `key-fault-timeout-line` | The key was not touched in time. |
| `key-try-answer-dialog`, `key-try-touch-blinking`, `key-try-unchanged` | Touch the key when its light blinks. / No light? Take it out and put it in again. / Nothing was changed. |
| `key-fault-unsupported-line` | It cannot do what Parties needs. |
| `key-fault-failed` | The security key did not finish |
| `key-try-nfc` | (A Mac has no reader for it) An adapter or a hub? Plug it in directly. |
| `key-fault-silent-hardware-line` | Not shown: a missing key is step 1, which waits |
| `restore-with-hardware-key-hint` | Plug in your key |

## Assets

Icons of the client: `Plug`, `Key`, `Fingerprint`, `Watching`, `Hidden`, `Lock`, `Info`, `Warning`, `Refresh`, `Lifebuoy`, `Check`. No pictures.

## Needs new lurq component

Nothing. To check while building: that a `text_input` with `mask()` does not let its text be copied, and that its text does
not reach the accessibility tree.

## Not verified

How keys behave is taken from the FIDO standard (CTAP 2) and general knowledge, and was not tried on a key: 8 attempts, a
restart after 3 wrong PINs in a row, at least 4 characters and at most 63 bytes, a touch that chooses among several keys,
and the code of 44 letters. The numbers on the screen come from the key, never from this page.

## Open questions

1. **The permission of macOS.** Whether the system asks for "Input Monitoring" before an application may use a key is to
   be found out on the Mac. If it does, one more step is needed before step 1 (what will be asked and why, and where to turn it on
   after a "no"). It is not drawn.
2. **Setting a PIN in our window.** It changes the key for every other use of it too. The card says so. If the owner
   would rather not do that in Parties, step 7 becomes a problem that sends the user to the program of the key's maker.
3. **A key whose PIN must be changed first** (some companies hand them out so) is not drawn. Until asked for, it is
   the problem "This security key cannot be used".
