# Spike 013: the iOS client in the simulator

**Date:** 2026-12-25  
**Question:** does `parties-ios` start, and do its pages work with the keyboard, the sheets and the files of iOS?  
**Verdict:** confirmed in the simulator, after three faults were corrected. Sound was silent, nothing was tried on an iPhone.

## Setup

| Component | Version / build |
|---|---|
| Commit of Parties | `687a462e` with the corrections named below |
| Rust toolchain | 1.97.1, debug build for `aarch64-apple-ios-sim` |
| Key crates | lurq 0.87.0, winit 0.30.13, wgpu 31.0.1 |
| Operating system | macOS 26.7.3, arm64; Xcode 27.2 (27B52); simulator with iOS 27.0 (24A434) |
| GPU, driver | The simulator's Metal device on an M5 |
| Devices (kind, not name) | A simulated iPhone 18 Pro, made for this and deleted after it; its window stayed closed |

## What was done

The program was the one of `apps/parties-ios` with four changes in a copy that is not committed: the sound host is
`AudioHost::silent()`, so that no microphone and no loudspeaker took part; lurq's MCP server is on; `wgpu-hal` has
the line for the simulator of [spike 016](016-ios-first-window.md); and the workspace is cut to what the trial needs.
A server and a second member ran beside it in one test program, which wrote messages and shared a synthetic screen.

Touches were real ones of iOS, made by a small XCUITest program: tap, hold, drag, turn, the home button, keys. Those
of lurq's MCP server do not reach the sheets of iOS.

```bash
cargo build --offline -p parties-ios --target aarch64-apple-ios-sim
sh apps/parties-ios/bundle.sh simulator <target>/aarch64-apple-ios-sim/debug/parties-ios <bundle>
xcrun simctl install <device> <bundle>/Parties.app
xcrun simctl launch --stdout=app.out --stderr=app.err <device> app.parties.client
xcodebuild test-without-building -xctestrun <touches> -destination "id=<device>"
xcrun simctl io <device> screenshot shot.png
```

`xcrun simctl openurl` with a `parties://` link made iOS ask "Open in Parties?", which was answered with "Cancel". The
links were given by `XCUIApplication.open` instead.

## Findings

All **observed** unless it says otherwise.

1. winit takes a stated size of the window at its word on iOS. With the 390 x 844 of the phone form the window left black
   bars on a phone of 402 x 874. On a phone no size is stated now.
2. A picker that a button of the menu opens names nobody who shows it right after `presentViewController`. The code
   took that for a refusal, so nobody heard when the picker was swiped down, and the user was told that their photos
   could not be opened. The client looks again now when UIKit says that the picker is shown.
3. A sheet takes the keyboard, and lurq then takes the focus from the field. UIKit brought the keyboard back after the
   sheet: it stood there without a field, also over other pages, and XCUITest said that nothing had the keyboard's
   focus. The keyboard goes before the sheet now.
4. With a line in the log for each step, in the copy of the trial: the menu names who shows it as soon as the call that
   shows it is back, a picker opened from it only when UIKit says that it is shown. What hears each of them went a
   moment after it was gone: the menu left by "Cancel", both pickers swiped down, the picker of photos closed. The
   picker of files goes by itself after a choice.
5. A HEIC photo arrives as a JPEG, and neither it nor a JPEG of the library had a block for the place in the copy the
   server got. The pictures of the simulator have one.
6. The picture that iOS keeps for the application switcher is a plain surface when the recovery phrase is shown, and
   the page itself when it is an ordinary one.
7. The decoder of the stream was OpenH264, on the processor: VideoToolbox offered none in the simulator. A stream of
   640 x 360 with 30 frames a second lost none in the ten seconds the log counts. Once another page was in front the
   log named no received pictures any more, as the rule is (`wanted_stream` in `live/route/video.rs`). The application
   still used about 30 % of a core in a room, also in the background. What for was not looked into; the sound was the
   silent one, and all of it a debug build.
8. After "Paste" in the menu of iOS lurq draws the caret before the pasted text until the next key. What is typed goes
   to its end, where it belongs.
9. Notices lie over the head of a page, and "back" cannot be pressed until they go.
10. **Assumed:** that a sheet that UIKit refuses to show is freed too. It did not happen here. A refusal made on purpose,
    with the same lines in the log, would show it.

## Measurements

| What | Value | How often measured, how to repeat |
|---|---|---|
| Processor, a page at rest | 0.0 % | Once, debug build, `ps` |
| Memory with a chat with pictures | 285 MB resident | Once, debug build, `ps` |
| Processor in a voice room with a stream on show, page of the chat in front | 22 % and 37 % | Two samples of 2 s, debug build, `top` |
| The same in the background | 27 % and 29 % | Two samples of 2 s, debug build, `top` |

They say nothing about a phone.

## Trial on a real machine

A simulator is no phone; what needs one is "not checked".

| Check | Result | Notes |
|---|---|---|
| First start: name, new identity, recovery phrase | pass | The Keychain of the simulator |
| Second start: identity and party are there | pass | |
| Joining with a code | pass | |
| A `parties://` link opens the join page, and nothing is sent yet | pass | With the application open, and when the link starts it |
| Chat: history, Cyrillic, emoji, pictures, sending | pass | |
| Keyboard: the page makes room, suggestions, paste | pass | But for finding 8 |
| Copying a message | pass | |
| Attaching photos and a file | pass | Two photos at once, a text file |
| Each sheet cancelled or swiped down, then "Attach" again | pass | After findings 2 and 3. Both pickers swiped down, the menu left by "Cancel" and by a tap beside it |
| Saving a file and a picture, the folder in Files | pass | "On My iPhone / Parties", a second file of the same name gets a number |
| Viewer: zoom, pull to close | pass | |
| Voice room: in, mute, out, seen by the other member | pass | With silent devices |
| Watching a stream, turning the phone, turning back | pass | Decoded on the processor |
| Background and back while in a room | pass | Seconds, not minutes |
| Decoding with VideoToolbox | not checked | The simulator has none |
| Sound, microphone, camera | not checked | |
| Notifications, permission questions | not checked | None was asked, because the sound was silent |
| Live photo, video, photo that is in iCloud alone, very large photo | not checked | |
| Everything on an iPhone | not checked | |

Pictures: a stream, upright and turned.

![The voice room with a stream, and the stream on the whole turned screen](assets/013/stream.png)

## Issues observed

- With the first start winit logs some 150 warnings, "processing non `RedrawRequested` event after the main event loop",
  and then no more. Nothing was seen to go wrong with it.
- iOS logs "Unbalanced calls to begin/end appearance transitions" for the controller of the window. Nothing was seen to
  go wrong with it.
- The shadow under the panel of a whole page ends in a line that can be seen.

## What this settles

- Section of the documents or open decision affected: in [18-ios-client.md](../architecture/18-ios-client.md) the rows of
  section 7 on what was written from the headers, and the steps 1, 2, 3 and 6 to 8 of section 4 as far as a simulator
  can show them.
- Does the result contradict a document? Yes: that a sheet names who shows it right after the call was wrong for
  the pickers (finding 2). The document is corrected.
- Next step: CallKit, then an iPhone, with the load in a voice room measured in a release build (finding 7).
