# Spike 014: the phone layout on Android

**Date:** 2026-12-23  
**Question:** does the layout both phones share work on Android: the room the system leaves, Back, turning, sizes?  
**Verdict:** confirmed, in an emulator of Android 16, for the pages that are built: parties, a party, the voice room, a lost connection.
Chat, the first run, joining, Members and "You" are still empty, so the keyboard was not tried in this layout. No phone was tried.

## Setup

| Component | Version / build |
|---|---|
| Commit of Parties | `a94088e` with the change this report comes with, debug build with the media crates optimised |
| Key crates | `winit` 0.30.13, `android-activity` 0.6.2, lurq from the fork at `6041ef60` |
| Android's side | NDK r30, `GameActivity` 4.4.0, `minSdk` 29, `targetSdk` 36 |
| Operating system | Android 16 (x86-64) in the emulator 36.3.10, without a window and without sound; server and the other member on Windows 11 Pro |
| GPU, driver | the emulator's Vulkan |

## What was done

The first run is not built, so the identity and the party were made with the build before this one (`18433b2`, the layout of the desktop),
and the new package was installed over it. The other member was the engine without a window. Each item was done once.

```powershell
adb shell input keyevent 4; adb shell input keyevent --longpress 4      # Back, and Back held
adb shell input swipe 2 1200 600 1200 150                               # the gesture from the edge
adb shell cmd overlay enable com.android.internal.systemui.navbar.threebutton
adb shell settings put system user_rotation 1                           # also 3, and 0 again
adb shell wm size 720x1280; adb shell wm density 320                    # a small phone; 1600x2560 for a tablet
adb shell settings put system font_scale 1.3; adb shell cmd uimode night no
```

## Findings

All observed:

![A party list, a party, the voice room and the room with a lost connection](assets/014/pages.png)

1. **The room the system leaves is right**: heads start under the status bar, the bars stand over the gesture line or the three buttons. On
   its side the phone keeps the side with the camera free, whichever side that is. Taps land where the picture is, turned too.
2. **Back goes through the pages**: from "You" and from the room to the page of the tab "Parties", from a party to the list, from the menu
   of a party to the party. The three-button bar and the gesture from the edge do the same.
3. **Back on the first page leaves the screen and ends nothing**: the launcher is in front, the process and the service of the call are the same,
   the server still counts two members, and the window comes back as it was left. The gesture does it too.
4. **A held Back is one step**, as a key and on the button of the bar. A press that slides off the button does nothing.
5. **The bars' icons are light** when the phone itself is in light mode.
6. **Sizes**: 360 x 640, 411 x 914 and 800 x 1280 dp, and 914 x 411 on its side. Nothing is cut off. A tablet gets the phone stretched.
7. **The size of text the user chose in the system changes nothing.** At 1.3 the texts are as large as before.
8. **A server that goes away**: about half a minute later "Connection lost" stands on the page of the party and of the room, and after its return
   the room is there again without a tap. "Leave" is grey meanwhile, while the notification of the call can leave
   ([spike 012](012-android-voice-in-the-background.md)).
9. **Tapping a person shows nothing, and the next Back is lost**: the state opens a card for which the phone has no sheet yet.
10. "Leave" in the room ends the service; swiped away, the process was gone after 3 s, and the next start showed its window. No crash and no warning in the log.

## Measurements

A start took 1.0 and 1.5 s until the activity was displayed (`am start -W`, debug build, two runs). Frame rate: not measured.

## Trial on a real machine

| Item | Result |
|---|---|
| Pages, tabs, voice strip, menu of a party | pass, emulator |
| Back: key, three buttons, gesture, held | pass, emulator |
| Turning, small phone, tablet | pass, emulator |
| The keyboard and the input over it in this layout | not checked: no page with an input is built |
| Watching a stream, zooming with two fingers | not checked |
| The first picture at a cold start in light mode | not checked |
| Android 10 to 15; a phone; a foldable phone | not checked |

## Issues observed

Numbers 7, 8 and 9 belong to the shared layout, and were told to its session.

## What this settles

Step 6 of [20](../architecture/20-android-client.md) works for the pages there are. It is done when the empty pages have come and were tried with
the keyboard.
