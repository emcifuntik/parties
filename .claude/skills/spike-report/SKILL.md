---
name: spike-report
description: Records the evidence from a feasibility spike, a measurement or a trial on a real machine as a report in docs/spikes/. Use after trying out a codec, a driver, an operating system interface or a library, after measuring a stream or the client, and whenever a claim about how a system behaves needs to be backed by what was actually observed.
argument-hint: <spike name>
---

# Spike report

Spike: $ARGUMENTS

Much of this project rests on how drivers, codecs and operating systems behave, which differs between machines and is
seldom written down. A spike report is how an assumption becomes a recorded fact, or a recorded blocker. Code may
depend on such a claim only once a report, or a document that says how it was seen, backs it.

## Write the report

1. Copy [template.md](template.md) to `docs/spikes/NNN-<slug>.md`. `NNN` is the next free three-digit number in
   that directory, starting at `001`.
2. Fill every section. Where there is nothing, write "none" or "not done" — an empty section reads as "forgot".
3. Record only what was observed. For each statement be clear which it is:
   - **observed** — you ran it and saw it; the command and output are in the report;
   - **reported** — a tool, a doc or a person says so; cite the source;
   - **assumed** — neither; say what would confirm it.
4. Exact versions for everything that took part: Rust toolchain, crates that matter, the version of the operating
   system, GPU and driver, the commit of Parties.
5. Commands verbatim, in the order they were run, including the ones that failed.
6. Pictures go in `docs/spikes/assets/NNN/` and are linked from the report. Never commit a picture of somebody's
   screen or camera, titles of windows, names of devices or machines, addresses or keys: the repository is public.
7. End with a verdict and what it changes: which section of the documents or open decision this settles, and what the
   next step is. If the result contradicts a document, say so explicitly and correct the document;
   if it contradicts a decision of the owner, ask them.

## Trials on a real machine

When the spike runs the client or touches a device, the report uses the checklist in the template.

- The owner's word comes first for anything that opens a window, records the screen, plays or records sound, or opens
  a camera.
- What the owner saw or heard and told is **reported**, not observed.
- Each item is pass, fail or not checked. "Not checked" is a valid entry; a guessed "pass" is not.
