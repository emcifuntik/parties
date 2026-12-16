//! The transfers of a session: what connects the rows of
//! [`crate::transfer`] to the tasks that move the bytes.
//!
//! The session task owns every transfer: its row, the steps of its state
//! machine, and the task that carries out the step that is under way. A
//! step reports through a counter (how far it is) and through its result;
//! the session task samples the first at a bounded rate and takes the
//! second when the step ends. A step never touches the state.
//!
//! Each step carries the number of its attempt. A step that was overtaken
//! (the connection it ran on is gone and the transfer goes on with the
//! next) reports late, and its report is recognised by its number and
//! dropped.

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use parties_proto::bytes::Bytes;
use parties_proto::limits::{CONTENT_HASH_LEN, MAX_ATTACHMENTS_PER_MESSAGE, UPLOAD_TOKEN_LEN};
use parties_proto::text;
use parties_proto::v2::{self, Response, client_frame::Body, response::Payload};
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinSet;

use super::inline::file_streams;
use super::task::{Answer, Live, SessionTask};
use crate::error::RequestError;
use crate::limits::{
    MAX_ACTIVE_DOWNLOADS, MAX_ACTIVE_UPLOADS, MAX_FINISHED_DOWNLOADS, MAX_QUEUED_DOWNLOADS,
    MAX_UPLOADS,
};
use crate::pictures::{PictureError, PictureHash};
use crate::state::{Change, Row};
use crate::transfer::worker::{self, Hashed, StreamFailure, Token, Wanted, WantedInline};
use crate::transfer::{
    DownloadMachine, NewUpload, Transfer, TransferError, TransferId, TransferKind, TransferStatus,
    UploadMachine, UploadSource, UploadStep,
};

/// Where the answer to a command of the transfers goes.
pub(crate) type TransferReply = oneshot::Sender<Result<TransferId, TransferError>>;

/// What a caller asks of the transfers of a session.
pub(crate) enum TransferCommand {
    /// Add a file to the draft of an open chat.
    Upload {
        channel_id: u64,
        upload: NewUpload,
        reply: TransferReply,
    },
    /// Fetch an attachment to a path.
    Download {
        attachment: v2::Attachment,
        path: PathBuf,
        reply: TransferReply,
    },
    /// Cancel a transfer that runs, or remove the row of one that ended.
    Cancel {
        id: TransferId,
        reply: oneshot::Sender<bool>,
    },
}

/// What a step of a transfer reports when it ends.
pub(super) enum WorkerOutput {
    /// The source of an upload was read.
    Hashed {
        id: TransferId,
        attempt: u64,
        result: Result<Hashed, TransferError>,
    },
    /// An upload stream ended.
    Uploaded {
        id: TransferId,
        attempt: u64,
        result: Result<v2::Attachment, StreamFailure>,
    },
    /// A download ended.
    Downloaded {
        id: TransferId,
        attempt: u64,
        result: Result<(), StreamFailure>,
    },
    /// A step that was cancelled has stopped and cleaned up.
    Cancelled { id: TransferId },
    /// A fetch of an attachment into memory ended.
    Inline {
        wanted: WantedInline,
        result: Result<Bytes, StreamFailure>,
    },
    /// The user's profile picture was sent, or not.
    Picture {
        reply: Option<oneshot::Sender<Result<(), PictureError>>>,
        result: Result<(), PictureError>,
    },
    /// A look at the disk for profile pictures ended: what it found, by
    /// hash.
    KeptPictures { found: Vec<(PictureHash, Bytes)> },
    /// A look at the disk for an attachment that is shown in place ended.
    KeptInline {
        wanted: WantedInline,
        found: Option<Bytes>,
    },
    /// A helper that has nothing to report.
    Quiet,
}

struct Upload {
    channel_id: u64,
    machine: UploadMachine,
    source: UploadSource,
    media_type: String,
    width: u32,
    height: u32,
    hashed: Option<Hashed>,
    token: Option<Token>,
    /// Ends the reading of the file early.
    stop_reading: Arc<AtomicBool>,
}

struct Download {
    machine: DownloadMachine,
    wanted: Wanted,
    /// The order in which downloads ended, to drop the oldest row.
    ended: u64,
}

enum Kind {
    Upload(Upload),
    Download(Download),
}

