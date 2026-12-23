//! Splitting a state snapshot into `Ready` frames
//! (`docs/architecture/03-protocol-v2.md` section 5.3).
//!
//! A snapshot that does not fit one control frame is sent as several
//! `Ready` frames in a row. Every frame but the last has `more` set, the
//! repeated fields are spread over the frames in the order they hold, and
//! every other field is sent in the first frame only.
//! [`parties_proto::snapshot::ReadyAssembler`] puts the frames back
//! together on the client; splitting and assembling a snapshot gives the
//! snapshot back.
//!
//! The server makes a snapshot when it admits a session, and a snapshot
//! that cannot be sent must be noticed there, before the client is told it
//! was accepted. [`ReadyFrames::split`] is therefore the only way to make a
//! [`ReadyFrames`], and a value of that type is always within the limits a
//! client enforces.
//!
//! The splitter lives in `parties-proto`, next to the assembler it has to
//! agree with, so that a field added to `Ready` is spread and counted in one
//! place. This module names it for the code that sends it.

pub use parties_proto::snapshot::{ReadyFrames, SnapshotSplitError};
