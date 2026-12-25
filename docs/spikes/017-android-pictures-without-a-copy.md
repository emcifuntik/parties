# Spike 017: pictures of MediaCodec on Android without a copy

**Date:** 2026-12-24  
**Question:** can the window draw a decoded picture from the hardware buffer (`AHardwareBuffer`) the decoder left it in, with lurq's Vulkan, and
is it worth it?  
**Verdict:** confirmed for H.264 and H.265 in an emulator of Android 16: the pictures are right. That it is worth it is **not** shown there: the
emulator spends more of the processor on it than on the copy, not less. A phone has to say.

## Setup

| Component | Version / build |
|---|---|
| Commit of Parties | `bf5bcfcb` with the change this report comes with |
| lurq | the fork's 0.85.1 (`6041ef60`) with the hardware buffers and a fix of the shell, both of this change |
| Key crates | `wgpu`, `wgpu-hal` 31.0.1, `ash` 0.38, `ndk` 0.9.0, Rust 1.97.1 |
| Android's side | NDK r30, `minSdk` 29, `targetSdk` 36 |
| Operating system | Android 16 (x86-64) in the emulator 36.3.10, without a window and without sound; server and sender on Windows 11 Pro |
| Graphics | Vulkan 1.4 of the emulator, passed on to the card of the computer |

## What was done

The decoder by itself, with pictures in buffers and in memory, against the software decoders:

```powershell
cargo test -p parties-encdec --release --test media_codec --target x86_64-linux-android --no-run
adb push <the test program> /data/local/tmp/; adb shell /data/local/tmp/<the test program> --ignored --nocapture --test-threads=1
```

lurq's import and its colours, by its own tests (`hardware_buffers`), pushed to the emulator and run in the same way.

The application, with a member without a window that shares a test pattern encoded by the graphics card, 1280 x 720 at 30 a second. Two builds
of the same tree: as it is, and with `drawing_card` of `apps/parties-android/src/drawn_buffers.rs` answering `None`, which is the way through
memory.

```powershell
adb shell cat /proc/<pid>/task/*/stat               # twice, 20 s apart: the processor of each thread
adb logcat                                          # "watched stream session", every ten seconds
adb shell settings put system user_rotation 1       # on its side
adb shell input keyevent 3                          # Home; 26 for the lock
adb shell dumpsys meminfo <pid>; adb shell ls /proc/<pid>/fd
```

Tried and given up: Vulkan's validation layer on the computer, under the emulator. The emulator hung at its start, twice.

## Findings

All observed, but where it says otherwise:

![The stream in the room, alone, and with the phone on its side](assets/017/without-a-copy.png)

1. **The buffer can be drawn.** The emulator has `VK_ANDROID_external_memory_android_hardware_buffer`, the foreign queue family and the
   conversion of YCbCr. The decoder's buffer is `Y8Cb8Cr8_420`; Vulkan calls its format `UNDEFINED` with an external number, so it can be read
   through a conversion made for that number only, never as two planes.
2. **The colours the driver suggests are wrong for us.** It names BT.601 of the full range, our streams are BT.709 of the video range. What the
   stream says is used and the suggestion is not. The pictures then equal those of the software decoder: 0.18 of 255 off in the mean, 0.6 at worst,
   at 1280 x 720 and at 854 x 480, where the buffer is larger than the picture.
3. **`wgpu-hal` 31.0.1 does not switch the YCbCr conversion on**: it fills the structure for the feature and does not chain it (read in its
   source). lurq asks for it itself when it opens the device.
4. **No fence ever came** in the emulator: an image was written when it was given out. A real driver may give one, and it is waited for.
5. **A picture has to be matched by its time.** An image that comes late would otherwise be shown for the next one, and the stream would stay
   one picture late.
6. **The first picture costs more.** The first call of a decoder with a surface took about 100 ms, about 9 ms in memory; the first import into
   Vulkan took between 2 and 90 ms.
7. **One picture of ten was lost once**, in one early run, and never again. Not explained. A test with two decoders at once missed its count once
   too (35 of 40), with builds running on the computer, and passed six times of six after it.
