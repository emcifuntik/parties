# 20 — The Android client

> Status: plan, 2026-12-23. The owner asked for the client (D-45); everything else here is proposed.
> **Steps 1 to 3 are done, in an emulator** ([spike 003](../spikes/003-lurq-on-android.md),
> [spike 010](../spikes/010-android-connection.md)). No phone was tried. The client is `apps/parties-android`. It joined a party and
> chatted in the layout of the desktop; since step 6 it has the phone layout, whose pages for members and "You" are still empty.
> **Step 4, voice, works in the emulator** ([spike 011](../spikes/011-android-voice.md)) and is not done: the echo,
> the earpiece and headsets need a phone. **Step 5, voice in the background, works in the emulator**
> ([spike 012](../spikes/012-android-voice-in-the-background.md)); an hour of it needs a phone.
> **Step 6, the phone layout, works in the emulator as far as its pages are built** ([spike 014](../spikes/014-android-phone-layout.md)).
> **Step 7, watching, works in the emulator** with its pictures through memory ([spike 015](../spikes/015-android-hardware-decoding.md));
> half an hour of it needs a phone. **Step 8, files, clipboard, links and notifications, works in the emulator**
> except for what section 4, "What the client asks of the system", names as not seen or not tried. **Step 9, a package for people, is
> begun** (section 6). "Run" is what was seen in the emulator of
> Android 16, "checked" is the type checker alone,
> "seen" is from our code or the source of a dependency at the version in `Cargo.lock`, "read" is from a document, "assumed" is neither.

## 1. In short

- The engine builds for Android with its C code and without a change; 183 of its tests pass in the emulator, a real server among them.
- lurq did not support Android. What it lacked is a shell for the system, not a renderer or a layout. We wrote it, and
  lurq's author took it as experimental (section 3). It is in lurq since 0.86.0, and the frames of a decoder without a copy since 0.88.0,
  which every client of Parties is built on. No fork is used any more.
- Our window opens, draws, turns, comes back from the background and takes text and emoji from a software keyboard in the emulator, on a
  patched lurq and winit.
- The phone layout is one for both phones and belongs to the iOS work ([18](18-ios-client.md)).
- Version one: voice, chat and watching streams. The camera comes after it, one's own screen after that.

## 2. What the workspace has for Android

| Part | Today | Missing |
|---|---|---|
| `parties-proto`, `-perm`, `-identity`, `-media`, `-l10n` | Checked | Nothing |
| `parties-transport` | Checked. `ring` has assembly for this target (builds with the NDK); connections, media and trust run | Nothing seen so far. Wi-Fi to mobile data during a call: run, without a reconnect ([spike 012](../spikes/012-android-voice-in-the-background.md)) |
| `parties-store` | Checked; SQLite is bundled. `OsKeystore` puts the identity key into a file sealed with a key of Android's Keystore, through `android-native-keyring-store`, a crate of the project we use on Windows and macOS; it reaches Java by itself. Run: a second start signs in with the identity of the first | The crate does not say when the system could not write the file (seen), so a full disk may lose a new identity key without a word. If its very first write fails, the next run finds a key without the file's configuration, and the keystore does not open until the application's data is cleared (read in its source) |
| `parties-audio` | A backend of our own on AAudio, through the crate `ndk` (`device/aaudio_backend.rs`). Run: a room is heard and the microphone reaches it. The one of `cpal` asks for neither the voice preset nor the voice usage (seen), so the system's echo cancellation would stay off; `cpal` is not built for Android. Section 4. A telephone call interrupts a room and it comes back: run | AAudio's own count of underruns is not read; what our ring lacked is counted, as everywhere |
| `parties-encdec` | `Platform::Android`: MediaCodec decodes H.264, H.265 and AV1 as far as the phone has them in hardware, then H.264 and AV1 on the processor. Its pictures are in hardware buffers where the window draws those, in memory otherwise. Run: they are those of the software decoders. Section 4, "Watching" | A phone. Encoding with MediaCodec, which only the camera and the screen need |
| `parties-video` | Checked; pipelines and test patterns | The camera, and the screen through MediaProjection |
| `parties-core` | Checked. `PlatformServices` has a seam for the keystore, the devices and the video (seen) | In `apps/parties-android` the keystore, the sound and the decoders of the phone are connected; what is shared is the test pattern of the engine, and the layout offers no share. The interface sounds (`cues`) are not played |
| `parties-ui` | Builds with its window; `window::run_in` opens it in an activity, with `StartOptions::form` a phone's | The pages of the phone layout that are still empty |
| `parties-desktop` | Not for a phone. The composition of engine, store and window lives in it (seen) | Nothing. The part both phones need is in `parties-phone` ([18](18-ios-client.md) section 2), and what every client needs, the rules for notifications, links and names of files, in `parties-shell` |
| `parties-update` | `PLATFORM` is not one a package exists for | Section 6 |

C and C++ code: libopus through CMake, SQLite, OpenH264, `ring`, and `GameActivity`. All of it builds with NDK r30, for x86-64 and arm64. So
does the assembly of the AV1 decoder on the processor (`rav1d`): the NDK's compiler takes it for arm64, and `nasm` for x86-64. Our library is linked
with `-Bsymbolic` for it (`build.rs`), because it reaches the tables of the decoder directly, and the linker refuses that for names another
library could replace (run: without it neither target links).

## 3. The window

What lurq needs, from the trial and from its source:

| Need | State |
|---|---|
| Start, surface taken and given back, safe area with the keyboard, fonts | Written in the trial in about 120 lines; run |
| Fallback fonts for each script and for emoji | A list as `ios_fallback.rs` is one |
| Text input | Written in the trial in 214 lines; run. `GameActivity` keeps the text of the input and hands it over whole; the shell compares and applies it. On iOS the same task took 1816 lines. Not there: the underline of a word being composed, and the bar with "copy" and "paste" |
| Emoji | Written in the trial in 350 lines; run. The system's font keeps them in a format lurq does not draw |
| Clipboard, links, files and photos | Not in lurq's shell. The client has them by itself, through Java (section 4); lurq takes the clipboard from it |
| Haptics, the settings of the system | Not written; each is a call into Java |
| The window opened again while the process lives | With winit as published the application hangs once Android ends its activity, on the Back button for one. Three lines in winit mend it; run. The patch is not carried: the Back key goes to the application, and where Android ends the activity we close the window ourselves and then end the process (section 4; run) |
| Pictures of a hardware decoder without a copy | In lurq since 0.88.0, from us: `AHardwareBuffer` in Vulkan. The client uses it where lurq says that it draws them, and memory otherwise |
| Screen readers | Nothing in lurq for Android, as on iOS |

The choices:

| Choice | Costs | Judgement |
|---|---|---|
| **An Android shell in lurq**, written by us, carried as a patch at first and offered upstream | About 700 lines so far, and 30 in winit; haptics are still to come; the clipboard, links and files are in our client. Every new lurq is tried by us until its author takes it | **Proposed.** One window for all systems, as `AGENTS.md` asks. The iOS shell shows that the toolkit allows for it |
| Ask lurq's author for Android and wait | Nothing of ours, and no date | Worth asking at once, beside the first |
| A window in Kotlin on top of the engine | Every screen a second time, with its own faults, for one system. It breaks the rule of one UI layer | Not needed: steps 1 and 2 showed that lurq can do it |

