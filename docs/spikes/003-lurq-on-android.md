# Spike 003: does lurq build for Android

**Date:** 2026-12-23  
**Question:** can lurq 0.85.0, which does not name Android among its systems, be made to run there, and what would that take?  
**Verdict:** inconclusive — all of its Rust passes the type checker for Android, and so does our window on top of it, with a patch of
about 170 lines. Nothing was linked, installed or started: that takes the NDK, which is not on the machine.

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
device.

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

## Measurements

| What | Value | How often measured, how to repeat |
|---|---|---|
| Type check of lurq alone | 60 s | Once, not a claim about lurq |

## Trial on a real machine

| Check | Result | Notes |
|---|---|---|
| The library links | not checked | Needs the NDK |
| A window opens in the emulator | not checked | Needs the NDK, a virtual device and `GameActivity` |
| Back from the background | not checked | |
| Typing with the software keyboard, Cyrillic included | not checked | Not written either |
| Any phone | not checked | |

## Issues observed

None beside the stub's.

## What this settles

- Section of the documents or open decision affected: [20](../architecture/20-android-client.md) section 3.
- Does the result contradict a document? No. Section 6.1 of [08](../architecture/08-client-design.md) says nothing of Android.
- Next step: step 1 of [20](../architecture/20-android-client.md): the NDK, and the first window in an emulator without a window of its
  own.
