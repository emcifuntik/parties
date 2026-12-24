//! The attachments a session fetches into memory to be shown in place
//! ([`crate::transfer::inline`]).
//!
//! The files themselves are in the cache of the engine; the session holds
//! what it was asked for and what is under way. A fetch is a step like
//! those of the transfers and runs among them, but it has no row: nobody
//! asked for a file, somebody looks at a message.
//!
//! A file the cache in memory does not hold is looked for on disk first
//! ([`crate::cache`]), when the engine keeps pictures there and the
//! server gave the session its cache key: one at a time, on the blocking
//! pool, with or without a connection, in the folder of this server and
//! with its keys. Only what the disk does not have is fetched, and what
//! was fetched is written to the disk.

use std::collections::VecDeque;

use parties_proto::bytes::Bytes;
use parties_proto::limits::MAX_FILE_STREAMS;
use tokio::time::Instant;

use super::task::SessionTask;
use super::transfers::WorkerOutput;
use super::wire::Live;
use crate::limits::{INLINE_RETRY_AFTER, MAX_ACTIVE_INLINE_FETCHES, MAX_WANTED_INLINE};
use crate::pictures::PictureHash;
use crate::state::Change;
use crate::transfer::TransferError;
use crate::transfer::worker::{self, StreamFailure, WantedInline};

/// The fetches into memory of a session.
pub(super) struct InlineJobs {
    /// What to look for on disk before the server is asked, in the order
    /// it was asked for. With `wanted`, at most [`MAX_WANTED_INLINE`].
    on_disk: VecDeque<WantedInline>,
    /// The file that is being looked for on disk.
    looking: Option<PictureHash>,
    /// What to fetch, in the order it was asked for: at most
    /// [`MAX_WANTED_INLINE`].
    wanted: VecDeque<WantedInline>,
    /// What is being fetched: at most [`MAX_ACTIVE_INLINE_FETCHES`].
    in_flight: Vec<PictureHash>,
}

impl InlineJobs {
    pub(super) const fn new() -> Self {
        Self {
            on_disk: VecDeque::new(),
            looking: None,
            wanted: VecDeque::new(),
            in_flight: Vec::new(),
        }
    }

    /// How many file streams the fetches use right now.
    pub(super) fn running(&self) -> usize {
        self.in_flight.len()
    }
}

/// The file streams a connection may have open at once.
pub(super) fn file_streams() -> usize {
    usize::try_from(MAX_FILE_STREAMS).unwrap_or(usize::MAX)
}

impl SessionTask {
    /// Someone asked for an attachment the cache does not hold.
    pub(super) fn inline_wanted(&mut self, wanted: WantedInline) {
        let Some(hash) = PictureHash::from_slice(&wanted.sha512) else {
            return;
        };
        let jobs = &mut self.inline;
        let known = jobs.in_flight.contains(&hash)
            || jobs.looking == Some(hash)
            || jobs
                .wanted
                .iter()
                .chain(&jobs.on_disk)
                .any(|queued| queued.sha512 == wanted.sha512)
            || self
                .shared
                .pictures
                .inline
                // Held, or known not to be had for now: a question that
                // was on its way while the fetch failed must not start
                // the fetch again.
                .with(|cache| cache.contains(&hash) || cache.is_missing(&hash, Instant::now()));
        if known || jobs.on_disk.len() + jobs.wanted.len() >= MAX_WANTED_INLINE {
            return;
        }
        // Sorted out by the next look: to the disk when the session has
        // the keys of its server's files, to the server otherwise.
        jobs.on_disk.push_back(wanted);
    }

    /// Looks for the next file on disk: one at a time, in the order they
    /// were asked for. It needs no connection, and it needs the keys:
    /// without them every file is fetched.
    pub(super) fn inline_look(&mut self) {
        let Some((disk, keys)) = self.kept() else {
            let waiting = core::mem::take(&mut self.inline.on_disk);
            self.inline.wanted.extend(waiting);
            return;
        };
        if self.inline.looking.is_some() {
            return;
        }
        let (wanted, hash) = loop {
            let Some(wanted) = self.inline.on_disk.pop_front() else {
                return;
            };
            if let Some(hash) = PictureHash::from_slice(&wanted.sha512) {
                break (wanted, hash);
            }
        };
        self.inline.looking = Some(hash);
        let now = self.shared.unix_seconds();
        self.transfers.workers.spawn(async move {
            let found = tokio::task::spawn_blocking(move || disk.get(&keys, &hash, now))
                .await
                // The runtime is ending: nothing was found.
                .ok()
                .flatten();
            WorkerOutput::KeptInline { wanted, found }
        });
    }

    /// The look at the disk ended. A file that was found, and is as long
    /// as its record says, is in the cache from now on; any other is
    /// fetched.
    pub(super) fn inline_looked(&mut self, wanted: WantedInline, found: Option<Bytes>) {
        let Some(hash) = PictureHash::from_slice(&wanted.sha512) else {
            return;
        };
        self.inline.looking = None;
        match found {
            // The bytes have the hash of the record: the cache checked.
            Some(bytes) if bytes.len() as u64 == wanted.size => {
                self.shared
                    .pictures
                    .inline
                    .with(|cache| cache.insert(hash, bytes));
                self.batch.push(Change::Inline(hash));
            }
            _ => self.inline.wanted.push_back(wanted),
        }
    }

    /// Starts the next fetches, as far as there is room: so many at once,
    /// and only on a file stream the uploads and downloads leave free.
    /// They were given theirs before this is called.
    pub(super) fn inline_pump(&mut self, live: &mut Live) {
        if live.connection.close_reason().is_some() {
            return;
        }
        while self.inline.in_flight.len() < MAX_ACTIVE_INLINE_FETCHES
            && self.transfers.streams_in_use() + self.inline.in_flight.len() < file_streams()
        {
            let Some(wanted) = self.inline.wanted.pop_front() else {
                return;
            };
            let Some(hash) = PictureHash::from_slice(&wanted.sha512) else {
                continue;
            };
            self.inline.in_flight.push(hash);
            let connection = live.connection.clone();
            self.transfers.workers.spawn(async move {
                let result = worker::fetch_inline(connection, wanted).await;
                WorkerOutput::Inline { wanted, result }
            });
        }
    }

    /// A fetch ended. A file that arrived whole and with its hash is kept;
    /// one the connection was lost under is fetched again on the next;
    /// anything else is not asked for again for a while.
    pub(super) fn inline_fetched(
        &mut self,
        wanted: WantedInline,
        result: Result<Bytes, StreamFailure>,
    ) {
        let Some(hash) = PictureHash::from_slice(&wanted.sha512) else {
            return;
        };
        self.inline.in_flight.retain(|held| *held != hash);
        match result {
            Ok(bytes) => {
                // Whole and with its hash: it goes to the disk as well.
                self.keep_on_disk(vec![(hash, bytes.clone())]);
                self.shared
                    .pictures
                    .inline
                    .with(|cache| cache.insert(hash, bytes));
            }
            Err(StreamFailure::Lost) => {
                // Nothing is known about the file: it keeps its place.
                self.inline.wanted.push_front(wanted);
                return;
            }
            Err(StreamFailure::Failed(error)) => {
                if matches!(
                    error,
                    TransferError::Malformed | TransferError::Overrun | TransferError::HashMismatch
                ) {
                    self.chat.diagnostics.transfers_refused += 1;
                }
                let retry_at = Instant::now() + INLINE_RETRY_AFTER;
                self.shared
                    .pictures
                    .inline
                    .with(|cache| cache.set_missing(hash, retry_at));
            }
        }
        self.batch.push(Change::Inline(hash));
    }
}
