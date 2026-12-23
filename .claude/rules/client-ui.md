---
paths:
  - "crates/parties-ui/**"
  - "apps/parties-desktop/**"
  - "l10n/**"
---

# The client window

Document 08.

## Framework

- UI is lurq only. Do not add egui, React, Tauri or a web view.
- Build from the components of `parties-ui` and of lurq before writing a widget. lurq moves fast: read the version in
  `Cargo.lock` (its source is in the cargo registry), not from memory. Docs: <https://ivanzaida.github.io/lurq/> and
  <https://docs.rs/lurq>.
- Video reaches the window as a texture on the GPU, never through memory in every frame.

## State and mutation

- The window shows `ShellState`. A user's action is a `Command`; `live/route` turns commands into effects as plain
  functions; the driver runs the effects against the engine.
- What only this window knows (the open page, a selection) is view state and is not sent or stored, unless it is a
  setting.
- A control that is drawn works, or it is not drawn.

## Look

- Colours, spacing, radii and text come from the theme tokens and the text roles. No raw colours, sizes or weights in
  components.
- Every text comes from `l10n/`, in plain words for people who are not technicians. Errors say what happened and what
  to do.
- Every state is designed: hover, pressed, focused, disabled; empty, loading, failed; one row and far too many; the
  smallest window.
- Everything works with the keyboard, and the shortcuts work while the window is in the background.
- An animation is judged by its frames, not by the code.

## Design handoff

- UI is implemented from `docs/design/specs/<feature>.md`, written by the designer from the Mazok files in `design/`.
- Do not open or edit `.mazok` or `.pen` files from code tasks. If the spec is missing or ambiguous, ask for a design pass
  instead of improvising a layout.

## Trying it

- Pictures without the user's client: `cargo run -p parties-ui --example glass_shell -- --view <view> --capture <png>`.
- A window for a trial opens on the left or right monitor, never the main one, and never takes the focus. Never act
  in the user's own running client.

## The MCP interface (`--mcp`)

- It is a client of the window, not a second way in: its tools send the same commands and read the same state.
- It is for trials and tests, is off in a normal start, and has no tool that runs a program or reads files.
- A picture supports a judgment; it does not replace a check of the state.
