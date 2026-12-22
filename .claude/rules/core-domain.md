---
paths:
  - "crates/parties-proto/**"
  - "crates/parties-perm/**"
  - "crates/parties-identity/**"
  - "crates/parties-media/**"
  - "crates/parties-transport/**"
  - "crates/parties-core/**"
  - "crates/parties-server/**"
  - "crates/parties-store/**"
  - "crates/parties-update/**"
---

# Protocol, server and client engine

Documents 02 to 07 and 09. These crates must work headless: in a test, in a bot, behind `partiesctl`.

## Dependencies

- No dependency on lurq, a window or a GPU. `parties-proto` depends on none of the others; the rest point inward to
  it.
- The client never writes a rule of the server a second time: permissions, limits and wire checks come from the
  shared crates.

## State

- Every state has one owner, a task; others send it commands and read snapshots or events. No shared state behind
  ad-hoc mutexes.
- The media path never waits on the control path, on a database or on a lock an administrator's action can hold.
- State machines take the time and the events as arguments, so that they are tested without devices or sockets.
- A change of several rows is one transaction: all of it or none.

## Input that is not trusted

- Whatever a peer, a file, a link or the clipboard gives is checked where it enters and returns a typed error. No
  panic, no allocation whose size the sender chooses.
- Every queue, buffer and count has a named bound, and a word on what happens when it is reached.
- A new parser gets a harness in `parties-fuzz` and a row in document 11, section 2.1.
- Nothing personal in a log: no names, texts, addresses, keys or titles of windows.

## The wire

- A number of a field in the `.proto` files is never used again. A change of the format is written down in
  document 03.
- The server decides; the client shows what it may expect. A permission is checked on the server for every request.

## Tests expected here

Unit tests for rules and state machines; property tests for permissions, parsers and sequence arithmetic; a real
server in the process for what two sides do together, no stand-in for it.
