# Spike 016: a first window of lurq on iOS

**Date:** 2026-12-23  
**Question:** does our code build for iOS, and does lurq draw, hear taps and take text there?  
**Verdict:** confirmed in the simulator, with one change to `wgpu-hal` that the simulator needs. Not tried on an iPhone.

## Setup

| Component | Version / build |
|---|---|
| Commit of Parties | `b599924`; the commits after it change documents only |
| Rust toolchain | 1.97.1, with `aarch64-apple-ios` and `aarch64-apple-ios-sim` |
| Key crates | lurq 0.85.0 (with the change of `packaging/macos/patch-lurq.sh`), wgpu-hal 31.0.1 |
| Operating system | macOS 26.7.3, arm64; Xcode 27.2 (27B52); simulator with iOS 27.0 (24A434) |
| GPU, driver | The simulator's Metal device |
| Devices (kind, not name) | A simulated iPhone 17, made for this and deleted after it |

## What was done

The probe is a small program outside of the repository: a component with a few lines of text, a box that counts taps,
a text input, and `parties_ui::window::app()` for fonts and theme. A clock changes a number once a second. lurq's MCP
server was on, because the simulator shares the network of the Mac.

```bash
rustup target add --toolchain 1.97.1 aarch64-apple-ios aarch64-apple-ios-sim
export IPHONEOS_DEPLOYMENT_TARGET=26.0
cargo build --locked -p parties-core --target aarch64-apple-ios-sim   # passes
cargo build --locked -p parties-core --target aarch64-apple-ios       # passes
cargo build --target aarch64-apple-ios-sim                            # the probe
codesign -s - --force Probe.app
xcrun simctl boot <device>                                            # no window: the Simulator application stays closed
xcrun simctl install <device> Probe.app
xcrun simctl launch --stdout=out.log --stderr=err.log <device> org.example.ios-probe
xcrun simctl io <device> screenshot shot.png
```

The first start ended the program:

```text
-[MTLSimDevice newIndirectCommandBufferWithDescriptor:maxCommandCount:options:]:1256:
failed assertion `not supported in the simulator'
```

Two environment variables of wgpu did not help: with `WGPU_STRICT_WEBGPU_COMPLIANCE=1`, alone or together with
`WGPU_ALLOW_UNDERLYING_NONCOMPLIANT_ADAPTER=1`, lurq found "no suitable GPU adapter". Then, in a copy of `wgpu-hal`
named under `[patch.crates-io]`, `render_icb_probe_allowed` in `src/metal/adapter.rs`:

```diff
-    !is_virtual && !tier1_mac
+    !is_virtual && !tier1_mac && !cfg!(target_abi = "sim")
```

After that the window was drawn. Taps and text were sent with `lurq_touch` and `lurq_interact`. The first taps gave a
wrong place (logical pixels, where the tool takes physical ones) and hit nothing, although it answered "ok".

## Findings

1. **Observed:** `parties-core` builds for the simulator and for the device, with its C code (libopus, SQLite, OpenH264,
   `ring`). `parties-ui` with the feature `window` builds for the simulator.
2. **Observed:** a Rust program with a plain `main` starts and gets its window. No Swift and no Xcode project took part.
   `Info.plist` names `LurqSceneDelegate`.
3. **Observed:** size (1206 x 2622 at 3), safe area (62 above, 34 below), Latin and Cyrillic text are right. The first
   draw still has 800 x 600 at 1; the right size comes with the next one.
4. **Observed:** two taps on the box counted two. A tap into the input opened the keyboard, the safe area below grew to
   328, and the height of the keyboard was given as 294. "Привет, party" arrived in the input. The taps and the text
   came through lurq's own tools, so UIKit's touches and its keyboard were not tried.
5. **Observed:** `Foreground`, `Active`, `Rotated(Portrait)`, `Inactive` and `Background` arrive as application events.
6. **Observed:** behind another application the probe drew once in one trial of 4 seconds and not at all in the second.
   Whether lurq stopped drawing or the system stopped the program was not told apart.
7. **Observed:** the abort comes from a trial `wgpu-hal` makes when it opens the device.
   **Assumed:** a real iPhone does not abort there. A start on one would confirm it.

## Measurements

| What | Value | How often measured, how to repeat |
|---|---|---|
| Processor time at one draw a second | 2.4 to 6.3 % of a core | `ps`, one look in each of three starts, debug build |
| Memory | 263 MB | The same; debug build, the process in the simulator |

## Trial on a real machine

| Check | Result | Notes |
|---|---|---|
| The window is drawn | pass | Simulator |
| Taps and text | pass | Through lurq's tools |
| Real touches, the system's keyboard, scrolling | not checked | |
| Turning the phone | not checked | |
| An iPhone | not checked | Needs an identifier and a profile |

![The probe in the simulator, with the keyboard's first greeting](assets/007/first-window.png)

## Issues observed

- `wgpu-hal` 31.0.1 cannot open the simulator's device. It was worked around in a copy, and was not reported.
- `Unbalanced calls to begin/end appearance transitions for <WinitUIViewController>` is written twice at each start.
  Nothing wrong was seen from it.

## What this settles

- Section of the documents or open decision affected: [18](../architecture/18-ios-client.md) sections 1 and 4.
- Does the result contradict a document? no. It bears on [02](../architecture/02-target-architecture.md) section 8,
  which gives the life cycle to a Swift host: lurq has it.
- Next step: `apps/parties-ios` with the engine and a connection to a test server. The change to `wgpu-hal` goes into a
  script beside `patch-lurq.sh`, for the simulator only.