struct Entry {
    kind: Kind,
    name: String,
    size: u64,
    /// How many bytes the step under way has moved.
    progress: Arc<AtomicU64>,
    /// The number of the step under way.
    attempt: u64,
    /// Stops the step under way.
    cancel: Arc<Notify>,
    /// The transfer was cancelled while a step ran: the row goes when the
    /// step has stopped.
    removing: bool,
    error: Option<TransferError>,
    attachment: Option<v2::Attachment>,
}

impl Entry {
    fn is_running(&self) -> bool {
        match &self.kind {
            Kind::Upload(upload) => upload.machine.is_running(),
            Kind::Download(download) => download.machine == DownloadMachine::Running,
        }
    }

    fn is_over(&self) -> bool {
        match &self.kind {
            Kind::Upload(upload) => upload.machine.is_over(),
            Kind::Download(download) => {
                matches!(
                    download.machine,
                    DownloadMachine::Done | DownloadMachine::Failed
                )
            }
        }
    }

    /// The row as it is published.
    fn row(&self, id: TransferId, connected: bool, shown: u64) -> Transfer {
        let (kind, status) = match &self.kind {
            Kind::Upload(upload) => (
                TransferKind::Upload {
                    channel_id: upload.channel_id,
                },
                upload.machine.status(connected),
            ),
            Kind::Download(download) => (
                TransferKind::Download {
                    attachment_id: download.wanted.attachment_id,
                },
                download.machine.status(connected),
            ),
        };
        let status = status.unwrap_or_else(|| {
            TransferStatus::Failed(self.error.clone().unwrap_or(TransferError::Disconnected))
        });
        let transferred = match status {
            TransferStatus::Done => self.size,
            TransferStatus::Active => self.progress.load(Ordering::Relaxed).min(self.size),
            // What a row showed stays while nothing moves.
            _ => shown,
        };
        Transfer {
            id,
            kind,
            name: self.name.clone(),
            size: self.size,
            transferred,
            status,
            attachment: self.attachment.clone(),
        }
    }
}

/// The transfers of a session.
pub(super) struct Transfers {
    rows: BTreeMap<TransferId, Entry>,
    next_id: u64,
    /// The steps under way, and the helpers.
    pub(super) workers: JoinSet<WorkerOutput>,
    /// Whether the session is connected.
    connected: bool,
    /// Tokens of uploads that were cancelled while no stream carried
    /// them: the server is told on the next occasion. At most
    /// [`MAX_UPLOADS`]; a token beyond that runs out by itself.
    orphans: Vec<Token>,
    ended: u64,
}

impl Transfers {
    pub(super) fn new() -> Self {
        Self {
            rows: BTreeMap::new(),
            next_id: 0,
            workers: JoinSet::new(),
            connected: true,
            orphans: Vec::new(),
            ended: 0,
        }
    }

    /// Whether bytes are moving: the rows are sampled while they do.
    pub(super) fn moving(&self) -> bool {
        self.rows.values().any(|entry| match &entry.kind {
            Kind::Upload(upload) => upload.machine.status(true) == Some(TransferStatus::Active),
            Kind::Download(download) => download.machine == DownloadMachine::Running,
        })
    }

    /// How many file streams the uploads and downloads may be using: the
    /// steps under way, of which reading a file for its hash needs none
    /// and is counted all the same.
    pub(super) fn streams_in_use(&self) -> usize {
        let (uploads, downloads) = self.running();
        uploads + downloads
    }

    fn running(&self) -> (usize, usize) {
        let mut uploads = 0;
        let mut downloads = 0;
        for entry in self.rows.values().filter(|entry| entry.is_running()) {
            match entry.kind {
                Kind::Upload(_) => uploads += 1,
                Kind::Download(_) => downloads += 1,
            }
        }
        (uploads, downloads)
    }
}

/// A megabyte count of the limits as bytes.
const fn mib(mib: u32) -> u64 {
    (mib as u64) * 1024 * 1024
}

/// What the pump starts for one transfer.
enum Start {
    Hash {
        source: UploadSource,
        stop: Arc<AtomicBool>,
    },
    Announce {
        request: v2::BeginUpload,
    },
    Stream {
        source: UploadSource,
        token: Token,
        resume: bool,
        hashed: Hashed,
    },
    Download {
        wanted: Wanted,
    },
    Fail(TransferError),
}

impl SessionTask {
    // -----------------------------------------------------------------
    // Rows
    // -----------------------------------------------------------------

