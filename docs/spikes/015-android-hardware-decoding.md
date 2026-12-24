# Spike 015: watching streams with MediaCodec on Android

**Date:** 2026-12-24  
**Question:** can Parties watch its streams through MediaCodec, called from Rust and with the pictures in memory, and what does Android
expect of us for it?  
**Verdict:** confirmed for H.264 and H.265 in an emulator of Android 16. Speed, heat, battery and AV1 on hardware are open: they need a phone.

## Setup

| Component | Version / build |
|---|---|
| Commit of Parties | `7080510` with the change this report comes with |
| Key crates | `ndk` 0.9.0 (`media`, `api-level-28`), `rav1d` 1.1 and OpenH264 as the measure |
| Android's side | NDK r30, `minSdk` 29, `targetSdk` 36 |
| Operating system | Android 16 (x86-64) in the emulator 36.3.10, without a window and without sound; server and sender on Windows 11 Pro |
| Decoders | `c2.goldfish.h264.decoder`, `c2.goldfish.hevc.decoder`: called hardware, and the computer's. `c2.android.av1-dav1d.decoder`: software |

## What was done

Which decoders there are, and which of them the system calls hardware:

```powershell
adb shell dumpsys media.player
```

The decoder by itself, against the software decoders, on streams made in the test:

```powershell
cargo test -p parties-encdec --release --test media_codec --target x86_64-linux-android --no-run
adb push <the test program> /data/local/tmp/; adb shell /data/local/tmp/<the test program> --ignored --nocapture --test-threads=1
```

The application, with a member without a window that shares a test pattern encoded by the graphics card, as H.264, H.265 and AV1:

```powershell
adb shell input keyevent 3                          # Home; 26 for the lock
adb shell settings put system user_rotation 1       # on its side
adb shell top -b -n 2 -d 5 -p <pid>
adb logcat                                          # "watched stream session", every ten seconds
```

## Findings

All observed, but where it says otherwise:

![Before watching, watching, the stream alone, and back](assets/015/watching.png)

1. **The keyframes are enough.** No `csd-*` is given, and all three codecs start from the parameter sets in the stream.
2. **The pictures are right.** H.264 and AV1 equal the software decoder sample by sample, at 854 x 480, 1366 x 768 and 1920 x 1080 too; H.265 has the
   colours it was made of.
3. **`ndk` 0.9 must not be asked for buffers.** A codec the system took away answers with a positive number (1101), which the crate reads as
   that of a buffer, and reading a buffer that is not there panics (seen in the source). In notify mode every number comes as what it is.
4. **The flexible layout cannot be read** from the NDK: asked for it, the emulator names `0x7F420888` and no layout. NV12 (21) or I420 (19) has to
   be asked for by number.
5. **A rule for how long to wait has to forgive.** The first one took a decoder that was late once for one that always holds a picture
   back, and the stream stayed one picture late for good. The review found it with a made-up clock, no trial had shown it.
6. **A decoder may hold pictures back.** The AV1 decoder answers two units late, and at once with `low-latency`.
7. **Broken units may give no error.** The H.264 decoder of the emulator hides the damage, and it took a further keyframe until the pictures
   were right.
8. **Android does not stop a decoder in the background.** With the application left or the phone locked, 30 pictures a second were decoded for
   nobody, until the activity told the window that nobody sees it. Since then none is.
9. **AV1 on the processor wants its assembly**, as on the computer. The library did not link with it until the linker was told `-Bsymbolic`: the
   assembly reaches its tables directly, which is refused for names a shared library exports.
10. **The bars of the system stay over a stream that fills the screen** unless they are hidden. The first time ever Android lays a notice over
   it, and Back does nothing until it is tapped away.

## Measurements

One `decode` call in the test, optimised build, on a computer busy with other builds:

| Stream | First | Mean of the others | Longest |
|---|---|---|---|
| H.264 854 x 480 | 11.9 ms | 4.3 ms | 5.0 ms |
| H.264 1366 x 768 | 19.0 ms | 7.2 ms | 9.8 ms |
| H.264 1920 x 1080 | 28.9 ms | 9.0 ms | 10.6 ms |
| AV1 854 x 480, processor, `low-latency` | 19.8 ms | 7.4 ms | 9.2 ms |

Making a decoder took 28 to 50 ms, once 124 ms. Java's list of decoders took 29 to 219 ms, once in a run.

In the application, 1280 x 720, as its own log says:

| Stream | Decoder | Received, decoded a second | One picture | Processor (100% is one core) |
|---|---|---|---|---|
| H.264, 30 a second | MediaCodec | 29.7, 30.1 | 5.6 ms | 33% |
| H.265, 30 a second | MediaCodec | 26.8, 28.9 | 8.1 ms | 55% |
| AV1, 30 a second | the processor, with its assembly | 29.7, 30.5 | 5.1 ms | 45% |
| AV1, 30 a second, the build before | the processor, without it | 23.8, 25.3 | 17.7 ms | 71% |
| H.264, 60 asked for | MediaCodec | 36.9, 37.0 | 5.3 ms | not measured |

One run each of about 30 s, a debug build with optimised media crates; the last row is what the sender managed. No picture was dropped. The
process had 218 to 227 MB. The share of the processor holds the window and the voice too, and moves with what else the computer does.

They say nothing about a phone.

## Trial on a real machine

| Item | Result |
|---|---|
| H.264 and H.265 watched in the room, filled, turned and turned back | pass, emulator |
| Home, lock, another tab, and back | pass, emulator: no picture decoded meanwhile, the call goes on |
| The one who shares stops | pass, emulator |
| Two decoders at once | pass in the test; two streams at once in the application: not checked |
| A phone: speed, half an hour, temperature, battery | not checked |
| AV1 on hardware; layouts of Qualcomm, MediaTek and others | not checked |
| The system takes the decoder away (`RECLAIMED`) | not checked, handled by the documentation |
| Android 10 to 15 | not checked |

## Issues observed

The sender without a window is a debug build and fell below 30 pictures a second while others built on the computer. The freezes counted then are
its own.

## What this settles

The first half of step 7 of [20](../architecture/20-android-client.md): MediaCodec can be used from Rust, through memory. The second half, pictures
that stay on the graphics card, needs `AHardwareBuffer` in lurq. Whether it is worth it is for the numbers of a phone to say. The first phone is also to
show how long its decoder takes from input to output: the rule for waiting was tried with slow decoders on a made-up clock only.
