# Spike 004: does the window of lurq work on Linux

**Date:** 2026-12-23  
**Question:** can the window of Parties run on Linux with lurq 0.85.0, which says "Linux is not supported", and under X11 or Wayland?  
**Verdict:** confirmed — it opens, draws and takes input under both. Under X11 and XWayland it does what the client needs, apart from
copying text. Under Wayland it cannot hide, and it freezes while nobody can see it, unless the present mode is changed.

## Setup

| Component | Version / build |
|---|---|
| Commit of Parties | `3e9423c` |
| Rust toolchain | 1.97.1 |
| Key crates | `lurq` 0.85.0, `winit` 0.30.13, `wgpu` 31.0.1, `arboard` 3.7.0; `ab_glyph` 0.2.33 instead of the locked 0.2.32 |
| Operating system | Ubuntu 24.04 in WSL 2, kernel 5.15.167.4, in an installation of its own that was removed afterwards |
| GPU, driver | none: Mesa 25.2.8 draws on the processor (`llvmpipe`, LLVM 20.1.2) through Vulkan |
| Displays | virtual only: Xvfb 21.1.12 with openbox 3.6.1; weston 13.0.0, headless; sway, headless, with XWayland 23.2.6 |
| Devices (kind, not name) | none, no sound |

## What was done

`DISPLAY`, `WAYLAND_DISPLAY` and `PULSE_SERVER` of WSL were unset in every command, so that nothing reached the screen or the
speakers of the machine.

```sh
cargo build --locked -p parties-ui --example window_probe --example glass_shell   # failed in ab_glyph, finding 1
cargo update -p ab_glyph --precise 0.2.33                                         # then it built
Xvfb :8 -screen 0 1600x1000x24 & DISPLAY=:8 openbox &
DISPLAY=:8 glass_shell --capture party.png --view party --size 1440x900           # and --view stream, --view popped-out
weston --backend=headless --renderer=pixman --socket=wl-7 --idle-time=0 &
WAYLAND_DISPLAY=wl-7 glass_shell --capture party.png --view party --size 1440x900
WLR_BACKENDS=headless WLR_RENDERER=pixman sway -c <a config with XWayland and one output>
```

`glass_shell` is the example of `parties-ui` with the main window on made-up data. `window_probe` was written for this and is not in
the repository: a small window that counts up every 16 ms, takes commands (`hide`, `show`, `min`, `top`, `move`, `quit`) on its input,
and prints each second how many frames it drew and how late its clock came. `xdotool`, `xclip` and `wtype` typed and pasted.

## Findings

1. **Observed:** with the lock file of the repository nothing with a window compiles for Linux. `ab_glyph` 0.2.32 uses a field that
   `owned_ttf_parser` 0.25.3 made private. `ab_glyph` 0.2.33 mends it. Only Linux takes these crates (winit's own title bar on
   Wayland), so no other build shows it. After that `parties-ui` compiled without a change to our code.
2. **Observed:** the window looks as it should under X11 and Wayland: glass, blur, icons, pictures, Latin and Cyrillic. The
   emoji of a reaction is an empty box until a font with emoji is installed (`fonts-noto-color-emoji`).
3. **Observed:** under Wayland the thread of the interface freezes while the window is not shown. On another workspace of sway for
   5 s, its clock came 4996 ms late. Minimised in weston it stopped for good: it did not answer `quit` either and had to be killed. The stack ends in
   `wl_display_dispatch_queue`, under wgpu's `Queue::present`: the driver waits for a compositor that takes no frames. lurq's limit of
   one second does not cover this wait.
4. **Observed:** with `WgpuRenderEngine::with_present_mode(Mailbox)` the freeze is gone in both compositors: 62 frames a second all
   along, clock at most 5.2 ms late. **Assumed:** that the drivers of real cards do the same.
5. **Observed:** under X11 and XWayland nothing froze: covered, hidden, minimised or on another workspace. It also went on
   drawing there, 62 frames a second for a window nobody sees, because the probe asked for them.
6. **Observed:** hiding works under X11 and XWayland and does nothing under Wayland. Moving works under X11 and XWayland. Under
   Wayland lurq reports the new place although a program cannot choose it there. Staying above others works under X11.
7. **Observed:** what the window copies is lost at once under X11, for other programs and for the window itself. lurq makes an
   `arboard::Clipboard` for each copy and drops it; the text lives only as long as the last such object. A program of a few lines
   shows both: nothing arrives without a second `Clipboard` held open, and the text arrives with one. **Assumed:** that the clipboard
   manager of GNOME or KDE hides this. Holding one open in the client mends it without a change in lurq.
