# parties-e2e

The end-to-end runner of Parties 2.0. It starts a real `parties-server`
and real `parties` clients, drives the clients' windows the way a person
does (a pointer, keys, a paste) through the MCP endpoint a test build of
the client serves, and writes a report with screenshots and with contact
sheets of recorded frames.

It is not part of `cargo test`: it opens windows and takes minutes.

## Run it

```
cargo run --profile e2e -p parties-e2e                 # every scenario
cargo run --profile e2e -p parties-e2e -- chat voice   # those whose name contains a filter
cargo run --profile e2e -p parties-e2e -- window       # a filter that is a name: that scenario alone
cargo run --profile e2e -p parties-e2e -- --list       # name the scenarios
cargo run --profile e2e -p parties-e2e -- --quick settings
```

The runner first builds the client with its `mcp` feature and the server
into the folder it runs from (`--no-build` skips that). The profile `e2e`
is a development build with optimisation: the client keeps its debug
assertions, which the `mcp` feature needs (a release build with it does
not compile), and draws fast enough for the frame recordings to mean
something. `--profile dev` works too and is slower.

| Option | Meaning |
|---|---|
| `--list` | Name the scenarios and end |
| `--report-dir <DIR>` | Where the report goes; default `target/e2e-reports/<time>/` of the workspace, which Git ignores |
| `--no-build` | Use the programs beside the runner as they are |
| `--position <X,Y>` | Where the first window opens, in physical pixels; default `-30000,200`, where no monitor is |
| `--quick` | Audit the layout at the smallest window size only |

It ends with `0` when every step passed, `1` when a step failed and `2`
when it could not run.

## What it leaves alone

A person may be working on the machine the runner runs on.

- **The windows are where no monitor is** (`-30000,200`). A window there
  is drawn, pictured and recorded like any other. `--position` takes an
  `x` of `-2200` or less only: the main monitor has its corner at `0,0`,
  and no window opens on it.
- **The client keeps its windows off the main monitor itself.** Started
  with `--mcp` and a `--position` that is not on the main monitor, it
  puts a fence around that monitor
  (`keep_off_the_main_monitor` in
  `apps/parties-desktop/src/os/windows/win32.rs`): a change of a
  window's place that would lead onto it does not happen, and a new
  window, whose place the system would choose there, shows at the place
  the client was started at. `app_state` tells under
  `system.window.fence` how many windows the fence is around, where
  those that show really are, and how often it had to refuse a change or
  send a window back. The runner starts no scenario with a client that
  has no fence, and after every scenario a refusal, a window seen on the
  main monitor or a window in front is a failure of its own.
- **No window takes the keyboard focus.** The clients start with
  `--no-activate`, and with `--mcp` their window thread refuses every
  activation.
- **Input goes through MCP only.** The pointer, the keyboard and the
  clipboard of the machine are not touched: a client under test keeps a
  clipboard of its own, answers its file dialogs from a queue the runner
  fills, opens no folder and shows no notification
  (`apps/parties-desktop/src/driven.rs`).
- **No device is used.** The clients start with `--audio none --video
  none --keystore file --no-hotkeys --no-notifications
  --no-autostart-change --no-tray`: what they share is a test pattern,
  their microphone and speakers are virtual, their camera is a test
  pattern, their codecs are software, and the sound of the machine they
  "capture" for music is a tone. `app_state` says so under
  `system.devices`, and the runner starts no scenario with a client
  that says `system` there.
- **No dialog of the system for a passkey or a hardware key.** A client
  started with `--mcp` asks an authenticator of its own
  (`DrivenAuthenticator` in `driven.rs`) and never the system's;
  `app_state` says so under `system.authenticator.driven`, and the
  runner starts no scenario with a client that does not.
- **No key chord of the clipboard.** `Client::key` refuses Ctrl+C,
  Ctrl+X and Ctrl+V: a paste goes through `Client::paste`, which hands
  the text to the window and reads no clipboard.
- **Maximise and the whole screen** need a monitor. A window that is
  maximised or made to fill a screen from where no monitor is lands on
  the main one, so the runner first moves it onto the monitor to the
  left of the main one, wholly, and home again afterwards
  (`World::side_place`, `Client::go_home`); for those steps the window
  shows there, without the focus. Without such a monitor the steps are
  skipped and the report says so.
- **No press on the title bar or on an edge of the window.** A press
  there begins a move or a resize of the system, which runs in a loop of
  its own until a real mouse button comes up. `Client::click_at` refuses
  a point on an edge.

Every program the runner starts has no console window and ends with the
runner, also when the runner panics. A runner that is killed leaves them
behind; the next run from the same reports folder ends them first. Each
run keeps the process ids of what it started in a list of its own
(`running-<pid of the runner>.txt` beside the report folders); a list
whose runner still runs is left alone, and only a `parties` or
`parties-server` with a listed id is ended.

Several runs at once are safe: each has a report folder of its own
(made atomically, so two runs of one second get two folders), its data
under that folder, a free loopback port for its server, and its own
list of programs. Every call of a tool is a connection of its own, and
a run makes tens of them a second: when the machine has no port for one
at the moment, the call is tried again for up to ten seconds
(`mcp::connect`), and the report says how long that took under "Time
the runner waited".

