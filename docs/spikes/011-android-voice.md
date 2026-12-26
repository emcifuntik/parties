# Spike 011: voice on Android

**Date:** 2026-12-23  
**Question:** does the client hear and play a voice room through AAudio on Android, and what becomes of the call when it begins, ends and is
refused the microphone?  
**Verdict:** confirmed, in an emulator — a room is heard and a microphone reaches the others. The echo, the earpiece, headsets, how late
the sound is and whether speech is understood need a phone, and none was tried.

## Setup

| Component | Version / build |
|---|---|
| Commit of Parties | `45206c1` with the change this report comes with; the first trial on an earlier state of it |
| Rust toolchain | 1.97.1, target `x86_64-linux-android`, release |
| Key crates | `ndk` 0.9.0, `jni` 0.22.4, `android-activity` 0.6.2, lurq from the fork at `6041ef60` |
| Android's side | NDK r30, `GameActivity` 4.4.0, `minSdk` 29, `targetSdk` 36 |
| Operating system | Android 16 (x86-64) in the emulator 36.3.10, without a window; the server and the other member on Windows 11 Pro 10.0.26300 |
| GPU, driver | the emulator's Vulkan |
| Devices (kind, not name) | the emulator's loudspeaker and microphone, no others |

## What was done

The other member was the engine without a window, with virtual devices (`HeadlessPlatform`, `VirtualBackend`): it joined the first voice
room, sent a tone of 440 Hz or nothing, and printed once a second how loud and at which frequency it heard the room.

The emulator was started twice as below, which reads the microphone from a file and writes what it plays into another, so nothing was heard
and no microphone was open. The last trial had `-allow-host-audio` in place of `-audio wav`: the microphone of the computer, with the
owner's word, for 18 seconds. Only levels were printed and nothing was kept.

```powershell
$env:QEMU_AUDIO_DRV = 'wav'; $env:QEMU_WAV_PATH = 'out.wav'; $env:QEMU_WAV_IN_PATH = 'mic.wav'
emulator -avd <device> -no-window -no-snapshot -audio wav
adb shell wm density 180
adb logcat -s RustStdoutStderr
adb shell dumpsys audio            # the mode, and who set it
adb shell dumpsys media.audio_flinger   # the streams, and the level of each second
```

## Findings

1. **Observed:** the first join shows the dialog of the system for the microphone, and playback runs meanwhile. After "Don't allow" the
   client says that it may not use the microphone, and does not ask again. A permission given later (`pm grant`) opens the microphone at
   the next look, without a restart. Sent to the background, the dialog stays and is there on the return.
2. **Observed:** what was played went to the file as the tone the other member sent, for 43 seconds.
3. **Observed:** the microphone of the computer reached the other member without a break for 13 seconds, as the noise of a room looks: a peak
   three to seven times the mean. That it is understood as speech nobody listened to.
4. **Observed:** the phone is in `MODE_IN_COMMUNICATION` from the join until about a second after leaving, and in `MODE_NORMAL` after it.
   Leaving and joining again within a second does not leave the mode. In every join each stream was opened once, also
   without the microphone, and nothing crashed.
5. **Observed:** the system has the streams as voice: source `VOICE_COMMUNICATION`, usage `VOICE_COMMUNICATION`. It gave no low latency
   (mode asked for 12, granted 10) and showed no effect on the microphone's stream, so **the echo cancellation of the system was not seen
   at work**. The emulator may have none (assumed); `dumpsys media.audio_flinger` on a phone would tell.
6. **Observed:** without a bound the stream had a buffer of 4360 frames, 91 ms, with a burst of 960. The client logged gaps in what it
   played: AAudio may take up to its whole buffer at once, and the worker keeps two bursts ahead. A buffer of two bursts made them rare,
   see below. That the size of the buffer was the cause is concluded from this, not traced.

## Measurements

| What | Value | How often measured, how to repeat |
|---|---|---|
| Gaps in the first 30 s after a join, buffer as the system gives it | 21 gaps, 169 ms in all (13 of them, 118 ms, in ten seconds) | Once; the lines "the speakers ran dry" of the client |
| Gaps in the first 46 s, buffer of two bursts | 2 gaps, 22 ms in all | Once. The computer was not equally busy in both |
| Later runs of 14 s, buffer of two bursts | None in one; 4 gaps, 90 ms, in another, where the microphone overran once as well | Once each. So rarer, and not gone |
| Of the last build, the file of the emulator | One silence of 10 ms in 43 s of tone, besides its start and end | Once |

## Trial on a real machine

| Check | Result | Notes |
|---|---|---|
| Two people understand each other | not checked | Needs a phone |
| Echo on the loudspeaker | not checked | Needs a phone |
| Earpiece, wired, USB and Bluetooth headset, a change between them | not checked | The emulator has a loudspeaker alone. A late change of route was only simulated, with the engine and a fake phone |
| Android 10 to 15 | not checked | |
| A phone call in between, the lock screen, the background | not checked | Step 5 |

## Issues observed

- **The microphone file of the emulator is of no use for speech.** Recorded straight from its sound card (`tinycap`, without the client),
  it is single samples with silence between them. The noise suppression removes that, as it should. With the suppression off it went
  through.
- `pm grant` just before `adb emu kill` was lost with the next start.
- The gear in the title bar did not answer to taps, so the settings of voice were set in the database. The layout of the desktop goes with
  step 6; the cause was not looked for.

## What this settles

- Section of the documents or open decision affected: [20](../architecture/20-android-client.md), step 4 and "Voice".
- Does the result contradict a document? no
- Next step: the same on a phone, with somebody who listens.
