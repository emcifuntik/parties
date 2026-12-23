# 20 — The Android client

> Status: plan, 2026-12-23. The owner asked for the client (D-45); everything else here is proposed.
> **Steps 1 to 3 are done, in an emulator** ([spike 003](../spikes/003-lurq-on-android.md),
> [spike 007](../spikes/007-android-connection.md)). No phone was tried. The client is `apps/parties-android`; it joins a party and chats, in
> the layout of the desktop. **Step 4, voice, works in the emulator** ([spike 008](../spikes/008-android-voice.md)) and is not done: the echo,
> the earpiece and headsets need a phone. "Run" is what was seen in the emulator of Android 16, "checked" is the type checker alone,
> "seen" is from our code or the source of a dependency at the version in `Cargo.lock`, "read" is from a document, "assumed" is neither.

## 1. In short

- The engine builds for Android with its C code and without a change; 183 of its tests pass in the emulator, a real server among them.
- lurq as published does not support Android. What it lacked is a shell for the system, not a renderer or a layout. We wrote it, and
  lurq's author takes it as experimental (section 3); until it is merged we build on a fork.
- Our window opens, draws, turns, comes back from the background and takes text and emoji from a software keyboard in the emulator, on a
  patched lurq and winit.
- The phone layout is one for both phones and belongs to the iOS work ([18](18-ios-client.md)).
- Version one: voice, chat and watching streams. The camera comes after it, one's own screen after that.

## 2. What the workspace has for Android

| Part | Today | Missing |
|---|---|---|
| `parties-proto`, `-perm`, `-identity`, `-media`, `-l10n` | Checked | Nothing |
| `parties-transport` | Checked. `ring` has assembly for this target (builds with the NDK); connections, media and trust run | A change of network, Wi-Fi to mobile data, is not tried on any system |
| `parties-store` | Checked; SQLite is bundled. `OsKeystore` puts the identity key into a file sealed with a key of Android's Keystore, through `android-native-keyring-store`, a crate of the project we use on Windows and macOS; it reaches Java by itself. Run: a second start signs in with the identity of the first | The crate does not say when the system could not write the file (seen), so a full disk may lose a new identity key without a word. If its very first write fails, the next run finds a key without the file's configuration, and the keystore does not open until the application's data is cleared (read in its source) |
| `parties-audio` | A backend of our own on AAudio, through the crate `ndk` (`device/aaudio_backend.rs`). Run: a room is heard and the microphone reaches it. The one of `cpal` asks for neither the voice preset nor the voice usage (seen), so the system's echo cancellation would stay off; `cpal` is not built for Android. Section 4 | Interruptions by a phone call, audio focus and the background: step 5. AAudio's own count of underruns is not read; what our ring lacked is counted, as everywhere |
| `parties-encdec` | Checked. AV1 and H.264 decode on the processor. The platform counts as `Other` (seen) | MediaCodec, decoding first. Without it a phone cannot show H.265, and AV1 on the processor costs battery |
| `parties-video` | Checked; pipelines and test patterns | The camera, and the screen through MediaProjection |
| `parties-core` | Checked. `PlatformServices` has a seam for the keystore, the devices and the video (seen) | In `apps/parties-android` the keystore and the sound are connected; the video is what the engine brings itself. The interface sounds (`cues`) are not played |
| `parties-ui` | Builds with its window, on the fork of lurq (section 4); `window::run_in` opens it in an activity | The phone layout |
| `parties-desktop` | Not for a phone. The composition of engine, store and window lives in it (seen) | The part both phones need, in a crate of its own: [18](18-ios-client.md) section 2 |
| `parties-update` | `PLATFORM` is not one a package exists for | Section 6 |

C and C++ code: libopus through CMake, SQLite, OpenH264, `ring`, and `GameActivity`. All of it builds with NDK r30, for x86-64 and arm64.

## 3. The window

What lurq needs, from the trial and from its source:

