# Spike 007: a connection from Android

**Date:** 2026-12-23  
**Question:** do the engine, the keystore, the client database and the window work together in an application on Android, against a real
server?  
**Verdict:** confirmed, in an emulator — the application makes an identity, joins with a code, sends a message, signs in again after it
was killed, and comes back by itself after the server was. No phone was tried.

## Setup

| Component | Version / build |
|---|---|
| Commit of Parties | `801dc88` with the change this report comes with |
| Rust toolchain | 1.97.1, targets `x86_64-linux-android` (run) and `aarch64-linux-android` (built) |
| Key crates | `lurq` 0.85.1 with our three pull requests, from the fork: `7b33513b` in the first trial, `6041ef60` in the second; `android-activity` 0.6.2, `android-native-keyring-store` 2.0.0 |
| Android's side | NDK r30, `GameActivity` 4.4.0, Gradle 8.13 with its Android plugin 8.13.2, `minSdk` 29, `targetSdk` 36 |
| Operating system | Android 16 (x86-64) in the emulator, without a window and without sound; the server on Windows 11 Pro 10.0.26300 |
| GPU, driver | the emulator's Vulkan |
| Devices (kind, not name) | none |

## What was done

```powershell
pwsh apps/parties-android/build.ps1 -Target x86_64-linux-android
# in apps/parties-android/host
gradle :app:assembleDebug --offline
adb install -r app/build/outputs/apk/debug/app-debug.apk
adb shell wm density 160
adb shell am start -W -n app.parties.client/.MainActivity
```

`parties-server` ran on the computer, bound to its loopback, which the emulator reaches at 10.0.2.2. Taps and text came through
`adb shell input`, so the software keyboard was on the screen but the text did not go through its keys
([spike 003](003-lurq-on-android.md) did that).

The trial ran twice on the same day: first on an earlier state of the change, then again on the state that is committed, after the
window had been put under the bars of the system and lurq's typing had been rewritten. In the second a message went through keys of
the software keyboard. Where the two differ, a finding says so.

The density was set to 160 because only the layout of the desktop exists. At the emulator's own 420 that layout does not fit the screen.

## Findings

1. **Observed:** the application starts and shows the first run. A typed name makes an identity and shows its recovery phrase; the
   database is in the application's `files`, the sealed key in its `shared_prefs`.
2. **Observed:** a join code is recognised, the server answers before the join, and the join is admitted. The server's log has the
   session, and a message sent from the application is in the channel.
3. **Observed:** after `am force-stop` a new start shows the same fingerprint and signs in without a code. So the identity key was read
   back from the keystore by another process.
4. **Observed:** away to the home screen and back, the session is there and the window draws.
5. **Observed:** the server was killed and started again. The client was admitted again 54 s after the kill the first time and 37 s the
   second, by itself. **Until it notices, the screen says "Online"**: a killed server says no goodbye, and the connection ends at its
   idle limit of 30 s (seen in our code). That is the engine's, the same on every system.
6. **Observed:** no panic, no crash and no "not responding" of this application in `logcat` during all of it.
7. **Observed:** the title bar of the desktop, with its three buttons, lies under the system's status bar. The phone layout
   has none.
8. **Observed in the source:** when the window's own button closes it, the process stays, and winit makes no second loop in it. The next
   start then ends at once, until the system ends the process. Not tried. It belongs to step 5 of
   [20](../architecture/20-android-client.md), which opens the window again.
9. **Observed in the source:** `android-native-keyring-store` drops the answer when the system could not write its file. A full disk can
   lose a new identity key without a word.
10. **Observed:** what is typed stood in the log of the system, a join code with its secret too, from two sources. winit warns of every
    text with the text in it; the client leaves winit out of its log now, and the second build showed no such line. `GameActivity`
    writes the same from Java at debug level, under the tag `gti.InputConnection`. **That one is still there**: a risk in document 20.
11. **Observed once:** the emulator's kernel panicked (`fatal_exception_in_interrupt`, while it freed memory of its own) as the
    application was started right after an installation. Ten starts later on, six of them right after an installation or with
    cleared data, did not repeat it. The cause is not known; the trace has nothing of the application.
12. **Observed:** the keyboard covers the input for messages, because the layout of the desktop does not heed the safe area. The phone
    layout has to.

## Measurements

| What | Value | How often measured, how to repeat |
|---|---|---|
| Start to the first frame the system counts, process not running | 2.3 s the first time, 1.0 s later | Once each, `am start -W`. In an emulator: not a claim about a phone |
| The same in the second trial | 1.0 to 2.7 s in eight starts, 14.8 s in one | The slow one was the first start of a new build; it did not repeat, and why is not known |
| Admitted again after the server was killed | 54 s and 37 s | Once in each trial, from the server's log |

## Trial on a real machine

| Check | Result | Notes |
|---|---|---|
| Any phone | not checked | |
| The screen locked, Wi-Fi to mobile data | not checked | Step 5 |
| Closing with the window's button and opening again | not checked | Finding 8 |
| An Android older than 16 | not checked | |

Pictures: none are kept. They show a recovery phrase and a join code.

## Issues observed

Findings 5 and 7 to 12.

## What this settles

- Section of the documents or open decision affected: step 3 of [20](../architecture/20-android-client.md).
- Does the result contradict a document? No.
- Next step: step 4, voice. It needs the owner's leave for the microphone, and a phone.
