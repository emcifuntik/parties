# 16 — Translating the client

How the texts of the client and of its installer are kept, how a language
is added, and what checks one. English is the only language today
([12](12-decisions.md), D-40).

## 1. Where the texts are

Every text a person reads is a message in a [Fluent](https://projectfluent.org)
file:

| File | What it holds |
|---|---|
| `l10n/en/ui/*.ftl` | The window, a file per area: `chat.ftl`, `settings.ftl`, `errors.ftl` |
| `l10n/en/shell.ftl` | What is outside of the window on every system: the notifications of what happens in a party |
| `l10n/en/desktop.ftl` | The same on a desktop alone: the tray, the file dialogs |
| `l10n/en/phone.ftl` | The same on a phone alone: the notification of a call, and what surrounds the others. And what both phones say of files in the window. The texts of the phone's window are in `l10n/en/ui/phone.ftl` |
| `l10n/en/android.ftl` | What Android alone says of files, in its window: where they go, that there is no room or no application to choose with |
| `l10n/en/ios.ftl` | What iOS alone needs, in its window: that the client could not start, where saved files are, and that the pickers did not open; and the buttons of the menu before the pickers |
| `l10n/en/ios-permissions.ftl` | What iOS shows when it asks the user for a permission. `apps/parties-ios/bundle.sh` puts it into the bundle, a file per language; no program shows it. One line each, without arguments |
| `l10n/en/setup.ftl` | The dialogs of the Windows installer |

A message is a name, which is never translated, and a text, which is:

```text
# Beside the user's own name in a list. Tight.
common-you = you

# $name (String) - a member of the party
failed-kick = Could not kick { $name }.

# $count (Number) - how many members there are
members-count = { $count ->
    [one] { $count } member
   *[other] { $count } members
}
```

- The comment above a message is for the translator: where the text stands,
  what is ambiguous, that there is little room ("Tight"), and what each
  argument is.
- An argument (`{ $name }`) is filled in by the program. It may stand
  anywhere in the sentence. Its name is not translated.
- A choice (`{ $count -> … }`) gives a text for each plural form. The names
  of the forms are the ones the language has (`one`, `few`, `many`,
  `other`), not the ones English has; one of them, marked with `*`, is for
  everything else. A translation may choose by any argument marked
  `(Number)`, whether English does or not.
- Some messages are a part that is put into another one: the comment says
  so. `common-sentences` puts two sentences next to each other.

## 2. Adding a language

1. Copy the folder `l10n/en` to `l10n/<tag>`. The tag is the one the system
   uses: `de`, `pl`, `pt-BR`. Take the short form unless there will be two
   variants of the language: `de` answers a system set to `de-AT` as well.
2. In `ui/common.ftl`, set `language-name` to the name of the language in
   itself: `Deutsch`. That is what the list of languages shows.
   `common-decimal-mark` is what stands between a number and its decimals.
3. Translate the texts. Leave out what is not translated yet: a message
   that is not there is shown in English. Do not leave the English text in
   the file, or nobody will find it again.
4. Build the client and the installer. Nothing in the program has to be
   changed: the build finds the folder, the client takes the language if
   the system is set to it, and the settings show a list "Language" on
   the page "App and notifications" as soon as there are two.

The files are part of the programs; nothing is read from the disk. A
changed text shows after the next build.

The language of the client follows the system until the user chooses one. A
choice counts at once, without a restart: what is open is drawn again in
the new language. A notice that is on the screen at that moment stays as it
is until it goes. The installer always takes the language of the system. A
text that became the user's own when something was made, such as the name of
a new role or of a key, stays in the language of that moment.

## 3. What checks a translation

| Check | When | What it finds |
|---|---|---|
| `parties-l10n-build`, in the build scripts | Every build, as an error | A file that is not Fluent, with its line; a message twice, or one English has not; an argument that is unknown or left out; a plural chosen by a text; a reference to nothing; a language without its name |
| The same | Every build, as a warning | The messages the language lacks |
| The Rust compiler | Every build | A message the program shows and nobody wrote, an argument too few or of the wrong kind; as a warning, a message nobody shows |
| `cargo test -p parties-shell` | Tests | A language the window has and the notifications have not |
| `cargo test -p parties-phone` | Tests | A language the window has and the notification of a call has not |
| `cargo test -p parties-desktop` | Tests | A language the window has and the tray has not |
| `cargo test --manifest-path apps/parties-android/Cargo.toml l10n` | Tests, by hand: GitHub does not run this workspace yet | A language the window has and what Android says of files has not |
| `cargo test -p parties-ios` | Tests | A language the window has and what iOS alone says has not |
| `cargo test -p parties-ios --test bundle` | Tests | A text for a permission that English has not, that has an argument, or that is no whole sentence. One a language lacks is shown in English |

No check reads what a translation says. Somebody who speaks the language
has to look at the running client.

Two more tests are about the program and need no translation. They draw
every screen in a made-up language (`parties_l10n::pseudo`), which is
English with an accent on every letter, about two fifths longer, between
marks: «Çåånçééļ». It exists in tests only; the client refuses to be built
for release with it. `crates/parties-ui/tests/translated.rs` finds with it
a text that did not come out of a message, and a control that has no room
for a longer one. The places that have room for one line and no more are in
its list `TIGHT`; there, and wherever a translation is longer still, a text
loses its end to an ellipsis. Keep to the length of the English text where
a comment says "tight". `crates/parties-ui/tests/loose_texts.rs` reads the
source and refuses a sentence written into it.

## 4. What is not translated

- What people wrote and named: messages, names of parties, rooms, channels,
  roles and members, topics, reasons, file names.
- The name Parties, and names of formats and products: AV1, H.264, H.265,
  Opus, NVENC, Media Foundation, PNG, Windows Hello.
- Signs and numbers that are the same everywhere: `1080p`, `×`, `12 / 50`,
  `+3`, `·` between two facts, `@everyone`, fingerprints, addresses, codes,
  the recovery phrase (its words are a fixed list), the names of the keys
  F1 to F24 and of the ones that carry a character.
- Units are messages (`{ $ms } ms`, `{ $mbps } Mbps`, `{ $db } dB`), because a language may
  write them in another way or with another space.
- The names and search words of emoji: they come from the tables of
  Unicode, in English.
- Log lines, `--help` and other output of command-line programs, the names
  of the MCP interface, and the words of Windows inside an error.

## 5. For who changes the program

- A text is a call: `msg::failed_kick(name)` for the message `failed-kick`.
  The functions are made by the build script, in the module `l10n::msg` of
  `parties-ui`, `parties-shell`, `parties-phone`, `parties-desktop`,
  `parties-android` and `parties-ios`, and `texts::msg` of `parties-setup`. A message without arguments is a `&'static str` and
  costs an index; one with arguments is a `String`, formatted when it is
  asked for, about a microsecond.
- Format where the model is made, not where a frame is drawn.
- A sentence is one message. Do not join pieces, and do not add an `s`.
- An argument needs its line in the comment, `# $name (String) - what it
  is` or `(Number)`: the type of the function is made of it.
- `tests/translated.rs` has the list of what the fixtures say in place of
  people. A new text on that list is an exception that wants a reason.