    /// Brings the published row of a transfer in line with its entry.
    fn transfer_row(&mut self, id: TransferId) {
        let Some(entry) = self.transfers.rows.get(&id) else {
            return;
        };
        let shown = self
            .state
            .transfers
            .get(id)
            .map_or(0, |row| row.transferred);
        let row = entry.row(id, self.transfers.connected, shown);
        if let Ok(Some(row)) = self.state.transfers.upsert(id, row) {
            self.batch.push(Change::Transfer(Row::Upserted(id, row)));
        }
    }

    /// Takes a transfer out: its entry and its row.
    fn transfer_drop(&mut self, id: TransferId) {
        let Some(entry) = self.transfers.rows.remove(&id) else {
            return;
        };
        if self.state.transfers.remove(id) {
            self.batch.push(Change::Transfer(Row::Removed(id)));
        }
        if let Kind::Upload(upload) = entry.kind {
            self.chat_upload_gone(upload.channel_id, id);
        }
    }

    /// An upload became an attachment of a message that was sent: its row
    /// goes, and there is nothing to cancel.
    pub(super) fn transfer_forget(&mut self, id: TransferId) {
        self.transfer_drop(id);
    }

    /// Cancels a transfer and removes its row. A step that is under way
    /// is stopped first, and the row goes once it has cleaned up: the
    /// stream of an upload is reset with `CANCELLED`, the partial file of
    /// a download is deleted. Returns whether there was such a transfer.
    pub(super) fn transfer_remove(&mut self, id: TransferId) -> bool {
        let Some(entry) = self.transfers.rows.get_mut(&id) else {
            return false;
        };
        if entry.removing {
            return true;
        }
        if entry.is_running() {
            entry.removing = true;
            entry.cancel.notify_one();
            if let Kind::Upload(upload) = &entry.kind {
                upload.stop_reading.store(true, Ordering::Relaxed);
                // An announcement has no step that could report back.
                if upload.machine.status(true) == Some(TransferStatus::Preparing)
                    && upload.hashed.is_some()
                {
                    self.transfer_drop(id);
                }
            }
            return true;
        }
        match &entry.kind {
            // The server holds a token no stream carries: it is told.
            Kind::Upload(upload) => {
                if let Some(token) = upload.token.filter(|_| upload.machine.holds_token())
                    && self.transfers.orphans.len() < MAX_UPLOADS
                {
                    self.transfers.orphans.push(token);
                }
            }
            // A download that waits may have left a partial file.
            Kind::Download(download) if download.machine == DownloadMachine::Queued => {
                let part = worker::part_path(&download.wanted.path);
                self.transfers.workers.spawn(async move {
                    let _ = tokio::fs::remove_file(part).await;
                    WorkerOutput::Quiet
                });
            }
            Kind::Download(_) => {}
        }
        self.transfer_drop(id);
        true
    }

    /// A transfer ended without its file.
    fn transfer_fail(&mut self, id: TransferId, error: TransferError) {
        let Some(entry) = self.transfers.rows.get_mut(&id) else {
            return;
        };
        if matches!(
            error,
            TransferError::Malformed | TransferError::Overrun | TransferError::HashMismatch
        ) {
            self.chat.diagnostics.transfers_refused += 1;
        }
        entry.error = Some(error);
        match &mut entry.kind {
            Kind::Upload(upload) => upload.machine.failed(),
            Kind::Download(download) => download.machine = DownloadMachine::Failed,
        }
        self.transfer_ended(id);
    }

    /// A transfer is over: its row says so, and of the downloads that
    /// ended only the newest keep theirs.
    fn transfer_ended(&mut self, id: TransferId) {
        self.transfers.ended += 1;
        let ended = self.transfers.ended;
        if let Some(Entry {
            kind: Kind::Download(download),
            ..
        }) = self.transfers.rows.get_mut(&id)
        {
            download.ended = ended;
        }
        self.transfer_row(id);
        self.transfers_trim();
    }

    /// Drops the rows of the downloads that ended longest ago, beyond the
    /// number that is kept.
    fn transfers_trim(&mut self) {
        loop {
            let ended: Vec<(u64, TransferId)> = self
                .transfers
                .rows
                .iter()
                .filter_map(|(id, entry)| match &entry.kind {
                    Kind::Download(download) if entry.is_over() => Some((download.ended, *id)),
                    _ => None,
                })
                .collect();
            if ended.len() <= MAX_FINISHED_DOWNLOADS {
                return;
            }
            match ended.iter().min() {
                Some((_, oldest)) => self.transfer_drop(*oldest),
                None => return,
            }
        }
    }