| Need | State |
|---|---|
| Start, surface taken and given back, safe area with the keyboard, fonts | Written in the trial in about 120 lines; run |
| Fallback fonts for each script and for emoji | A list as `ios_fallback.rs` is one |
| Text input | Written in the trial in 214 lines; run. `GameActivity` keeps the text of the input and hands it over whole; the shell compares and applies it. On iOS the same task took 1816 lines. Not there: the underline of a word being composed, and the bar with "copy" and "paste" |
| Emoji | Written in the trial in 350 lines; run. The system's font keeps them in a format lurq does not draw |
| Clipboard, links, haptics, the settings of the system, files and photos | Not written; each is a call into Java |
| The window opened again while the process lives | With winit as published the application hangs once Android ends its activity, on the Back button for one. Three lines in winit mend it; run. The patch is not carried: the Back key goes to the application, and the rest is for step 5 |
| Pictures of a hardware decoder without a copy | lurq shares textures by handle on Windows and Apple only (seen). Through memory it works on every system; an `AHardwareBuffer` in Vulkan comes after it |
| Screen readers | Nothing in lurq for Android, as on iOS |

The choices:

| Choice | Costs | Judgement |
|---|---|---|
| **An Android shell in lurq**, written by us, carried as a patch at first and offered upstream | About 700 lines so far, and 30 in winit; the clipboard, links, haptics and files are still to come. Every new lurq is tried by us until its author takes it | **Proposed.** One window for all systems, as `AGENTS.md` asks. The iOS shell shows that the toolkit allows for it |
| Ask lurq's author for Android and wait | Nothing of ours, and no date | Worth asking at once, beside the first |
| A window in Kotlin on top of the engine | Every screen a second time, with its own faults, for one system. It breaks the rule of one UI layer | Not needed: steps 1 and 2 showed that lurq can do it |

