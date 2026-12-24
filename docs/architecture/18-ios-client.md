# 18 — The iOS client

The plan for Phase 6 of [10](10-migration-plan.md): what is there, what is missing, and steps that can each be shown.
Written on 2026-12-23 from the code and from documentation. Later that day the engine was built for iOS and a first
window ran in the simulator ([spike 016](../spikes/016-ios-first-window.md)), and then the engine with a connection to
a server ([spike 008](../spikes/008-ios-connection.md)); nothing ran on an iPhone yet. "Seen" is
from our code or from the source of a dependency at the version in `Cargo.lock`, "read" is from a document, "tried" is
from the spikes, "assumed" is none of them.

The rules of the client stay: lurq draws every screen, the engine knows nothing of the window, and everything the user
does is a `Command`.

## 1. Survey

### What the workspace has for `aarch64-apple-ios` and `aarch64-apple-ios-sim`

| Part | State |
|---|---|
| `parties-proto`, `-perm`, `-identity`, `-media`, `-transport`, `-l10n` | No code for one system that matters here (seen). They build as they are (tried) |
| `parties-encdec` | The VideoToolbox backend is under `target_vendor = "apple"`, and the choice of backends knows iOS (seen). OpenH264's build names iOS (seen). `rav1d` builds without its assembly. It builds (tried), and has not decoded or encoded anything on iOS |
| `parties-core` | Builds the system's video for Windows and macOS only; elsewhere a host with test patterns and the machine's codecs remains, which is enough to watch (seen). Builds for the simulator and for the device (tried) |
| `parties-video` | No camera on iOS. The one of macOS is AVFoundation too, but its module sits beside ScreenCaptureKit and AppKit (seen) |
| `parties-audio` | A backend of our own on the voice-processing unit, with the audio session (`device::ios`, since 2026-12-24; section 2). `cpal` is not used: its iOS host is on the RemoteIO unit, without echo cancellation, and leaves the audio session to the application (seen). The question for the microphone and the real-time priority of the worker are those of macOS. Builds for the simulator and for the device; its rules are tested on computers with a unit and a session that are not real. **Nothing of it has run on iOS** |
| `parties-store` | SQLite is bundled. The keystore is the Keychain, through the store `protected` of the crate we use on macOS: the only one for iOS, and it needs a signed application (read, its documentation). An entry is written with the access "after first unlock, this device only" (seen), because with the default a reconnect behind a locked screen may not sign in (assumed). A probe kept the identity this way in the simulator (tried); the keystore of `parties-store` itself has not run on iOS yet |
| `parties-ui` | Everything is laid out for a window of at least 1020 x 640; the stream view already takes `CVPixelBuffer`s on Apple (seen). No layout for a phone is built; the first drawings are pictures of 2026-11-12 in `docs/design/glass-2026-11/iphone/` (seen). The text family falls back to the generic `sans-serif` (seen). Builds for the simulator, and its text is drawn (tried) |
| `parties-desktop` | The composition (engine, database, feed of the window) is in the desktop application and cannot be used by a phone (seen). The rules for cues, notifications and links from outside are in `parties-shell` since 2026-12-24, for every client, and the composition of a phone is in `parties-phone` (section 2); nothing of either ran on iOS yet |
| C code | libopus through CMake, SQLite, OpenH264, `ring`. All of it builds with Xcode's SDK (tried) |

### lurq 0.85.0