    // -----------------------------------------------------------------
    // Commands
    // -----------------------------------------------------------------

    /// Carries out a command of the transfers.
    pub(super) fn transfer_command(&mut self, command: TransferCommand) {
        match command {
            TransferCommand::Upload {
                channel_id,
                upload,
                reply,
            } => {
                let added = self.upload_add(channel_id, upload);
                // The row is published before the caller hears of it.
                self.publish();
                let _ = reply.send(added);
            }
            TransferCommand::Download {
                attachment,
                path,
                reply,
            } => {
                let added = self.download_add(&attachment, path);
                self.publish();
                let _ = reply.send(added);
            }
            TransferCommand::Cancel { id, reply } => {
                let removed = self.transfer_remove(id);
                self.publish();
                let _ = reply.send(removed);
            }
        }
    }

    fn transfer_add(&mut self, kind: Kind, name: String, size: u64) -> TransferId {
        self.transfers.next_id += 1;
        let id = TransferId(self.transfers.next_id);
        self.transfers.rows.insert(
            id,
            Entry {
                kind,
                name,
                size,
                progress: Arc::default(),
                attempt: 0,
                cancel: Arc::new(Notify::new()),
                removing: false,
                error: None,
                attachment: None,
            },
        );
        self.transfer_row(id);
        id
    }

    fn upload_add(
        &mut self,
        channel_id: u64,
        upload: NewUpload,
    ) -> Result<TransferId, TransferError> {
        let Some(in_draft) = self.chat.draft_len(channel_id) else {
            return Err(TransferError::NotOpen);
        };
        let unsent = self
            .transfers
            .rows
            .iter()
            .filter(|(id, entry)| {
                matches!(entry.kind, Kind::Upload(_)) && self.chat.holds_upload(**id)
            })
            .count();
        if in_draft >= MAX_ATTACHMENTS_PER_MESSAGE || unsent >= MAX_UPLOADS {
            return Err(TransferError::TooMany);
        }
        let name = text::file_name(&upload.name)
            .map_err(TransferError::Name)?
            .into_owned();
        if !upload.media_type.is_empty() {
            text::media_type(&upload.media_type).map_err(TransferError::MediaType)?;
        }
        let kind = Kind::Upload(Upload {
            channel_id,
            machine: UploadMachine::new(),
            source: upload.source,
            media_type: upload.media_type,
            width: upload.width,
            height: upload.height,
            hashed: None,
            token: None,
            stop_reading: Arc::default(),
        });
        let id = self.transfer_add(kind, name, 0);
        self.chat_upload_added(channel_id, id);
        Ok(id)
    }

    fn download_add(
        &mut self,
        attachment: &v2::Attachment,
        path: PathBuf,
    ) -> Result<TransferId, TransferError> {
        let Ok(sha512) = <[u8; CONTENT_HASH_LEN]>::try_from(attachment.sha512.as_ref()) else {
            return Err(TransferError::BadAttachment);
        };
        if attachment.id == 0 {
            return Err(TransferError::BadAttachment);
        }
        let waiting = self
            .transfers
            .rows
            .values()
            .filter(|entry| matches!(entry.kind, Kind::Download(_)) && !entry.is_over())
            .count();
        if waiting >= MAX_ACTIVE_DOWNLOADS + MAX_QUEUED_DOWNLOADS {
            return Err(TransferError::TooMany);
        }
        // Two downloads into one file would write over each other.
        let taken = self.transfers.rows.values().any(|entry| match &entry.kind {
            Kind::Download(download) => !entry.is_over() && download.wanted.path == path,
            Kind::Upload(_) => false,
        });
        if taken {
            return Err(TransferError::PathInUse);
        }
        let kind = Kind::Download(Download {
            machine: DownloadMachine::Queued,
            wanted: Wanted {
                attachment_id: attachment.id,
                size: attachment.size,
                sha512,
                path,
            },
            ended: 0,
        });
        // The name is shown and nothing else.
        Ok(self.transfer_add(kind, attachment.name.clone(), attachment.size))
    }

    // -----------------------------------------------------------------
    // Steps
    // -----------------------------------------------------------------

