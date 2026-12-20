# 15. End-to-end tests of the running client

Unit tests and headless tests of the window model did not see what a
person saw in an hour with the real client on 2026-12-20: buttons that do
nothing, lists that do not open, text that is cut, changes without
motion. The end-to-end runner (`apps/parties-e2e`) tests the client as a
running program. Its README has the details; this is the summary and the
rules.

## What it is

- **A test build of the client that can be driven.** The Cargo feature
  `mcp` of `parties-ui` and `parties-desktop` (off by default; a release
  build with it does not compile) and the start option `--mcp` serve
  lurq's embedded MCP server on the loopback interface, with tools of the
  client's own: `app_state`, `layout_tree`, `record_frames`,
  `frames_sheet`, `window_mode`, `system_answer_dialog`,
  `system_attend`, `system_point_on_screen`. With `--mcp` the client keeps a clipboard of
  its own, answers file dialogs from a queue, opens no folder, shows no
  notification, never takes the keyboard focus and keeps its windows off
  the main monitor.
- **A runner.** `cargo run --profile e2e -p parties-e2e -- [FILTER]...`
  starts a server on a loopback port with fresh data and clients with
  fresh data, drives the windows through MCP with a pointer, keys and
  pastes, and writes `report.md`, screenshots and contact sheets under
  `target/e2e-reports/<time>/`. It ends with `1` when a step failed. It
  is not part of `cargo test`.

## What every screen gets

1. **Layout** at the smallest window size, 1280x720, 1600x900, 2160x1350
   and maximised: nothing outside the window, no text out of its box or
   squeezed, no children of a row over each other, and what does not fit
   scrolls. A screenshot per size. A dialog is a screen too: the ones a
   scenario opens by name get every size, what a pressed control opens
   gets the usual size and the smallest.
2. **Every control pressed.** A control whose press changes neither the
   state, nor the picture, nor asks anything of the system fails. Lists
   must show all rows whole, also at the smallest size of the window, and
   close on a second press, on Escape and on a press beside them; dialogs
   and menus on Escape and on a press beside them; switches must toggle
   and toggle back.
3. **Motion from recorded frames.** `record_frames` records what the
   window presents, `frames_sheet` folds it into one picture with a label
   per frame and measures it. A change counts as animated when at least
   five frames differ, none of them carries more than 60 % of the change,
   and it lasts 60 ms or more. One frame that carries all of it is a jump
   cut, and fails.

## Rules

- A feature of the window is not done until a scenario of the runner
  uses it through the window. A test that dispatches a command to the
  model does not count for this.
- A check is not weakened to make a run pass. A defect that is known
  gets a label in `apps/parties-e2e/src/known.rs`, which sorts it in the
  report; its check keeps failing until the defect is fixed.
- Whatever the client asks of the system must have a stand-in in
  `apps/parties-desktop/src/driven.rs` before a scenario may press the
  control that asks: a run must not open a dialog of the system, use a
  device or reach the clipboard of the person at the machine. This holds
  for passkeys and hardware keys in particular: once the client asks a
  real authenticator, `--mcp` needs a virtual one.
- The runner's windows stay where no monitor is and never take the
  focus; no scenario presses the title bar or an edge of the window (the
  system would move or resize the window in a loop of its own).
- A window that is on no monitor lands on the main one when it is
  maximised, made to fill a screen or put back from either, and so does
  a new window whose place the system chooses. A driven client therefore
  fences the main monitor itself (`keep_off_the_main_monitor`), and a
  scenario that needs a monitor moves the window onto the one beside the
  main one first (`World::side_place`) and home afterwards. A refusal of
  the fence or a window seen on the main monitor fails the scenario: it
  is a mistake of the scenario, not of the client.

## Add a scenario

Write a function over `World` in `apps/parties-e2e/src/scenarios/`, take
the clients from a stage (`identity`, `owner`, `members`), act through
`Client`, report through `world.report`, and add a line to
`scenarios::ALL`. For a new screen, `screen::audit` does the layout and
the controls; add steps for what the feature means beyond that (what the
other member sees, what is on the clipboard, what file was written).
