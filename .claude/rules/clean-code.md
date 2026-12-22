# Clean code

Applies to every source file of the Rust workspace and its scripts. This file has no `paths` scope on purpose: it
always loads.

## Hard limits (mechanical)

| Limit | Value |
|---|---|
| Line length | at most 150 characters |
| File length | at most 600 lines |

- Covered: `.rs`, `.wgsl`, `.hlsl`, `.ps1`, `.sh`, `.py`, `.js`, `.ts` under `crates/`, `apps/`, `fuzz/`, `scripts/`,
  `packaging/`, `sounds/`, `.claude/`, `.github/`. Tests and build scripts count. Generated bindings, the C++ tree
  and the rows of a table in a doc comment do not.
- Checked by `pwsh scripts/check-limits.ps1` (part of `pwsh scripts/gate.ps1`) and after every edit by a hook. A
  violation is a blocker in review.
- Files over a limit when the limits came are in `scripts/limits-baseline.txt`. They may not grow: a change that
  needs room in one moves a responsibility out of it first. After a split run `check-limits.ps1 -Tighten`. Never
  raise a number or add a file there by hand.
- Do not dodge the limits: no `#[rustfmt::skip]` to keep a wide line, no moving code into an included file or macro
  just to hide its length, no editing the thresholds or the script.
- A file approaching 600 lines is a signal to split **by responsibility** (a type and its impl, a parser stage,
  a group of related commands), not to cut at an arbitrary line. Name the new modules after what they own.
- A line approaching 150 characters usually wants a named intermediate value or an extracted function, not just a
  line break.

`cargo fmt` keeps code within 100 columns, the width this repository uses. It does not break long string literals or
comments on stable, and nothing in rustfmt or clippy checks file length, which is why the script exists.

## Judgment rules (checked by the reviewer)

- One responsibility per function and per module. If describing it needs "and", split it.
- Names say what a thing is in the domain (`reorder_window`, not `flag2` or `tmp`). No abbreviations that are not
  already domain terms (SFU, PLI, MTU, RTT are fine).
- No dead code, no commented-out code, no `todo!()` / `unimplemented!()` left in a finished change.
- No `unwrap()` / `expect()` / `panic!` on fallible input in library crates; return a typed error. They are fine in
  tests and where an invariant is proven on the lines right above.
- Comments explain why, not what. Delete a comment that only restates the code.
- No duplicated logic: if the same rule is written twice, it gets one home.
- A change contains only what its task needs. No drive-by refactors or reformatting of untouched code. Files here are
  CRLF or mixed: keep the line endings of a file as they are.
- Do not silence a lint with `#[allow(...)]` to get the gate green. If a lint is genuinely wrong for a spot, allow
  it on the narrowest item with a one-line reason.