    /// Starts every step that can start now: reading a file needs no
    /// connection, everything else does, and only so many transfers run
    /// at once.
    pub(super) fn transfers_pump(&mut self, mut live: Option<&mut Live>) {
        // A connection that is closed and not yet seen to be takes no new
        // stream: a step that just lost it would start over at once.
        let connected = live
            .as_deref()
            .is_some_and(|live| live.connection.close_reason().is_none());
        let turned = self.transfers.connected != connected;
        self.transfers.connected = connected;
        if !connected {
            live = None;
        }
        if let Some(live) = live.as_deref_mut() {
            for token in core::mem::take(&mut self.transfers.orphans) {
                let connection = live.connection.clone();
                self.transfers.workers.spawn(async move {
                    worker::cancel_upload(connection, token).await;
                    WorkerOutput::Quiet
                });
            }
        }
        let ids: Vec<TransferId> = self.transfers.rows.keys().copied().collect();
        for id in ids {
            let (uploads, downloads) = self.transfers.running();
            // A fetch into memory holds a file stream too: the connection
            // has four for all of them, and the server resets a fifth.
            let stream_free = uploads + downloads + self.inline.running() < file_streams();
            let limit = self.upload_limit(id);
            let Some(entry) = self.transfers.rows.get_mut(&id) else {
                continue;
            };
            if entry.removing {
                continue;
            }
            let start = match &mut entry.kind {
                Kind::Upload(upload) => {
                    let step = upload
                        .machine
                        .step(connected, uploads < MAX_ACTIVE_UPLOADS && stream_free);
                    let start = match (step, upload.hashed, upload.token) {
                        (UploadStep::Hash, _, _) => Some(Start::Hash {
                            source: upload.source.clone(),
                            stop: Arc::clone(&upload.stop_reading),
                        }),
                        (UploadStep::Announce, Some(hashed), _) => match limit {
                            Some(max) if hashed.size > max => {
                                Some(Start::Fail(TransferError::TooLarge {
                                    size: hashed.size,
                                    max,
                                }))
                            }
                            _ => Some(Start::Announce {
                                request: v2::BeginUpload {
                                    channel_id: upload.channel_id,
                                    name: entry.name.clone(),
                                    size: hashed.size,
                                    media_type: upload.media_type.clone(),
                                    sha512: Bytes::copy_from_slice(&hashed.sha512),
                                    width: upload.width,
                                    height: upload.height,
                                },
                            }),
                        },
                        (UploadStep::Stream { resume }, Some(hashed), Some(token)) => {
                            Some(Start::Stream {
                                source: upload.source.clone(),
                                token,
                                resume,
                                hashed,
                            })
                        }
                        _ => None,
                    };
                    if start
                        .as_ref()
                        .is_some_and(|start| !matches!(start, Start::Fail(_)))
                    {
                        upload.machine.begun(step);
                    }
                    start
                }
                Kind::Download(download) => download
                    .machine
                    .starts(connected, downloads < MAX_ACTIVE_DOWNLOADS && stream_free)
                    .then(|| {
                        download.machine = DownloadMachine::Running;
                        Start::Download {
                            wanted: download.wanted.clone(),
                        }
                    }),
            };
            let Some(start) = start else {
                // Nothing to start. What a row says only changes with the
                // connection: "queued" is "waiting" without one.
                if turned {
                    self.transfer_row(id);
                }
                continue;
            };
            entry.attempt += 1;
            let attempt = entry.attempt;
            let cancel = Arc::clone(&entry.cancel);
            let progress = Arc::clone(&entry.progress);
            match (start, live.as_deref_mut()) {
                (Start::Fail(error), _) => self.transfer_fail(id, error),
                (Start::Hash { source, stop }, _) => {
                    self.transfers.workers.spawn(async move {
                        tokio::select! {
                            result = worker::hash_source(source, Arc::clone(&stop)) => {
                                WorkerOutput::Hashed { id, attempt, result }
                            }
                            () = cancel.notified() => {
                                stop.store(true, Ordering::Relaxed);
                                WorkerOutput::Cancelled { id }
                            }
                        }
                    });
                }
                (Start::Announce { request }, Some(live)) => {
                    self.send(
                        live,
                        Body::BeginUpload(request),
                        String::new(),
                        Answer::UploadBegin { id, attempt },
                    );
                }
                (
                    Start::Stream {
                        source,
                        token,
                        resume,
                        hashed,
                    },
                    Some(live),
                ) => {
                    let connection = live.connection.clone();
                    self.transfers.workers.spawn(async move {
                        let sending =
                            worker::upload(connection, source, token, resume, hashed, progress);
                        tokio::select! {
                            result = sending => WorkerOutput::Uploaded { id, attempt, result },
                            // Dropping the step resets its stream with
                            // `CANCELLED`: the server drops the upload.
                            () = cancel.notified() => WorkerOutput::Cancelled { id },
                        }
                    });
                }
                (Start::Download { wanted }, Some(live)) => {
                    let connection = live.connection.clone();
                    let part = worker::part_path(&wanted.path);
                    self.transfers.workers.spawn(async move {
                        let fetching = worker::download(connection, wanted, progress);
                        tokio::select! {
                            result = fetching => WorkerOutput::Downloaded { id, attempt, result },
                            () = cancel.notified() => {
                                let _ = tokio::fs::remove_file(part).await;
                                WorkerOutput::Cancelled { id }
                            }
                        }
                    });
                }
                // The machines name these steps only while connected.
                (Start::Announce { .. } | Start::Stream { .. } | Start::Download { .. }, None) => {}
            }
            self.transfer_row(id);
        }
    }

