# 18 — The iOS client

The plan for Phase 6 of [10](10-migration-plan.md): what is there, what is missing, and steps that can each be shown.
Written on 2026-12-23 from the code and from documentation. Later that day the engine was built for iOS and a first
window ran in the simulator ([spike 016](../spikes/016-ios-first-window.md)), and then the engine with a connection to
a server ([spike 008](../spikes/008-ios-connection.md)). The application itself, `apps/parties-ios`, is written since
2026-12-24. Since 2026-12-25 it runs in the simulator with silent sound
([spike 013](../spikes/013-ios-client-in-the-simulator.md)); **nothing ran on an iPhone yet**. "Seen" is
from our code or from the source of a dependency at the version in `Cargo.lock`, "read" is from a document, "tried" is
from the spikes, "assumed" is none of them.

The rules of the client stay: lurq draws every screen, the engine knows nothing of the window, and everything the user
does is a `Command`.

## 1. Survey

### What the workspace has for `aarch64-apple-ios` and `aarch64-apple-ios-sim`

| Part | State |
|---|---|
| `parties-proto`, `-perm`, `-identity`, `-media`, `-transport`, `-l10n` | No code for one system that matters here (seen). They build as they are (tried) |
| `parties-encdec` | The VideoToolbox backend is under `target_vendor = "apple"`, and the choice of backends knows iOS (seen). OpenH264's build names iOS (seen). `rav1d` builds without its assembly. In the simulator OpenH264 decoded a stream, because VideoToolbox offers no decoder there ([spike 013](../spikes/013-ios-client-in-the-simulator.md)). On an iPhone VideoToolbox is asked first, and that has not run; nothing was encoded on iOS |
| `parties-core` | Builds the system's video for Windows and macOS only; elsewhere a host with test patterns and the machine's codecs remains, which is enough to watch (seen). Builds for the simulator and for the device (tried) |
| `parties-video` | No camera on iOS. The one of macOS is AVFoundation too, but its module sits beside ScreenCaptureKit and AppKit (seen) |
| `parties-audio` | A backend of our own on the voice-processing unit, with the audio session (`device::ios`, since 2026-12-24; section 2). `cpal` is not used: its iOS host is on the RemoteIO unit, without echo cancellation, and leaves the audio session to the application (seen). The question for the microphone and the real-time priority of the worker are those of macOS. Builds for the simulator and for the device; its rules are tested on computers with a unit and a session that are not real. **Nothing of it has run on iOS** |
| `parties-store` | SQLite is bundled. The keystore is the Keychain, through the store `protected` of the crate we use on macOS: the only one for iOS, and it needs a signed application (read, its documentation). An entry is written with the access "after first unlock, this device only" (seen), because with the default a reconnect behind a locked screen may not sign in (assumed). The keystore of `parties-store` kept the identity in the simulator over a second start (tried) |
| `parties-ui` | Everything is laid out for a window of at least 1020 x 640; the stream view already takes `CVPixelBuffer`s on Apple (seen). The layout for a phone is in `components/phone` since then (section 2). The text family falls back to the generic `sans-serif` (seen). Builds for the simulator, and its text is drawn (tried) |
| `parties-desktop` | The composition (engine, database, feed of the window) is in the desktop application and cannot be used by a phone (seen). The rules for cues, notifications and links from outside are in `parties-shell` since 2026-12-24, for every client, and the composition of a phone is in `parties-phone` (section 2), which `parties-ios` uses. Both ran in the simulator; cues were not heard and notifications not shown there |
| C code | libopus through CMake, SQLite, OpenH264, `ring`. All of it builds with Xcode's SDK (tried) |

### lurq

In use is 0.88.0, since 2026-12-25. The table was made with 0.85.0, and what was tried was tried with that; the run in the simulator
([spike 013](../spikes/013-ios-client-in-the-simulator.md)) was with 0.87.0. The text input of iOS (`app/winit_shell/ios_text.rs`) and
the clipboard outside Android are the same in all three (compared). What 0.88.0 changes for iOS is when the next frame is asked for
after a video has left the window: a page that follows a video could stay half drawn before (seen in its source, not run on iOS).