8. **Observed:** pasting works under X11. Under Wayland, with XWayland off, nothing was pasted and nothing copied. **Read:** lurq
   takes `arboard` without its Wayland feature, so the clipboard needs an X server.
9. **Observed:** at a scale of 125% the window is blurred under XWayland and sharp under Wayland (second picture). It is readable.
10. **Observed once:** under X11 lurq told of a minimised window late: "minimised" came only after the window was back, and stayed for
    about five seconds. Not looked into.

## Measurements

On a processor that also drew the picture, from debug builds. They say that nothing spins, not how fast it is.

| What | Value | How often measured, how to repeat |
|---|---|---|
| Processor at rest, X11 | 120 ms in 6 s (2% of one core) | Once, `/proc/<pid>/stat` of `window_probe` after `still` |
| Processor at rest, Wayland | 150 ms in 6 s; 140 ms with Mailbox | Once each, the same way |
| Frames at rest | 0 | Each run |
| Build of both examples, 8 jobs | 67 s after the dependencies that had built before the failure | Once |

## Trial on a real machine

None. This is what the virtual displays showed.

| Check | X11 | XWayland | Wayland |
|---|---|---|---|
| Opens and draws | pass | pass | pass |
| Typing, Cyrillic too | pass | not checked | pass |
| Paste | pass | not checked | fail, without XWayland |
| Copy | fail | not checked | fail, without XWayland |
| Resize from outside | pass; the client's smallest size is kept | not checked | not checked |
| Hide and show | pass | pass | fail |
| Second window (a popped-out stream) | pass | not checked | pass |
| Above other windows | pass | not checked | not checked |
| Not visible for a while | pass | pass | fail; pass with Mailbox |
| Closes by itself | pass | pass | pass |
| Tray, dropped files, moving and resizing with the mouse | not checked | not checked | not checked |
| GNOME, KDE, a real graphics card, a game in front | not checked | not checked | not checked |

Pictures: [the window under X11](assets/004/window-x11.png); [the same text at 125%](assets/004/scale-125.png), XWayland above,
Wayland below.

## The client itself, later the same day

The change of step L2 of [19](../architecture/19-linux-client.md) on commit `7a9535a`: a debug build, on the same kind of virtual
displays, against a server built from the same source on the loopback interface. The devices were silent, the video a test pattern.

```sh
PARTIES_PORT=27801 PARTIES_PUBLIC_ADDRESS=127.0.0.1 parties-server --data-dir srv &
DISPLAY=:21 parties --data-dir d1 --keystore file --audio none --video none --no-hotkeys &
```

| Check, each seen once | Result |
|---|---|
| Opens under X11 and under Wayland (weston), draws the first-run page | pass |
| Ends by itself when its window is closed, exit code 0 | pass, under X11 |
| A second start with the same data directory hands over and ends | pass |
| Makes an identity, joins with a join code, sends a message, enters a voice room | pass, under X11 |
| Copied text reaches another program: the button "Copy", and Ctrl+C in the message field | pass, under X11: finding 7 is mended |
| Typing under a Russian layout, one key every 40 ms or so | pass |
| "Save as file" without a portal | nothing happens and nothing is said; the client goes on |
| Two clients: one shares a test pattern of 720p, the other watches ([picture](assets/004/client-stream.png)) | pass: 30 frames a second, H.264 in software, no frame lost, shown from memory |
| Processor at rest on the first-run page | under 10 ms in 5 s, in both |

Not checked: sound, real capture, a real graphics card, a real desktop, freezing of the client itself under Wayland (only the small
window was put out of sight there), and the keystore, which Linux has none of yet.

`xdotool type` lost Cyrillic letters in the client when it typed fast. It changes the layout for each letter; with a real Russian layout
nothing was lost. The first-run page speaks of "Windows Hello" on Linux too.

## Issues observed

- WSL mounts the folder of the X sockets read-only, so sway could not start XWayland. A mount namespace of its own solved it.
- `wtype` lost the first letter typed. Taken for a fault of the tool, not looked into.
- A clipboard manager (`xfce4-clipman`) ended at once in the virtual display, so finding 7 was not tried with one.

## What this settles

- Section of the documents or open decision affected: [19](../architecture/19-linux-client.md) section 4, D-44.
- Does the result contradict a document? No. It confirms the freeze that 19 only assumed, and adds the clipboard and `ab_glyph`.
- Next step: L2 of 19, after the owner's answers.