## The report

`report.md` lists the failures nobody has yet ("Product, new"), then
the failures that are defects known and assigned, each with who has it
(`src/known.rs`), then what could not be tested here and why, then
every step. Its head says how long each scenario took, where the time
went in the clients' tools, and what the runner itself waited for (a
window to come to rest, and by name every wait that ran out). A step
names its files:

- `shots/`: screenshots. A layout finding has a picture of its place;
  a scenario that stopped has a picture, the tree (`-tree.txt`) and the
  state (`-state.json`) of every window.
- `sheets/`: contact sheets. Each is one recording folded into a grid;
  a cell says its frame number and the milliseconds since the first
  frame, in yellow when the frame differs from the one before.
- `server.log`, `client-<name>.log`: what the programs printed.

## What is checked

- **Scenarios** (`src/scenarios/`): the features, each through the
  window. `--list` names them.
- **Layout** (`src/audit.rs`, `src/screen.rs`), for every screen at the
  smallest size the window takes, at 1280x720, 1600x900 and 2160x1350
  logical pixels and maximised: nothing outside the window, no text out
  of its box, no text given far less or far more room than its length
  needs, no two children of a row or a column over each other, and what
  holds more than it shows scrolls. A text of the class `excerpt` (a
  quoted message, a line of a notice) is cut by design: the rule about
  the room of a text passes it by. What stands at the right edge of a
  bar (`screen::right_edge_holds`) keeps its distance to that edge at
  the smallest size. The dialogs a scenario opens by name
  (the share picker, the camera menu, the join dialog, the crop dialog)
  get the same at every size (`screen::audit_overlay`); what a pressed
  control opens is audited at the usual size and at the smallest.
- **Controls** (`src/screen.rs`, `src/press.rs`): every element of a
  screen with a handler for a press, and every element drawn like one
  beside it, is pressed. A press that changes neither the state of the
  window, nor the picture, nor asks anything of the system is a failure.
  What a press opens is audited and closed again: a list by a second
  press, by Escape and by a press beside it; a dialog or a menu by Escape
  and by a press beside it; a switch is put back. Every list is opened
  once more at the smallest size of the window. What changes by itself
  is not the effect of a press: a field such as `latency_ms`, or a
  notice that goes away while the press is recorded. The emoji picker
  (`#emoji-picker`, `emoji_picker` in the state) is a layer like a menu.
  A control whose press only brings a notice is pressed twice: the
  second time with no notice left and with the recording cut to the
  place where the notice comes, so the verdict is about the notice
  (`screen::notice`).
- **Motion** (`src/motion.rs`, the verdict in
  `crates/parties-ui/src/mcp/sheet.rs`): what comes, goes or moves is
  recorded frame by frame, and each frame is placed on the way from the
  first picture to the last. It counts as animated when at least two
  frames lie between the two, no frame covers more than 70 % of the
  way, and the way takes 40 ms or more (timed from the first frame that
  left the first picture, with one frame of the way added for the one
  before it); a frame that came late while the window was drawing
  shares its step with the one frame that was dropped before it; a
  picture that ends where it began (a pulse) is judged by
  counting its frames. Record the thing
  that moves and nothing else: a bar that appears at once beside a
  sliding switch makes the recording a jump cut (`screen::switch`
  records the pill of the switch for that reason). The movements of the
  client take 140, 220, 320 or 480 ms (`client::LONGEST_MOTION`): what
  left is in the layout for that long, so "it is gone" is waited for
  (`Client::wait_gone`, `wait_layout`), never read at once.
- **The first frame of a window**: every client records its main window
  from the first answer of its MCP server (`Client::take_opening`);
  `scenarios::opened_complete` passes when the first frame it has is the
  settled picture, and skips when the window had presented many frames
  before the recording began.
- **Motion on a live picture**: a window that shows a stream or a
  camera preview presents most frames without the recorder seeing them.
  `Motion::unseen` tells such a recording, and its step is skipped with
  that reason. The controls on a stream are judged by
  `screen::watch` and `motion::watched`: the element must come or go
  while an animation of the toolkit runs for 60 ms or more. Whether a
  live picture moves is told from screenshots (`share::smoothness`).
- **Sound**: `Client::sound` speaks a tone into the virtual microphone
  and `Client::hears` says how loud a tone is in what the virtual
  speakers were handed. Music between two clients is a tone of 440 Hz
  on the left that the sharer's device "plays".

## The tools of a client

A client started with `--mcp` serves lurq's MCP tools (`lurq_inspect`,
`lurq_interact`, `lurq_screenshot`, `lurq_resize`, ...) and these of its
own (`crates/parties-ui/src/mcp/`, `apps/parties-desktop/src/driven.rs`):

