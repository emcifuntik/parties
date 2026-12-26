# Spike 003: does lurq build for Android

**Date:** 2026-12-23  
**Question:** can lurq 0.85.0, which does not name Android among its systems, be made to run there, and what would that take?  
**Verdict:** feasible, with patches — in an emulator of Android 16 our window opens, draws, turns, comes back from the background and
from the Back button, and takes Latin, Cyrillic and emoji from a software keyboard, on lurq with about 700 lines added and winit with
about 30. No phone was tried. The first part of this report is the type check, the second ("The trial in the emulator") the window, the
third ("Typing in the emulator") the keyboard.

## Setup

| Component | Version / build |
|---|---|
| Commit of Parties | `b599924` |
| Rust toolchain | 1.97.0-nightly (e95e73209 2026-05-05), the one installed toolchain that has the target `aarch64-linux-android`. The pinned 1.97.1 does not have it |
| Key crates | `lurq` 0.85.0, `winit` 0.30.13, `wgpu` 31.0.1, `android-activity` 0.6.1 and, for the insets, 0.6.2, `cpal` 0.18.2, `ndk` 0.9.0 |
| Operating system | Windows 11 Pro 10.0.26300 |
| GPU, driver | not relevant |
| Devices (kind, not name) | none, and no emulator was started |

Found beside it: Android Studio with its Java 21, an SDK with platform 36, build tools 36.1.0, `adb`, emulator 36.3.10 and images of
Android 16 for x86-64 and arm64. The emulator says that hardware acceleration is usable (`emulator -accel-check`). No NDK, no virtual
device; both were added for the second part.

## What was done

`cargo check` only. The build scripts of `ring`, SQLite, libopus and OpenH264 want a C compiler for Android, so a stub stood in for
the compiler, the archiver and CMake: it answers the questions of the `cc` crate through clang and writes empty files. **So no C code
of ours or of a dependency was compiled.**

```powershell
$env:CC_aarch64_linux_android = $env:CXX_aarch64_linux_android = $env:AR_aarch64_linux_android = "<stub>"
$env:RANLIB_aarch64_linux_android = $env:CMAKE_aarch64_linux_android = "<stub>"; $env:RUSTC_WRAPPER = ""
cargo +nightly-2026-05-06 check --offline --locked --target aarch64-linux-android `
  -p parties-proto -p parties-perm -p parties-media -p parties-identity -p parties-l10n
cargo +nightly-2026-05-06 check --offline --locked --target aarch64-linux-android `
  -p parties-transport -p parties-store -p parties-audio -p parties-encdec -p parties-video -p parties-core
cargo +nightly-2026-05-06 check --offline --locked --target aarch64-linux-android `
  -p parties-testkit -p parties-ui --no-default-features --features parties-ui/live