| Need | State (seen in its source; what was tried says so) |
|---|---|
| Start | winit calls `UIApplicationMain` itself, with no delegate. A scene delegate of lurq's (`LurqSceneDelegate`) must be named in `Info.plist`; an application linked against the iOS 27 SDK without scenes ends at launch. A Rust program with a plain `main` starts this way, without Swift (tried) |
| Touch, safe area, keyboard, turning, haptics, frames above 60 Hz | There. The keyboard counts as part of the safe area. Size, safe area, taps and the height of the keyboard are right in the simulator (tried, with lurq's own tools instead of a finger) |
| Front and background, links, shortcuts | There, as `AppEvent`. Front and background arrive (tried) |
| Sheets, tabs, stacked pages, swiped rows, pull to refresh | Components of lurq |
| Files and photos | The system's document picker and photo picker |
| A phone on a desktop | `App::emulate` gives a window the size and safe area of a phone, and the mouse as fingers: the phone layout can be built and tested on Windows |
| Copying a text | `copy_to_clipboard` goes through `arboard`, which has no iOS and takes it for a Linux with X11. It is expected to compile and to fail when used. Copy and paste inside text inputs use the system's own pasteboard, and so does our clipboard (section 2) |
| Screen readers | Nothing for VoiceOver was found. The macOS part names `NSAccessibility`, the iOS part does not |
| Building | The renderer's texture is not `Send`, which stopped the build on macOS and iOS; lurq has that since 0.85.2, and 0.88.0 compiles for iOS as it is, for the simulator and for a phone (tried 2026-12-25). `wgpu-hal` 31.0.1 ends the program in the simulator unless one line of it is changed (tried); `packaging/macos/patch-wgpu-hal.sh` changes it, for the simulator alone |
| Systems | Its README supports "the latest release" of iOS only |

### The Mac

Xcode 27.2, the iOS 27.2 SDK, a simulator with iOS 27.0 and, since 2026-12-23, Rust's two iOS targets are installed.

### Version 1.x

It was an iPhone application for iOS 16.3 and later with the background mode `audio`, a choice of audio routes, no
CallKit and no camera. Its `Info.plist` and its script for the archive are in the branch `legacy`; the script is worth
reading for the check of the debug symbols, nothing else is taken over.

## 2. How it is put together

```text
apps/parties-ios/
  src/            the program: its rules, which every system builds and tests
  src/ios/        what calls the system, and the start and the end; for iOS alone
  res/            Info.plist, the privacy manifest, the icon and the colour of the launch screen
  bundle.sh       puts a built program and these together into Parties.app
crates/parties-audio/src/device/ios/    a backend on the voice-processing unit, with the audio session
crates/parties-ui/src/components/phone/    the phone layout, for both phones
```

- **No Swift and no Xcode project.** lurq starts UIKit from a plain Rust `main`, as the first trial showed, and owns the
  life cycle: a program in another language would have nothing to do. The bundle is a folder with a few files, made by a
  script as on macOS. `parties-ios` is a member of the main workspace, because it uses the same lurq; on another system
  its program says that it is for iOS and ends.
- **The oldest iOS is 26, and the application is for iPhones alone.** It turns with the phone, but not upside down: on its
  side a watched stream fills it, which is the layout's doing (`components/phone/turning.rs`), as on Android.
  The window gives no size of its own on a phone: iOS would take a smaller one at its word and leave the rest black (tried).
- **The start**: the data directory, the keychain, the client of `parties-phone`, the window. Where one of them fails the
  window says one sentence (`run_message` of `parties-ui`), and the log says which.
- **The data** is in `Library/Application Support/Parties` and is kept out of the backups of the phone. The keys are in the
  keychain for this device only, so a backup restored on another phone would bring a database that names keys which are
  not there. Android does the same.
- **Who looks**: the window is seen from "foreground" to "background" and attended only while "active". lurq tells these,
  and `StartOptions::on_app_state` hands them on, for every system that has them.
- **The end.** `UIApplicationMain` never returns, so nothing can come after the window. If iOS ends the application while it
  runs, it says so (`UIApplicationWillTerminateNotification`) and gives about five seconds (read, Apple's reference of
  `applicationWillTerminate`): the client leaves the room and closes its sessions and the database within three, on the
  main thread, for the process ends when that returns. An application that was suspended is ended without a word. Then the
  server gives up the session after thirty seconds of silence, and the database is whole, because SQLite's log is written
  so that it is at every moment. That the notification comes to an application with scenes, and that nothing of the stop
  needs the main thread, is assumed.
- **A secret in the window.** iOS takes a picture of an application that leaves the screen, for the list of the
  applications. While a recovery phrase or a join code is shown, a view in the dark colour of the window lies over it
  from "inactive" until "active". It hears of that from UIKit itself and not from lurq, which tells it a turn of the loop
  later. **iOS lets no application forbid a screenshot or a recording of the screen**, so on an iPhone, unlike on Android,
  the user can take a picture of their phrase, and so can a program that mirrors the screen.
- **The keyboard and a secret.** The fields of the recovery phrase and of the join code ask for the keyboards for addresses
  (`KeyboardKind::Email`, `Url`) and name no content. For these lurq turns off capitals, corrections and the check of
  spelling (seen, `ios_text.rs`). It has nothing to forbid a keyboard of another maker, which may learn what is typed, and
  iOS allows that only to an application with a delegate of its own; only a field that hides its text keeps them out.
- **The clipboard** is the general pasteboard of iOS, read when the user pastes in our own menus and pages. The menu iOS
  shows over a text field, and Cmd+C and Cmd+V, are lurq's text view, which uses the same pasteboard without asking us:
  the two agree in what they hold. They differ in the length of a paste, which only ours cuts at 32,768 characters.
- **The screen** stays lit while a stream is watched. While one fills the phone, the status bar and the bar at the bottom
  go. Neither winit nor lurq hands that on, so the application replaces the two answers of winit's view controller, in the
  way lurq replaces its answer about the ways the phone may be turned.
- **The log** goes to the standard error of the program. iOS keeps that for nobody: it is read from a Mac that started the
  application (`xcrun simctl launch --console`, `xcrun devicectl device process launch --console`).
- **Files that are sent.** The rules are `files.rs`, `question.rs`, `photos.rs` and `temporary.rs`, and are tested on every system; the
  calls are `ios/pickers.rs` and `ios/image_io.rs`. Photos and files were sent from the simulator ([spike 013](../spikes/013-ios-client-in-the-simulator.md))
  and not from an iPhone.
  - The client opens the pickers of iOS itself: a menu with the photo library and Files, and then one of the two. lurq has pickers too, and
    they are not used: by its source it never answers when one goes without a word, leaves out photos that could not be copied
    without saying so, and does not ask for the order of the choice. There is no camera in the menu. The picker of photos runs outside of
    the application, which so needs no permission and no text for one (read, `PHPicker.h`).
  - Photos come in the order the user chose them, which the client asks for (`PHPickerConfigurationSelectionOrdered`), and no more than
    the message still takes. The picker of files knows no such limit: if more were chosen, the window says how many were taken. Folders cannot
    be chosen. Of a live photo the picture is sent.
  - **A photo from the library loses the place it was taken at.** ImageIO copies it without its position and without encoding it
    again (`CGImageDestinationCopyImageSource` with `kCGImageMetadataShouldExcludeGPS`), and the copy is read again to see that none is
    left. A type of file ImageIO cannot do that for goes as it is if it says no place, as a GIF, and as a JPEG if it does. By
    the header this does not find a place that a camera hides in notes of its own ("MakerNote") or an application in tags of its own.
  - **A photo in HEIC or HEIF becomes a JPEG**, because no other client shows it: upright, with a quality of 0.9, and at most 12.5
    million pixels (`MAX_JPEG_PIXELS`), so that its file stays below the 8 MB which clients show inside a message by themselves. It says nothing
    any more of the date and the camera. A photo of 48 megapixels gets smaller by this. The same is done with a HEIC that becomes the user's
    own picture, wherever it was chosen.
  - **Videos go as they are, with the place that may be in them, and so does everything that is chosen in Files**, a HEIC too: whoever
    wants to send the photo itself chooses it there. Whether something from the library is a photo or a video, the library says, and the
    name is not looked at: a video is never opened as a picture, and what the library calls a photo is never sent if it cannot be read.
  - A photo of more than 256 MB, and one that cannot be read, is left out with a word. So is one of more than 100 million pixels that would
    have to become a JPEG (`MAX_PHOTO_PIXELS`), because only for that it is decoded; a JPEG or PNG of more pixels is copied without its place
    and sent. One conversion is not interrupted by the end of the client, which does not wait for it.
  - What the library hands over is moved into a folder of the client in `tmp`, where the photos made of it are too; what is chosen in Files,
    iOS puts into `tmp` itself, and the client moves it into that folder too: no header says what happens to a copy when a second file of the
    same name is chosen while the first still waits to be sent. All of it stays until the next start, because the engine does not
    say when an upload was read for the last time; the start deletes these folders by their names, and nothing else. A copy that nobody will
    read, because it was one too many or a JPEG was made of it, goes at once. Whether it is ours is decided after links are resolved: `/var` is
    one to `/private/var` on macOS and, we assume, on iOS, so one path may have two spellings, and a link in our folders may lead out of them.
  - The client does not look whether there is room before it takes a photo. By then iOS has made the copy, and moving it takes none.
    The question itself is one Apple wants a reason for in the privacy manifest (E174.1, read), which is not given.
- **One answer to each question.** Whoever asked waits until iOS says how the menu or the picker ended: by the block of a button, by the
  delegate of the picker, or, for a sheet that is swiped down, by `presentationControllerDidDismiss:`, which by the header is not
  called for a sheet the program dismisses. The first word about a sheet counts and the others do not, so a sheet that goes after a
  choice takes nothing back, however long the photos take. No clock is involved: a photo in iCloud takes as long as it takes. What Apple does not
  say is whether anybody hears of a sheet that goes with its window. So whoever hears it is held by the sheet alone, and answers when iOS frees the
  sheet: the user is told that nothing could be opened. iOS frees a menu that was left and a picker that was swiped down or closed (tried); **that it frees
  one that goes with its window or that it refuses to show is an assumption.** A sheet on the screen and the
  `UIPresentationController` that presents it hold each other (read, `UIPresentationController.h`), and no header says who ends that. If nobody
  did, "Attach" and the button for the picture would do nothing until the next start. A sheet that UIKit refuses to show gets no such object
  from us: the client asks for it, to say where the menu hangs and to hear of a swipe, only once the sheet names who shows it. The menu does as
  soon as the call that shows it is back (tried), and by Apple's reference a popover may be set up then. A picker that a button of the menu opens does
  not yet (tried), so the client looks again when UIKit says that the sheet is shown. A photo whose loading iOS forgets counts as one that could
  not be read, in the same way.
  When the client stops, whoever waits is released at once, with the picker still open. The loading goes on until the process ends, which is within
  seconds: it answers with an `NSProgress` that can be cancelled, but no header says that this stops it.
- **The keyboard goes before a sheet comes.** The sheet takes it from the field, which loses the focus, and UIKit would bring it back after the
  sheet with no field that hears it (tried).
- **While the chosen photos are fetched the window says so**, with the card "Getting your files" over the composer, once that has taken 300 ms, and
  "Attach" is off. The delegate of the photo picker is the moment the user has chosen: `Sheet::has_photos` tells the open question
  (`Choices::choice_is_made` of `parties-phone`), and the answer follows with the last photo. What is chosen in Files is there with the answer.
  A picker that is left brings no card. How the state knows is in [08](08-client-design.md).
  A photo for the user's own picture shows nothing meanwhile, and "Attach" does nothing until it is here.
  The other way round "Change picture" does nothing while photos for a message are fetched: one question is open at a time.
- **Files that are saved** go into `Documents` without a question, under a name that is free there, by the rules Android has
  (`downloads.rs` of `parties-phone`). The application Files shows that folder as "On My iPhone / Parties", because of two keys in
  the `Info.plist`, and the window says so once in a run. The user may open, move and delete there what they like, and also sees
  the `.part` of a file that is on its way. The folder goes into the backups of the phone, and goes with the application.
- **Notifications** tell of a mention, of somebody who joins the user's room and of a stream that begins in it, while the user is not at the
  window: by the rules of `notices.rs` in `parties-phone`, which Android has too. They are made on the phone (`ios/notice_center.rs`), so they
  come only while the process runs, and take no entitlement, no key in the `Info.plist` and no entry in the privacy manifest. What each
  becomes is `notices.rs`, tested on every system. **None of it has run on iOS.**
  - Each of the three has a switch on the page "Notifications", and all are off in a new client, as on the desktop
    ([08](08-client-design.md) section 7). The page has no switch of a sound, for the client plays no interface sounds.
  - One for each party and kind, which the next takes the place of, and a thread for each party. A mention lights the screen up and makes the
    sound of the system; what happens in the room does neither (interruption level "passive"). Unlike on Android the user cannot turn the two
    on and off apart in the settings of the system, only in ours.
  - On a locked screen that hides previews stands what kind it is, and no name: each kind is a category of iOS with that text in place of the
    body, and the title is hidden with it (read, `UNNotificationCategory.h`). Whether previews are hidden is the user's setting; with
    "Always" the names stand on the locked screen. iOS is told of the categories before the first notification, and again when the language changed.
  - In the text of a notification iOS reads "%%" as "%" and takes out what else looks like a place for an argument (read, the reference of
    `body`), so a name with a "%" is written that way. The reference says nothing like that of a title, which is the name of the party.
  - While the user is at the window nothing is shown, and all that lie there go when they come back. An application in front of which the control
    centre lies is in the foreground for iOS, which then asks a delegate; it shows what the shared rule gives. The delegate is set before
    `UIApplicationMain`, because by the header it has to be there before the launch is over. A tap opens the application and does nothing else.
  - **iOS asks for the permission with the first voice room**, never at the start, and after the question for the microphone (`permission.rs`):
    the user is in a room, has answered for the microphone, and the application is in front. The end of that question is known from the block iOS calls when
    it is gone (read, `AVAudioApplication.h`), which `parties-audio` hands on; whether it was answered long ago is looked up when a room is
    entered. So whoever never opens their microphone is not asked. iOS keeps the answer and asks nobody twice, and a refusal changes
    nothing else. The question comes whether or not one of the three switches is on, so in a new client it comes before there is anything to
    show. **Known gap:** after a refusal the page of the settings is still there, and does not say that nothing will come.
- **The bundle.** `bundle.sh simulator|device PROGRAM FOLDER` checks for what the program was built, writes the version of
  the workspace into the `Info.plist`, puts the texts of the permissions beside it for each language
  (`l10n/<language>/ios-permissions.ftl`, [16](16-translation.md)), compiles the icon and the colour of the launch screen,
  and checks what came out. It signs with no identity. The simulator reads the entitlements from a section of the program
  ([spike 008](../spikes/008-ios-connection.md)), which the build puts there for the simulator alone. The identifier is
  `app.parties.client`, as Android's, and stands in `res/Info.plist` and nowhere else. The privacy manifest gives
  Apple's reasons for two kinds of calls the program links: times of files, and the clock that runs since the start of
  the phone. SQLite also asks for the kind of a file system, which Apple counts as a question about free space; none of
  its reasons for that is true for us, so none is given, and App Store Connect may object (step 10).
- **The audio session belongs to `parties-audio`**, behind the seam `CallAudio` that Android has too: category, mode,
  routes, interruptions, a restart of the media services. The application makes an `IosBackend` and is told nothing;
  it says when it comes to the front (`Front`), so that a microphone which was refused behind a locked screen is
  tried within a second and not after its thirty, and whether iOS activates the session (`Activation`, the next point).
  The session is asked in this order: the permission (only for a microphone), the category, the activation, the route, the
  unit.
- **The voice room is a call of iOS**, through CallKit: iOS shows it on the locked screen and in the island, and "mute" and
  "end" there, on a headset or in a car act on the client. What CallKit is asked, told and answered is `voice_call.rs`, plain rules that
  are tested on every system; `ios/call_kit.rs` carries it out. **None of it has run on iOS.**
  - Entering a room is an outgoing call that starts by itself, without video, one at a time, and not in the list of recent calls. Nobody
    is ever called, and nothing rings. A call has one place for a name, so it is "room, party". Another room is another name of the same
    call, and a lost connection is nothing iOS hears of. A room entered while the last call still ends waits for that end.
    **Known:** nothing limits that wait. If iOS agreed to the end and never carries it out, the rooms after it have no call; each has its
    sound, from the backend after the five seconds below.
  - "End" in iOS stops the sound at once, before the server heard of it, and the window says nothing of that. Until the user is out of the room it
    has no new call, unless they press a room after the end, the same one or another: then the sound waits for iOS again, and the call begins when
    they are there. A room that was pressed before the end is over with it, for the end is the last press.
    **Known:** when the room pressed after the end belongs to another party and that one refuses, or the user leaves again, while the server of the first is still slow, a call
    begins for the room that was ended, and its sound with it: what the client hears is the same as when the user pressed that room again. It lasts until the
    first server answers the leave. A server that refuses the leave keeps the user in the room, and the window says that; the room is without sound and without a
    call then, until the user leaves it or goes to another. The server of this project has no reason to refuse one (read in its code).
    When one room is pressed before the end and another after it, and the task that watches the call sees neither the leave nor the moment between them
    (milliseconds, read in the code and not seen), the second press does not count as new: that room is without sound and without a call until the next press.
  - What the user does in iOS becomes an `Order`, as a button of Android's notification does. The client recognises the actions it asked for
    itself by their identifier, so nothing is sent back to where it came from. "Unmute" fails while a moderator muted the user, and every action
    fails after the client stopped. Each is answered in the call that brings it, so none is left without an answer.
  - A telephone call puts the room on hold: the sound stops, the user stays in the room and the server hears nothing of it. iOS takes the
    room back when the user ends the telephone call (assumed). When the other side hangs up, the room may stay on hold (assumed, from reports of
    developers), and the window has no button for that: the client then asks iOS to take it back, once `CXCallObserver` says that no other call is
    left. If iOS refuses, it asks again when the user presses or enters another room or comes to the window, and never while another call goes on.
    **Known:** the window says during a hold that Parties keeps trying to bring the sound back. It does not try then: iOS gives it back.
  - **iOS activates the session**, with the rank of a telephone call. The client is not to do it, and the session may not be active before (assumed,
    from reports of developers: iOS may then say nothing). So the sound is told from the press on the room, before a server answered, and again when it
    is over. The backend sets the category, waits in the place of the activation, and goes on the moment iOS says
    that the session is active: the audio thread asks for such news each round and not once a second. The window does not call that an error
    (`DeviceError::Awaited`).
  - The word may never come (assumed, from the same reports). **Five seconds** after it first asked the backend activates the session itself, as without CallKit: longer than a
    system that works takes, and short enough for a user who hears nothing not to leave. Chosen, not measured. After an interruption that is
    no call the wait begins anew. What the backend activated it gives back, and what iOS activated iOS ends.
  - A session iOS activated may be lost without a word, or the unit may not start in it. The backend then activates it itself, at once and
    without the five seconds: iOS says once for a call that it activated the session, so no word is on its way (assumed), and it is what the backend does
    without CallKit. If iOS says something later, that holds.
  - **When iOS refuses the call** the room goes on without one until it is left, the backend activates the session at once, and the user
    is told nothing. When iOS forgets the calls (`providerDidReset`) the client leaves a room that has one, as after "end" in iOS. A room
    without a call does not depend on iOS, and goes on.
  - **It is off where the region of the phone is mainland China**, and in the simulator (`call_rule.rs`); everything is as without CallKit then.
    That applications there may not use CallKit is read in a report of 2018-05-19 that quotes Apple's letter to developers
    ("apps cannot offer CallKit functionality in China", 9to5mac.com), not in a document of Apple. That it still holds, and that the region set in the phone is what counts, is
    assumed. That CallKit is of no use in the simulator is assumed too; the sound there stays the one that was tried.
  - The `Info.plist` has the background mode `voip` beside `audio`. By Apple's reference a request for a call is refused with `unentitled` most
    commonly because `voip` is missing there, and `CXError.h` has an error of its own for that. It takes no entitlement and no push.
- **One unit for both directions.** The seam `AudioBackend` opens capture and playback apart; the voice-processing unit
  is one unit with both. The backend shares it between the two streams. Its input is on only while a microphone is
  open, and can only be switched while the unit is not set up: a microphone that opens or closes leaves a short gap in
  what is heard. The rate is the one the unit says, and another rate of the hardware opens both streams again.
- **What breaks opens again**, as on Android: an interruption closes the streams and the owner of the devices tries
  once a second, also after a refusal that depends on the background. An end that iOS never tells is found by asking
  for the sound every ten seconds, and a unit that calls nobody for three seconds is given up whatever it says.
- **A try must not harm what works**, nor go on for ever without a word (`device::ios::patience`). A microphone that is
  refused while the speakers run would stop them twice for each try, so it is tried again after thirty seconds, or when
  an interruption ends, the devices change or the application comes to the front. The window says meanwhile that the
  microphone is off, until it is back. After three units in a row that call nobody the next one waits thirty seconds too,
  and the window says that the sound is paused.
- **What hangs is left behind**: the thread of the devices waits a quarter of a second for a callback, and then never
  touches that unit again. The next stream makes a new one, and the log counts those that were left. After three the
  backend makes no other and lists no devices, which the window says, until the media services start anew.
- **The route**: a car (CarPlay) counts as a headset, so a call stays there. When iOS takes the sound from the device
  that was chosen, the client brings it back three times in a call, and then leaves it where iOS put it until the
  user chooses another device or the connected devices change.
- **The software canceller and gain** are to be off on a phone, where the unit does the same. The settings are those of a
  computer, where both are off unless the user turns them on.
- **Noise suppression is that of the desktop**: the client carries the network of DeepFilterNet3 (D-47 in
  [12](12-decisions.md)), and voice activity goes by it. Its switch is on the page "Voice and audio" of the phone. It is built and linted for iOS and has not run there. Not known:
  whether an iPhone keeps up with it (a phone that is too slow is found out, and the microphone then passes as it is),
  what it takes of the battery, and what it does together with the suppression of the voice-processing unit.
- **What the phones share.** The layout knows neither iOS nor Android: it asks for the safe area, for "back", and for
  what the platform can do. What every client needs, a desktop too, is in `parties-shell`: when a change in a party is a
  notification, links from outside, and names of files. What only a phone needs is in `parties-phone`
  ([02](02-target-architecture.md) section 3), which `parties-android` and `parties-ios` use. On iOS it
  has run in the simulator. It has:
  - `client`: the engine, the client database and the window's feed put together, started and stopped. The application
    hands in its version, how long the client may take to stop, the keystore, the sound and the video;
  - `call`, `call_watch`, `orders`: which voice room the user is in, what a notification says of it, and what its buttons
    do. The display for the call is the only one that has to be there, because the same task carries out the buttons;
  - `notices`, `screen`, `secrets`: the other notifications, the screen while a stream is watched, and who may take a
    picture of the window. Each display may be absent; without the one for notices the window offers no settings for them;
  - `files`: a trait that answers what the window asks of files, puts a word into the window, and is told that the client
    ends. How a file is chosen is each application's own. Both use `choices` (the question that is open), `file_names`, and `downloads`
    (the place of a file that is saved);
  - `clipboard`, `links`, `zone`: texts, `parties://` links on their way into the window, the time zone;
  - the texts of the notifications and of files, `l10n/en/phone.ftl` ([16](16-translation.md)).

  Of these `parties-ios` has all. Its display for the call is CallKit, and the question for the notifications hears of the first room beside it. A display
  may ask to be told that a call is coming (`CallDisplay::expect`), which only CallKit needs.

## 3. What a phone cannot do as a computer does

- **Outside of a voice room the system stops the application** soon after it leaves the screen. The connection ends
  after 30 seconds of silence. Messages and mentions do not arrive until the application is opened: that takes push
  notifications, and those take a relay run by the project ([09](09-feature-parity.md) section 9, question Q4).
  Notifications made on the phone itself work only while the user is in a voice room.
- **In a voice room** the background modes `audio` and `voip` are to keep the process and its network alive (assumed). That this holds for an hour
  behind a locked screen is what step 4 has to show. During a hold the client plays nothing, so `audio` alone gives no reason to keep it.
  Expected is that iOS lets it run on, because its call is still there (assumed). If it does not, the server gives the session up after
  30 seconds, and the client comes back into the room when it runs again.
- **The simulator** has no real microphone path, no echo and no locked screen worth measuring. Steps 3 and 4 need an
  iPhone, and an iPhone needs an application identifier and a development profile, which the owner makes.

## 4. Steps

Each ends in something to look at. A step starts when the one before was shown.

| # | Step | Shown by | Needs from the owner |
|---|---|---|---|
| 1 | **First window.** The program and its bundle, a lurq window with our theme and fixtures | A picture from the simulator, taken without its window; a report in `docs/spikes/` | Rust's iOS targets on the Mac, and leave to start a simulator. **Shown on 2026-12-23 with a probe, and on 2026-12-25 with the program and its bundle ([spike 013](../spikes/013-ios-client-in-the-simulator.md))** |
| 2 | **A connection.** Keychain, data directory, engine; joins a party on a test server and lists its rooms | A picture, and the log of the server | Leave for a simulator and a test server. **Shown on 2026-12-23 with a probe, and on 2026-12-25 with the program and the Keychain** |
| 3 | **Voice.** The voice-processing unit; first in the simulator with silent devices, then on an iPhone. The backend is written since 2026-12-24 and has not run; with silent devices a room was entered and left on 2026-12-25 | Two people hear each other; echo over the loudspeaker is judged by ear | An iPhone, the identifier and the profile; leave for the microphone |
| 4 | **Voice in the background.** Locked screen, a phone call in between, headphones in and out, Wi-Fi to mobile data | An hour without a drop, from the log | Time with the phone. With and without CallKit: a telephone call that the user ends and one that the other side ends, both behind a locked screen |
| 5 | **The phone layout**, drawn in Mazok in `design/parties-phone.mazok`: three directions for the main screens (tabs as in November; one party with voice as a sheet; room and chat together), then every screen of the chosen one. **The owner chose the tabs; their screens are drawn** | The drawings | A look at the screens |
| 6 | **The layout built**: parties, rooms, chat, voice, settings; built and tested on Windows as an emulated phone first | Pictures at three sizes, then the simulator. Gone through in the simulator on 2026-12-25 | — |
| 7 | **Watching**: decoding with VideoToolbox, one stream filling the screen, turned sideways, several at once. One stream was watched in the simulator, upright and turned, on 2026-12-25 | A stream from a computer on the phone, with frame rate and temperature after 30 minutes | — |
| 8 | **Being a good application**: CallKit, files and photos in the chat, notifications in a voice room, links, copying a text. Written since 2026-12-24, CallKit since 2026-12-25. Files, photos, links and copying work in the simulator; notifications and CallKit have not run | A checklist gone through on the phone, with the call on the locked screen, in the island, on a headset and in a car | An answer about CallKit in China: whether the client is offered there, and whether the region of the phone is the right thing to go by |
| 9 | **The camera** | A picture on another client | Leave for the camera |
| 10 | **TestFlight**: signing, archive, privacy manifest, the workflow on GitHub | A build in TestFlight | The entry in App Store Connect, the profile, the word for each upload |

Step 5 depends on no other and can start as soon as it is known where to draw. Steps 7 to 9 can change places.

After the first version: sending the screen (ReplayKit), push notifications, iPad, passkeys and hardware keys.

## 5. What the App Store asks for

From the review guidelines, read on 2026-12-23:

| Rule | For us |
|---|---|
| 1.2, content of users | A way to filter, a way to report with an answer in good time, a way to block a person, and a published contact. **We have neither reporting nor blocking**: no command and no document names them. Without them a refusal is to be expected. They belong to every client and touch protocol and server, so they are a task of their own, and they do not hold up TestFlight with testers of our own |
| 2.1, completeness | The reviewer needs a party they can enter: a public test server with a join code |
| 2.5.4, background | Background work only for what it is meant for; voice is named there |
| 5.1.1, accounts | An application that makes accounts must be able to delete them (seen in a summary only). Whether an identity on the device counts is open; [07](07-server-management.md) section 11 plans deletion on a server |
| Encryption | We bring our own TLS and QUIC, so the declaration of 1.x ("no non-exempt encryption") cannot be taken over unread. Apple's page did not load; to be settled before step 10 |

## 6. Questions for the owner

| # | Question | Proposed |
|---|---|---|
| 1 | The oldest iOS | iOS 26: lurq promises only the newest, and one version back is what we can still try |
| 2 | iPad | Not in version one. An iPhone application starts on an iPad in a window; a layout of its own comes later |
| 3 | What version one can do with pictures | Watch streams and cameras. Its own camera right after the first TestFlight build, its own screen after launch |
| 4 | Which iPhone the trials run on | — |
| 5 | Messages while the application is closed | Not in version one: it takes a relay run by the project, for Android too |
| 6 | Reporting and blocking | Start early, for all clients at once |
| 7 | Where the phone screens are drawn, and which direction | Answered on 2026-12-23: in Mazok; tabs |
| 8 | The identifier of the application. 1.x had another one on iOS (`com.parties.ios`), so for iOS and the App Store 2.0 is a new application and no update of it. To be settled before step 10 | `app.parties.client`, as on Android: 2.0 starts anew |

Answers are in [12](12-decisions.md) as D-43.

## 7. Risks

| Risk | Answer |
|---|---|
| lurq was tried on no phone here: text input and scrolling work in the simulator, battery is not known | The first trial on an iPhone; what is broken is reported upstream |
| The voice-processing unit changes the volume of other sound, and gives its own sample rate | Step 3, on a real phone, before the layout is built |
| The backend for the sound was written from Apple's headers and guides. Assumed, and to be tried in step 3: the unit plays with its input off and does not make iOS ask; the order of the loudspeaker, the preferred microphone and the category moves the sound between loudspeaker, earpiece and headset; the notification of an interruption, deprecated in iOS 27, still comes; asking for the sound during a telephone call is refused and disturbs nothing; the list of the inputs stays the same when only the route changes, and a device that goes is missing there by the poll after its notification; a car lists its microphone among the inputs; three seconds are enough for a unit to call for the first time; a new unit works beside one that hangs (`kAudioUnitErr_MultipleVoiceProcessors` says that some platforms refuse it); how long the gap is when a microphone opens | Step 3 with a list of these, on a real phone |
| When both directions keep failing and no interruption is told, the call is given up a second after the last try and begun again by the next (`CALL_LINGER` in `call/live.rs`). Each begin and end may stop and start the music of another application (assumed) | Step 3: music plays in another application while the sound of the client is refused, for example behind a locked screen; judged by ear and from the log |
| By the header a program may activate its session in the background only as the one that is now playing (`AVAudioSessionErrorCodeCannotInterruptOthers`). So after a telephone call behind a locked screen the sound may not come back until the user opens the application: the client tries once a second and is refused (assumed, from the header) | Since 2026-12-25 iOS activates the session for a call of CallKit, which is written and has not run. Without CallKit the gap stays: in China, in a room whose call iOS refused, and when iOS does not say that it activated the session. Step 4, with a telephone call behind a locked screen |
| CallKit was written from Apple's headers and reference (iOS 27.2). Read: the delegate is held weakly and called on the queue it was given; the answer to a request comes on the queue of the controller; a request iOS agrees to comes back as an action to perform; an action whose time is over is not to be answered; no date is "now". Assumed, and to be tried on a phone: an action comes back with the identifier it was asked with; the category is set by the time iOS activates the session, or may be set after; the unit starts in a session iOS activated, with the rate and period that were wished before; iOS says that the session is not active for every hold and every end; an interruption that comes with a hold is over when iOS activates the session again; five seconds are enough; "end" in iOS leaves the room before anything is heard again; a call that is asked for and ended at once leaves nothing on the screen; iOS shows a name of two names whole; asking for the hold to end when no other call is left disturbs nobody; an application that ends with a call leaves none behind; `CXCall.UUID` of our call is the identifier it was asked with, by which the client tells the calls of others from its own; no interruption is told after "end" in iOS, of which the window would say that the sound is paused; the question for the microphone and the one for notifications come while the first call starts | The same list as for the sound: a room entered, left and changed from the window and from the locked screen, mute from each side, a moderator's mute, a telephone call ended by either side and one of more than 30 seconds, a phone set to China. Also a room entered right after another was left: the client allows one group of calls (`maximumCallGroups`) and asks for the second call in the callback that carries out the end of the first, so iOS may answer `MaximumCallGroupsReached`, and that room goes without a call. And a room entered while the session the backend activated itself is still active: whether iOS says then that it activated the session for the new call |
| Known gaps of the sound in rare states of the device, found in review and left open. A unit that calls nobody only while its input is on keeps the speakers silent too, though they alone would play. After a third unit that hangs, a microphone may stay off until the user joins again or chooses a device, if the media services start anew within a second. An input that falls silent while the output runs is not noticed, and the window says nothing. No test covers that a unit that worked for a while clears the count of those that stood still. That a refused microphone comes back at once after unlocking is tested without a phone only | Step 3 shows whether iOS ever does this, before anything is built for it |
| The application was written from headers, Apple's reference and the source of lurq and winit. The views over a secret are in the picture iOS takes (tried in the simulator). Assumed: every window of the application is found through its scenes; the replaced answers of winit's controller are asked for again when the application says so; iOS reads the clipboard for us without holding the main thread; the notification of another time zone comes after a journey; Apple's rule about backups holds for all that is in the folder; the assembly of the AV1 decoder runs on every iPhone with iOS 26; 1 MB of stack is enough for the window on the main thread | An iPhone, with a list of these |
| Files and photos were written from the same. Seen in the simulator: a picker can be shown from the block of a button of the menu; the menu of an iPhone looks right; a swipe is told by one of the two delegates; the picker of files goes by itself after a choice; iOS frees a menu that was left and a picker that was swiped down or closed; a sent photo has no place. Assumed: iOS frees what goes with its window and what UIKit refused to show; the menu hangs right on a wide screen; iOS puts copies from Files into `tmp/app.parties.client-Inbox`; the library hands over a type that is asked for by the name of its family ("public.image"); ImageIO says of real photos of an iPhone what its headers say, and the copy without a place has none; a JPEG of 12.5 million pixels is below 8 MB for nearly all photos; a photo of 100 million pixels can be decoded in the memory iOS gives | The same list, with photos of the phone itself, a live photo, a video and a photo that is in iCloud alone |
| Notifications were written from the same. Assumed, and to be tried in the simulator first: the delegate may be set, and the notifications of an earlier process taken away, before `UIApplicationMain`; iOS calls the block of the question for the microphone also when the application is in the background by then; a question of iOS takes the input from the application and gives it back; a notification that arrives as the user comes to the window goes to the delegate or is taken away with the others; one that is shown right after the others were taken away stays, though by its reference iOS takes them away on another thread; the categories are there when the first notification needs them; the sound of a mention is heard while the voice-processing unit runs, and does not disturb the call; a passive notification leaves a locked screen dark; a "%" in a title is shown as it is | The same list, with two parties, each kind, a locked screen with previews and without, the control centre over the window, a tap with the application open and closed, and each answer to both questions |
| lurq links the camera of iOS, and App Store Connect may ask for a permission text for it although the client offers none (assumed) | Step 10 |
| iOS kills an application that uses too much memory or processor time in the background | The window is to draw nothing while it is not seen; whether it does on iOS is measured in step 4. So is the load of a voice room itself, of which a debug build in the simulator took about 30 % of a core |
| A screen reader cannot use the application | Known gap of lurq on iOS. Put upstream; it is not promised for version one |
