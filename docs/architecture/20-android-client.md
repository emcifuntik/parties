# 20 — The Android client

> Status: plan, 2026-12-23. The owner asked for the client (D-45); everything else here is proposed.
> **Steps 1 and 2 are done, in an emulator** ([spike 003](../spikes/003-lurq-on-android.md)). No phone was tried and nothing of it is in the
> repository yet but this plan. "Run" is what was seen in the emulator of Android 16, "checked" is the type checker alone, "seen" is from
> our code or the source of a dependency at the version in `Cargo.lock`, "read" is from a document, "assumed" is neither.

## 1. In short

- The engine builds for Android with its C code and without a change; 183 of its tests pass in the emulator, a real server among them.
- lurq does not support Android, and nothing upstream speaks of it. What it lacks is a shell for the system, not a renderer or a
  layout. That is work of ours, of the kind its iOS shell is, and the largest part of it is text input.
- Our window opens, draws, turns, comes back from the background and takes text and emoji from a software keyboard in the emulator, on a
  patched lurq and winit.
- The phone layout is one for both phones and belongs to the iOS work ([18](18-ios-client.md)).
- Version one: voice, chat and watching streams. The camera comes after it, one's own screen after that.

## 2. What the workspace has for Android

| Part | Today | Missing |
|---|---|---|
| `parties-proto`, `-perm`, `-identity`, `-media`, `-l10n` | Checked | Nothing |
| `parties-transport` | Checked. `ring` has assembly for this target (builds with the NDK); connections, media and trust run | A change of network, Wi-Fi to mobile data, is not tried on any system |
| `parties-store` | Checked; SQLite is bundled | `OsKeystore` answers `Unsupported` (seen). The key goes into a file sealed with a key of Android's Keystore, which is reached through Java |
| `parties-audio` | Checked. `cpal` has a backend for AAudio, from Android 8 | It asks for neither the voice preset nor the voice usage (seen), so the system's echo cancellation stays off, and without its feature `realtime` it does not ask for low latency. So a backend of our own on AAudio, through the crate `ndk`, which `cpal` brings and which has both. The permission for the microphone, the choice of loudspeaker, earpiece or headset, and interruptions by a phone call go through Java |
| `parties-encdec` | Checked. AV1 and H.264 decode on the processor. The platform counts as `Other` (seen) | MediaCodec, decoding first. Without it a phone cannot show H.265, and AV1 on the processor costs battery |
| `parties-video` | Checked; pipelines and test patterns | The camera, and the screen through MediaProjection |
| `parties-core` | Checked. `PlatformServices` has a seam for the keystore, the devices and the video (seen) | An implementation of it for Android |
| `parties-ui` | Checked with its window, on the patched lurq | The phone layout; a font family of its own, instead of the generic one |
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
| The window opened again while the process lives | With winit as published the application hangs once Android ends its activity, on the Back button for one. Three lines in winit mend it; run. So winit is carried as a patch too, or the three lines are offered to its authors |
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
is. What lurq's repository says about it (read the same day): Android is outside its plan for now, by its author's decision, so the
pull requests are an offer and he may refuse them.

| Pull request to lurq, open since 2026-12-23 | What it has |
|---|---|
| ivanzaida/lurq#428: emoji kept as graphs of shapes | For every system, with tests; it stands by itself |
| ivanzaida/lurq#429: a window in an activity of Android | Start, surface, safe area, fonts, a page of documentation, and lurq's phone demo as a Gradle project |
| ivanzaida/lurq#430, a draft: typing | The software keyboard; on top of the second |

winit is changed by others already: pull requests are open there for the end of the activity (rust-windowing/winit#4752), the text
of the keyboard (rust-windowing/winit#4736) and its action key (rust-windowing/winit#4801), for the next version and not for 0.30. Until
then the application hangs when the system ends its activity, and "Send" on the keyboard does nothing. Typing itself does not wait for
winit.

## 4. How it is put together

```text
apps/parties-android/
  src/        the library: `android_main`, PlatformServices of Android
  host/       the Gradle project: manifest, activity, the service for voice, small bridges in Kotlin
crates/parties-audio/src/device/          a backend on AAudio
crates/parties-encdec/src/backends/       MediaCodec
```

- **The process owns the engine, not the activity.** Android ends an activity when it likes. The engine is made once in a process; a
  window attaches to it and leaves it.
- **A foreground service of the type `microphone` keeps a call alive**, with a notification that names the room and has "mute" and
  "leave". It starts when the user joins, while the window is in front, which Android demands, and stops when they leave.
- **Outside a voice room the system stops the application** some time after it left the screen, as on an iPhone. Messages then wait
  until it is opened. Push notifications take a relay run by the project (question Q4) and are not in version one.
- **The host stays thin**: Kotlin only where the system wants Java. The rules are in Rust.
- **`parties://`** is an intent filter. Sound over Bluetooth, the camera and notifications each ask for a permission when first used,
  not at the start.

## 5. Steps

Each ends in something to look at, and a step starts when the one before was shown.

| # | Step | Shown by | Needs from the owner |
|---|---|---|---|
| 1 | **Done 2026-12-23. First window.** NDK, Gradle project, library; the window with our theme and fixtures, away and back, turned | Pictures from an emulator that runs without a window and without sound; spike 003 goes on | The tools of section 7 |
| 2 | **Done 2026-12-23 in the emulator, not on a phone. Typing.** The software keyboard: Latin, Cyrillic, emoji, corrections, the input above the keyboard | A recording from the emulator, then a phone. **Here the choice of section 3 is made** | A phone, or word that the emulator will do |
| 3 | **A connection.** Keystore, data directory, engine; joins a party on a test server | A picture and the server's log | — |
| 4 | **Voice** on AAudio with the system's echo cancellation, loudspeaker, earpiece and headset | Two people hear each other; the echo is judged by ear | Leave for the microphone, a phone |
| 5 | **Voice in the background**: the service, a locked screen, a phone call in between, Wi-Fi to mobile data, the window closed and opened again | An hour without a drop, from the log | Time with the phone |
| 6 | **The phone layout** of the iOS work on Android: back, insets, sizes | Pictures at three sizes | — |
| 7 | **Watching** with MediaCodec, first through memory, then without a copy | A stream from a computer, with frame rate and temperature after 30 minutes | — |
| 8 | **Being a good application**: files and photos, clipboard, links, notifications in a call | A checklist gone through on the phone | — |
| 9 | **A package for people**: signing, the workflow, the way of updates | An APK that a stranger can install | The answers of section 8, the signing key |
| 10 | After version one: the camera, then the screen with MediaProjection | A picture on another client | Leave for camera and screen |

Step 3 needs no window: the engine can go ahead as a program started through `adb` if step 1 or 2 takes long.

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
| 7 | What do we build on until lurq and winit have released it? | Our fork of lurq by commit in `Cargo.toml`, and the patch of winit beside it. Step 3 needs an answer |

## 9. Risks

| Risk | Answer |
|---|---|
| lurq cannot be made to run well at a sensible price | Steps 1 and 2 come first and are small; the engine loses nothing by it |
| We alone keep Android alive in lurq | Offered upstream early; until then each new lurq is tried on the emulator before we take it |
| Makers of phones end applications in the background, a service or not | Step 5 on a real phone; more than one maker before a release |
| The system's echo cancellation differs from phone to phone | Our own canceller is there and can be turned on; judged by ear in step 4 |
| `unsafe` and Java bridges spread through the client | They live in `apps/parties-android` and the platform crates, behind safe interfaces |
