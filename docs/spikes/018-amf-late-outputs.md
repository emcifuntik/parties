# Spike 018: AMF gives finished frames without being given another

**Date:** 2026-12-25  
**Question:** does the hardware encoder of an AMD graphics unit give the frames that are inside it when it is only asked
(`QueryOutput`), with no further frame going in?  
**Verdict:** confirmed on one graphics unit, run once — four frames that were inside came out in order, one for each query. The
card was free: how it behaves while something else holds it was not tried.

## Setup

| Component | Version / build |
|---|---|
| Commit of Parties | `0f9094e4` with the change on top that became `e70640b9` |
| Rust toolchain | rustc 1.97.1, test profile (not optimised) |
| Key crates | `parties-amf` of this repository |
| Operating system | Windows 11 Pro, build 26300 |
| GPU, driver | AMD Radeon(TM) Graphics, the unit inside the processor; driver 32.0.21042.62 (Adrenalin 2026.04.17). Read from the system the same day, after the trial. The version AMF gives itself was not recorded |
| Devices (kind, not name) | none |

## What was done

H.264, 1280 x 720, 60 frames a second, 4 Mbit/s, low latency, grey pictures in system memory, a Direct3D 11 device AMF makes
itself. The wait of a query (`query_timeout_ms`) is a frame interval, 17 ms.

First try: `Encoder::encode` with a wait of 0, then `Encoder::poll`. It said nothing about the question, because the card was free
and every frame came out in the call that gave it:

```text
4 came with a frame, 0 are inside
nothing to ask for
```

Second try, the one in the repository: four frames are given to the component itself (`SubmitInput`) without a query in between,
then it is asked until four have come, and once more:

```powershell
cargo test -p parties-amf --test late_outputs -- --ignored --nocapture
```

```text
Ok after 146.4µs
Ok after 1.4156ms
Ok after 1.4364ms
Ok after 1.4628ms
nothing inside: Repeat after 22.8321ms
test frames_inside_come_out_when_asked_without_another_frame ... ok
```

## Findings

1. **Observed:** the frames inside came out by asking alone, in the order they went in.
2. **Observed:** a query with nothing inside answered `AMF_REPEAT` after its wait, and later than it was set to.
3. **Assumed:** frames that wait for a busy card come out in the same way once it is free. A run of this test while something
   else loads the card would confirm it.
4. **Assumed:** other AMD graphics units and drivers do the same. The test run there would confirm it.

## Measurements

| What | Value | How often measured, how to repeat |
|---|---|---|
| The first query, four frames inside | 0.15 ms | once, the command above |
| Each of the three after it | 1.42 to 1.46 ms | once |
| A query with nothing inside, set to wait 17 ms | 22.8 ms | once |

## Trial on a real machine

| Check | Result | Notes |
|---|---|---|
| Frames inside come out without another one | pass | run once |
| The same on a busy card | not checked | |
| The same through `AmfEncoder` of `parties-encdec` (`ask_finished`) | not checked | tests with made-up encoders only |
| H.265 and AV1 | not checked | |

Pictures: none.

## Issues observed

The computer switched off without a warning some minutes after this trial, when other tests with the same encoder were due. Whether
they had begun is not known, and neither is the cause. Until it is, the test is not to be repeated on that machine.

## What this settles

- Section of the documents or open decision affected: [08](../architecture/08-client-design.md) section 5.1, "After a hitch the
  share catches up": the encode thread asks AMF for what is inside while the source gives no frame.
- Does the result contradict a document? no
- Next step: the test on a busy card and on another AMD graphics unit, with the owner's word.