    /// The most the member may upload in the channel of an upload, in
    /// bytes, when the mirror knows a limit.
    fn upload_limit(&self, id: TransferId) -> Option<u64> {
        let Kind::Upload(upload) = &self.transfers.rows.get(&id)?.kind else {
            return None;
        };
        let limits = self
            .state
            .preview_limits(&self.state.me, Some(upload.channel_id))?;
        // 0 is what a server that sent no limits reads as: not a limit
        // the client can hold a file against. The server decides.
        (limits.max_upload_size != 0).then(|| mib(limits.max_upload_size))
    }

    /// A step ended.
    pub(super) fn transfer_output(&mut self, output: WorkerOutput) {
        match output {
            WorkerOutput::Quiet => {}
            WorkerOutput::Picture { reply, result } => self.picture_sent(reply, result),
            WorkerOutput::Inline { wanted, result } => self.inline_fetched(wanted, result),
            WorkerOutput::KeptPictures { found } => self.pictures_looked(found),
            WorkerOutput::KeptInline { wanted, found } => self.inline_looked(wanted, found),
            WorkerOutput::Cancelled { id } => {
                if self
                    .transfers
                    .rows
                    .get(&id)
                    .is_some_and(|entry| entry.removing)
                {
                    self.transfer_drop(id);
                }
            }
            WorkerOutput::Hashed {
                id,
                attempt,
                result,
            } => {
                let Some(entry) = self.transfer_current(id, attempt) else {
                    return;
                };
                match result {
                    Ok(hashed) => {
                        entry.size = hashed.size;
                        if let Kind::Upload(upload) = &mut entry.kind {
                            upload.hashed = Some(hashed);
                            upload.machine.hashed();
                        }
                        self.transfer_row(id);
                    }
                    Err(error) => self.transfer_fail(id, error),
                }
            }
            WorkerOutput::Uploaded {
                id,
                attempt,
                result,
            } => {
                let Some(entry) = self.transfer_current(id, attempt) else {
                    return;
                };
                let Kind::Upload(upload) = &mut entry.kind else {
                    return;
                };
                match result {
                    Ok(attachment) => {
                        // The attachment is the file that was sent.
                        let same = upload.hashed.is_some_and(|hashed| {
                            attachment.id != 0
                                && attachment.size == hashed.size
                                && attachment.sha512.as_ref() == hashed.sha512.as_slice()
                        });
                        if same {
                            upload.machine.completed();
                            entry.attachment = Some(attachment);
                            self.transfer_row(id);
                        } else {
                            self.transfer_fail(id, TransferError::Malformed);
                        }
                    }
                    Err(StreamFailure::Lost) => {
                        upload.machine.disconnected();
                        self.transfer_row(id);
                    }
                    Err(StreamFailure::Failed(error)) => self.transfer_fail(id, error),
                }
            }
            WorkerOutput::Downloaded {
                id,
                attempt,
                result,
            } => {
                let Some(entry) = self.transfer_current(id, attempt) else {
                    return;
                };
                let Kind::Download(download) = &mut entry.kind else {
                    return;
                };
                match result {
                    Ok(()) => {
                        download.machine = DownloadMachine::Done;
                        self.transfer_ended(id);
                    }
                    Err(StreamFailure::Lost) => {
                        download.machine.disconnected();
                        self.transfer_row(id);
                    }
                    Err(StreamFailure::Failed(error)) => self.transfer_fail(id, error),
                }
            }
        }
    }

