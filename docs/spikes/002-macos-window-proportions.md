# Spike 002: what keeps a window in proportion on a Mac

**Date:** 2026-12-23  
**Question:** does AppKit's `contentAspectRatio` hold the toolkit's window of a popped-out stream in the proportions of its picture
while the user drags an edge?  
**Verdict:** confirmed — AppKit holds them, if they are said again as a drag begins, at each step of it and as it ends: winit makes
AppKit forget them each time.

## Setup

| Component | Version / build |
|---|---|
| Commit of Parties | `04a8038` with the change that adds `os/macos/stream_window.rs`, not yet committed |
| Rust toolchain | 1.97.1 |
| Key crates | `lurq` 0.85.0 as `packaging/macos/patch-lurq.sh` leaves it, `winit` 0.30.13, `objc2-app-kit` 0.3.2 |
| Operating system | macOS 26.7.3 (25G342) |
| GPU, driver | not relevant |
| Devices (kind, not name) | an Apple M5 MacBook Air, its own screen, two pixels to a point |

## What was done

The programs of parts 1 to 3 were written for this and are not kept. What they found is kept as a test,
`apps/parties-desktop/tests/stream_window.rs`. No program came to the front, and no pointer was moved: a drag here is a press, some moves
and a release that the program sends to its own window (`NSWindow.sendEvent` for the press, `NSApplication.postEvent` for the
rest). AppKit then runs its own loop for a live resize, with its notifications.

### 1. Windows of AppKit alone

A small program in Objective-C with a borderless window that can be resized and one with a title bar, both 480 x 270 points, held
to 16 to 9 (`contentAspectRatio` 3840 x 2160, `contentMinSize` 120 x 67.5, `contentMaxSize` 1920 x 1080). Sizes are of the content,
in points. "Asked for" is the size attribute of accessibility, set by the program on its own window.

```text
asked for 600x270, not held          600 x 270
asked for 640x270                    480 x 270
asked for 50x20                      120 x 68
setContentResizeIncrements 1x1       contentAspectRatio is 0x0 from then on
asked for 640x270 after that         640 x 270
dragged, delegate like winit's       648 x 270
```

With an observer of the two ends of a drag that sets the three values again, made after the delegate was set:

```text
right +160      647 x 364      bottom right +160,-90   818 x 460
right -160      321 x 181      bottom right -100,-90   382 x 215
left -160       814 x 458      top left -160,+90       814 x 458
top +90         811 x 456      right -2000             120 x 68
```

The width of a window grows by more than the pull where the window moves under the events, which are in its own coordinates.

The order of the observers, with a second window whose delegate came after the observer:

```text
second window, old observer     970 x 270
second window, new observer     640 x 360
```

Where AppKit takes hold of the right edge, by how far inside the window the press is:

```text
0.5: yes  1.5: yes  2.5: yes  3.5: no  4.5: no  5.5: no  6.5: no  7.5: no  8.5: no
```

### 2. The client's own window, first try

The state of the fixture `glass_pop_out` in `parties_ui::window::run_with`, the main window hidden, in a bundle with `LSUIElement`, with
`os::hold_shape()`: the window of the stream is opened by the client's own code. Dragged one edge after the other, held at the two ends of a
drag only:

```text
right 520 x 291   left 668 x 359   bottom 706 x 419   top 777 x 497   bottom right 897 x 517
```

The proportions were wrong by up to 60 points. A library loaded into the program that watched the methods of `NSWindow` named the call after which
`contentAspectRatio` was gone: `setStyleMask:`, from `is_zoomed` of winit, from `is_maximized`, which lurq calls when a window
was resized.

### 3. The client's own window, held at each change of the size as well

```text
16 to 9:  right 517 x 291   left 665 x 374   bottom 743 x 418   top 901 x 507   bottom right 937 x 527   right, far in 120 x 68
the picture becomes 4 to 3: 120 x 90
4 to 3:   right 240 x 180   left 480 x 360   bottom 560 x 420   top 685 x 514   bottom right 712 x 534   right, far in 120 x 90
```

Each step in between was in proportion too. The application in front was the same before and after, and the window's own was never active.

### 4. The test

```sh
cargo test --locked -p parties-desktop --test stream_window
```

Its windows are wholly transparent, and their delegate does what winit's does in both places. It passed. With each of the three
notifications left out in turn, and with the check of the window, of its delegate or of the scale left out, it failed.

## Findings

1. **Observed:** `setContentResizeIncrements:` and `setStyleMask:` each reset `contentAspectRatio`; `contentMinSize` and
   `contentMaxSize` stay.
2. **Observed:** winit 0.30.13 calls the first as a live resize begins and ends, and the second twice each time it is asked whether a
   borderless window is maximised.
3. **Observed:** observers of a notification are called in the order they were made, the delegate as the one made with
   `setDelegate:`. **Assumed:** that it stays so; AppKit does not promise it. The test fails if it changes.
4. **Observed:** AppKit makes whole points of the size it works out.
5. **Observed:** `NSApplication.windows` still has a closed window that was once on the screen, eight seconds later. winit takes its
   delegate off as it closes, which is how the shell tells.
6. **Observed:** AppKit resizes a window with proportions that is pulled by one edge to both sides of the middle of the others.
7. **Assumed:** that a drag by hand does the same. The loop and the notifications are AppKit's own; the press came from the
   program and not from the window server.

## Measurements

none

## Trial on a real machine

| Check | Result | Notes |
|---|---|---|
| The client's window keeps 16 to 9 and 4 to 3 at every edge tried | pass | five of eight places; the test has all eight |
| It stops at the narrowest width | pass | 120 points, which are 240 pixels |
| It stops at the widest width | not checked | 1920 points are more than the screen has; that AppKit is told so is checked |
| The focus stays where it was | pass | |
| A drag by hand | not checked | |
| A screen of one pixel to a point, two screens, a Mac of Intel | not checked | |

Pictures: none

## Issues observed

- The first test had a delegate that did only half of what winit does, and passed while the client's own window lost its
  proportions. It was the trial with the real window that showed it.
- The press right after a window was moved by the program does not start a drag; the test waits for a moment.

## What this settles

- Section of the documents or open decision affected: [08](../rust-rewrite/08-client-design.md) sections 6 and 7.
- Does the result contradict a document? no
- Next step: a drag by hand, when the client is next looked at on a Mac.
