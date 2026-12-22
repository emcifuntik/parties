---
paths:
  - "crates/parties-audio/**"
  - "crates/parties-video/**"
  - "crates/parties-encdec/**"
  - "crates/parties-amf/**"
  - "crates/parties-nvcodec/**"
  - "apps/parties-desktop/src/os/**"
---

# Sound, video and the operating systems

Document 08 (media in the client engine, platform services) and `docs/video-pipeline.md` (how 1.x did it).

## What is known

- What a driver, a codec or a system does is a hypothesis until it was seen. Structures and numbers taken from memory
  or from another project are checked against the vendor's header or a machine, and the evidence goes into a
  `spike-report` before other code rests on it.
- Name the machine: a result on one GPU, driver or version of a system says nothing about the next.

## Code

- `unsafe` stays behind a safe API; every block states the invariant it relies on. No lint table looser than the
  crate has.
- A device, a driver or a permission may be missing or go away at any moment. That is a typed error and a way on
  (another encoder, no sound), not a panic.
- The threads of sound do not allocate, lock, log or wait.
- Pictures stay on the GPU from capture to encoder and from decoder to window. A path through memory is named as one.
- A share or a microphone is only on when the user turned it on, and the user can see that it is.

## Trials

- Tests that need a screen, a camera, a microphone or a GPU are `#[ignore]`d with the reason, and run only with the
  owner's word where they touch their devices or screen.
- Titles of windows, names of devices and pictures of a screen are the owner's: print counts.
- Measure in a run of about a minute, with the numbers and the way to repeat it in the report.