```

All three finished without an error. The first try of the second one failed three times on the stub itself, which answered like the
compiler of Microsoft and wrote an archive that is none; with that mended it passed.

lurq was checked from a workspace outside the repository, with the lock file of Parties:

| Step | Result |
|---|---|
| lurq as published, features `winit`, `wgpu`, `canvas`, `image`; winit with `android-native-activity` | Passes |
| `arboard` 3.7.0 alone, which lurq's feature `clipboard` takes and our window turns on | 8 errors: it has no code for Android |
| A copy of lurq with the patch below, called from an `android_main` | Passes |
| `parties-ui` with its default features (`window`, `live`) on that copy | Passes |

One run of lurq was cut off by a time limit of our own and repeated; it says nothing about lurq.

The patch, in lines added:

| Part | Lines | What it does |
|---|---|---|
| Entry, surface, insets | 102 | `run_in(AndroidApp)`, because winit needs the application's handle before it makes its loop. The surface is let go at `suspended`, nothing is drawn until `resumed`, and a frame is asked for then. Bars, cutout and keyboard go into lurq's `SafeAreaInsets` |
| Fonts | 14 | Loads `/system/fonts`; names Roboto and Noto as the generic families |
| Clipboard | 50 | Leaves `arboard` out. A placeholder: nothing is copied |

## Findings

1. **Observed:** the engine and everything below it needs no change to pass the type checker for Android.
2. **Observed:** lurq's renderer, layout and window shell pass as published. What fails is the clipboard's dependency.
3. **Observed in the source:** without a change lurq cannot be started. `WinitWindow::run` makes the event loop without the
   application's handle.
4. **Observed in the source:** without a change it cannot survive the background. Android takes the window's surface away there, and
   lurq's handler has no `suspended`. The renderer has what is needed (`release_window_surface`; the next frame makes the surface
   again).
5. **Observed in the source:** without a change it draws no text. `fontdb` looks into no directory on Android, and the fallback lists
   of `cosmic-text` are empty there.
6. **Observed in the source:** winit drops the changes of the insets and of the keyboard ("TODO"), so the shell has to ask for them.
   `android-activity` gives them, and the text of the software keyboard, under a `GameActivity` only. Under a `NativeActivity` it
   gives neither. `GameActivity` brings C++ and a library from Google's Maven repository.
7. **Observed in the source:** lurq knows a phone already: touch, momentum, the coarse pointer and Android's back key are common code.
   Text input, haptics, links, the file picker and the settings of the system exist for iOS alone (`ios.rs` 1446 lines, `ios_text.rs`
   1816 lines) and answer "unsupported" or nothing on Android.
8. **Observed in the source:** winit makes one event loop in a process and answers a second with an error, except in a browser; lurq
   unwraps it. Android ends an activity and starts another in the same process, and a service that carries a call keeps that process
   alive. So a user who swipes the window away during a call and opens it again would end the application. The patch does not mend
   this. It has to be mended in winit or by a shell that is not made anew.
9. **Assumed:** that a window opens, that Vulkan or OpenGL ES draws it as on other systems, that the patch does at run time what it
   says, and that touch feels right. A start in the emulator confirms the first three, a phone the last.

## The trial in the emulator

Setup: NDK r30 (30.0.16248370), Rust 1.97.1 with `x86_64-linux-android` and `aarch64-linux-android`, API level 29 for the compiler,
`GameActivity` 4.4.0, Gradle 8.13 with the Android plugin 8.13.2, emulator 36.3.10 with Android 16 for x86-64, started with `-no-window
-no-audio`. Debug builds. The trial's package lies outside the repository: an activity of a few lines in Java, and a library that mounts
our `Shell` on the fixtures, or a page with two inputs.

| What | Result |
|---|---|
| The engine's crates with all their C and C++, for x86-64 and arm64 | Build. No change to our code |
| The library with the window, for x86-64 and arm64 | Links. The segments of the arm64 one are aligned to 16 KB |
| Our window on Vulkan and on OpenGL ES, with the emulator drawing on the computer's card (`-gpu host`) | Drawn whole: theme, icons, text, blur |
| Home and back; turned and turned back | The same picture as before, compared point by point below the status bar; the process lives |
| Back button, then opened again | With winit as published the application hangs. With the patch it opens in the same process with the same picture |
| Bars of the system and the height of the keyboard | Arrive in `ctx.safe_area()`. Our desktop layout does not heed them: its title bar lies under the status bar |
| A touch on an input | Focuses it, shows the caret and raises the keyboard |
| Text from the keyboard | Did not arrive in this trial; see the next one |
| Latin, Cyrillic, Chinese | Drawn. The emoji was not; see the next trial |

Tests of the engine, built for x86-64 and run in the emulator through `adb`; 16 test programs were chosen, not the whole suite:

| Package | Programs | Result |
|---|---|---|
| `parties-transport` | `handshake`, `media`, `streams`, `trust` | 66 passed |
| `parties-testkit` (a real server and clients over QUIC) | `relay`, `smoke` | 14 passed |
| `parties-store` | `settings`, `identity`, `open`, `secrets` | 36 passed, 1 failed: `open` reads a seed file by its path in the source tree, which is not in the emulator |
| `parties-audio` | `worker`, `end_to_end`, `no_alloc`, `echo` | 34 passed, 1 failed: see finding 13 |
| `parties-encdec` | `software_av1`, `software_h264` | 33 passed, 1 ignored |

Findings, numbered on:

10. **Observed:** Android ends the activity on Back, winit only writes the event `Destroy` to the log, and the activity's `onDestroy` waits
    for the native thread for ever. So finding 8 is worse than it was read: the application hangs before a second loop is asked for. Three
    lines in winit mend both: leave the loop at `Destroy`, and allow another one after it. A window swiped away from the list of
    applications was not tried.
11. **Observed:** in a debug build wgpu names its objects, and the emulator's Vulkan driver ends the process on such a name.
    `WGPU_DEBUG=0` avoids it.
12. **Observed:** with the emulator's software renderer (`-gpu swiftshader_indirect`) the first frame is shown and every later one waits a
    second for a picture of the surface and is dropped. With `-gpu host` this does not happen, on Vulkan or OpenGL ES, at a frame latency
    of 1 or 2. That it is the emulator's fault is assumed. A computer without a card, such as a runner of GitHub, may therefore not be able
    to show the window.
13. **Observed:** `a_talker_in_the_room_survives_double_talk` measures 29.0 dB before the double talk, as it does on Linux. The test allows
    25 dB on Linux and asks for 35 dB elsewhere, Android included. Why the systems differ is not known; it matters where the system's own echo
    cancellation is not used.
14. **Observed in the source:** winit hands over touches and keys of `GameActivity` and drops its text events.

## Typing in the emulator

The same setup. Added to the copy of lurq: `android_text.rs` (214 lines), which compares the text the keyboard keeps with the text of
the focused input and carries over the part that differs, and `colr_emoji.rs` (350 lines), which draws emoji. Two keyboards typed:

- Google's, which the image brings, by touches on its keys: Latin and emoji.
- One of our own in the trial's package, which does what a script says through Android's interface for keyboards: compose, commit, mark
  written text for a correction, delete, select, press Return. **All Cyrillic came through this one**: Google's was not brought to show its
  Russian layout.

| What | Result |
|---|---|
| Google's keyboard: "Hello", its delete key, space, an emoji from its panel | Arrive |
| Russian word composed letter by letter, then committed | Arrives, each letter at once |
| Emoji of several code points: a thumb with a skin tone, a family | Arrive whole and are deleted whole |
| A word corrected before the caret; text typed into the middle and over a selection | Right, and the caret where it should be |
| Return | A line in an input of several lines, no change to the text in one of a single line. That a "Send" key sends was not tried |
| From one input to another and back | Each keeps its text; the keyboard gets the text of the input it is in |
| A masked input | The keyboard is told that it is a password; dots are drawn |
| A tap beside the inputs; Back; a tap on the same or another input after Back | The keyboard goes; goes; comes again |
| A writing line at the bottom of the window | Rises above the keyboard and sinks with it |
| An input in a scrolled page, which the keyboard would cover | The page scrolls until it is seen; lurq does that by itself |
| Emoji of the system's font | Drawn. On the computer all 3560 pictures of that font were drawn by the same code and none was empty; about twenty were looked at |

Of these twelve through our own keyboard are checks of a script, run twice without a failure or a crash; the places of the
inputs were measured on screenshots and looked at. The search for the changed part has two tests, run on the computer.

Findings, numbered on:

15. **Observed:** Android 16 keeps its emoji as graphs of shapes (`COLR` version 1) and has no bitmaps of them. swash, which draws
    lurq's glyphs, gives nothing for them. `skrifa` reads the graph and `tiny-skia` paints it; lurq depends on both already. A sweep
    gradient is painted in one colour.
16. **Observed in the source:** a word being composed is taken as ordinary text, so it is not underlined, and an app sees it before the
    user confirms it. Autocorrection works on it all the same.
17. **Assumed:** that other keyboards (Samsung's, SwiftKey, those for Chinese and Japanese) behave. None was tried.
18. **Observed, on lurq 0.85.1 and winit as published:** typing works without a patch of winit. Its loop turns when the keyboard writes, and
    lurq looks at the text then. Only the action key and the end of the activity are lost (finding 10). lurq's own phone demo runs so: its
    glass, its inputs, the way to the background and back, and a turn were looked at.
19. **Observed:** an application that targets Android 16 is not given the Back key, and the system ends its activity. With
    `android:enableOnBackInvokedCallback="false"` in the manifest the key arrives and lurq goes back by itself.
20. **Observed:** the insets need `android-activity` 0.6.2. winit 0.30 takes 0.6.1 too, where they are missing and lurq does not build.

## Measurements

| What | Value | How often measured, how to repeat |
|---|---|---|
| Type check of lurq alone | 60 s | Once, not a claim about lurq |
| Engine for Android from nothing, debug | 40 s for x86-64, 46 s for arm64 | Once each |
| The trial's package, debug, x86-64 | 72 MB | Once; says little of a release build |
| One emoji of 48 pixels drawn from its graph, on this computer | 0.7 ms | Mean of 3560, once. A drawn glyph is kept by lurq. A phone was not measured |

## Trial on a real machine

| Check | Result | Notes |
|---|---|---|
| Typing with the software keyboard, Cyrillic included | not checked on a phone | Works in the emulator |
| Frame rate, touch, battery, sound | not checked | The emulator says nothing about them |
| Any phone | not checked | |

## Issues observed

Findings 10 to 20.

## What this settles

- Section of the documents or open decision affected: [20](../architecture/20-android-client.md) section 3.
- Does the result contradict a document? No. Section 6.1 of [08](../architecture/08-client-design.md) says nothing of Android.
- What the choice in that section was waiting for is there: a window that opens, comes back and takes Cyrillic from a software keyboard.
- Next step: step 3 of [20](../architecture/20-android-client.md): a connection.
