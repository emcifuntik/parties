# 19 — The Linux desktop client

> Status: plan, 2026-12-23. The owner asked for the client (D-44); everything else here is proposed.
> The window was tried on virtual displays in Linux ([spike 004](../spikes/004-lurq-on-linux.md)). The client compiles there
> (section 3) and was tried there on such displays, with silent devices and test patterns. "Read" is from sources on disk, "run" says what ran,
> "reported" is from the web, "assumed" is neither.

## 1. In short

- The engine and everything below it already build for Linux, because `partiesctl` stands on them: the packages of the
  server were built and tried on x86-64 and arm64 ([11](11-quality-and-release.md) section 5.3).
- `parties-desktop` compiles for Linux since 2026-12-23 (section 3), without the services Linux has no code for. Without a
  keystore only a trial starts (section 2).
- lurq says "Linux is not supported", and yet our window opens, draws and takes input there (run). On Wayland it cannot be
  hidden or placed, and freezes while nobody sees it. Under X11, XWayland included, it works, apart from copying text.
- So the window runs under X11 first, with two small mends of our own and no patch of lurq (section 4).
- The long part is video: capture, hardware encoders and decoders have no Linux code at all.

## 2. What each crate lacks

Read, unless it says otherwise.

| Crate | On Linux today | Missing |
|---|---|---|
| `parties-proto`, `-perm`, `-identity`, `-transport`, `-media`, `-l10n` | In the Ubuntu job of `rust.yml` | Nothing |
| `parties-core` | In that job too | `VideoHost::system()` with Linux sources; `patterns()` is what there is |
| `parties-store` | The database works. `OsKeystore` answers `Unsupported` | The Secret Service of the desktop, through a store crate of the keyring project we already use |
| `parties-audio` | Devices through `cpal` on ALSA. Opus, noise suppression and echo cancellation are the same code everywhere | A trial on PipeWire; the sound of a shared screen (`system_capture/unsupported.rs`); a real-time priority for the worker |
| `parties-video` | Pipelines and test patterns | Screens, windows, cameras, small pictures, the preview of one's own share |
| `parties-encdec` | OpenH264 both ways, `rav1d` for AV1. No H.265 at all, no AV1 encoder | A hardware backend; an own entry in `Platform` instead of `Other` |
| `parties-nvcodec` | Compiles; `Library::open` answers `UnsupportedPlatform`, and frames come in as Direct3D 11 textures only | The names of the Linux libraries, `dlopen`, frames through CUDA |
| `parties-amf` | Compiles as a stub | Nothing planned: section 5.4 |
| `parties-ui` | Compiles; in the Ubuntu job of `rust.yml` | A font family of its own, a card for decoded pictures, texts that name things of Windows |
| `parties-desktop` | Compiles; in that job too. The clipboard and the file dialogs are there | The services below |
| `parties-update` | `PLATFORM` is "other", so no update is ever offered | A platform name and an installer: section 6 |
| `parties-setup` | Windows only, stays so | — |

What `parties-desktop` has for Linux is in `src/os/linux`: the clipboard (section 4.1), and a tray that answers `Unsupported`,
so that a close of the window quits. The file dialogs are those of the portal, or of `zenity` where there is none. The
other services answer `Unsupported` or nothing in `src/os/mod.rs`, and the client goes on.

**The keystore is the exception.** Without one `Shell::start` fails, and the client ends with "there is no keystore for this
platform" (run). Until step L3 brings one it starts only for a trial, with `--keystore file`, which a debug build alone allows.