    /// The entry a report is about, when the report is of the step that
    /// is under way. A transfer that was cancelled meanwhile goes now.
    fn transfer_current(&mut self, id: TransferId, attempt: u64) -> Option<&mut Entry> {
        let entry = self.transfers.rows.get(&id)?;
        if entry.attempt != attempt {
            return None;
        }
        if entry.removing {
            self.transfer_drop(id);
            return None;
        }
        self.transfers.rows.get_mut(&id)
    }

    /// The server answered `BeginUpload`.
    pub(super) fn upload_announced(
        &mut self,
        id: TransferId,
        attempt: u64,
        result: Result<Response, RequestError>,
    ) {
        let token = match result {
            Ok(Response {
                payload: Some(Payload::BeginUpload(announced)),
                ..
            }) => <[u8; UPLOAD_TOKEN_LEN]>::try_from(announced.token.as_ref())
                .map_err(|_| TransferError::Malformed),
            Ok(_) => Err(TransferError::Malformed),
            // The request never reached the server, or its answer never
            // came back: the announcement is made again on the next
            // connection.
            Err(RequestError::Disconnected | RequestError::NotConnected) => {
                if let Some(Entry {
                    kind: Kind::Upload(upload),
                    attempt: current,
                    ..
                }) = self.transfers.rows.get_mut(&id)
                    && *current == attempt
                {
                    upload.machine.disconnected();
                    self.transfer_row(id);
                }
                return;
            }
            Err(error) => Err(TransferError::Refused(error)),
        };
        let current = self
            .transfers
            .rows
            .get_mut(&id)
            .filter(|entry| entry.attempt == attempt && !entry.removing);
        let Some(entry) = current else {
            // The upload was cancelled meanwhile: the server is told.
            if let Ok(token) = token
                && self.transfers.orphans.len() < MAX_UPLOADS
            {
                self.transfers.orphans.push(token);
            }
            return;
        };
        match token {
            Ok(token) => {
                if let Kind::Upload(upload) = &mut entry.kind {
                    upload.token = Some(token);
                    upload.machine.announced();
                }
                self.transfer_row(id);
            }
            Err(error) => self.transfer_fail(id, error),
        }
    }

    /// Publishes how far the transfers that move are.
    pub(super) fn transfer_progress(&mut self) {
        let moving: Vec<TransferId> = self
            .transfers
            .rows
            .iter()
            .filter(|(_, entry)| entry.is_running())
            .map(|(id, _)| *id)
            .collect();
        for id in moving {
            self.transfer_row(id);
        }
    }

    /// The connection ended: what ran on it goes on with the next one.
    pub(super) fn transfers_disconnected(&mut self) {
        self.transfers.connected = false;
        let ids: Vec<TransferId> = self.transfers.rows.keys().copied().collect();
        for id in ids {
            if let Some(entry) = self.transfers.rows.get_mut(&id) {
                // What was under way reports late, if at all: its number
                // is no longer the step's.
                match &mut entry.kind {
                    Kind::Upload(upload) => {
                        if upload.machine.status(true) != Some(TransferStatus::Preparing)
                            || upload.hashed.is_some()
                        {
                            if upload.machine.is_running() {
                                entry.attempt += 1;
                            }
                            upload.machine.disconnected();
                        }
                    }
                    Kind::Download(download) => {
                        if download.machine == DownloadMachine::Running {
                            entry.attempt += 1;
                        }
                        download.machine.disconnected();
                    }
                }
            }
            self.transfer_row(id);
        }
    }

    /// The session is over: nothing moves any more. The uploads of the
    /// drafts go with it, and a download that did not end says so.
    pub(super) fn transfers_shutdown(&mut self) {
        self.transfers.workers.abort_all();
        self.transfers.connected = false;
        let ids: Vec<TransferId> = self.transfers.rows.keys().copied().collect();
        for id in ids {
            let over = self
                .transfers
                .rows
                .get(&id)
                .is_none_or(|entry| entry.is_over());
            if !over {
                self.transfer_fail(id, TransferError::Disconnected);
            }
        }
    }
}
