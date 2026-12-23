# Spike 005: how many frames the window of a popped-out stream draws

**Date:** 2026-12-23  
**Question:** why does a stream in a window of its own lag on Windows, and does it still once that window is told of each
picture?  
**Verdict:** confirmed — lurq 0.85.0 does not draw a second window for a new picture of a video. Told of each picture by
the client, that window drew a stream of 60 pictures a second at 57 to 59 frames a second in 15 runs of 16, and at 52 in
one, with pauses whose cause is not known.

## Setup

| Component | Version / build |
|---|---|
| Commit of Parties | before: `b599924`, with the example uncommitted on top and nothing announced; after: the commit that adds this report, on `b7a85fe` |
| Rust toolchain | rustc 1.97.1, release profile |
| Key crates | lurq 0.85.0, wgpu 31.0.1, winit 0.30.13 |
| Operating system | Windows 11 Pro, build 26300 |
| GPU, driver | NVIDIA GeForce RTX 5090, 32.0.16.1742 |
| Devices (kind, not name) | one screen of 60 Hz, a virtual one; both windows lay beside it, where nobody sees them |

The pictures were made up: NV12 in memory, 60 a second, given to the stream of the fixture by a thread, as the client
gives the pictures of a decoder that leaves them in memory.

## What was done

`examples/stream_frames.rs` opens the windows of the application and records with lurq's profiler what each presented.
Each run was one of these, one at a time, with `__COMPAT_LAYER=DpiUnaware`:

```powershell
cargo build --release -p parties-ui --example stream_frames
stream_frames --in main --stream 1920x1080 --fps 60 --warm-up 3 --seconds 5 --position 6000,120
stream_frames --in pop-out --stream 1920x1080 --fps 60 --warm-up 3 --seconds 5 --position 6000,120
stream_frames --in pop-out --main hidden --stream 1920x1080 --fps 60 --warm-up 3 --seconds 5 --position 6000,120
```

and the same with `--stream 2560x1440`. The runs before the cure also had `--renderer wgpu` or `--renderer dx12`, which
the client still had then. There were three batches of them:

- A: 2 seconds of warm-up, 6 measured. Too short a warm-up: the windows were still starting while it was measured, with
  dx12 for some 3 of the 6 seconds. Its numbers are of a window that was up for part of the time only.
- B: 3 seconds of warm-up with wgpu and 7 with dx12, 5 measured. Without the runs whose main window is hidden.
- C: `--warm-up 5`, 5 measured, wgpu, the popped-out window alone. What is said of "before" rests on B and C.

The processor time is that of the threads of the process, read by a script over 3 or 4 seconds of a run.

## Findings

1. **Observed:** before the cure the popped-out window presented almost nothing once it was up: with wgpu no frame in
   four runs of 5 seconds (C), with the main window shown and hidden, and 0 and 1 in two more (B); with dx12 0 and 27 (B).
   The same stream in the main window ran at 53 to 58 frames a second (B).
2. **Observed:** in one run before the cure that window presented 27 frames in a row, 24 of them for a movement of the
   interface that ran in it (`timeline_active`). While something else makes it draw, the picture moves.
3. **Read in the source of lurq 0.85.0** (`src/app/winit_shell.rs`): the main window presents for a picture it has not
   drawn (`video_to_present`). A second window is asked to draw only if its tree needs it (`check_redraw`,
   `Tree::needs_redraw`), and a new picture does not count. `about_to_wait` does count it, and turns the loop without a
   pause until it is drawn.
4. **Observed:** that polling took the UI thread between 7 and 99 % of a core before the cure. It takes 1 to 3 % now.
5. **Observed:** it was so with both renderers, and a pass took 0.2 ms: drawing was not what took too long. By its source,
   lurq draws both windows on one thread, which waits for the display for all of them at once.
6. **Reported** (its change log): lurq 0.85.1 changes nothing about second windows or video. Its code was not compared.

## Measurements

60 pictures a second were given. "Before" are batches B and C, with wgpu. Batch A gave, with wgpu, 45 and 55 frames a second
in the main window and 0 to 2 frames in the popped-out one, and with dx12 28 and 34 a second and 1 frame: see above for
why its rates say little.

| What | Before | After | How often measured |
|---|---|---|---|
| Main window, 1080p | 57 frames a second (dx12: 53) | 58 | 1 run before, beside a build; 1 after |
| Main window, 1440p | 53 (dx12: 58) | 59 | 1 before, beside a build; 1 after |
| Popped out, 1080p, main window shown | 0 frames in 5 s, twice (dx12: 0) | 52, then 58 to 59 | 2 before, 8 after |
| Popped out, 1080p, main window hidden | 0 frames in 5 s | 57 to 59 | 1 before, 6 after |
| Popped out, 1440p, main window shown | 1 and 0 frames in 5 s (dx12: 27) | 59 | 2 before, 1 after |
| Popped out, 1440p, main window hidden | 0 frames in 5 s | 59 | 1 before, 1 after |
| Popped out: between two frames | not measurable | median 16.6 to 16.7 ms, 99 % within 17.7 to 28.7 ms | all runs after but the two of "Issues" |
| Popped out: a picture's age when presented | not measurable | 5 to 11 ms on average | 4 runs |
| UI thread, popped out | 7 to 75 % of a core (dx12: 86 and 99 %) | 1 to 3 % | 6 before, 4 after |

## Trial on a real machine

| Check | Result | Notes |
|---|---|---|
| The stream looks smooth in a window on the screen | not checked | the owner's eye |
| It stays smooth over a game, and while the pointer moves over the window | not checked | |
| Pictures on the graphics card, as a hardware decoder leaves them | not checked | the runs used pictures in memory |
| macOS | not checked | there `packaging/macos/patch-lurq.sh` makes lurq draw the window by itself as well |

Pictures: none.

## Issues observed

- In two of the first four runs after the cure there were pauses of 152 and 118 ms. Twelve runs after them had none over
  36 ms. What they were is not known.
- "Presented" is when the call that presents returned. When a screen showed the frame was not measured, and a window
  beside the screen may be treated otherwise than one on it; the main window, measured there too, ran at the full rate.
- A pause of 4 ms of tokio lasts 15.5 ms here (median of 300, in a small program of its own). The client looks for the
  pictures of a stream with such a pause (`PICTURE_POLL`), so in both windows a picture may be found later than the
  documents say. Not measured in the client, and not changed.

## What this settles

- Section of the documents or open decision affected: 08, section 6.4, "Pictures".
- Does the result contradict a document? yes — it said that each new picture wakes the windows that draw it and that they
  draw it by themselves. That holds for the main window only; the section says so now.
- Next step: the owner looks at a popped-out stream. When lurq draws a second window for a new picture,
  `ShellModel::announce_pictures` can go.
