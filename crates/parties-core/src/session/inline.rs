//! The attachments a session fetches into memory to be shown in place
//! ([`crate::transfer::inline`]).
//!
//! The files themselves are in the cache of the engine; the session holds
//! what it was asked for and what is under way. A fetch is a step like
//! those of the transfers and runs among them, but it has no row: nobody
//! asked for a file, somebody looks at a message.

use std::collections::VecDeque;

use parties_proto::bytes::Bytes;
use parties_proto::limits::MAX_FILE_STREAMS;
use tokio::time::Instant;

use super::task::{Live, SessionTask};
use super::transfers::WorkerOutput;
use crate::limits::{INLINE_RETRY_AFTER, MAX_ACTIVE_INLINE_FETCHES, MAX_WANTED_INLINE};
use crate::pictures::PictureHash;
use crate::state::Change;
use crate::transfer::TransferError;
use crate::transfer::worker::{self, StreamFailure, WantedInline};

/// The fetches into memory of a session.
pub(super) struct InlineJobs {
    /// What to fetch, in the order it was asked for: at most
    /// [`MAX_WANTED_INLINE`].
    wanted: VecDeque<WantedInline>,
    /// What is being fetched: at most [`MAX_ACTIVE_INLINE_FETCHES`].
    in_flight: Vec<PictureHash>,
}

impl InlineJobs {
    pub(super) const fn new() -> Self {
        Self {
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
            || jobs
                .wanted
                .iter()
                .any(|queued| queued.sha512 == wanted.sha512)
            || self
                .shared
                .pictures
                .inline
                // Held, or known not to be had for now: a question that
                // was on its way while the fetch failed must not start
                // the fetch again.
                .with(|cache| cache.contains(&hash) || cache.is_missing(&hash, Instant::now()));
        if !known && jobs.wanted.len() < MAX_WANTED_INLINE {
            jobs.wanted.push_back(wanted);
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
            Ok(bytes) => self
                .shared
                .pictures
                .inline
                .with(|cache| cache.insert(hash, bytes)),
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