8. **Nothing is left behind.** After opening and leaving a stream 50 times the heap was at 55.2 MB (54.7 before), the process at 156 MB (160),
   with 210 open files (205).
9. **A page after a stream could stay empty.** 5 of 14 changes from a watched stream to the chat showed no content until the screen was
   touched; without a stream none of 14. lurq presented the first frame of the page's fade itself, because a video had just played, and asked for
   no second one, on every system (read in its source). With the fix none of 41 changes to the three other pages stayed empty,
   and none of 14 to the chat in the build of the final code (2026-12-25), where H.264 and H.265 were looked at once more.
   On lurq 0.87.0 with the same change (`08298ca5` of the fork) again none of 14, and H.264 in the tile and filled was right.
   Whether a page stayed empty after pictures through memory too was not tried; what lurq did wrong does not look at where a picture is (read).

## Measurements

Optimised media crates in a debug build, the two builds in turn on the same stream, three rounds with two times of 20 s each, so six values to a
cell; other builds ran on the computer most of the time. 100% is one core. The noise model of the voice takes between 3% and 20% by itself in no
order, so it is left out of the sum.

| H.264 | Decoded a second | Thread that draws | Process without the voice's thread | One `decode` call | Process, PSS |
|---|---|---|---|---|---|
| 1280 x 720, in buffers | 22.3 to 25.4 | 18.9 to 23.4%, mean 20.6% | 42 to 58%, mean 47% | 8.2 to 10.7 ms, mean 9.0 | 158 to 169 MB |
| 1280 x 720, through memory | 20.3 to 24.9 | 11.3 to 17.6%, mean 13.7% | 33 to 57%, mean 43% | 7.7 to 21.5 ms, mean 11.6 | 170 to 176 MB |
| 1920 x 1080, in buffers | 10.0 to 11.5 | 10.9 to 13.4%, mean 11.9% | 27 to 34%, mean 30% | 7.2 to 9.8 ms, mean 8.4 | 167 to 168 MB |
| 1920 x 1080, through memory | 8.8 to 11.1 | 7.1 to 9.3%, mean 7.9% | 27 to 37%, mean 31% | 10.3 to 17.0 ms, mean 12.5 | 175 to 184 MB |

30 pictures a second were asked for; the rest the sender did not make. No picture was dropped.

- The thread that draws is dearer with buffers: by about seven points at 720p, and by four at 1080p with less than half the pictures. Nearly
  all of its time is in the kernel in both builds (720p, four times 20 s: `utime` 3 to 11 ticks, `stime` 386 to 507 with buffers and 265 to
  289 without). That this is the emulator passing each call of Vulkan to the computer is assumed: a profile would show it, and the emulator
  allows none without loosening a setting of its security.
- The copy grows with the picture and the work with buffers does not: at 1080p the two are even.
- With a buffer the decoder's thread is free about 3 to 4 ms earlier for each picture, and the process is 8 to 14 MB smaller.

The values say nothing about a phone.

## Trial on a real machine

| Item | Result |
|---|---|
| H.264 and H.265 watched in the room, with the colours of the still picture before it | pass, emulator |
| Filled, turned and turned back | pass, emulator |
| Home, lock, another tab, and back | pass, emulator: no picture decoded meanwhile |
| Broken units, with pictures in buffers | not checked |
| AV1: the emulator has no hardware decoder for it, so its pictures are in memory | not checked |
| Back to memory when a decoder's images fail | not checked with a decoder of Android; tested with stand-ins |
| What the calls into Vulkan are, judged by its validation layer | not checked |
| A phone: Adreno, Mali and others, a fence, protected or odd formats, heat, battery | not checked |
| Android 10 to 15 | not checked |

## Issues observed

- One build at a time and other builds on the computer: every time above moves with them.
- The sender without a window is a debug build and falls below 30 pictures a second while others build: to about 24 at 1280 x 720, to 11 at
  1920 x 1080.

## What this settles

The second half of step 7 of [20](../architecture/20-android-client.md) for the emulator. The document agrees with it: buffers where lurq says that it
draws them, memory otherwise. Step 7 is done when a phone has shown a stream for half an hour,
and the same comparison of the two ways belongs to that trial: if memory is cheaper there too, `drawing_card` is the one place to change.
