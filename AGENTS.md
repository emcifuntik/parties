# Parties

Voice, chat and screen sharing: a desktop client (Windows, macOS, later iOS) and a server (Windows, Linux) that
anybody can run. Both are written in Rust and live in this one Cargo workspace.

The design source of truth is [docs/architecture/](docs/architecture/README.md). Read the section about a
subsystem before working on it. `12-decisions.md` says what the owner decided and what is only proposed. If code or
a request contradicts the documents, say so instead of silently picking one, and bring the document up to date in
the same change.

## Layout

```text
crates/, apps/       the Cargo workspace (docs/architecture/02-target-architecture.md, section 3)
fuzz/                the fuzz targets, a workspace of their own
l10n/                every text a user sees
sounds/              the sounds of the client and the script that makes them
docs/                architecture/ (the design documents), self-hosting.md, spikes/ (reports of what was tried)
design/              designs made in Mazok, one `.mazok` file per subject; their specs go to docs/design/specs/
design.pen           the design of the desktop client up to December 2026 (Pencil), for reference
scripts/             gate.ps1, check-limits.ps1
images/              the pictures design.pen shows
packaging/           installers, images, service files
vendor/              crates of others with a correction of ours: the root Cargo.toml says which and why
```

## Hard constraints

- **Stack:** Rust, [lurq](https://github.com/ivanzaida/lurq) for the window, QUIC for the network. lurq is the only
  UI framework: never add egui, React, Tauri, a web view or another UI layer.
- **One implementation of every rule.** Wire types, permissions and limits live in shared crates that the server,
  the client and `partiesctl` use.
- **One way to change things:** everything the user does is a `Command` to the core of the window, whether it comes
  from a button, a shortcut, a test or the MCP interface. Components never change state themselves.
- **Layering:** the protocol, permission, identity, media and client engine crates know nothing of lurq, the window
  or a GPU. The client engine runs headless. Dependencies point inward to `parties-proto`.
- **Untrusted input:** nothing that comes from a peer, a file or a link may panic, and every queue, buffer and count
  has a named bound.
- **`unsafe`** only in the platform crates, each block with the invariant it relies on.
- **No migration and no dead code:** 2.0 starts anew. No compatibility with anything older: neither data nor protocol of
  an earlier application, nor earlier states of the branch.
- **Never in the repository:** keys, tokens, local paths, names of people or machines.

## Checks

```powershell
pwsh scripts/gate.ps1                                              # limits, fmt and clippy of the changed packages
pwsh scripts/gate.ps1 -Test '-p parties-store --test settings'     # and the tests this change adds or alters
pwsh scripts/check-limits.ps1                                      # only the limits
```

- **Do not run the test suite after every change.** Run the gate, and of the tests only those the change adds or
  alters, by name. GitHub runs the whole suite on every platform after a push; read its result.
- The whole suite runs locally only when the owner asks for it.
- `parties-e2e` runs only when the owner asks for it.
- A step that was skipped or not run is not a step that passed: say which it was.

## Clean code limits

No source line longer than **150 characters**, no source file longer than **600 lines**. Files that were longer when
the limits came are listed in `scripts/limits-baseline.txt`: they may shrink and may not grow. All the rules:
[.claude/rules/clean-code.md](.claude/rules/clean-code.md). Rules for parts of the tree are next to it.

## How work gets done

Changes that are not trivial go through the agent loop (`/dev-loop <task>`): **designer** (UI tasks only, works in
Mazok) → **implementer** → **reviewer** → fixes, until the reviewer approves or three review rounds are used up.

- The designer is the only writer of the design, the implementer the only writer of code; the reviewer writes
  nothing. The session that runs the loop does not write the code itself, or the review stops being independent.
- Trivial edits (a text, a fix of a few lines) may skip the loop. The gate must still pass.
- A finished change is committed. Pushes go to the branch of the work, never to `main`; a merge needs the owner's
  word.
- After a task its worktrees, branches and build directories go.
- The owner uses this machine while agents work: no window that takes the focus, no sound, microphone or camera
  without their word.

## Honesty about unverified things

Say what was verified and how. Never present an assumption about a driver, an operating system, a codec or a library
as a fact; "written but not run", "run once" and "not measured" are different things. What a claim rests on is
recorded with the `spike-report` skill.

## Language

Talk to the owner in the language they write in. Code, comments, commit messages, documentation and the texts of the
application are in English.

## UI typography contract

- Text takes its size, weight and family from the semantic roles of `parties-ui` (`theme::typography`, `TextRole`).
  Components set none of them.
- At most two font families across the application: the one of the interface, and a second only for a clearly distinct
  role such as code or cryptographic material.
- Prefer a semantic role over styling one text. A heavier weight is for exceptional emphasis and does not replace the
  role.
