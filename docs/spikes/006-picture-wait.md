# Spike 006: how late the driver finds a picture of a stream

**Date:** 2026-12-23  
**Question:** does the 4 ms pause between two looks at a picture slot last longer in the client on Windows, and how old is a
picture when it is put into the surface the window draws?  
**Verdict:** confirmed — the pause lasted 10 to 15 ms (median) and up to 22, and a picture was 10 to 12 ms old (median) on
a quiet machine. Since a picture wakes the driver it is 0.03 to 0.07 ms old (median).

## Setup

| Component | Version / build |
|---|---|
| Commit of Parties | before: `42f89f3` with the measuring program on top; after: the commit that adds this report |
| Rust toolchain | rustc 1.97.1, release profile |
| Key crates | tokio 1.54.1, lurq 0.85.0 |
| Operating system | Windows 11 Pro, build 26300 |
| GPU, driver | not used by the measuring program; NVIDIA GeForce RTX 5090, 32.0.16.1742, for the windows of finding 3 |
| Devices (kind, not name) | none; processor AMD Ryzen 9 7950X |

## What was done

`crates/parties-ui/tests/live_picture_age.rs` runs the real server, a client that shares a test pattern of 320 x 180
and a client that watches it, all in one process with the software codecs and without a window. A thread that never rests
notes when a picture came into the slot and when the driver had announced it, which it does right after it put the picture
into the surface. 2 seconds of warm-up, 10 measured. A "run" below is one of its two tests, with 60 or with 30 pictures a
second:

```powershell
cargo test --release -p parties-ui --test live_picture_age -- --ignored --nocapture --test-threads 1
```

For the runs before the change the driver also noted how long each of its pauses lasted, from the start of its `select!` to
the end of the sleep. That code was not committed.

The timer beside real windows was read with `examples/stream_frames.rs` and a runtime of tokio added to it for these two
runs, not committed either, that slept 4 ms again and again. The windows lay beside the screen, without the focus:

```powershell
cargo build --release -p parties-ui --example stream_frames
stream_frames --in main --stream 1920x1080 --fps 60 --warm-up 3 --seconds 5 --position 6000,120
stream_frames --in pop-out --stream 1920x1080 --fps 60 --warm-up 3 --seconds 5 --position 6000,120
```

Before the change each test ran three times, and both builds ran by turns afterwards: the new one six times with 60 pictures a
second and three times with 30, the old one twice and once. "Quiet" below are the first three: this session built nothing
beside them, but the load of the machine was not read. "Busy" are the later ones: other sessions were building. In the last
four of them the load was read about once a second, and the processor was 56 to 100 % busy; in the others it was not read.

## Findings

1. **Observed:** the pause of 4 ms in the driver had a median of 10 ms with 60 pictures a second and of 15 ms with 30, and
   lasted up to 22 ms on a quiet machine. That the packets of the stream end some pauses early, which would explain why the
   busier stream has the shorter ones, is **assumed**; a count of what woke the runtime would confirm it.
2. **Observed:** a picture was therefore 10.5 to 11.6 ms old (median) when it was in the surface, and 15 to 18 ms or
   more in one of twenty. Few were missed: 0 or 1 of 600. The distance between two pictures suffered more: 16.8 ms apart in
   the slot (95 % within 17.5), they were put into the surface 15.6 ms apart, and one in twenty 27 ms or more.
3. **Observed:** a process with the windows of the application open has no finer timer: a sleep of 4 ms lasted 15.4 ms there
   (median; 99 % within 16.3), with the main window alone and with a popped-out one.
4. **Observed:** woken by the picture, the driver has it in the surface after 0.03 to 0.07 ms (median) in all runs, and the
   pictures are as far apart in the surface as they are in the slot.
5. **Observed:** a tail stays when the machine is busy: 95 % of the pictures were in the surface within 0.06 to 8.6 ms, and
   single ones took 16 to 43 ms in seven of nine measurements. In most of those the slot
   itself got its pictures irregularly too. That the threads waited for a processor is **assumed**; runs on an idle machine
   after the change are missing.

## Measurements

Age of a picture in the surface, in milliseconds: the range over the runs. One value a run.

| What | Median | 95 % | 99 % | Worst | How often measured |
|---|---|---|---|---|---|
| Before, 60 a second, quiet | 10.5 to 11.0 | 15.4 to 15.5 | 15.8 to 16.0 | 17.0 to 18.8 | 3 runs |
| Before, 30 a second, quiet | 11.2 to 11.6 | 18.1 to 18.3 | 19.3 to 19.7 | 19.8 to 21.1 | 3 runs |
| Before, 60 a second, busy | 5.1 and 10.8 | 12.9 and 15.6 | 15.0 and 15.9 | 17.0 and 16.2 | 2 runs |
| Before, 30 a second, busy | 7.1 | 16.0 | 18.4 | 37.4 | 1 run |
| After, 60 a second, busy | 0.05 to 0.07 | 0.14 to 8.6 | 0.8 to 16.5 | 16.0 to 42.6 | 6 runs |
| After, 30 a second, busy | 0.03 to 0.04 | 0.06 to 2.4 | 0.08 to 7.7 | 0.16 to 15.7 | 3 runs |

| Between two pictures, 60 a second | In the slot: median, 95 % | In the surface: median, 95 % | How often measured |
|---|---|---|---|
| Before, quiet | 16.8, 17.4 to 17.5 | 15.6, 27.6 to 27.9 | 3 runs |
| After, the quietest run | 16.8, 17.5 | 16.8, 17.6 | 1 run of 6 |
| After, all | 16.8, 17.5 to 26.1 | 16.8 to 16.9, 17.6 to 27.2 | 6 runs |

| The pause of 4 ms in the driver | 5 % | Median | 95 % | Worst | How often measured |
|---|---|---|---|---|---|
| 60 a second, quiet | 5.0 to 5.2 | 10.1 to 10.3 | 16.8 | 18.9 to 19.4 | 3 runs |
| 30 a second, quiet | 5.5 to 5.7 | 15.2 | 18.2 to 18.8 | 21.1 to 22.3 | 3 runs |

| Beside open windows, 5 seconds each | Mean | Median | 95 % | 99 % | Worst | How often measured |
|---|---|---|---|---|---|---|
| A sleep of 4 ms, main window alone | 15.5 | 15.4 | 16.1 | 16.3 | 16.6 | 1 run |
| A sleep of 4 ms, stream popped out | 15.5 | 15.4 | 16.1 | 16.2 | 16.5 | 1 run |

## Trial on a real machine

| Check | Result | Notes |
|---|---|---|
| A stream looks smoother in the main window and popped out | not checked | the owner's eye |
| Slot to screen in a window that is fed by the engine | not checked | `stream_frames` feeds its pictures itself |
| Pictures on the graphics card, as a hardware decoder leaves them | not checked | the runs used pictures in memory |
| macOS | not checked | its timer was not measured; the wake-up is the same code |

Pictures: none.

## Issues observed

- The machine was not quiet for the runs after the change. The three runs of the old build among them show the old wait
  under the same conditions.
- The program sees the announcement, not the write into the surface; the driver makes it right after.

## What this settles

- Section of the documents or open decision affected: 08, section 6.4, "Pictures", and the open issue of
  [spike 005](005-pop-out-frames.md) about the pause.
- Does the result contradict a document? yes — 08 said that the slot is looked at every 4 ms; it was every 10 to 15. It says
  now that a picture wakes the task.
- Next step: none for the driver. The other short sleeps of tokio in the client are as coarse on Windows; whether one of them
  matters was not looked at.