| Tool | What it does |
|---|---|
| `app_state` | The state of the window as JSON, a hash of it, and what the client asked of the system. A recovery phrase, a PIN and a join code are `Secret` in the state. The one exception is `system.clipboard`: it holds what was copied last, whole, also a code or a phrase after "Copy", which the scenarios read |
| `layout_tree` | Every element with its place, classes and text, in pixels of a screenshot |
| `record_frames` | Starts recording the frames the window presents: all of it, an element by its id, or a rectangle |
| `frames_sheet` | Ends the recording when no frame came for a while and writes the contact sheet with its measures |
| `window_mode` | Normal, maximised, the whole screen, minimised; with `x` and `y` the window is moved there first |
| `system_answer_dialog` | Queues what the next file dialog of a kind answers |
| `system_attend` | Says whether somebody looks at the window, which the client otherwise tells by the focus it never has here |
| `system_point_on_screen` | Whether a point of the screen is on a monitor |
| `system_authenticator` | Scripts the authenticator of a driven client: `fail_next` and `fail_next_ask` with an `error` (`cancelled`, `no_prf`, `no_authenticator`, `no_credential`, `exists`, `full`, `timeout`, `pin_invalid`, `pin_blocked`, `unsupported`, `unavailable`, `too_old`, `failed`), `waits` (a request stays open until it is cancelled), `choose` (a passkey or a hardware key answers), `next_seed`, `add_credential`, `delete_credential` |
| `system_sound` | The virtual devices: `speak` a tone into the microphone, `listen` and `heard` for what the speakers were handed, `capture_fails` and `capture_ends` for the sound of the machine that music shares |

`app_state` also says under `system.authenticator` what the
authenticator holds and what it was asked, under `system.devices` what
the client runs on, and under `window` whether the window is at rest
(`idle`, `needs_redraw`, `animating`) and how many frames it drew
(`frames`). Ask with `fields: []` for the window alone.

The endpoint listens on the loopback interface and asks for the token of
its discovery file (`%LOCALAPPDATA%\lurq\mcp\<pid>.json`).

## Add a scenario

1. Write `fn my_feature(world: &mut World) -> Res<()>` in a file of
   `src/scenarios/`.
2. Take the clients from a stage of `scenarios/mod.rs`: `identity`,
   `owner` or `members`. A stage does nothing when the world is there
   already, so the scenario runs alone as well as after the others.
3. Act through `Client` (`click`, `fill`, `type_text`, `paste`, `key`,
   `wait_state`, `wait_layout`) and say what was seen through
   `world.report` (`check`, `add`). For a control whose effect matters,
   `press::press` records the frames and says what changed; for a whole
   screen, `screen::audit` does the layout and every control.
4. Add a line to `scenarios::ALL`.

A step that cannot be done returns its fault with `?`. The runner reports
it with a picture, the tree and the state of every window, and goes on
with the next scenario.

A check runs the same whether or not its defect is known: a label of
`src/known.rs` only sorts a failure in the report. When a defect is
fixed its check passes; do not weaken a check to make a run green.

## Limits

- A run types faster than a person: the server lets a member send five
  messages in five seconds. A message it did not take says "Not sent."
  and why; the scenarios then wait and press "Try again"
  (`scenarios::sent`) and the report says that they did, with the line
  it read. The `chat` scenario sends such a burst on purpose. The slow
  mode of one channel is set by `partiesctl` only, never from the
  window, so it is not what refuses there.
- The rows of the other members in the list of a room and the picture
  of a party in the switcher have no id: the first is found beside
  `#own-room-row`, the second is read from the state.
- The first frame of a second window (a popped-out stream) is not
  judged: it shows a live picture, which the recorder does not see.
- A text that ends in an ellipsis and lost only a few letters is not
  found: the toolkit does not say how wide a text would be, so the audit
  goes by how many pixels a letter of that size usually takes.
- One scale of the screen: the one of the machine. The sizes of the
  layout audit are logical pixels times that scale.
- What needs a device is not tested: real audio devices, a real
  camera, a captured screen, a hardware encoder, the system's own
  dialog for a passkey or a hardware key (Windows Hello, a password
  manager, a real YubiKey). The flows around them are tested on the
  virtual ones.
- `lurq_wait` answers five seconds after its limit when a window never
  comes to rest. `Client::settle` asks `window.idle` instead.
- The recorder keeps a frame only when the window lays out again. On a
  window with a live picture a recording holds two or three frames of
  hundreds: see "Motion on a live picture" above.
- The tray icon is not there in a run (`--no-tray`), so "Close to
  tray", which hides the window at a request to close and keeps the
  client, is not tested: `closing` tests that a client without a tray
  icon ends at the first request in every state.
- A client that was closed must have ended before it is started again
  on the same data: the second start would hand over to the first and
  end at once. Use `Client::close`, then `World::stop_client`.
- What a person does with the frame of the window is not played: a drag
  of the title bar or of an edge is a loop of the system's on the real
  pointer. So the smallest size of the window is not tested against a
  drag.
- The toolkit says where it asked its window to be, not where it is:
  use `Client::place` and `Client::rects`, which read the system's
  answer from the fence, never `system.window.place`.
- Windows only, like the client's test build.