| Need | State (seen in its source; what was tried says so) |
|---|---|
| Start | winit calls `UIApplicationMain` itself, with no delegate. A scene delegate of lurq's (`LurqSceneDelegate`) must be named in `Info.plist`; an application linked against the iOS 27 SDK without scenes ends at launch. A Rust program with a plain `main` starts this way, without Swift (tried) |
| Touch, safe area, keyboard, turning, haptics, frames above 60 Hz | There. The keyboard counts as part of the safe area. Size, safe area, taps and the height of the keyboard are right in the simulator (tried, with lurq's own tools instead of a finger) |
| Front and background, links, shortcuts | There, as `AppEvent`. Front and background arrive (tried) |
| Sheets, tabs, stacked pages, swiped rows, pull to refresh | Components of lurq |
| Files and photos | The system's document picker and photo picker |
| A phone on a desktop | `App::emulate` gives a window the size and safe area of a phone, and the mouse as fingers: the phone layout can be built and tested on Windows |
| Copying a text | `copy_to_clipboard` goes through `arboard`, which has no iOS and takes it for a Linux with X11. It is expected to compile and to fail when used. Copy and paste inside text inputs use the system's own pasteboard |
| Screen readers | Nothing for VoiceOver was found. The macOS part names `NSAccessibility`, the iOS part does not |
| Building | The renderer's texture is not `Send`, which stopped the build on macOS; the same line is under `target_os = "ios"`. `packaging/macos/patch-lurq.sh` mends both. `wgpu-hal` 31.0.1 ends the program in the simulator unless one line of it is changed (tried) |
| Systems | Its README supports "the latest release" of iOS only |

### The Mac

Xcode 27.2, the iOS 27.2 SDK, a simulator with iOS 27.0 and, since 2026-12-23, Rust's two iOS targets are installed.

### Version 1.x

It was an iPhone application for iOS 16.3 and later with the background mode `audio`, a choice of audio routes, no
CallKit and no camera. Its `Info.plist` and its script for the archive are in the branch `legacy`; the script is worth
reading for the check of the debug symbols, nothing else is taken over.

## 2. How it is put together

```text
apps/parties-ios/
  src/            the static library: the C entry, the services of iOS
  host/           the Xcode project: main.swift, Info.plist, assets, the bridge to CallKit
crates/parties-audio/src/device/ios/    a backend on the voice-processing unit, with the audio session
crates/parties-ui/src/components/phone/    the phone layout, for both phones
```

- **The host is thin, and it does not own the application's life cycle.** lurq starts UIKit itself, so `main.swift`
  hands the library its callbacks and calls one function that does not return. [02](02-target-architecture.md)
  section 8 says so too, since the first trial showed that this works.
- **The audio session belongs to `parties-audio`**, behind the seam `CallAudio` that Android has too: category, mode,
  routes, interruptions, a restart of the media services. The application makes an `IosBackend` and is told nothing.
  It is asked in this order: the permission (only for a microphone), the category, the activation, the route, the
  unit. CallKit activates the session itself; that is not built, and the backend will have to leave it to CallKit then.
- **One unit for both directions.** The seam `AudioBackend` opens capture and playback apart; the voice-processing unit
  is one unit with both. The backend shares it between the two streams. Its input is on only while a microphone is
  open, and can only be switched while the unit is not set up: a microphone that opens or closes leaves a short gap in
  what is heard. The rate is the one the unit says, and another rate of the hardware opens both streams again.
- **What breaks opens again**, as on Android: an interruption closes the streams and the owner of the devices tries
  once a second, also after a refusal that depends on the background. An end that iOS never tells is found by asking
  for the sound every ten seconds, and a unit that calls nobody for three seconds is given up whatever it says.
- **A try must not harm what works**, nor go on for ever without a word (`device::ios::patience`). A microphone that is
  refused while the speakers run would stop them twice for each try, so it is tried again after thirty seconds, or when
  an interruption ends or the devices change. The window says meanwhile that the microphone is off, until it is back.
  After three units in a row that call nobody the next one waits thirty seconds too, and the window says that the
  sound is paused.
- **What hangs is left behind**: the thread of the devices waits a quarter of a second for a callback, and then never
  touches that unit again. The next stream makes a new one, and the log counts those that were left. After three the
  backend makes no other and lists no devices, which the window says, until the media services start anew.
- **The route**: a car (CarPlay) counts as a headset, so a call stays there. When iOS takes the sound from the device
  that was chosen, the client brings it back three times in a call, and then leaves it where iOS put it until the
  user chooses another device or the connected devices change.
- **The software canceller, suppressor and gain** are to be off on a phone, where the unit does the same. Nothing does
  that yet: the settings are those of a computer. The canceller and the gain are off unless the user turns them on. The
  suppressor is on by default and suppresses nothing yet: D-47 ([12](12-decisions.md)) asks for the feature `denoise` in
  this client too, and this build does not turn it on. Until it does, the microphone passes as it is, 30 ms late, and
  the level alone opens the gate.
- **What the phones share.** The layout knows neither iOS nor Android: it asks for the safe area, for "back", and for
  what the platform can do. What every client needs, a desktop too, is in `parties-shell`: when a change in a party is a
  notification, links from outside, and names of files. What only a phone needs is in `parties-phone`
  ([02](02-target-architecture.md) section 3), which `parties-android` uses and `parties-ios` is to use. **Nothing of it
  has run on iOS.** It has:
  - `client`: the engine, the client database and the window's feed put together, started and stopped. The application
    hands in its version, how long the client may take to stop, the keystore, the sound and the video;
  - `call`, `call_watch`, `orders`: which voice room the user is in, what a notification says of it, and what its buttons
    do. The display for the call is the only one that has to be there, because the same task carries out the buttons;
  - `notices`, `screen`, `secrets`: the other notifications, the screen while a stream is watched, and who may take a
    picture of the window. Each display may be absent; without the one for notices the window offers no settings for them;
  - `files`: a trait that answers what the window asks of files, puts a word into the window, and is told that the client
    ends. How a file is chosen is each application's own: Android's rules for it are in `parties-android`;
  - `clipboard`, `links`, `zone`: texts, `parties://` links on their way into the window, the time zone;
  - the texts of the notifications, `l10n/en/phone.ftl` ([16](16-translation.md)).

## 3. What a phone cannot do as a computer does

- **Outside of a voice room the system stops the application** soon after it leaves the screen. The connection ends
  after 30 seconds of silence. Messages and mentions do not arrive until the application is opened: that takes push
  notifications, and those take a relay run by the project ([09](09-feature-parity.md) section 9, question Q4).
  Notifications made on the phone itself work only while the user is in a voice room.
- **In a voice room** the background mode `audio` keeps the process and its network alive. That this holds for an hour
  behind a locked screen is what step 4 has to show.
- **The simulator** has no real microphone path, no echo and no locked screen worth measuring. Steps 3 and 4 need an
  iPhone, and an iPhone needs an application identifier and a development profile, which the owner makes.

## 4. Steps

Each ends in something to look at. A step starts when the one before was shown.

| # | Step | Shown by | Needs from the owner |
|---|---|---|---|
| 1 | **First window.** The library, the Xcode project, a lurq window with our theme and fixtures | A picture from the simulator, taken without its window; a report in `docs/spikes/` | Rust's iOS targets on the Mac, and leave to start a simulator. **Shown on 2026-12-23 with a probe; the library and the Xcode project are still to come** |
| 2 | **A connection.** Keychain, data directory, engine; joins a party on a test server and lists its rooms | A picture, and the log of the server | Leave for a simulator and a test server. **Shown on 2026-12-23 with a probe; the Keychain is in `parties-store` since then, and has not run there yet** |
| 3 | **Voice.** The voice-processing unit; first in the simulator with silent devices, then on an iPhone. The backend is written since 2026-12-24 and has not run | Two people hear each other; echo over the loudspeaker is judged by ear | An iPhone, the identifier and the profile; leave for the microphone |
| 4 | **Voice in the background.** Locked screen, a phone call in between, headphones in and out, Wi-Fi to mobile data | An hour without a drop, from the log | Time with the phone |
| 5 | **The phone layout**, drawn in Mazok in `design/parties-phone.mazok`: three directions for the main screens (tabs as in November; one party with voice as a sheet; room and chat together), then every screen of the chosen one. **The owner chose the tabs; their screens are drawn** | The drawings | A look at the screens |
| 6 | **The layout built**: parties, rooms, chat, voice, settings; built and tested on Windows as an emulated phone first | Pictures at three sizes, then the simulator | — |
| 7 | **Watching**: decoding with VideoToolbox, one stream filling the screen, turned sideways, several at once | A stream from a computer on the phone, with frame rate and temperature after 30 minutes | — |
| 8 | **Being a good application**: CallKit, files and photos in the chat, notifications in a voice room, links, copying a text | A checklist gone through on the phone | An answer about CallKit in China |
| 9 | **The camera** | A picture on another client | Leave for the camera |
| 10 | **TestFlight**: signing, archive, privacy manifest, the workflow on GitHub | A build in TestFlight | The entry in App Store Connect, the profile, the word for each upload |

Step 5 depends on no other and can start as soon as it is known where to draw. Steps 7 to 9 can change places.

After the first version: sending the screen (ReplayKit), push notifications, iPad, passkeys and hardware keys.

## 5. What the App Store asks for

From the review guidelines, read on 2026-12-23:

| Rule | For us |
|---|---|
| 1.2, content of users | A way to filter, a way to report with an answer in good time, a way to block a person, and a published contact. **We have neither reporting nor blocking**: no command and no document names them. Without them a refusal is to be expected. They belong to every client and touch protocol and server, so they are a task of their own, and they do not hold up TestFlight with testers of our own |
| 2.1, completeness | The reviewer needs a party they can enter: a public test server with a join code |
| 2.5.4, background | Background work only for what it is meant for; voice is named there |
| 5.1.1, accounts | An application that makes accounts must be able to delete them (seen in a summary only). Whether an identity on the device counts is open; [07](07-server-management.md) section 11 plans deletion on a server |
| Encryption | We bring our own TLS and QUIC, so the declaration of 1.x ("no non-exempt encryption") cannot be taken over unread. Apple's page did not load; to be settled before step 10 |

## 6. Questions for the owner

| # | Question | Proposed |
|---|---|---|
| 1 | The oldest iOS | iOS 26: lurq promises only the newest, and one version back is what we can still try |
| 2 | iPad | Not in version one. An iPhone application starts on an iPad in a window; a layout of its own comes later |
| 3 | What version one can do with pictures | Watch streams and cameras. Its own camera right after the first TestFlight build, its own screen after launch |
| 4 | Which iPhone the trials run on | — |
| 5 | Messages while the application is closed | Not in version one: it takes a relay run by the project, for Android too |
| 6 | Reporting and blocking | Start early, for all clients at once |
| 7 | Where the phone screens are drawn, and which direction | Answered on 2026-12-23: in Mazok; tabs |

Answers are in [12](12-decisions.md) as D-43.

## 7. Risks

| Risk | Answer |
|---|---|
| lurq on a phone was tried by nobody here: text input, scrolling, battery | Step 1 and 2 come before any layout is built; what is broken is reported upstream |
| The voice-processing unit changes the volume of other sound, and gives its own sample rate | Step 3, on a real phone, before the layout is built |
| The backend for the sound was written from Apple's headers and guides. Assumed, and to be tried in step 3: the unit plays with its input off and does not make iOS ask; the order of the loudspeaker, the preferred microphone and the category moves the sound between loudspeaker, earpiece and headset; the notification of an interruption, deprecated in iOS 27, still comes; asking for the sound during a telephone call is refused and disturbs nothing; the list of the inputs stays the same when only the route changes, and a device that goes is missing there by the poll after its notification; a car lists its microphone among the inputs; three seconds are enough for a unit to call for the first time; a new unit works beside one that hangs (`kAudioUnitErr_MultipleVoiceProcessors` says that some platforms refuse it); how long the gap is when a microphone opens | Step 3 with a list of these, on a real phone |
| When both directions keep failing and no interruption is told, the call is given up a second after the last try and begun again by the next (`CALL_LINGER` in `call/live.rs`). Each begin and end may stop and start the music of another application (assumed) | Step 3: music plays in another application while the sound of the client is refused, for example behind a locked screen; judged by ear and from the log |
| By the header a program may activate its session in the background only as the one that is now playing (`AVAudioSessionErrorCodeCannotInterruptOthers`). So after a telephone call behind a locked screen the sound may not come back until the user opens the application: the client tries once a second and is refused (assumed, from the header) | Step 4, with a telephone call behind a locked screen; with CallKit iOS activates the session |
| Known gaps of the sound in rare states of the device, found in review and left open. A unit that calls nobody only while its input is on keeps the speakers silent too, though they alone would play. After a third unit that hangs, a microphone may stay off until the user joins again or chooses a device, if the media services start anew within a second. An input that falls silent while the output runs is not noticed, and the window says nothing. No test covers that a unit that worked for a while clears the count of those that stood still. After unlocking, a refused microphone may take 30 seconds to come back | Step 3 shows whether iOS ever does this, before anything is built for it; the application tells the backend when it comes to the front |
| iOS kills an application that uses too much memory or processor time in the background | The window is to draw nothing while it is not seen; whether it does on iOS is measured in step 4 |
| A screen reader cannot use the application | Known gap of lurq on iOS. Put upstream; it is not promised for version one |
