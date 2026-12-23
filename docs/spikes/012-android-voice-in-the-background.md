# Spike 012: a call in the background on Android

**Date:** 2026-12-23  
**Question:** does a voice room go on when the client is in the background, the screen is locked, a phone call comes, the network changes or
the server goes away, and does the client end cleanly when it is closed?  
**Verdict:** confirmed, in an emulator of Android 16 — all of it. The hour without a drop that the plan asks for, battery and other
versions of Android need a phone.

## Setup

| Component | Version / build |
|---|---|
| Commit of Parties | `9e3c6c9` with the change this report comes with, debug build with the media crates optimised |
| Rust toolchain | 1.97.1, target `x86_64-linux-android` |
| Key crates | `ndk` 0.9.0, `jni` 0.22.4, `winit` 0.30.13, `android-activity` 0.6.2, lurq from the fork at `6041ef60` |
| Android's side | NDK r30, `GameActivity` 4.4.0, `minSdk` 29, `targetSdk` 36 |
| Operating system | Android 16 (x86-64) in the emulator 36.3.10, without a window; server and the other member on Windows 11 Pro 10.0.26300 |
| GPU, driver | the emulator's Vulkan |
| Devices (kind, not name) | the emulator's own, read from a file and written to a file: no sound, no microphone |

## What was done

The other member was the engine without a window with virtual devices: it sent a tone and printed each second what it had received.

```powershell
adb shell dumpsys activity services app.parties.client    # the service and its types
adb shell dumpsys notification --noredact                 # the notification and its buttons
adb shell dumpsys audio                                   # the mode of the phone and who has the focus
adb emu gsm call 5551234; adb emu gsm accept 5551234; adb emu gsm cancel 5551234
adb shell dumpsys battery unplug; adb shell input keyevent 223; adb shell dumpsys deviceidle force-idle
adb shell svc wifi disable
adb shell am start --windowingMode 5 -n app.parties.client/.MainActivity   # a floating window, for the second trial
adb shell input keyevent 187; adb shell input swipe 540 1200 540 100 200   # out of the list of recent applications
```

The trial ran twice: findings 1 to 9 on the first state of the change, 10 to 13 after a review had it mended (the move between two parties,
"Mute" pressed twice, a second activity). The second had two servers. After it, "Leave" was mended for the moment after a reconnect;
that moment has tests and was not met here. "Mute" and "Leave" in the notification were tried once more on the last build.

## Findings

1. **Observed:** the first join asks for the microphone and then for notifications, one after the other. Until the microphone was allowed the
   service had the type `mediaPlayback`; after the answers it had `microphone`.
2. **Observed:** after Home the microphone went on reaching the other member, and what they sent was played. The notification
   shows room and party. "Mute", "Unmute" and "Leave" in it work while another application is in front, and the button changes with the state.
3. **Observed:** the same with the screen off and the phone forced into deep sleep (`deviceidle` in `IDLE`), both ways.
4. **Observed:** a phone call that rings does not stop the voice (the phone was set to vibrate). Once answered, both streams closed; after it
   was hung up both opened again by themselves, about three seconds later, with the client in the background all the time.
5. **Observed:** Wi-Fi off, so that the mobile network took over: no reconnect and no gap longer than a second at the other member. One line in
   the log says that the network was unreachable once. The way back was not seen: the phone in deep sleep did not take Wi-Fi again in 14 s.
6. **Observed:** the server killed for about half a minute, with the screen locked: the notification says "Reconnecting…", the service stays, and the
   call comes back with the microphone. The client noticed the loss only after some thirty seconds, its idle limit.
7. **Observed:** "Leave" while the server is away ends the call, and the client does not come back into the room when the server does.
8. **Observed:** swiped out of the recent applications during a call: the others see the member leave at once, service, notification,
   wake lock and the mode of the phone are gone, the process ends by itself, and the next start is a fresh one. Opened again 0, 0.3 and 1 second
   after the swipe the window was there each time. No hang, no "not responding".
9. **Observed:** the buttons in the title bar of the desktop's layout do not answer to a tap in the full screen, and do in a floating window. In the
   full screen they lie under the status bar of the system, which most likely takes the taps (concluded from this, not traced).
10. **Observed:** twelve moves from a room of one party straight into a room of another: after each the service had its type, the wake lock was
    held and there was one notification. After leaving none of them was left.
11. **Observed:** both permissions refused: the service runs as `mediaPlayback`, without a notification, also after Home. The question for the
    microphone left open and the permission given later in the settings of the system: the type became `microphone` when the window came
    back, and the microphone was heard.
12. **Observed:** the close button of the window, pressed in a floating window during a call, ends the process and all that belongs to the call.
13. **Observed:** four times "Leave" and into the room again as fast as taps can: in the room with everything three times, once out of it with nothing
    left. The server lets a member join or leave once a second, which may be why (assumed).

## Measurements

| What | Value | How often measured, how to repeat |
|---|---|---|
| Voice back after hanging up | About 3 s | Once; the other member's count of received packets |
| Gaps in what the phone played, locked and in deep sleep | 17 ms in 21 full seconds of tone | Once, in the file of the emulator |
| "The speakers ran dry" in the log, locked and in deep sleep | 1 to 8 times, 2 to 107 ms, in ten seconds | Five such lines in about 80 s, some while the server was away |
| The process ends after the swipe | About 2 s from the swipe, animation included | Once |

A longer stretch of the same file has gaps of 100 to 300 ms in every second. They came from the other member, which fed its tone too slowly;
once it had a reserve they were gone.

## Trial on a real machine

| Check | Result | Notes |
|---|---|---|
| An hour without a drop | not checked | Needs a phone |
| Battery | not checked | Needs a phone |
| Android 10 to 15 | not checked | The rules for such services differ between them |
| A phone of a maker who ends applications in the background | not checked | |
| Another application that takes the sound for a moment, or for good | not checked | The rules have tests with a fake phone |
| Activity taken by the system in the background ("Don't keep activities") | not checked | The setting had no effect the way it was set |
| A second activity before the first has ended | not checked | Read in the bytecode of `GameActivity`, and mended after it |
| Back from the mobile network to Wi-Fi | not checked | See finding 5 |

## Issues observed

- A microphone file of the emulator is played once and is silence after its end: it has to be longer than the trial.

## What this settles

- Section of the documents or open decision affected: [20](../architecture/20-android-client.md), step 5.
- Does the result contradict a document? yes — document 20 planned that the process owns the engine. It belongs to the activity, because winit
  makes one window in a process; closing the application therefore ends the call. The document is corrected.
- Next step: the phone layout, and an hour on a phone when there is one.