| Service | Proposed on Linux |
|---|---|
| Tray | `StatusNotifierItem` over D-Bus without GTK. `ksni` does that (reported: Unlicense, which D-18 does not list yet). GNOME shows such icons only with an extension; without one a close quits, which the shell does already |
| Global shortcuts, push to talk | In an X11 session the keys are polled as on Windows. In a Wayland session the portal `GlobalShortcuts` (reported: it tells press and release; KDE and Hyprland have it, GNOME's state is not settled). There the user picks the keys in a dialog of the system, so our page changes |
| Notifications | `org.freedesktop.Notifications` |
| Start at sign-in | A file in `~/.config/autostart` |
| `parties://` | `x-scheme-handler/parties` in the `.desktop` file |
| Staying awake | The portal `Inhibit`, else `logind` |
| Memory, languages, fonts | `/proc/self/smaps_rollup`; `LANGUAGE`, `LC_MESSAGES`, `LANG`; the family fontconfig names |
| One client per data directory | Works as on macOS, but the socket lies in the temporary directory, which on Linux all users share. It moves to `$XDG_RUNTIME_DIR` |
| Passkeys, hardware keys | None at first; the window says so already |
| Light and dark | lurq cannot tell on Linux. The portal `Settings` can |

## 3. What kept the client from compiling

Three dependencies, and nothing in our own code. What was done:

- `ab_glyph` is 0.2.33 in our lock file: 0.2.32 does not compile beside `owned_ttf_parser` 0.25.3. Only Linux builds them.
- `rfd` (file dialogs) has the features `xdg-portal` and `tokio`, for Linux alone. Without them it compiles its portal code
  without the crate that code needs. The other runtime it offers, `async-std`, is discontinued. The shell opens dialogs from
  the blocking threads of its own runtime, so the one `rfd` needs is there.
- `tray-icon` is not built for Linux. It brings GTK 3 and `libappindicator` and needs a GTK event loop on the thread of the
  window, where winit runs its own. With it two crates of D-18 left what is built
  (`option-ext`, `target-lexicon`); `cargo deny` still asks for their exceptions.

**Run (2026-12-23, Ubuntu 24.04 in WSL 2):** clippy over all targets of `parties-ui` and `parties-desktop`, and the tests of the
system services, of the one client per data directory, of the paths and of the command line. A dialog on a session bus
without a portal chose nothing, and a text copied under Xvfb through another clipboard of the process stayed. Two clients in
virtual displays joined a server, wrote, entered a voice room and watched a test pattern
([spike 004](../spikes/004-lurq-on-linux.md)).

**Run on GitHub (2026-12-23, Ubuntu):** the whole suite. What failed: nine test files of `parties-ui`, and one test of the server
that lost the first bytes of a download, a fault of that test. The window names no font on Linux, so text is drawn in whatever is
found, on GitHub in DejaVu Sans, which is wider than Segoe UI: sizes are off, and one English line is cut in the smallest window.
Naming an installed font would not end that, since every distribution has another. It ends with the font that is to be built into
every client, Inter. One more test counted on the window being at rest and met its fade-in. Both faults of tests are mended.

## 4. lurq on Linux

lurq 0.85.0 with winit 0.30.13 and wgpu 31.0.1. winit has X11 and Wayland compiled in and takes Wayland where
`WAYLAND_DISPLAY` is set. lurq offers no switch.

### 4.1 X11 and Wayland

Hiding, the place of the window, staying above others under X11, and the last row were run; the rest is read.

| What the client needs | X11 | Wayland |
|---|---|---|
| Hide the window to the tray and show it again | Yes | **No**: `set_visible` does nothing |
| Bring the window to the front | Asked of the window manager | `focus_window` does nothing |
| The place of the window, saved and restored | Yes | **No** |
| A popped-out stream above other windows | Yes | **No**: `set_window_level` does nothing |
| Icon in the task bar | Yes | Only through an application id, which lurq does not set |
| Files dropped into the window | Yes | **No**: winit sends no such event |
| Moving and resizing a window without a frame | Yes | Yes |
| Knowing that nobody can see the window | Yes, when fully covered | Never told |
| Copy and paste | Yes; without our mend copied text is lost at once | Only through XWayland |
| Sharp at 125% | Yes in an X11 session, blurred under XWayland | Yes |
| Going on while nobody sees the window | Yes | **No**: the interface freezes, see below |

On both: lurq draws on the thread of the interface, not on one of its own as on Windows. Pictures of a stream go through
memory: lurq shares textures by handle on Windows and macOS only. It also takes a texture of wgpu in RGBA, which may serve
later (L7). Rounded corners are not made by the system.

**The freeze (run):** on Wayland a compositor takes no frames of a window that is minimised or on another workspace. The driver
then waits inside `present`, on the thread of the interface, for as long as that lasts. The present mode `Mailbox`, which lurq
lets us choose, ended that with Mesa's software driver. Real drivers were not tried. The client asks for it on Linux
(`crates/parties-ui/src/window.rs`).

**The clipboard (run):** lurq opens a clipboard for each copy and closes it, and under X11 the text goes with it. The client
keeps one open of its own on Linux for as long as it runs (`src/os/linux/clipboard.rs`), and copies through it.

### 4.2 What this suggests

**Proposed: the window runs under X11, which is XWayland in a Wayland session**, by leaving `WAYLAND_DISPLAY` out of what winit
sees. Desktops that dropped their X11 session keep XWayland (reported for GNOME 50). Capture, shortcuts and notifications go
over D-Bus and do not care. The price is a slightly blurred window at scales such as 125%
([picture](../spikes/assets/004/scale-125.png)). `Mailbox` is set on Linux all the same, so that a Wayland window can be offered
as an experiment. It becomes the default when lurq or winit can hide one.

### 4.3 What the trial could not answer

It ran on virtual displays with a software driver. A real graphics card, GNOME, KDE, sound, the tray, files dropped into the
window and a game in front need a real desktop (L3).

### 4.4 If a later lurq stops working on Linux

| Choice | Cost |
|---|---|
| Mend it: a patch we carry, as `packaging/macos/patch-lurq.sh` does, offered to lurq | Small for single faults. We test every new lurq on Linux ourselves, since its author does not |
| A window shell of our own under lurq's tree and renderer, as its iOS shell is one | Larger; it also opens the way to a Wayland window that can be hidden |
| Wait until lurq supports Linux | Nothing to do and nobody to wait for: its author plans none |

Another interface framework is not a choice (AGENTS.md).

## 5. Media

### 5.1 Voice

`cpal` uses ALSA by default, which reaches PipeWire through a plugin most desktops install. It has a PipeWire backend too,
which needs `libpipewire` to build. Start with ALSA, measure delay and devices, and change only for a reason. The sound of a
shared screen needs PipeWire in any case, and must leave out our own voices.

### 5.2 Capture

The portal `ScreenCast` with PipeWire, in X11 sessions too, where the desktop has one. A program cannot list screens and
windows there: the system shows its own picker. Our picker with small pictures therefore becomes one button on Linux, which is
work for the designer. X11 without a portal would need a second capture. It is left out.

### 5.3 Cameras

V4L2, or the camera portal inside a sandbox.

### 5.4 Encoders and decoders

| Way | For | Against |
|---|---|---|
| Vulkan Video | One wrapper for all three makers; takes the buffers of the capture; wgpu draws with Vulkan as well | Reported: on Intel it is from this summer, on AMD it was behind a switch at first. State per driver not checked |
| VAAPI, and NVENC with our own wrapper | VAAPI is the older way on AMD and Intel; most of `parties-nvcodec` is written | Two backends; NVENC needs the captured picture brought into CUDA |
| AMF | We have the wrapper | Assumed to need AMD's own driver package, which few install. Not planned |

A spike decides between the first two. Until then a share is H.264 made on the processor, and H.265 streams of others cannot
be shown: the client tells the room what it decodes ([08](08-client-design.md) section 5.3).

## 6. Packages and updates

| Form | Runs on | Who updates it | Costs |
|---|---|---|---|
| AppImage | Every distribution with a recent enough glibc | Our updater from Depot, as on a Mac: one signed file replaced by another | The client writes its own `.desktop` file |
| `.deb`, `.rpm` | Debian, Ubuntu; Fedora, openSUSE | The system, from a repository we would have to run and sign; without one, by hand | The tools are in the server's workflow already |
| Flatpak | Every distribution, through Flathub | Flathub, not Depot | A sandbox around shortcuts and devices, and a second way to release |

**Proposed:** x86-64 only. AppImage first, since it alone has updates from Depot (D-41) at once; `.deb` and `.rpm` with it,
as they cost little, telling of a new version without installing it; Flatpak later. Built on Debian 12 like the server.

Neither the release workflow nor Depot changes before the owner agrees. Depot was not read for how it takes a new platform.

## 7. Steps

Each ends with something to show, and each piece goes through `/dev-loop`.

| # | Step | What is shown |
|---|---|---|
| L1 | Trial of lurq: **done** | [Spike 004](../spikes/004-lurq-on-linux.md) |
| L2 | The client compiles: **done** and tried in a virtual display. On GitHub its tests wait for the built-in font (section 3); `rust.yml` compiles `parties-ui` and `parties-desktop` on Ubuntu | A green job, and the client against test patterns and silent devices in a virtual display |
| L3 | Shell and voice: tray, keystore, notifications, links, start at sign-in, one client, shortcuts, sound | Two clients talk, one of them on a real Linux desktop |
| L4 | AppImage, `.deb` and `.rpm`, not published | Installed and removed on clean systems of each family |
| L5 | Watching streams, from memory | A stream of Windows seen on Linux, with processor use measured |
| L6 | Sharing a screen through the portal, encoded on the processor, then its sound | A Linux screen seen on Windows |
| L7 | Hardware encoders and decoders: the spike, then the backend | The same share with figures beside those of Windows |
| L8 | Cameras; updates from Depot; the release, on the owner's word | An update that installs itself |

L4 comes before video on purpose: people can try voice and chat early. Global shortcuts on GNOME may stay open after L3.

## 8. Risks

| Risk | What is done |
|---|---|
| lurq breaks on Linux with any release, and nobody but us notices | The Ubuntu job of L2 draws the window in a virtual display and compares it |
| Push to talk does not work in games on some Wayland desktops | Said on the page of the shortcuts, which then points to voice activation |
| No keystore on a bare window manager | The client says so and does not write the key in the clear on its own |
| Drivers differ more than on Windows | The software codecs stay the fallback; a backend that fails is left out, as on Windows |

## 9. Questions for the owner

| # | Question | Proposed |
|---|---|---|
| 1 | Where may the trial run? | **Answered:** in a separate Ubuntu in WSL 2, removed afterwards. Done |
| 2 | Is there a real Linux desktop for L3 and later, and with which graphics card? | Without one, voice, scaling, the portals and hardware video stay untried. A live system on a USB stick would do |
| 3 | Which distributions have to work? | Ubuntu 24.04 and newer, Debian 12 and newer, current Fedora. Others are welcome and not promised |
| 4 | Is a window under XWayland good enough for the first version? | Yes; the trial agrees (section 4.2) |
| 5 | Which packages? | AppImage with updates from Depot, `.deb` and `.rpm` beside it, Flatpak later |
| 6 | May a first version go out with voice, chat and watching, before sharing with hardware encoders? | Yes, as a beta |
