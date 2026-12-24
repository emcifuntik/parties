//! What a test turns on the scripted chat server, and what it reads from it.

use parties_proto::bytes::Bytes;
use parties_proto::limits::RATE_CHAT_SEND;
use parties_proto::v2::{self, Status, StatusCode};

/// What a test can make the server do wrong, and where it stops.
#[derive(Clone, Debug, Default)]
pub struct Knobs {
    /// Refuse every `SendMessage` with this.
    pub refuse_send: Option<StatusCode>,
    /// Refuse every `AckRead` with this.
    pub refuse_ack: Option<StatusCode>,
    /// Refuse every `BeginUpload` with this.
    pub refuse_upload: Option<StatusCode>,
    /// Answer a send before the event that announces the message, instead
    /// of after it.
    pub respond_first: bool,
    /// Put this many messages more into a page of history than it may
    /// hold.
    pub history_extra: usize,
    /// Stop reading an upload once this many bytes of it are held, until
    /// the hold is taken away or the connection ends.
    pub hold_upload_at: Option<u64>,
    /// Stop sending a download once this many bytes of it are sent.
    pub hold_download_at: Option<u64>,
    /// Send a download with one byte changed.
    pub corrupt_download: bool,
    /// Send this many bytes more than a download announces.
    pub download_extra: usize,
    /// Send other bytes than the picture asked for.
    pub wrong_picture: bool,
    /// Announce pictures as larger than a picture may be.
    pub huge_picture: bool,
}

/// What the server was asked, for a test to look at.
#[derive(Clone, Debug, Default)]
pub struct Asked {
    /// How many `SendMessage` the server refused as its knob says.
    pub sends_refused: usize,
    /// How many `BeginUpload` the server refused as its knob says.
    pub uploads_refused: usize,
    /// Every `AckRead`: (user, channel, message).
    pub acks: Vec<(u64, u64, u64)>,
    /// Every `Typing`: (user, channel).
    pub typing: Vec<(u64, u64)>,
    /// Every `FetchHistory`.
    pub history: Vec<v2::FetchHistory>,
    /// The hashes of every `FetchPicture`.
    pub pictures: Vec<Vec<Bytes>>,
    /// The offset every upload stream that resumed was told.
    pub upload_resumes: Vec<u64>,
    /// The offset every download stream asked for.
    pub download_offsets: Vec<u64>,
    /// How many upload streams were cancelled by their client.
    pub uploads_cancelled: usize,
    /// How many picture upload streams completed.
    pub pictures_uploaded: usize,
}

/// The refusal a knob asks for, which is counted. One for the rate names
/// the wait of a server whose budget for the chat is empty.
pub(super) fn refusal(code: StatusCode, count: &mut usize) -> Status {
    *count += 1;
    let mut refusal = super::status(code);
    if code == StatusCode::RateLimited {
        refusal.retry_after_ms = RATE_CHAT_SEND.interval().as_millis() as u32;
    }
    refusal
}