The decision was to fall after step 2: a window that opens, comes back from the background and takes Cyrillic from a software keyboard.
The emulator shows all three. **Decided by the owner (2026-12-23): the support goes to lurq as pull requests**, so the first choice it
is. lurq's author reviewed them the same day and takes Android, as experimental ([his
answer](https://github.com/ivanzaida/lurq/pull/429)).

| Pull request to lurq | What it has |
|---|---|
| ivanzaida/lurq#428: emoji kept as graphs of shapes, **merged** | For every system, with tests; it stands by itself |
| ivanzaida/lurq#429: a window in an activity of Android, **merged on 2026-12-23** | Start, surface, safe area, fonts, a page of documentation, and lurq's phone demo as a Gradle project |
| ivanzaida/lurq#430: typing, **merged** | The software keyboard; on top of the second |
| ivanzaida/lurq#441: a page that follows a video appears whole, opened on 2026-12-25 | For every system. Compiled for iOS on a Mac, not run there |
| ivanzaida/lurq#442: a video's frames in hardware buffers, opened on 2026-12-25 | "Without a copy" of section 4 |

winit is changed by others already: pull requests are open there for the end of the activity (rust-windowing/winit#4752), the text
of the keyboard (rust-windowing/winit#4736) and its action key (rust-windowing/winit#4801), for the next version and not for 0.30. Until
then "Send" on the keyboard does nothing, and an application has to close its window itself when the system ends its activity, as ours does. Typing itself does not wait for
winit.

## 4. How it is put together

```text
apps/parties-android/
  src/        the library: `android_main`, the bridges to Java, the files of the phone
  host/       the Gradle project: manifest, activity, `CallAudio.java`, `CallService.java`, `Clipboard.java`,
              `Files.java`, `Notices.java`, `Permissions.java`, `VideoDecoders.java`, `Zone.java`; what R8 keeps and takes out
              (`app/proguard-rules.pro`); the licences (`app/licences.gradle`); Gradle itself by its version (`gradlew`)
  build.ps1   builds the library and puts it where Gradle packs it; with `-Lint` it lints it
  check_apk.py   looks into a release package: section 6
crates/parties-phone/src/                 the client put together, and what follows it for a phone; no Android in it
crates/parties-audio/src/device/          `aaudio_backend.rs`, the streams; `call.rs`, the rules of a call
crates/parties-encdec/src/backends/       `media_codec/`, the decoder; how long it waits and where the samples are
l10n/en/phone.ftl                         the texts of the notifications, and what both phones say of files
l10n/en/android.ftl                       what Android alone says of files
```

To build it, with `ANDROID_NDK_HOME` naming NDK r30, `ANDROID_HOME` the SDK of section 7 and `JAVA_HOME` its Java. `gradlew` fetches Gradle 8.13
once and compares its digest. The emulator's library also takes `nasm` on the PATH, as the desktop client does:

```powershell
pwsh apps/parties-android/build.ps1 -Target x86_64-linux-android   # the emulator; without -Target an arm64 phone
cd apps/parties-android/host; ./gradlew :app:assembleDebug         # app/build/outputs/apk/debug/app-debug.apk
./gradlew :app:assembleRelease                                     # .../apk/release/app-release-unsigned.apk, section 6
python ../check_apk.py app/build/outputs/apk/release/app-release-unsigned.apk
```

- **It is a workspace of its own.** Until lurq 0.88.0 it was built on our fork of lurq (the owner, 2026-12-23), and a patch counts for a
  whole workspace, so inside the main one Windows and macOS would have been built on the fork too. That reason is gone since
  2026-12-25; whether the crate joins the main workspace is open. The price is a second `Cargo.lock` and a second list of patches
  (`rav1d`, `swash`, `cosmic-text`; `jni-sys` is its own, section 6), which have to follow the first, and that the commands for the workspace do not reach the crate: the gate lints it for
  Android where `ANDROID_NDK_HOME` is set, also after a change of `parties-audio`, `parties-encdec`, `parties-phone`, `parties-store` or
  `parties-ui`, whose code for Android is compiled nowhere else. `parties-encdec` is linted there too, with the test of its decoder; of the
  other four it finds what does not compile, and no lint. GitHub has a job for it (section 6).
- **The start and the end.** `android_main` opens the keystore, makes `client.sqlite` in the application's own directory
  (`internal_data_path`), starts the engine and opens the window; when the window's loop returns, it stops the engine. A start that fails
  is a line in `logcat` (tag `RustStdoutStderr`) and ends the activity.
- **The engine belongs to the run of the activity, and the process ends with it** (run). winit 0.30 makes one window in a
  process and does not leave its loop when the system ends the activity, both from spike 003; here is what stands in for that:
  1. `MainActivity.onDestroy` tells the library to close its window. That works without a surface, and is remembered when there is no
     window yet.
  2. The window's loop ends, the room is left, the engine stops, and `android_main` returns, for which the main thread waits. Leaving and
     stopping have three seconds at most (`APPLICATION` in `src/activity.rs`); Android calls an application hung after five.
  3. The service and its notification go, and the activity ends its own process. The next start is a new one.

  **What it costs: closing the application ends the call**, by swiping it away or because the system took the activity; a call goes on
  behind another application and behind a locked screen. A start in the very moment the old process ends may be lost with it, and the user
  taps again (assumed). Where the system puts a second activity into the process before it destroys the first, the first is told to end
  and waited for, three seconds at most; then the second ends, with a line in `logcat`, and the process with it (not tried).
- **Nothing is backed up.** The key that seals the identity stays on the phone, so a copy of the data could not be opened on another one:
  `allowBackup="false"`, and rules that exclude everything for the move to a new phone, which that attribute does not stop on
  the phones of some makers from Android 12 on (read in Android's documentation, not tried).
- **The manifest asks for `INTERNET`, `RECORD_AUDIO`, `MODIFY_AUDIO_SETTINGS`** and what a call in the background needs (below). The third is
  granted with the installation; without it the mode of the phone and the speakerphone do not change (read in Android's `AudioService`). `BLUETOOTH_CONNECT` is not asked for:
  neither the documentation nor the annotations of the calls we make name it (seen in the sources and the annotations of platform 36), but
  no Bluetooth device was tried. The microphone is not required, so that a device without one can install the client. AndroidX adds one more to the package, `DYNAMIC_RECEIVER_NOT_EXPORTED_PERMISSION`, which the
  application declares for itself and which gives it nothing of the system's.
- **Not connected yet:** the language of the phone. The window is in English until the user chooses another language. The picture cache on
  disk is off: pictures are fetched again after each start.
- **The window lies under the bars of the system on every version.** From Android 15 on the system wants that; for the earlier ones the
  activity asks for it and the bars are transparent, or the safe area of lurq would count them a second time (run on Android 16
  only).

### The phone layout

Tested on Windows without a window (`crates/parties-ui/tests/phone_window.rs`) and run in the emulator of Android 16
([spike 014](../spikes/014-android-phone-layout.md)). **Not tried: the keyboard in this layout, a phone.**

- **The window has the form of a phone** (`Form::Phone`): `PhoneShell`, the texts at its sizes, and no second window. The safe area, the
  keyboard and the size of a turned phone come from lurq; nothing of the layout is Android's.
- **Back goes to the pages first**: a press closes a sheet, a page, or leads to the tab "Parties". winit gives it as the key
  `BrowserBack` and answers the system that it was used, whatever comes of it (seen, `platform_impl/android/mod.rs` of 0.30.13), so the
  system does nothing by itself. A press that finds nothing to go back to is told to the host (`StartOptions::on_back`).
- **From the first page Back leaves the screen as the Home button does** (`MainActivity.toBackground`, `moveTaskToBack`): the activity does
  not end, and a call goes on. A finger from the edge that lurq takes for a way back does not do it; with the gestures of the
  system such a finger is the system's Back, and comes as the key (run).
- **A key that is held is one step.** Android repeats it, and lurq does not tell a repeat from a press, so the activity drops the repeats (run).
- **While the keyboard is up Back sends it away** (run in spike 003 with the inputs of the trial), and the system gives us no key for it
  (assumed). Should one reach the window all the same, the layout sends the keyboard away and moves no page.
- **The icons in the bars are light for good**, set in the theme of the activity: all eight lights of the window are dark. That theme is a
  dark one too, so the window is not white before it is drawn when the phone itself is in light mode.
- **A stream that fills the phone has it for itself** (`screen.rs` of `parties-phone`, `MainActivity.setScreen`). `LiveOptions::full_screen` says when; the bars of
  the system go, a finger from the edge brings them for a moment, and they come back with the room. Run: by the button, by Back, by
  turning the phone, and when the one who shares stops. The first time ever, Android lays a word of its own over the picture ("Viewing full
  screen"), and Back does nothing until "Got it" is tapped. The controls over the picture stood where they stood with the bars, because
  the hole of the camera asks for the same space at the top; where they stand on a phone without one was not tried. Nor was any of Android 10 to 15:
  AndroidX 1.9.0 calls `WindowInsetsController` from Android 11 on, and only Android 10 gets the old flags. Before Android 15 a window without the
  status bar reaches beside the hole only when it asks for it, so the theme does (`windowLayoutInDisplayCutoutMode`, `shortEdges`; not tried).
- **The screen stays lit while the page of the room has a watched stream**, filled or not (run: the flag of the window; that a screen does not go
  dark was not waited for). There is no signal for it: it is read from what the window shows (`ShellModel::stream_view`, the page and
  the room), after each turn. The computer stays awake for a watched stream behind a chat too; a phone does not, for there is no picture.
- **The window says whether somebody sees it** (`MainActivity.windowSeen`, `Attention` in `orders.rs` of `parties-phone`), and only the last word counts, also
  one from before the client was there. *On the screen* is `onStart` to `onStop`: off it no pictures are decoded and no saved party is asked. *The user is
  at it* is the focus and not `onResume`: beside another application both are resumed, and the window stays so under the
  notifications pulled down over it; a question for a permission takes the focus too. Without the focus no message is marked as read.
- **The size of text chosen in the system is not followed yet** (run): the shared layout has one size for each role.
- **What the phone cannot do is not offered.** The layout has no control for the camera or for sharing the screen. It
  shows what is only of use once copied, a join code, the address of a party and "Copy text" of a message, where `copies_texts` says so, and
  since the clipboard is connected it says yes.
- **The chat with the software keyboard** (run in the emulator of Android 16, 2026-12-24): the field stands above the keyboard, with tabs and
  strip away, upright and turned; the last message stays in view; Return makes a line; a drag over the messages and Back put the keyboard
  away and keep the draft. Whoever reads further up stays there when messages arrive. Read, written, answered and reacted to; **not
  tried: images and two fingers on them, editing and deleting, a chat of thousands of messages, a phone.**
- **First run, joining and keys** (run in the emulator of Android 16, 2026-12-24): a name, a key made on the phone, its phrase; joining by a
  link; the page for a party that answers with another key; Back on each. The keyboard corrects neither the code nor the phrase, but it
  offers words for both, and may learn them. Android has a flag against it (`IME_FLAG_NO_PERSONALIZED_LEARNING`), which is not set yet. The
  phrase was also seen in the list of recent applications; what is done against that is below, under "A secret on the screen".
  **Not tried: restoring a key from its phrase, a picture.**

### Voice

Built for x86-64 and arm64. Run in the emulator of Android 16 ([spike 011](../spikes/011-android-voice.md)): the dialog of the permission, a
refusal, sound both ways, the mode of the phone, leaving and joining again. **Not tried: whether people understand each other, the echo, the
earpiece and any headset, a change between them, a phone, another version of Android.** The emulator showed no echo cancellation at work.

| Part | Where | What |
|---|---|---|
| Streams | `parties-audio`, `device/aaudio_backend.rs` | Microphone with the preset `VoiceCommunication`, playback with the usage `VoiceCommunication` and the content `Speech`; 48 kHz, 32-bit float, shared, low latency, playback with a buffer of two bursts. A stream AAudio disconnects, as it does when the route changes, is opened again at the next look, once a second; also one that was disconnected before it started, because the route moves some time after it was asked for |
| The rules of a call | `parties-audio`, `device/call.rs` | When a call begins and ends, the list of devices, the default one. Without a system, so tested on every platform |
| What the system does | `host/`, `CallAudio.java`, called through `src/call_audio.rs` | The mode of the phone, the audio focus, the devices, the permission |

- **A call begins with the first open stream and ends a second after the last**: `MODE_IN_COMMUNICATION` in between, `MODE_NORMAL` after it.
  A stream is closed before it is opened again, and a call that ended there would move the route and break the new stream. The end gives
  back what we asked for; if another application is in a call, the system returns to its mode by itself (read in Android's `AudioService`,
  versions 10 and 12). The microphone is open only while something needs it, as on the desktop.
- **The devices** are what the system offers for calls. A headset has the name the system knows it by; the phone's own are "Speaker",
  "Earpiece" and "Wired headset" in every language, because the backend does not know the language of the window. The list of microphones
  has one entry, "Microphone": the system takes the one that goes with the route.
- **The default** is a headset, the one in use before any other, then Bluetooth, wired, USB, hearing aid; without one the loudspeaker. The
  earpiece is used only when the user chooses it.
- **A device is told from others by its kind and its name, and saved by its name alone**, as on the desktop: after a new start the first
  device of that name is taken. The address of a Bluetooth headset would tell two of the same name apart; it is left out because
  identifiers go to the log. Two such headsets are one entry.
- **Android 10 and 11 have no Bluetooth in a call.** There the only switch is the speakerphone: the loudspeaker, or else the wired or USB
  headset, or else the earpiece. From Android 12 on the application chooses the device, Bluetooth among them.
- **The microphone is asked for with the first room**, by the dialog of the system, once in a run of the program. Playback works
  meanwhile and after a refusal. The client looks again every second, so a permission given later in the settings of the system works
  without a new start.
- **Noise suppression is that of the desktop**: the client carries the network of DeepFilterNet3 ([12](12-decisions.md), D-47). It is on
  from the first start, and its switch is on the page "Voice and audio" of the phone. Seen in the emulator (Android 16, x86_64, 2026-12-24): it starts, keeps up with the
  microphone, and the thread of the audio takes about 15 % of one core. The tests of parties-audio with computed speech and typing (`--test
  noise`) pass there too. The even signal that the microphone of the emulator gives is no speech and is not sent, so a trial of the voice
  there needs speech. **Not known:** whether a phone is fast enough for it. One that is not takes it off (`SuppressionState::TooSlow`), and
  the microphone passes as it is, 30 ms late; after three more tries only the switch, turned off and on, or a new start of the client tries again.
  **Not known either:** what it does together with the suppression of the system, which the preset `VoiceCommunication` may bring.
- **Cancelling the echo is left to the system**, which the preset and the mode of the phone ask for it. Our own canceller is off and can be
  turned on.

### Voice in the background

Run in the emulator of Android 16 ([spike 012](../spikes/012-android-voice-in-the-background.md)): the service, the notification and its
buttons, a locked screen in deep sleep, a phone call, Wi-Fi to mobile data, the server away and back, the application swiped away and opened
again. **Not tried: a phone, an hour, the battery, another version of Android, another application that takes the sound.**

| Part | Where | What |
|---|---|---|
| Which room it is | `parties-phone`, `call.rs`, `call_watch.rs` | From the state of the engine: the room of the session that has the microphone, its party, whether the user is muted, whether the server is away. A task waits for changes and tells Java only of a change of what is shown |
| The buttons | `parties-phone`, `orders.rs`; the numbers Java knows them by in `src/java_numbers.rs` | "Mute" or "Unmute" and "Leave" become `Command`s, carried out by that task, because the thread of the window sleeps in the background. At most `MAX_WAITING_ORDERS` presses wait |
| The service and the notification | `host/`, `CallService.java`, through `src/call_notification.rs` | A foreground service that nobody else can start |
| The questions for permissions | `host/`, `Permissions.java` | Both in one go, never two dialogs at once |
| Interruptions | `parties-audio`, `device/call.rs`; what Android says of it in `src/call_state.rs` | Below |

- **The service follows the user's room, not the streams**: a user who is muted has no microphone open, and a room whose server is away has no
  stream at all. It starts with the room, while the window is in front, and stops when the room is left; a move straight
  into a room of another party keeps it. While the session comes
  back by itself the notification says "Reconnecting…".
- **Its type is `microphone`** once the microphone is allowed, `mediaPlayback` before that, after a refusal and on Android 10, which has no type
  for the microphone. Android 14 gives the first only while the application is in front (read): the type is asked for again when
  the user has answered the question and when the window comes back. If the system refuses the service, that is a line in `logcat`, and the call
  goes on for as long as Android lets it.
- **A partial wake lock** keeps the processor awake while the service runs.
- **The notification** is silent, names the room and the party, each at most `MAX_NAME_CHARS` characters, and opens the window. A locked screen
  that hides private content shows "In a voice room" without the names. A user whom a moderator muted gets no "Unmute", which would do nothing.
  From Android 13 on it needs a permission, asked for with the first room; without it all but the notification works (read).
- **"Leave" while the server is away gives up the session of the room**, and no other that is away too (`Command::GiveUpRoom`): the server cannot be told, and the session would
  come back into the room.
- **A telephone call interrupts the room.** While another application has the audio focus for a time, or the phone is in the mode of a
  telephone call, both streams are closed and the window says "The sound is paused. Parties keeps trying to bring it back."; they come back by themselves. It is looked at once
  a second, and each look lets the call run on (`INTERRUPTED_LINGERS`), so the focus, the mode and the device are not given back meanwhile:
  the end of the interruption would not be heard of. If it never ends, the room stays silent until the user leaves it. The text is the same when
  it was not a telephone but, say, an assistant: the system does not say who took the focus.
- **The focus lost for good does not end the room**, nor does a refusal: the user entered the room and hears it beside what plays. After such a
  loss Android gives no word of an end (read), so waiting for one would silence the room for ever. What may go on more quietly goes on as it is.
- **The permissions** for it, all given with the installation but the last: `FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_MICROPHONE`,
  `FOREGROUND_SERVICE_MEDIA_PLAYBACK`, `WAKE_LOCK`, `POST_NOTIFICATIONS`.

### Watching

The decoder is `backends/media_codec` of `parties-encdec`, on the crate `ndk`. It leaves its pictures in hardware buffers, which the window
draws without a copy, or in memory: see "Without a copy" below. Run in the emulator of Android 16, in two ways:

- by its own test (`tests/media_codec.rs`): H.264 up to 1920 x 1080 and AV1 up to 854 x 480 equal the software decoder sample by sample, H.265
  has the colours it was made of; a change of size, broken units and two streams at once. In hardware buffers the same, but for the broken
  units;
- in the application, with pictures through memory: a test pattern shared from the computer, H.264 at 1280 x 720 and H.265 at 1920 x 1080,
  was watched in the tile of the room for about two minutes and half a minute. At 30 pictures a second (H.264) every one was decoded, 6.5 ms
  each; in H.265 the sender managed no more than 8 to 10. H.265 at 1280 x 720 came with 30 pictures a second and all were decoded, for ten
  seconds;
- away from the window: after Home and with the phone locked no picture was decoded for about 25 s each, the call went on, and the
  pictures were back with the window.

**Not tried: a phone, AV1 on hardware, H.265 at 1920 x 1080 and a full rate, half an hour, temperature and battery.** The emulator calls its H.264 and H.265
decoders hardware; they are the computer's. Its AV1 decoder is one on the processor, so the client does not take it.

| Part | Where | What |
|---|---|---|
| Which decoders the phone has | `host/`, `VideoDecoders.java`, called through `src/video_codecs.rs`, read by `src/video_decoders.rs` | Those the system calls hardware, no encoder, no alias, none for protected video; the first of each codec. Asked once, by a thread of the engine soon after the start: the answer took 29 to 219 ms in the emulator, so the window does not wait for it |
| What the client decodes with | `src/phone_video.rs` | MediaCodec, then the processor. A room is told of H.265 after a decoder of it was made |
| One codec | `media_codec/codec.rs` | In byte buffer mode, or with a surface it renders into. It tells by itself what is ready, on its own thread |
| The decoder | `media_codec/decoder.rs` | A keyframe with other parameter sets, and any failure, get a new codec |
| How long a call waits | `media_codec/flight.rs` | For the picture of its own unit, at most 40 ms (`PICTURE_WAIT`), 250 ms at the first. A wait that ran out says that the decoder holds one unit more, and that many are not waited for again. What is left in it before each unit is the most it can hold, so a decoder that was only late once is waited for again as soon as it is empty when a unit comes. A decoder that overlaps its work gets units ahead, see below (rules with tests, on a made-up clock) |
| Pictures in hardware buffers | `media_codec/image_reader.rs`, `media_codec/image_rules.rs` (rules with tests that need no phone) | The surface of an `AImageReader`, and the images that come out of it |
| Who draws them | `parties-ui`, `live/video.rs`; `src/drawn_buffers.rs` | The first asks for memory when they are not drawn; the second hands them to lurq, which takes a pointer |
| Where the samples are in memory | `media_codec/picture_layout.rs` | NV12 and I420 with their padding. The flexible layout and 10 bits are refused. An H.264 or AV1 stream goes to the processor then. H.265 has no decoder there: the client stops offering it, and the one who shares takes another codec |

- **A decoder may be slow from the input to the output and still take a unit long before that**: 5 ms of work, 30 ms through. If each call waited
  for its own picture, it would fall behind a share of 60 pictures a second. That many phones are like this without `low-latency` is assumed.
  A call that begins within 1 ms of the end of the last (`RIGHT_AFTER`) had its unit waiting. When at least three such calls in a row
  (`CALLS_IN_A_ROW`) waited and together lost a whole picture on 60 a second, one unit more may stay in the decoder, up to three
  (`MAX_OVERLAP`). The calls are judged together, because overlapped pictures come out in groups, and by their time, because a quick decoder
  works a burst off by itself and is to get no delay for it. The unit goes again when 30 calls without a unit waiting (`SPARE_CALLS`) did not
  need it: at once would lose a picture each time with a decoder about as fast as the stream. After a pause of more than 100 ms (`PAUSE`) it
  goes at once, or a share that changes now and then would show each change only with the next one. Three units are enough for up to about 60 ms
  through at 60 pictures a second. A slower one falls behind as before.
- **AV1 on the processor has its assembly**, as in the desktop client. A picture of 1280 x 720 took 4.5 ms with it and 22 ms without in
  the emulator (run, x86-64, optimised, a made-up stream of 24 pictures). For arm64 it is built and was not run.
- **The size in the header of an AV1 stream** comes from another member and may say 65536 x 65536. A decoder is made for it only within the bounds of
  `parties-encdec` (`MAX_FRAME_DIMENSION`, `MAX_FRAME_PIXELS`); otherwise the unit is refused.
- **The room for one access unit is asked for** (`max-input-size`): half of what the samples of a picture take, at least 1 MiB and at most
  `MAX_ENCODED_FRAME_BYTES`. The emulator gives more, with it and without: 6 MiB for H.264 and H.265, 2 MiB for AV1 (run). What a phone gives without
  it is up to its maker.
- **A decoder the system takes away again and again never leads to the processor**: the receiver counts such a loss for the decoders of a
  graphics card, and not for one of the system. It asks for a keyframe and makes the same one again. Known, not seen, not changed.
- **The stream describes itself**: no `csd-*` is given, and the parameter sets in the keyframes were enough for all three codecs (run).
- **Android leaves chroma samples out of an odd picture in I420**: the last column was not written at 641 x 361 (run). NV12, which is asked for
  first, is whole.
- **A decoder that holds pictures back shows a still screen late**: the AV1 decoder of the emulator answers two units later, so the last
  two pictures of a share that pauses wait for the next. Asked for its low latency (`low-latency`) it answers at once (run); the client asks
  for it where the decoder lists the feature. What the hardware of a phone does is not known. The units that overlap have the same limit:
  the last one to three pictures before a pause stay in the decoder until the next unit, because nothing asks a decoder without one.
  The overlap starts only when units follow each other within `RIGHT_AFTER` (1 ms), an estimate to be measured on a phone.
  Shares above 60 pictures a second are judged as 60, so at 120 a decoder slower than 8 ms through falls behind.

#### Without a copy

The decoder renders into an image reader when the window says that lurq draws hardware buffers (`hardware_buffer_frames_drawn`, through
`VideoHost::with_drawing_card`). Without that answer it works in memory, as before.

- **A picture belongs to its access unit by its time.** The codec gives the image the time of the unit it was rendered for. An image that came
  too late is given back unused and never taken for the next. Pictures that are passed over are not rendered.
- **The image is waited for** at most 40 ms (`IMAGE_WAIT`) after the codec was told to render, its fence included: the renderer gets a buffer
  that is written. In the emulator an image was there within microseconds and no fence ever came (run); what a phone does is not known.
- **At most five images are out at once** (`HARDWARE_BUFFER_IMAGES`, with the reasons beside it). When all are, the picture is dropped and
  counted (`MediaCodecDecoder::dropped_pictures`, which only the tests read: the crate writes no log), and the decoder goes on.
- **An image goes back when the card has read it.** Until then lurq holds it, and the decoder does not write it. The reader lives until its last
  image is back, also after the decoder is gone.
- **The buffer may be larger than the picture**: the visible part is read from the image.
- **The colours are taken for BT.709 of the video range**, as on the other systems.
- **Back to memory.** A decoder that gets no reader, or no codec with one, when it is made reads its pictures into memory; the next one tries
  again. One whose images fail later, or did not come three times in a row (`MAX_IMAGES_MISSED`), says so (`DecodeError::NotOnTheCard`). The
  pipeline then makes the same decoder without a card for the rest of the stream, and counts no failure of the phone's decoder, which H.265
  has no other for (tested with a stand-in, `tests/decoder_choice.rs` of `parties-video`). When lurq cannot read a buffer the pipeline does
  the same, and the window has no picture until the next keyframe, which is asked for in both cases.
- **Run in the application**, in the emulator ([spike 017](../spikes/017-android-pictures-without-a-copy.md)): H.264 and H.265 in the tile, filled
  and turned, with the right colours; away from the window nothing is decoded; 50 times in and out leave nothing behind. **It is not cheaper
  there**: at 1280 x 720 the thread that draws takes about 21% of a core, and 14% through memory; at 1920 x 1080 the process is even. The emulator
  passes every call of Vulkan to the computer, so only a phone can say what the copy costs. The same comparison belongs to the first trial on one.
- **Not tried:** a phone, a fence of a real driver, and the way back to memory with a decoder of Android. The window's part of that way is
  tested with a stand-in for both (`tests/live_hardware_buffers.rs` of `parties-ui`).

### What the client asks of the system

Written on 2026-12-24. The rules are in Rust and have tests that need no phone (`cargo test` in `apps/parties-android`, and
`cargo test -p parties-phone` for those both phones share). What is said of
Android here is read in the sources of platform 36 or in its documentation, unless it says otherwise.

**Seen in the emulator, Android 16, and nowhere else:** the chooser with photos and files, several documents at once, going back without a
choice; saving to Downloads, also beside a file of that name from another application; links with the client open, closed and in its first
run, none opened a second time from the recent applications, broken ones refused; a mention and a join as notifications, without names on
the locked screen, gone after a tap that opens the window; copying to other applications, and pasting with the button of the screen
keyboard; the picture of the first run; the phrase kept out of screenshots and of the recent applications from its first frame on, and
the window free again after it; the client swiped away, also with the chooser open; an application that dies while its file is
copied; a phone without room for a download, which is said, and the same download when there is room; the times after a change of the
zone; Ctrl with A, C, V, X, Z and with a letter that has no command; a mention without the permission for notifications.

**Not seen in the emulator:** a second try that goes on in the middle of a file (a test does it with a real server). **Not tried:** a stream as a notification. Once in six tries the window stayed paler than it should be after a link had come during the first run;
that is not explained and was not seen again.

| Part | Rules | Java |
|---|---|---|
| Clipboard | `clipboard.rs` of `parties-phone`; `parties_ui::window::Clipboard` is what lurq is given | `Clipboard.java` |
| Files that are sent | `src/files.rs`, `src/copies.rs`; `files.rs`, `choices.rs` (the open question) and `file_names.rs` of `parties-phone` | `Files.java` |
| Files that are saved | `src/files.rs`; `downloads.rs` of `parties-phone` | `Files.downloads` |
| Links | `links.rs` of `parties-phone`, on `parties_shell::links` | `MainActivity.openLink` |
| Notifications | `notices.rs` of `parties-phone`, on `parties_shell::facts` | `Notices.java` |
| A secret on the screen | `secrets.rs` of `parties-phone`, on `ShellModel::secret_on_show` | `MainActivity.setSecrecy` |
| Ctrl and a letter | `src/keys.rs`, on `parties_ui::window::shortcut` | `MainActivity.dispatchKeyEvent` |
| The time zone | `zone.rs` of `parties-phone` | `Zone.java` |

**The clipboard** holds texts only. It is read when the user pastes and at no other time, because Android 12 and later say on the screen that an
application read it. A pasted text is cut at `MAX_PASTED_CHARS`. What is copied is not logged. lurq has no bar with "copy" and "paste" on
Android: a field takes them from the keys of a keyboard, or from lurq's gestures of three fingers.

**Ctrl and a letter** of a connected keyboard would type the letter: the text input of `GameActivity` takes the key and does not look at Ctrl (seen
in its class files and in the emulator), and winit 0.30, to which it could be left, tells no modifiers on Android (seen in its source). So
the activity takes these keys before both, and the window runs the command of the key by itself (`Host::edit`): select all, copy, cut,
paste, undo and redo. Every other character with Ctrl does nothing. With Alt held too, as AltGr is, a key types as before. Shift with an arrow and
Ctrl with an arrow still reach nobody as such: that takes a change in `GameActivity`'s text input and in winit.

**Files that are sent**

- "Attach" opens one chooser of the system: the documents, and beside them the photo picker where the phone has one (Android 13, or an
  older one whose modules were updated). The user's picture is asked for with the photo picker, and with the documents where there is none.
- A chosen file is an address of another application (`content:`; no other kind is taken). It is copied into a directory of its own in the
  cache, under the name that application gives it, made harmless, and the engine reads the copy. A name cannot lead out of the directory.
- **An application that dies while its file is copied does not take ours with it.** The system ends a process that holds a stable reference to a
  provider that dies, and `ContentResolver.openInputStream` takes one (seen: a copy from `com.android.externalstorage` ended the client).
  `Files.java` holds an unstable one. The file counts as one that could not be read, also when it came through a pipe, which ends then as
  if it were whole: the other side is asked once more after the last byte.
- **While the chosen files are copied the window says so**, with the card "Getting your files" over the composer, once that has taken 300 ms. The
  answer of the chooser is the moment the user has chosen, and the copies are made after it (`Files::chosen`). An answer without files brings no card.
  How the state knows is in [08](08-client-design.md). Seen in the emulator (Android 16, 2026-12-25) with a file of 400 MB: the card, then the row
  of the upload, then the word that the party takes 50 MB. Two pictures were there before a card was due.
- As many as the message still takes, ten at most (`Chat::MAX_UPLOADS`); if more were chosen, the window says how many were taken. A copy leaves `RESERVE` of the storage free. An application that gives nothing for
  `MAX_SILENCE` is not waited for. What could not be read is said in the window, and the others are sent.
- Ten files are more announcements than a server of the first budgets takes at once, five in five seconds ([03](03-protocol-v2.md), "Rate
  classes"). The engine waits and announces the others then ([08](08-client-design.md), "Files"). Seen with such a server and an engine that
  waited in another way (Android 16, 2026-12-24; not tried again since): of 17 files chosen ten
  were taken, with the word about it, all ten were uploaded, none failed, and they were sent as one message; with one file in the draft the
  word said 9. A message that is sent in the second after the last upload finds the budget empty and goes by itself a second later. Seen
  (Android 16, 2026-12-24) with "Send" pressed without a pause while the ten went up: the message was pale for about a second and then there
  once, with ten files; and with another channel opened while it was still pale: back in the first, it was there with its ten files.
- **Known gap:** uploads of a draft that is lost with the client count for an hour among the ten that a member may have under way or unsent
  ([03](03-protocol-v2.md), section 9). Until then new files are answered with "A limit of the party would be exceeded" (seen).
- The copies are deleted at the next start, all of them. Not earlier: the engine does not say which copy an upload that ended had read.
- A question that is open when the client stops, or whose activity is gone, is answered with nothing, so no thread of the engine waits on.

**Files that are saved** go to the phone's Downloads without a question, under a name that is free there ("report (1).pdf"). From Android 11 on an
application may write its own files there by their path, without a permission. The engine writes a file `.part` there and
renames it (seen on Android 16; 11 to 15 were not tried). Android 10 does not allow it: there the files go to the application's own directory, which
goes when the application is removed. The window says once in a run where they are. A download that failed and is tried again gets
the path of the first try, which the core names (`FileRequest::Save`), and goes on where that stopped. **If the user never tries again, or only
after a new start or sixteen more downloads, the `.part` stays in the folder**, and the file starts anew under another name.

**Links.** `parties://` opens the application, from a browser too. The link goes the way of the desktop's (`parties_shell::links`): it is
checked, waits for the end of a first run, and opens "Join a party". Nothing is sent to its host before the user joins. A link
longer than `MAX_LINK_LEN` is dropped in Java, and none is logged. An activity that is opened from the recent applications, or made anew by the
system, still has the link it once began with; that one is not opened again.

**Notifications** tell of a mention, of somebody who joins the user's room and of a stream that begins in it, while the user is not at the
window. When, is decided as on the desktop, by the settings of the client and "do not disturb".

- Each of the three has a switch on the page "Notifications", and all are off in a new client, as on the desktop
  ([08](08-client-design.md) section 7).
- There is one for each party and each kind, and the next takes its place. All go when the user is at the window again.
- Two channels, which the user finds in the settings of Android: "Mentions" makes a sound, "In your voice room" makes none.
- A locked screen that hides private content shows no name. Names and texts are shortened and not logged. A tap opens the window, not the place.
- The permission is the one asked for with the first room, for the notification of the call, whatever the three switches say.
  Without it nothing is shown, and the rest goes on.
- They come only while the application runs, which outside a voice room is not long (below). The sounds of the interface (`cues`) are not played,
  so the page has no switch of a sound and no volume.

**A secret on the screen**

- A recovery phrase, shown or typed: the window is `FLAG_SECURE`, against screenshots, recordings and the picture among the recent
  applications. It is set as soon as the key is being made, and taken back when the page is off the screen (`WAY_OUT`).
  **On Android 10 and 11 this may not be enough.** `GameActivity` draws into a surface of its own; whether a screenshot may have that is asked
  of the surface alone there, and from Android 12 on of the window above it too (read in the system's `Layer.cpp` of 11 and 12).
- A join code: people do send a screenshot of one, so that is left to them. From Android 13 on it is kept out of the recent applications
  (`setRecentsScreenshotEnabled`): the picture the system keeps is empty. Opened straight from the client, the list shows the living
  window for as long as the user looks at it, and the code with it (both seen on Android 16). **Before that nothing is done**, and the code is seen there: the only means would forbid the screenshot too.

**The time zone.** The dates and times of the window are those of the phone's zone at the moment they speak of, so a message of last winter has
winter time. When the phone gets another zone, they are written again.

What it is to become:

- **Outside a voice room the system stops the application** some time after it left the screen, as on an iPhone. Messages then wait
  until it is opened. Push notifications take a relay run by the project (question Q4) and are not in version one.
- **The host stays thin**: Java only where the system wants Java. The rules are in Rust.
- **The camera** asks for a permission when first used, as the microphone does, not at the start.

## 5. Steps

Each ends in something to look at, and a step starts when the one before was shown.

| # | Step | Shown by | Needs from the owner |
|---|---|---|---|
| 1 | **Done 2026-12-23. First window.** NDK, Gradle project, library; the window with our theme and fixtures, away and back, turned | Pictures from an emulator that runs without a window and without sound; spike 003 goes on | The tools of section 7 |
| 2 | **Done 2026-12-23 in the emulator, not on a phone. Typing.** The software keyboard: Latin, Cyrillic, emoji, corrections, the input above the keyboard | A recording from the emulator, then a phone. **Here the choice of section 3 is made** | A phone, or word that the emulator will do |
| 3 | **Done 2026-12-23 in the emulator, not on a phone. A connection.** Keystore, data directory, engine; joins a party on a test server, signs in again after both sides were killed | The server's log; [spike 010](../spikes/010-android-connection.md) | — |
| 4 | **Works in the emulator, 2026-12-23; not done before a phone was tried. Voice** on AAudio with the system's echo cancellation, loudspeaker, earpiece and headset | Two people hear each other; the echo is judged by ear | A phone |
| 5 | **Works in the emulator, 2026-12-23; not done before an hour on a phone. Voice in the background**: the service, a locked screen, a phone call in between, Wi-Fi to mobile data, the window closed and opened again | An hour without a drop, from the log | Time with the phone |
| 6 | **Works in the emulator, 2026-12-23, for the pages that are built; not done before members and "You" are there. The phone layout** of the iOS work on Android: back, insets, sizes (section 4) | Pictures at three sizes | — |
| 7 | **Works in the emulator, through memory and without a copy, 2026-12-24; not done before half an hour on a phone. Watching** with MediaCodec | A stream from a computer, with frame rate and temperature after 30 minutes, and the two ways compared | A phone |
| 8 | **Works in the emulator, 2026-12-24, but for what section 4 names; not done before a phone. Being a good application**: files and photos, clipboard, links, notifications (section 4) | A checklist gone through on the phone | — |
| 9 | **Begun 2026-12-25: what needs no key (section 6). A package for people**: signing, the workflow, the way of updates | An APK that a stranger can install | The answers of section 8, the signing key |
| 10 | After version one: the camera, then the screen with MediaProjection | A picture on another client | Leave for camera and screen |

## 6. How it reaches people

Read on Google's pages on 2026-12-23:

| Rule | For us |
|---|---|
| Google asks for verified developers since 2026-09-30, at first only where an application comes from a participating shop in Brazil, Indonesia, Singapore or Thailand, and "globally for all apps on certified Android devices in 2027". The full account costs 25 US dollars and wants an identity checked. Applications of others then take a one-time setup by the user, with a day of waiting | An APK from our page is not touched by it today, as we read it. During 2027 it needs a verified account all the same, so the account is not a question of Google Play alone |
| Google Play: new applications target Android 16 (API 36) | We target 36 from the start |
| Google Play: a new personal account needs a closed test with 12 testers for 14 days before the first release | Two weeks to plan for. An account of an organisation is not named there |
| Google Play: 64-bit code must work with memory pages of 16 KB | The NDK does so by itself since r28; the libraries we take ready-made are to be checked |
| Google Play reviews each type of foreground service | `microphone` for the call, `mediaPlayback` for who only listens; both are to be declared |

The key that signs an APK can never change without every user installing anew. It is made once, by the owner, and kept like the release
key. Client and server are one release (D-42): the APK becomes one more file of it once the owner agrees. An APK from our page is not
updated by Android; whether the client asks Depot, as on Windows, or the user looks for himself is open.

### What is there without a key

Written on 2026-12-25. `assembleRelease` makes a package without a signature, which no phone installs before it has one. The workflows of the
release do not build it. What is said of the package here was read out of it on Windows, for arm64 and x86-64.

**It runs in the emulator** (2026-12-25, Android 16, x86-64, signed with a debug key for the trial). It starts over the data of the debug build. Run in it:
a message typed with the software keyboard and sent, a voice room, a stream in H.265 through MediaCodec, the call going on behind the launcher, "Leave"
from the notification, a picture sent through the photo picker and saved to Downloads. The page of the recovery phrase is marked secure, the pages
around it are not. The icon was looked at in the launcher.

**The arm64 package ended at its first start** (2026-12-25, in the same emulator, which translates ARM), with "Expected an exception after ExceptionCheck"
from `jni` 0.22.4. A `jboolean` of Java is one byte, and the calling convention of ARM64 (AAPCS64) leaves what is above it in the register undefined.
`jni-sys` 0.4.1 declares it as a `bool` of Rust, for which the compiler takes the register to be clear, and so 71 calls of `ExceptionCheck` tested the whole of
it; the translator left something there. With those 71 instructions changed by hand, and nothing else, the application started and showed its first page.
Whether Android on a real phone clears the register was not looked at. The client builds a copy of the crate (`vendor/jni-sys`, selected in
`apps/parties-android/Cargo.toml`, which says why) whose functions return the byte, for all 13 that `jni` or its macros can call with a fixed list of
arguments; the other three, with a variable one, now have the byte for their type. Read in the arm64 library built with it: `jni` 0.22 calls five of
them, `ExceptionCheck`, `IsSameObject`, `IsInstanceOf`, `IsAssignableFrom` and `CallBooleanMethodA`, and the answer of each is tested as a byte. The crate of the
keystore calls through `jni` 0.21, whose `jboolean` is a byte already. The fault has not been reported upstream.
The other direction had the same fault: the `boolean` parameters of `windowSeen` and `keyWithControl` in `activity.rs` come as `u8` now. One place is left, in the
crate `ndk` 0.9.0: section 9.

**With the copy the arm64 package runs through the translator** (2026-12-26, a debug signature, installed afresh): the first start with a name and the page of
the phrase, a join link, the system's questions for the microphone and the notifications, a voice room, a stream in H.265 with MediaCodec, the call going on behind the
launcher, a message, a picture from the photo picker, and a second start that signs in with the key of the first. No text typed and no join code stood in the log.
The translator runs our code for ARM, but the system and the graphics are those of x86-64, so this says nothing of a phone's drivers or its speed.

**Not tried: a phone, the themed icon and the first screen.** The jobs `android`, `android-tests` and `deny` passed on GitHub on 2026-12-26, before the copy.

- **Nothing that is typed goes to the log.** The text input of `GameActivity` writes it with `Log.d`; R8 takes the calls of `Log.d` and `Log.v`
  out of the whole package. What it logs above these two levels has no text. The debug build still writes it.
- **What native code calls by name keeps its name**: the methods our library calls, by rules of ours; the native ones it answers, and what the
  C++ of `android-activity` looks up, by those of the Android plugin and of AndroidX (`@Keep`).
- **The library names no folder of the computer it was built on.** `build.ps1` gives them short names, for Rust and for C: `/cargo` for cargo's,
  `/rust`, `/ndk`, `/target`, and nothing for the repository. The rest of the path stays, and `parties-crash` reads the crate from it
  (`allowed.rs`). Before, more than two thousand paths began with the folder of the user.
- **The licences are in it** (document 11, section 5.4): `assets/THIRD-PARTY-NOTICES.txt`, `assets/licences.json` with the same for a page of the
  application, and `assets/LICENSE.txt`. The release build makes them by itself (`host/app/licences.gradle`), so it wants cargo and `ANDROID_NDK_HOME`,
  and the network once, for the POMs of the Java libraries: `./gradlew :app:javaLibraries` fetches them. They name 331 crates, 17 works inside of them, 45
  Java libraries, three works inside of Kotlin's, the NDK in two entries and the standard library of Rust, and make the package 0.25 MB larger. **Nothing in the application reads them yet**: the page comes with
  the phone layout, and the reading after it. Made with the real POMs on
  2026-12-26: all 45 name Apache-2.0. The package with them started in the emulator, over the one before.
- **`check_apk.py` looks for all four in the finished package.** It reads the names from the sources, so a method that is new in Rust and
  missing in the rules is found there.
- **The icon** is the mark in one drawing, made by `packaging/icons/make.py`: on the accent, in a circle of 66 of its 108 dp, which every
  shape of a phone leaves whole. A themed icon has the same shape. The window, and with it the first screen of Android 12 and later, has the ground of the
  light "Night".
- **The version** comes from `set_version.py`, as everywhere. The client tells it to the server and shows it on the page of the application, both
  from `Cargo.toml`. Android takes an update by a number, which the script makes of it: 2.1.0-beta.2 is 201003002. A name of a test version has the place
  that semantic versioning gives it, before its release. **There is no number beyond 20.99.99**, nor beyond the 999th test version, nor for a test
  version without a count behind a dot (`2.1.0-video-3`). The script writes 0 then. The other systems are released as always; the plugin of
  Gradle refuses to pack it. Two features (names of our own, `2.1.0-video.3`) may get the same number: nobody goes from one to the other by an update.
- **On GitHub** the job `android` of `rust.yml` lints, builds and packs for arm64 and runs the script; it names the NDK it takes and fails when the image has
  another. It keeps nothing. The tests of the crate have a job of their own on Windows, `android-tests`, and `cargo deny` reads the second lock file. Gradle looks for grave
  faults in a release build by itself (`lintVital`). That takes about 100 MB of libraries of Google's, was left out here, and runs on GitHub for the first
  time.

## 7. Tools

Here before: Android Studio with Java 21, the SDK with platform 36 and build tools, `adb`, the emulator with hardware acceleration,
images of Android 16. Installed on 2026-12-23, for steps 1 and 2:

| Tool | Size | From |
|---|---|---|
| NDK r30, the long-term version | 728 MB to download (read), 2.1 GB on the disk (measured) | Google |
| Rust's targets `aarch64-linux-android` and `x86_64-linux-android` for 1.97.1 | 140 MB each on disk (measured on another toolchain) | rustup |
| `GameActivity` and the plugin of Gradle, with what they need | Not known, assumed under 300 MB | Google's Maven repository |
| `nasm`, for the x86-64 library alone | It was here, for the desktop client | nasm.us |
| A virtual device from the Android 16 image that is here | No download; some GB on the disk while it exists (assumed) | — |

Later, before step 9: an image of the oldest Android we promise; the one of Android 9 that is here takes 2.8 GB on the disk (measured).

## 8. Questions for the owner

| # | Question | Proposed |
|---|---|---|
| 1 | May the tools of section 7 be installed, and the emulator started without a window and without sound? | **Answered 2026-12-23: yes.** Installed the same day |
| 2 | Is there an Android phone for trials, and which? | Needed at step 4 at the latest: an emulator says nothing about echo, touch or battery |
| 3 | The oldest Android | Android 10 (API 29): 96.6 % of the devices (read, October 2026). Android 8 would add 2.6 % |
| 4 | The way to people | An APK in the release first, Google Play after it |
| 5 | What version one can do with pictures | Watch only, as on the iPhone |
| 6 | May lurq's author be asked about Android, and may our shell be offered to him? | **Answered 2026-12-23: yes, as pull requests** |
| 7 | What do we build on until lurq and winit have released it? | **Answered 2026-12-23: our fork of lurq, by commit, until lurq has the support itself.** It has since 0.88.0. The patch of winit is not taken: with the Back key given to the application the activity does not end that way, and where Android ends it the window is closed from our side |
| 8 | Who reads the notices of the package once before the first release? | A person, for two things: the authors of `ndk`, `ndk-sys` and `ndk-context`, taken from the crates; and whether the 472 KB about the C library of Android are wanted (document 11, section 5.4) |

## 9. Risks

| Risk | Answer |
|---|---|
| lurq cannot be made to run well at a sensible price | Steps 1 and 2 come first and are small; the engine loses nothing by it |
| We alone keep Android alive in lurq | Offered upstream early; until then each new lurq is tried on the emulator before we take it |
| Makers of phones end applications in the background, a service or not | Step 5 on a real phone; more than one maker before a release |
| The system's echo cancellation differs from phone to phone | Our own canceller is there and can be turned on; judged by ear in step 4 |
| `GameActivity` writes the text of every input to the log of the system (run: a join code stood there), so recovery phrases too. Only the application itself and a computer on the USB cable can read it there | The shrinker takes those calls out of the release build, and `check_apk.py` finds none left (section 6). Run on 2026-12-25 in the emulator with that build: a message typed with the software keyboard and sent stood in no buffer of the log, neither from the application nor from the system. A join code and a recovery phrase were not typed in it. The debug build writes the text as before |
| `ndk` 0.9.0 takes the C `bool` of `AMediaFormat_getRect` for one of Rust, and the arm64 library tests its whole register (read, not seen to fail). A "no" taken for a "yes" would give the decoder through memory an empty crop | If a picture has a wrong size on a phone, look there first; a correction of `ndk`, or another way to read the crop |
| When crash reports come to Android, they are sent over TLS that asks the phone for its certificates: `rustls-platform-verifier` must be initialised with the activity, and its Kotlin class packed and kept by R8, or the client ends in a panic | Today nothing calls it, and the linker drops it from the library. To be done together with the crash reports |
| `unsafe` and Java bridges spread through the client | They live in `apps/parties-android` and the platform crates, behind safe interfaces |