The decision was to fall after step 2: a window that opens, comes back from the background and takes Cyrillic from a software keyboard.
The emulator shows all three. **Decided by the owner (2026-12-23): the support goes to lurq as pull requests**, so the first choice it
is. lurq's author reviewed them the same day and takes Android, as experimental ([his
answer](https://github.com/ivanzaida/lurq/pull/429)).

| Pull request to lurq, opened on 2026-12-23 | What it has |
|---|---|
| ivanzaida/lurq#428: emoji kept as graphs of shapes | For every system, with tests; it stands by itself |
| ivanzaida/lurq#429: a window in an activity of Android, **merged on 2026-12-23** | Start, surface, safe area, fonts, a page of documentation, and lurq's phone demo as a Gradle project |
| ivanzaida/lurq#430: typing | The software keyboard; on top of the second |

winit is changed by others already: pull requests are open there for the end of the activity (rust-windowing/winit#4752), the text
of the keyboard (rust-windowing/winit#4736) and its action key (rust-windowing/winit#4801), for the next version and not for 0.30. Until
then the application hangs when the system ends its activity, and "Send" on the keyboard does nothing. Typing itself does not wait for
winit.

## 4. How it is put together

```text
apps/parties-android/
  src/        the library: `android_main`, PlatformServices of Android
  host/       the Gradle project: manifest, activity and `CallAudio.java`; later the service for voice
  build.ps1   builds the library and puts it where Gradle packs it; with `-Lint` it lints it
crates/parties-audio/src/device/          `aaudio_backend.rs`, the streams; `call.rs`, the rules of a call
crates/parties-encdec/src/backends/       MediaCodec (not written)
```

To build it, with `ANDROID_NDK_HOME` naming NDK r30, and Java and the SDK of section 7 for Gradle 8.13:

```powershell
pwsh apps/parties-android/build.ps1 -Target x86_64-linux-android   # the emulator; without -Target an arm64 phone
cd apps/parties-android/host; gradle :app:assembleDebug            # app/build/outputs/apk/debug/app-debug.apk
```

- **It is a workspace of its own, on our fork of lurq.** Its `Cargo.toml` replaces lurq with one commit of
  `emcifuntik/lurq`, which holds the three pull requests of section 3, until lurq has them (the owner, 2026-12-23). A patch counts for a
  whole workspace, so inside the main one Windows and macOS would be built on the fork too. The price is a second `Cargo.lock`, which has
  to follow the first, and that the commands for the workspace do not reach the crate: the gate lints it for
  Android where `ANDROID_NDK_HOME` is set, also after a change of `parties-audio`, `parties-store` or `parties-ui`, whose code for Android is compiled
  nowhere else (of those three it finds what does not compile, and no lint); GitHub's workflows do not know it yet.
- **The start and the end.** `android_main` opens the keystore, makes `client.sqlite` in the application's own directory
  (`internal_data_path`), starts the engine and opens the window; when the window's loop returns, it stops the engine. A start that fails
  is a line in `logcat` (tag `RustStdoutStderr`) and ends the activity.
- **The engine belongs to the run of the activity so far**, not to the process as the next point wants it: that comes with step 5.
  Until then two faults of winit 0.30 stay, both from spike 003. The application hangs when the system ends its activity. And a process
  gives one window: after the window was closed with its own button, the next start in the same process ends at once, with a line in
  `logcat`, until the system has ended the process.
- **Nothing is backed up.** The key that seals the identity stays on the phone, so a copy of the data could not be opened on another one:
  `allowBackup="false"`, and rules that exclude everything for the move to a new phone, which that attribute does not stop on
  the phones of some makers from Android 12 on (read in Android's documentation, not tried).
- **The manifest asks for `INTERNET`, `RECORD_AUDIO` and `MODIFY_AUDIO_SETTINGS`.** The last is granted with the installation; without it
  the mode of the phone and the speakerphone do not change (read in Android's `AudioService`). `BLUETOOTH_CONNECT` is not asked for:
  neither the documentation nor the annotations of the calls we make name it (seen in the sources and the annotations of platform 36), but
  no Bluetooth device was tried. The microphone is not required, so that a device without one can install the client. AndroidX adds one more to the package, `DYNAMIC_RECEIVER_NOT_EXPORTED_PERMISSION`, which the
  application declares for itself and which gives it nothing of the system's.
- **Not connected yet:** the time zone and the language of the phone. The window is in English until the user chooses another language,
  and shows times in UTC. The picture cache on disk is off: pictures are fetched again after each start.
- **The window lies under the bars of the system on every version.** From Android 15 on the system wants that; for the earlier ones the
  activity asks for it and the bars are transparent, or the safe area of lurq would count them a second time (run on Android 16
  only).

### Voice

Built for x86-64 and arm64. Run in the emulator of Android 16 ([spike 008](../spikes/008-android-voice.md)): the dialog of the permission, a
refusal, sound both ways, the mode of the phone, leaving and joining again. **Not tried: whether people understand each other, the echo, the
earpiece and any headset, a change between them, a phone, another version of Android.** The emulator showed no echo cancellation at work.

| Part | Where | What |
|---|---|---|
| Streams | `parties-audio`, `device/aaudio_backend.rs` | Microphone with the preset `VoiceCommunication`, playback with the usage `VoiceCommunication` and the content `Speech`; 48 kHz, 32-bit float, shared, low latency, playback with a buffer of two bursts. A stream AAudio disconnects, as it does when the route changes, is opened again at the next look, once a second; also one that was disconnected before it started, because the route moves some time after it was asked for |
| The rules of a call | `parties-audio`, `device/call.rs` | When a call begins and ends, the list of devices, the default one. Without a system, so tested on every platform |
| What the system does | `host/`, `CallAudio.java`, called through `src/call_audio.rs` | The mode of the phone, the devices, the permission |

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
- **The microphone is asked for when a stream first wants it**, by the dialog of the system, once in a run of the program. Playback works
  meanwhile and after a refusal. The client looks again every second, so a permission given later in the settings of the system works
  without a new start.
- **Cancelling the echo is left to the system**, which the preset and the mode of the phone ask for it. Our own canceller is off and can be
  turned on.

What it is to become:

- **The process owns the engine, not the activity.** Android ends an activity when it likes. The engine is made once in a process; a
  window attaches to it and leaves it.
- **A foreground service of the type `microphone` keeps a call alive**, with a notification that names the room and has "mute" and
  "leave". It starts when the user joins, while the window is in front, which Android demands, and stops when they leave.
- **Outside a voice room the system stops the application** some time after it left the screen, as on an iPhone. Messages then wait
  until it is opened. Push notifications take a relay run by the project (question Q4) and are not in version one.
- **The host stays thin**: Java only where the system wants Java. The rules are in Rust.
- **`parties://`** is an intent filter. The camera and notifications each ask for a permission when first used, as the microphone does,
  not at the start.

## 5. Steps

Each ends in something to look at, and a step starts when the one before was shown.

| # | Step | Shown by | Needs from the owner |
|---|---|---|---|
| 1 | **Done 2026-12-23. First window.** NDK, Gradle project, library; the window with our theme and fixtures, away and back, turned | Pictures from an emulator that runs without a window and without sound; spike 003 goes on | The tools of section 7 |
| 2 | **Done 2026-12-23 in the emulator, not on a phone. Typing.** The software keyboard: Latin, Cyrillic, emoji, corrections, the input above the keyboard | A recording from the emulator, then a phone. **Here the choice of section 3 is made** | A phone, or word that the emulator will do |
| 3 | **Done 2026-12-23 in the emulator, not on a phone. A connection.** Keystore, data directory, engine; joins a party on a test server, signs in again after both sides were killed | The server's log; [spike 007](../spikes/007-android-connection.md) | — |
| 4 | **Works in the emulator, 2026-12-23; not done before a phone was tried. Voice** on AAudio with the system's echo cancellation, loudspeaker, earpiece and headset | Two people hear each other; the echo is judged by ear | A phone |
| 5 | **Voice in the background**: the service, a locked screen, a phone call in between, Wi-Fi to mobile data, the window closed and opened again | An hour without a drop, from the log | Time with the phone |
| 6 | **The phone layout** of the iOS work on Android: back, insets, sizes | Pictures at three sizes | — |
| 7 | **Watching** with MediaCodec, first through memory, then without a copy | A stream from a computer, with frame rate and temperature after 30 minutes | — |
| 8 | **Being a good application**: files and photos, clipboard, links, notifications in a call | A checklist gone through on the phone | — |
| 9 | **A package for people**: signing, the workflow, the way of updates | An APK that a stranger can install | The answers of section 8, the signing key |
| 10 | After version one: the camera, then the screen with MediaProjection | A picture on another client | Leave for camera and screen |

## 6. How it reaches people

Read on Google's pages on 2026-12-23:

| Rule | For us |
|---|---|
| Google asks for verified developers since 2026-09-30, at first only where an application comes from a participating shop in Brazil, Indonesia, Singapore or Thailand, and "globally for all apps on certified Android devices in 2027". The full account costs 25 US dollars and wants an identity checked. Applications of others then take a one-time setup by the user, with a day of waiting | An APK from our page is not touched by it today, as we read it. During 2027 it needs a verified account all the same, so the account is not a question of Google Play alone |
| Google Play: new applications target Android 16 (API 36) | We target 36 from the start |
| Google Play: a new personal account needs a closed test with 12 testers for 14 days before the first release | Two weeks to plan for. An account of an organisation is not named there |
| Google Play: 64-bit code must work with memory pages of 16 KB | The NDK does so by itself since r28; the libraries we take ready-made are to be checked |
| Google Play reviews each type of foreground service | `microphone` is what we use it for |

The key that signs an APK can never change without every user installing anew. It is made once, by the owner, and kept like the release
key. Client and server are one release (D-42): the APK becomes one more file of it once the owner agrees. An APK from our page is not
updated by Android; whether the client asks Depot, as on Windows, or the user looks for himself is open. **Nothing of the release was
changed.**

## 7. Tools

Here before: Android Studio with Java 21, the SDK with platform 36 and build tools, `adb`, the emulator with hardware acceleration,
images of Android 16. Installed on 2026-12-23, for steps 1 and 2:

| Tool | Size | From |
|---|---|---|
| NDK r30, the long-term version | 728 MB to download (read), 2.1 GB on the disk (measured) | Google |
| Rust's targets `aarch64-linux-android` and `x86_64-linux-android` for 1.97.1 | 140 MB each on disk (measured on another toolchain) | rustup |
| `GameActivity` and the plugin of Gradle, with what they need | Not known, assumed under 300 MB | Google's Maven repository |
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
| 7 | What do we build on until lurq and winit have released it? | **Answered 2026-12-23: our fork of lurq, by commit, until lurq has the support itself.** The patch of winit is not taken: with the Back key given to the application the activity does not end that way, and the rest is step 5's |

## 9. Risks

| Risk | Answer |
|---|---|
| lurq cannot be made to run well at a sensible price | Steps 1 and 2 come first and are small; the engine loses nothing by it |
| We alone keep Android alive in lurq | Offered upstream early; until then each new lurq is tried on the emulator before we take it |
| Makers of phones end applications in the background, a service or not | Step 5 on a real phone; more than one maker before a release |
| The system's echo cancellation differs from phone to phone | Our own canceller is there and can be turned on; judged by ear in step 4 |
| `GameActivity` writes the text of every input to the log of the system (run: a join code stood there), so recovery phrases too. Only the application itself and a computer on the USB cable can read it there | Before step 9: the shrinker of the Android build takes those calls out, and a trial shows that the log is clean |
| `unsafe` and Java bridges spread through the client | They live in `apps/parties-android` and the platform crates, behind safe interfaces |
