//! One session per server connection
//! (`docs/architecture/08-client-design.md` section 2,
//! `docs/architecture/02-target-architecture.md` section 6).
//!
//! A session is a task that owns the connection and is the only writer of
//! the session's state. Everything else talks to it through a
//! [`SessionHandle`]:
//!
//! - **Commands in.** A bounded queue of commands
//!   ([`COMMAND_QUEUE_CAPACITY`](crate::limits::COMMAND_QUEUE_CAPACITY)).
//!   Each request carries the one-shot channel its answer comes back on.
//! - **State out.** A `watch` channel holds the latest
//!   [`SessionState`] behind an `Arc`, and a `broadcast` channel carries
//!   the [`ChangeBatch`] of every input that changed something
//!   ([`SessionReader`], [`ChangeStream`]). The task publishes and never
//!   waits: a subscriber that falls behind loses the oldest batches and is
//!   told to read the snapshot again.
//!
//! No lock is held across an `await` anywhere, and the task holds no lock
//! of its own: its state is its own. The one lock it takes is the picture
//! cache of the engine, which guards plain data.
//!
//! # The chat
//!
//! The chat of a channel is state like everything else
//! ([`SessionState::chats`]), and the calls that change it are on the
//! handle: [`SessionHandle::open_chat`], [`SessionHandle::send_message`],
//! [`SessionHandle::mark_read`] and the others. They differ from a plain
//! [`SessionHandle::request`] in three ways: what the user wrote is
//! checked against the rules of the protocol before anything is sent, the
//! state follows at once, and the error is a [`ChatError`].

pub(crate) mod chat;
pub(crate) mod inline;
pub(crate) mod link;
pub(crate) mod media;
pub(crate) mod pictures;
pub(crate) mod task;
pub(crate) mod transfers;
pub(crate) mod video;

use std::path::PathBuf;
use std::sync::Arc;

use parties_identity::handshake::Exporter;
use parties_proto::text;
use parties_proto::v2::{self, Response, VideoCodec, client_frame::Body};
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio::time::Instant;

use self::chat::{ChatCommand, ChatReply};
use self::pictures::{OwnPicture, PictureReply};
use self::transfers::TransferCommand;
use self::video::VideoCommand;
use crate::chat::validate::{self, Reader};
use crate::chat::{
    ChatDiagnostics, ChatError, ChatMessage, HistoryLoad, MessageKey, NewMessage, SearchQuery,
    SearchResults,
};
use crate::diagnostics::SessionDiagnostics;
use crate::engine::SessionId;
use crate::error::RequestError;
use crate::pictures::{PictureHash, PictureLookup, PictureStore};
use crate::request::{BulkRequest, Request};
use crate::state::{ChangeBatch, SessionState, VoiceDiagnostics};
use crate::transfer::inline::InlineLookup;
use crate::transfer::worker::WantedInline;
use crate::transfer::{NewUpload, TransferError, TransferId};
use crate::video::VideoDiagnostics;

/// Where the answer to a command goes.
pub(crate) type Reply<T> = oneshot::Sender<Result<T, RequestError>>;

/// What a caller asks of a session task.
pub(crate) enum Command {
    /// Send a request on the control stream.
    Request {
        body: Body,
        reason: String,
        reply: Reply<Response>,
    },
    /// Run a request on a bulk stream of its own.
    Bulk { body: Body, reply: Reply<Response> },
    /// Change the user's mute and deafen flags, and tell the server when
    /// the session is in a voice channel.
    VoiceFlags {
        muted: Option<bool>,
        deafened: Option<bool>,
        reply: Reply<()>,
    },
    /// Leave the voice channel: the microphone went to a session on
    /// another server, and the user is in one voice room at a time.
    YieldVoice,
    /// Connect again now: skip the wait of a reconnect, or leave
    /// `Disconnected`.
    Reconnect,
    /// Disconnect and end the session.
    Close { done: oneshot::Sender<()> },
    /// Something of the chat: open a chat, send a message, mark as read.
    Chat(ChatCommand),
    /// Start or cancel an upload or a download.
    Transfer(TransferCommand),
    /// Share something, or watch a stream.
    Video(VideoCommand),
    /// Fetch the profile picture with this hash, which the cache of the
    /// engine does not hold.
    FetchPicture(PictureHash),
    /// Fetch this attachment into memory, which the cache of the engine
    /// does not hold.
    FetchInline(WantedInline),
    /// Tell the server that the user's profile picture changed: the new
    /// one, or none.
    OwnPicture {
        picture: Option<OwnPicture>,
        reply: PictureReply,
    },
    /// Name a new picture for the server, or none: a request of whoever
    /// may change the server.
    ServerPicture {
        picture: Option<OwnPicture>,
        reply: PictureReply,
    },
}

/// The channel binding of the connection a session is on, for as long as
/// it is on one: the session task writes it when a connection signed in
/// and takes it away when the connection ended.
#[derive(Clone, Default)]
pub(crate) struct ChannelBinding(Arc<std::sync::Mutex<Option<Exporter>>>);

impl ChannelBinding {
    /// The session is on a connection with this binding, or on none.
    pub(crate) fn set(&self, binding: Option<Exporter>) {
        *self.lock() = binding;
    }

    fn get(&self) -> Option<Exporter> {
        *self.lock()
    }

    /// The value is replaced whole: a panic while the lock was held left
    /// it as it was.
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Exporter>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// A handle to one session: requests in, state out. Cloning it is cheap.
pub struct SessionHandle {
    id: SessionId,
    commands: mpsc::Sender<Command>,
    reader: SessionReader,
    /// The picture cache of the engine.
    pictures: Arc<PictureStore>,
    binding: ChannelBinding,
}

impl Clone for SessionHandle {
    fn clone(&self) -> Self {
        Self {
            id: self.id,
            commands: self.commands.clone(),
            reader: self.reader.clone(),
            pictures: Arc::clone(&self.pictures),
            binding: self.binding.clone(),
        }
    }
}

impl core::fmt::Debug for SessionHandle {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SessionHandle")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl SessionHandle {
    pub(crate) const fn new(
        id: SessionId,
        commands: mpsc::Sender<Command>,
        reader: SessionReader,
        pictures: Arc<PictureStore>,
        binding: ChannelBinding,
    ) -> Self {
        Self {
            id,
            commands,
            reader,
            pictures,
            binding,
        }
    }

    /// The id of the session in its engine.
    #[must_use]
    pub const fn id(&self) -> SessionId {
        self.id
    }

    /// The state of the session right now.
    #[must_use]
    pub fn state(&self) -> Arc<SessionState> {
        self.reader.snapshot()
    }

    /// A reader of the session's state and of its changes.
    #[must_use]
    pub fn reader(&self) -> SessionReader {
        self.reader.clone()
    }

    /// The channel binding of the connection the session is on right now
    /// (the TLS exporter, `docs/architecture/03-protocol-v2.md` section
    /// 4.1), or `None` while it is on none. It is what a proof names that
    /// is made for this connection after the sign-in: the proof of
    /// `LinkKey`, which a key that is added to the account makes
    /// (`parties_identity::key_link`).
    ///
    /// A session that reconnects has another binding afterwards: a proof
    /// made for the old one is refused by the server, and is made again.
    #[must_use]
    pub fn channel_binding(&self) -> Option<Exporter> {
        self.binding.get()
    }

    /// Sends a request and waits for its typed result.
    ///
    /// # Errors
    ///
    /// A [`RequestError`]: what the server answered, or what went wrong on
    /// the way.
    pub async fn request<R: Request>(&self, request: R) -> Result<R::Response, RequestError> {
        self.request_with_reason(request, "").await
    }

    /// Sends an administrative request with the text the audit log keeps
    /// for it (`docs/architecture/07-server-management.md` section 5).
    ///
    /// # Errors
    ///
    /// As [`SessionHandle::request`].
    pub async fn request_with_reason<R: Request>(
        &self,
        request: R,
        reason: &str,
    ) -> Result<R::Response, RequestError> {
        let body = request.into_body();
        let reason = reason.to_owned();
        let response = self
            .ask(|reply| Command::Request {
                body,
                reason,
                reply,
            })
            .await?;
        R::result(response.payload)
    }

    /// Runs a bulk request on a stream of its own and returns its page,
    /// put together from the frames of the stream.
    ///
    /// # Errors
    ///
    /// As [`SessionHandle::request`].
    pub async fn fetch<B: BulkRequest>(&self, request: B) -> Result<B::Page, RequestError> {
        let body = request.into_body();
        let response = self.ask(|reply| Command::Bulk { body, reply }).await?;
        B::page(response.payload)
    }

    /// The diagnostics of the session's voice, as last sampled.
    #[must_use]
    pub fn voice_diagnostics(&self) -> VoiceDiagnostics {
        self.reader.voice_diagnostics()
    }

    /// The diagnostics of the session's video, as last sampled: per
    /// stream what its diagnostics card shows, and what became of the
    /// session's frames.
    #[must_use]
    pub fn video_diagnostics(&self) -> Arc<VideoDiagnostics> {
        self.reader.video_diagnostics()
    }

    /// The connection of the session and the counts of the audio tracks
    /// it receives, as last sampled: only while a diagnostics view is on
    /// show ([`SessionReader::session_diagnostics`]).
    #[must_use]
    pub fn session_diagnostics(&self) -> Arc<SessionDiagnostics> {
        self.reader.session_diagnostics()
    }

    /// Queues a command of the video service. `false` when the session
    /// has ended.
    pub(crate) async fn video(&self, command: VideoCommand) -> bool {
        self.commands.send(Command::Video(command)).await.is_ok()
    }

    /// Joins a voice channel, leaving the current one, with the user's
    /// mute and deafen flags as they are
    /// ([`SessionState::voice`](crate::SessionState::voice)).
    /// `decode_codecs` are the video codecs this client can decode; the
    /// session remembers them for the rejoin after a reconnect.
    ///
    /// Once the server has confirmed the join the session has the
    /// microphone
    /// ([`EngineState::microphone`](crate::EngineState::microphone)): it
    /// asks the server for the microphone's track by itself, sends the
    /// microphone and plays the room. A session on another server that was
    /// in a voice room leaves it.
    ///
    /// # Errors
    ///
    /// As [`SessionHandle::request`].
    pub async fn join_voice(
        &self,
        channel_id: u64,
        decode_codecs: &[VideoCodec],
    ) -> Result<(), RequestError> {
        let voice = self.state().voice.clone();
        self.request(v2::JoinVoice {
            channel_id,
            decode_codecs: decode_codecs.iter().map(|codec| *codec as i32).collect(),
            self_muted: voice.muted,
            self_deafened: voice.deafened,
        })
        .await
    }

    /// Leaves the voice channel.
    ///
    /// # Errors
    ///
    /// As [`SessionHandle::request`].
    pub async fn leave_voice(&self) -> Result<(), RequestError> {
        self.request(v2::LeaveVoice {}).await
    }

    /// Mutes or unmutes the user. The flag is the user's: it is kept
    /// while the session is in no voice channel and across reconnects, and
    /// the server is told whenever the session is in one.
    ///
    /// The flag takes effect at once: the microphone stops, or starts,
    /// before the server has answered.
    ///
    /// # Errors
    ///
    /// As [`SessionHandle::request`], when the server was told. When it
    /// refused, or the request could not be sent, the flag is back to
    /// what it was: the user and the server agree again. A connection
    /// that is lost before the answer leaves the flag set; the rejoin
    /// carries it.
    pub async fn set_muted(&self, muted: bool) -> Result<(), RequestError> {
        self.ask(|reply| Command::VoiceFlags {
            muted: Some(muted),
            deafened: None,
            reply,
        })
        .await
    }

    /// Deafens or undeafens the user; see [`SessionHandle::set_muted`]. A
    /// deafened user hears nothing and sends nothing.
    ///
    /// # Errors
    ///
    /// As [`SessionHandle::set_muted`].
    pub async fn set_deafened(&self, deafened: bool) -> Result<(), RequestError> {
        self.ask(|reply| Command::VoiceFlags {
            muted: None,
            deafened: Some(deafened),
            reply,
        })
        .await
    }

    // -----------------------------------------------------------------
    // The chat
    // -----------------------------------------------------------------

    /// Opens the chat of a channel: from now on
    /// [`SessionState::chats`] holds a window of its messages, kept
    /// current from the events of the server. Returns once the newest
    /// page is in the window.
    ///
    /// A session has at most
    /// [`MAX_OPEN_CHATS`](crate::limits::MAX_OPEN_CHATS) chats open:
    /// opening one more closes the one that was used longest ago. Opening
    /// a chat that is open only marks it as used.
    ///
    /// # Errors
    ///
    /// [`ChatError::NoSuchChannel`] for a channel that has no chat. When
    /// the page could not be fetched ([`ChatError::Request`]), the chat is
    /// open all the same, empty and not [`loaded`](crate::Chat::loaded);
    /// it is fetched again by the next call, and by itself once the
    /// session is connected again.
    pub async fn open_chat(&self, channel_id: u64) -> Result<(), ChatError> {
        self.ask_chat(|reply| ChatCommand::Open { channel_id, reply })
            .await
    }

    /// Closes a chat and cancels the uploads of its draft. It goes once no
    /// message sent there is undelivered, or when another needs its room.
    pub async fn close_chat(&self, channel_id: u64) {
        self.tell(Command::Chat(ChatCommand::Close { channel_id }))
            .await;
    }

    /// Fetches the page before the first message of the window. A window
    /// that grows beyond
    /// [`MAX_WINDOW_MESSAGES`](crate::limits::MAX_WINDOW_MESSAGES) drops
    /// its newest rows and remembers that there are newer ones
    /// ([`Chat::has_newer`](crate::Chat::has_newer)).
    ///
    /// # Errors
    ///
    /// [`ChatError::NotOpen`], [`ChatError::Busy`] while another page of
    /// the chat is being fetched, or [`ChatError::Request`].
    pub async fn load_older(&self, channel_id: u64) -> Result<(), ChatError> {
        self.load(channel_id, HistoryLoad::Older).await
    }

    /// Fetches the page after the last message of the window, for a window
    /// that does not reach the newest message.
    ///
    /// # Errors
    ///
    /// As [`SessionHandle::load_older`].
    pub async fn load_newer(&self, channel_id: u64) -> Result<(), ChatError> {
        self.load(channel_id, HistoryLoad::Newer).await
    }

    /// Moves the window to a message: the page around it replaces what the
    /// window held.
    ///
    /// # Errors
    ///
    /// As [`SessionHandle::load_older`]; `NotFound` inside
    /// [`ChatError::Request`] when the message does not exist any more.
    pub async fn jump_to_message(&self, channel_id: u64, message_id: u64) -> Result<(), ChatError> {
        self.load(channel_id, HistoryLoad::Around(message_id)).await
    }

    /// Moves the window back to the newest messages. This is also how a
    /// window is brought up to date by hand.
    ///
    /// # Errors
    ///
    /// As [`SessionHandle::load_older`].
    pub async fn jump_to_latest(&self, channel_id: u64) -> Result<(), ChatError> {
        self.load(channel_id, HistoryLoad::Newest).await
    }

    async fn load(&self, channel_id: u64, load: HistoryLoad) -> Result<(), ChatError> {
        self.ask_chat(|reply| ChatCommand::Load {
            channel_id,
            load,
            reply,
        })
        .await
    }

    /// The user read a channel up to a message. The unread marker of the
    /// channel ([`SessionState::read_states`]) moves at once, forward only
    /// and not past the newest message; the server is told after
    /// [`MARK_READ_DELAY`](crate::limits::MARK_READ_DELAY), so that a
    /// marker that moves while the user scrolls is one request. A server
    /// that refuses puts the marker back.
    ///
    /// The chat of the channel need not be open.
    pub async fn mark_read(&self, channel_id: u64, message_id: u64) {
        self.tell(Command::Chat(ChatCommand::MarkRead {
            channel_id,
            message_id,
        }))
        .await;
    }

    /// Sends a message in an open chat. The message is a row of the window
    /// when this returns, with the key returned and the delivery
    /// [`Delivery::Sending`](crate::Delivery::Sending). What becomes of it
    /// is state: the row is replaced by the message of the server, or its
    /// delivery turns to [`Delivery::Failed`](crate::Delivery::Failed)
    /// with the reason.
    ///
    /// A message with attachments is sent once every upload it names is
    /// complete.
    ///
    /// # Errors
    ///
    /// Nothing was queued: the text breaks a rule of the protocol
    /// ([`ChatError::Text`], with the error the server would find), the
    /// message has too many attachments or mentions, an attachment is not
    /// an upload of this chat's draft, the chat is not open, too many
    /// messages of the chat wait already, or the server said to wait
    /// ([`ChatError::SlowMode`]).
    pub async fn send_message(
        &self,
        channel_id: u64,
        message: NewMessage,
    ) -> Result<MessageKey, ChatError> {
        self.ask_chat(|reply| ChatCommand::Send {
            channel_id,
            message,
            reply,
        })
        .await
    }

    /// Sends a failed message again.
    ///
    /// # Errors
    ///
    /// [`ChatError::NoSuchMessage`] when the key names no failed message
    /// of the chat, [`ChatError::NotOpen`], or [`ChatError::SlowMode`].
    pub async fn retry_message(&self, channel_id: u64, key: MessageKey) -> Result<(), ChatError> {
        self.ask_chat(|reply| ChatCommand::Retry {
            channel_id,
            key,
            reply,
        })
        .await
    }

    /// Drops a message that failed, or one that still waits for its
    /// uploads. Its uploads are cancelled.
    ///
    /// # Errors
    ///
    /// [`ChatError::NoSuchMessage`] when the key names no such message, or
    /// one whose request is under way; [`ChatError::NotOpen`].
    pub async fn discard_message(&self, channel_id: u64, key: MessageKey) -> Result<(), ChatError> {
        self.ask_chat(|reply| ChatCommand::Discard {
            channel_id,
            key,
            reply,
        })
        .await
    }

    /// Replaces the text and the mentions of one of the user's messages.
    /// The window follows before this returns.
    ///
    /// # Errors
    ///
    /// [`ChatError::Text`] for text that breaks a rule,
    /// [`ChatError::TooManyMentions`], or what the server answered
    /// ([`ChatError::Request`]).
    pub async fn edit_message(
        &self,
        channel_id: u64,
        message_id: u64,
        text: &str,
        mentions: v2::Mentions,
    ) -> Result<(), ChatError> {
        let state = self.state();
        // A message that has attachments may have no text; of a message
        // the window does not hold that is not known, and the server
        // decides.
        let attachments = state
            .chats
            .get(channel_id)
            .and_then(|chat| chat.message(message_id).map(|row| row.attachments.len()))
            .unwrap_or(1);
        let max_chars = text::max_message_chars(state.settings.max_message_chars);
        text::message(text, max_chars, attachments)?;
        if mentions.user_ids.len() + mentions.role_ids.len()
            > parties_proto::limits::MAX_MENTIONS_PER_MESSAGE
        {
            return Err(ChatError::TooManyMentions);
        }
        self.request(v2::EditMessage {
            message_id,
            text: text.to_owned(),
            mentions: Some(mentions),
        })
        .await?;
        Ok(())
    }

    /// Deletes a message: the user's own, or with `ManageMessages`
    /// anyone's.
    ///
    /// # Errors
    ///
    /// What the server answered.
    pub async fn delete_message(&self, message_id: u64) -> Result<(), ChatError> {
        Ok(self.request(v2::DeleteMessage { message_id }).await?)
    }

    /// Reacts to a message with an emoji.
    ///
    /// # Errors
    ///
    /// [`ChatError::Text`] for text that is no emoji, or what the server
    /// answered.
    pub async fn add_reaction(&self, message_id: u64, emoji: &str) -> Result<(), ChatError> {
        text::reaction_emoji(emoji)?;
        Ok(self
            .request(v2::AddReaction {
                message_id,
                emoji: emoji.to_owned(),
            })
            .await?)
    }

    /// Takes the user's reaction back.
    ///
    /// # Errors
    ///
    /// As [`SessionHandle::add_reaction`].
    pub async fn remove_reaction(&self, message_id: u64, emoji: &str) -> Result<(), ChatError> {
        text::reaction_emoji(emoji)?;
        Ok(self
            .request(v2::RemoveReaction {
                message_id,
                emoji: emoji.to_owned(),
                user_id: 0,
            })
            .await?)
    }

    /// Pins a message in its channel, or removes the pin.
    ///
    /// # Errors
    ///
    /// What the server answered.
    pub async fn set_pinned(&self, message_id: u64, pinned: bool) -> Result<(), ChatError> {
        if pinned {
            Ok(self.request(v2::PinMessage { message_id }).await?)
        } else {
            Ok(self.request(v2::UnpinMessage { message_id }).await?)
        }
    }

    /// The user is typing in an open chat. Call it as often as keys are
    /// pressed: the server is told at most every
    /// [`TYPING_INTERVAL`](crate::limits::TYPING_INTERVAL), and sending
    /// the message ends it.
    pub async fn typing(&self, channel_id: u64) {
        self.tell(Command::Chat(ChatCommand::Typing { channel_id }))
            .await;
    }

    /// Searches the messages the member may read. The result is a page and
    /// is not kept: [`SearchQuery::before_id`] continues behind it.
    ///
    /// # Errors
    ///
    /// [`ChatError::Text`] for a query that is empty, too long or holds a
    /// character that is not allowed; otherwise what the server answered.
    pub async fn search_messages(&self, query: SearchQuery) -> Result<SearchResults, ChatError> {
        let words = text::search_query(&query.text)?.into_owned();
        let page = self
            .fetch(v2::SearchMessages {
                query: words,
                channel_id: query.channel_id.unwrap_or(0),
                author_id: query.author_id.unwrap_or(0),
                has_attachment: query.has_attachment,
                before_id: query.before_id.unwrap_or(0),
                limit: query.limit,
            })
            .await?;
        let (messages, dropped) = self.rows(page.messages, query.channel_id);
        Ok(SearchResults {
            messages,
            reached_end: page.reached_end,
            dropped,
        })
    }

    /// The pinned messages of a channel, newest first: all of them, at
    /// most fifty. The list is not kept.
    ///
    /// # Errors
    ///
    /// What the server answered.
    pub async fn pinned_messages(&self, channel_id: u64) -> Result<Vec<ChatMessage>, ChatError> {
        let page = self.fetch(v2::FetchPins { channel_id }).await?;
        Ok(self.rows(page.messages, Some(channel_id)).0)
    }

    /// Turns the messages of a page into rows, leaving out those that
    /// break a rule of the protocol; returns how many were left out.
    fn rows(
        &self,
        messages: Vec<v2::Message>,
        channel_id: Option<u64>,
    ) -> (Vec<ChatMessage>, usize) {
        let reader = Reader::of(&self.state());
        let wanted = messages.len();
        let rows: Vec<ChatMessage> = messages
            .into_iter()
            .filter_map(|message| validate::message(message, channel_id, &reader).ok())
            .collect();
        let dropped = wanted - rows.len();
        (rows, dropped)
    }

    /// What the server sent about the chat that the session did not keep.
    #[must_use]
    pub fn chat_diagnostics(&self) -> ChatDiagnostics {
        self.reader.chat_diagnostics()
    }

    // -----------------------------------------------------------------
    // Files
    // -----------------------------------------------------------------

    /// Adds a file to the message being written in an open chat and starts
    /// to upload it. The upload is a row of
    /// [`SessionState::transfers`] and of the chat's draft
    /// ([`Chat::uploads`](crate::Chat::uploads)) when this returns; name
    /// it in [`NewMessage::attachments`] to send it. An upload that no
    /// message is sent with is cancelled when its chat closes or the
    /// session ends.
    ///
    /// # Errors
    ///
    /// [`TransferError::NotOpen`], [`TransferError::TooMany`], or a name
    /// or media type that is not allowed. Everything that happens later
    /// (a file that cannot be read, a server that refuses the size) is
    /// the status of the row.
    pub async fn upload(
        &self,
        channel_id: u64,
        upload: NewUpload,
    ) -> Result<TransferId, TransferError> {
        self.ask_transfer(|reply| TransferCommand::Upload {
            channel_id,
            upload,
            reply,
        })
        .await
    }

    /// Fetches an attachment to `path`, which the caller chose: a user
    /// through a file dialog. The engine makes no path from the name an
    /// attachment has. The file is written next to `path` with `.part`
    /// appended and renamed once it is whole and has the hash of the
    /// attachment; a partial file from an earlier attempt is continued.
    ///
    /// The download is a row of [`SessionState::transfers`] when this
    /// returns.
    ///
    /// # Errors
    ///
    /// [`TransferError::BadAttachment`] or [`TransferError::TooMany`].
    pub async fn download(
        &self,
        attachment: &v2::Attachment,
        path: impl Into<PathBuf>,
    ) -> Result<TransferId, TransferError> {
        let attachment = attachment.clone();
        let path = path.into();
        self.ask_transfer(|reply| TransferCommand::Download {
            attachment,
            path,
            reply,
        })
        .await
    }

    /// Cancels a transfer, or removes the row of one that ended. The row
    /// is gone once nothing of the transfer is left: the server dropped
    /// the upload, the partial file of the download is deleted. Returns
    /// whether there was such a transfer.
    pub async fn cancel_transfer(&self, id: TransferId) -> bool {
        let (reply, answer) = oneshot::channel();
        let command = Command::Transfer(TransferCommand::Cancel { id, reply });
        self.commands.send(command).await.is_ok() && answer.await.unwrap_or(false)
    }

    async fn ask_transfer(
        &self,
        command: impl FnOnce(transfers::TransferReply) -> TransferCommand,
    ) -> Result<TransferId, TransferError> {
        let (reply, answer) = oneshot::channel();
        self.commands
            .send(Command::Transfer(command(reply)))
            .await
            .map_err(|_| TransferError::Disconnected)?;
        answer.await.map_err(|_| TransferError::Disconnected)?
    }

    // -----------------------------------------------------------------
    // Pictures
    // -----------------------------------------------------------------

    /// The profile picture of a member: the bytes when the engine holds
    /// them, otherwise "not yet", and then a fetch is under way and
    /// [`Change::Picture`](crate::Change::Picture) says when to ask again.
    /// Never waits.
    #[must_use]
    pub fn picture_of(&self, user_id: u64) -> PictureLookup {
        let state = self.state();
        let hash = state
            .member(user_id)
            .and_then(|member| PictureHash::from_slice(&member.picture_sha512));
        hash.map_or(PictureLookup::None, |hash| self.picture(hash))
    }

    /// The profile picture with this hash; see
    /// [`SessionHandle::picture_of`]. The hash is one a member record of
    /// this session's server carries: the server is asked for it.
    #[must_use]
    pub fn picture(&self, hash: PictureHash) -> PictureLookup {
        let now = Instant::now();
        let held = self.pictures.with(|cache| match cache.get(&hash) {
            Some(picture) => Some(PictureLookup::Ready(picture)),
            None if cache.is_missing(&hash, now) => Some(PictureLookup::Unavailable),
            None => None,
        });
        held.unwrap_or_else(|| {
            // A queue that is full asks again with the next lookup.
            let _ = self.commands.try_send(Command::FetchPicture(hash));
            PictureLookup::Pending
        })
    }

    /// An attachment as bytes in memory, to be shown where its message
    /// is: the file when the engine holds it, otherwise "not yet", and then
    /// a fetch is queued and [`Change::Inline`](crate::Change::Inline)
    /// says when to ask again. Never waits.
    ///
    /// Only an attachment of at most
    /// [`MAX_INLINE_LEN`](crate::limits::MAX_INLINE_LEN) bytes is fetched
    /// this way; anything longer is [`InlineLookup::Unavailable`] at once,
    /// and so is a record without an id or a SHA-512. The bytes handed out
    /// are the whole file with the hash of the record; what they are, the
    /// caller finds out from them and not from what the record says.
    ///
    /// Asking fetches. A caller asks only for what is on show, and only once
    /// a message of the server names it: until then the server refuses it,
    /// and that is remembered ([`INLINE_RETRY_AFTER`](crate::limits::INLINE_RETRY_AFTER)).
    #[must_use]
    pub fn inline_attachment(&self, attachment: &v2::Attachment) -> InlineLookup {
        let Some(hash) = PictureHash::from_slice(&attachment.sha512) else {
            return InlineLookup::Unavailable;
        };
        if attachment.id == 0
            || attachment.size == 0
            || attachment.size > crate::limits::MAX_INLINE_LEN
        {
            return InlineLookup::Unavailable;
        }
        let now = Instant::now();
        let held = self.pictures.inline.with(|cache| match cache.get(&hash) {
            Some(bytes) => Some(InlineLookup::Ready(bytes)),
            None if cache.is_missing(&hash, now) => Some(InlineLookup::Unavailable),
            None => None,
        });
        held.unwrap_or_else(|| {
            // A queue that is full asks again with the next lookup.
            let _ = self.commands.try_send(Command::FetchInline(WantedInline {
                attachment_id: attachment.id,
                size: attachment.size,
                sha512: *hash.as_bytes(),
            }));
            InlineLookup::Pending
        })
    }

    /// The picture of the server, as its settings name it: the bytes when
    /// the engine holds them, otherwise "not yet", and then a fetch is
    /// under way and [`Change::Picture`](crate::Change::Picture) says when
    /// to ask again. Never waits. It is read from the session and from
    /// nowhere else: a party the client is not signed in to shows none
    /// (`crate::cache`).
    #[must_use]
    pub fn server_picture(&self) -> PictureLookup {
        let hash = PictureHash::from_slice(&self.state().settings.picture_sha512);
        hash.map_or(PictureLookup::None, |hash| self.picture(hash))
    }

    /// Makes a file the picture of the server: a request of a member who
    /// may change the server (`ManageServer`). The file comes cropped and
    /// encoded like a profile picture: 256 by 256 pixels, JPEG or PNG, at
    /// most 128 KiB. The engine checks exactly that, and decodes nothing.
    ///
    /// The server is told the hash, and sent the bytes when it asks for
    /// them. The settings of the session carry the new hash once the
    /// server took the picture; every member is told then.
    ///
    /// # Errors
    ///
    /// A [`PictureError`](crate::pictures::PictureError) for a file that
    /// is not a picture as above (nothing was sent then), for a refusal of
    /// the server and for a session that is not connected.
    pub async fn set_server_picture(
        &self,
        bytes: parties_proto::bytes::Bytes,
    ) -> Result<(), crate::pictures::PictureError> {
        let format = crate::pictures::check_own(&bytes)?;
        let hash = PictureHash::of(&bytes);
        // Shown from memory at once, without a fetch of what was just
        // sent.
        self.pictures.with(|cache| {
            cache.insert(
                hash,
                crate::pictures::Picture {
                    format,
                    bytes: bytes.clone(),
                },
            );
        });
        self.server_picture_request(Some(OwnPicture {
            hash,
            format,
            bytes,
        }))
        .await
    }

    /// Goes back to a server without a picture: a request of a member who
    /// may change the server.
    ///
    /// # Errors
    ///
    /// As [`SessionHandle::set_server_picture`], but for the file.
    pub async fn remove_server_picture(&self) -> Result<(), crate::pictures::PictureError> {
        self.server_picture_request(None).await
    }

    async fn server_picture_request(
        &self,
        picture: Option<OwnPicture>,
    ) -> Result<(), crate::pictures::PictureError> {
        let (reply, answer) = oneshot::channel();
        self.commands
            .send(Command::ServerPicture { picture, reply })
            .await
            .map_err(|_| RequestError::NoSuchSession)?;
        answer.await.map_err(|_| RequestError::Disconnected)?
    }

    /// Tells the server about the user's new picture, or that there is
    /// none.
    pub(crate) async fn own_picture(
        &self,
        picture: Option<OwnPicture>,
    ) -> Result<(), crate::pictures::PictureError> {
        let (reply, answer) = oneshot::channel();
        self.commands
            .send(Command::OwnPicture { picture, reply })
            .await
            .map_err(|_| RequestError::NoSuchSession)?;
        answer.await.map_err(|_| RequestError::Disconnected)?
    }

    /// Queues a command of the chat and waits for its answer.
    async fn ask_chat<T>(
        &self,
        command: impl FnOnce(ChatReply<T>) -> ChatCommand,
    ) -> Result<T, ChatError> {
        let (reply, answer) = oneshot::channel();
        self.commands
            .send(Command::Chat(command(reply)))
            .await
            .map_err(|_| RequestError::NoSuchSession)?;
        answer.await.map_err(|_| RequestError::Disconnected)?
    }

    /// Queues a command nobody waits for. An error means the session has
    /// ended.
    async fn tell(&self, command: Command) {
        let _ = self.commands.send(command).await;
    }

    /// Asks the session to connect again now.
    pub(crate) async fn reconnect(&self) -> bool {
        self.commands.send(Command::Reconnect).await.is_ok()
    }

    /// Tells the session to leave its voice channel: the microphone went
    /// to another session.
    pub(crate) async fn yield_voice(&self) {
        // An error means the session has ended, which leaves the channel
        // too.
        let _ = self.commands.send(Command::YieldVoice).await;
    }

    /// Disconnects and ends the session; returns once it is gone.
    pub(crate) async fn close(&self) {
        let (done, gone) = oneshot::channel();
        if self.commands.send(Command::Close { done }).await.is_ok() {
            // An error means the task ended without answering: gone too.
            let _ = gone.await;
        }
    }

    /// Queues a command and waits for its answer. When the queue is full
    /// this waits for room; the task takes commands without waiting on the
    /// network, so room comes soon.
    async fn ask<T>(&self, command: impl FnOnce(Reply<T>) -> Command) -> Result<T, RequestError> {
        let (reply, answer) = oneshot::channel();
        self.commands
            .send(command(reply))
            .await
            .map_err(|_| RequestError::NoSuchSession)?;
        // The task dropped the reply: the connection or the session ended.
        answer.await.map_err(|_| RequestError::Disconnected)?
    }
}

/// Reads the state of one session.
///
/// To follow a collection row by row: take a [`ChangeStream`] first, then
/// the snapshot, and apply every batch whose
/// [`revision`](ChangeBatch::revision) is greater than the snapshot's.
pub struct SessionReader {
    snapshot: watch::Receiver<Arc<SessionState>>,
    /// Never read: new subscribers are made from it.
    changes: broadcast::Receiver<ChangeBatch>,
    diagnostics: watch::Receiver<VoiceDiagnostics>,
    chat_diagnostics: watch::Receiver<ChatDiagnostics>,
    video_diagnostics: watch::Receiver<Arc<VideoDiagnostics>>,
    session_diagnostics: watch::Receiver<Arc<SessionDiagnostics>>,
}

impl Clone for SessionReader {
    fn clone(&self) -> Self {
        Self {
            snapshot: self.snapshot.clone(),
            changes: self.changes.resubscribe(),
            diagnostics: self.diagnostics.clone(),
            chat_diagnostics: self.chat_diagnostics.clone(),
            video_diagnostics: self.video_diagnostics.clone(),
            session_diagnostics: self.session_diagnostics.clone(),
        }
    }
}

impl core::fmt::Debug for SessionReader {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SessionReader").finish_non_exhaustive()
    }
}

impl SessionReader {
    pub(crate) const fn new(
        snapshot: watch::Receiver<Arc<SessionState>>,
        changes: broadcast::Receiver<ChangeBatch>,
        diagnostics: watch::Receiver<VoiceDiagnostics>,
        chat_diagnostics: watch::Receiver<ChatDiagnostics>,
        video_diagnostics: watch::Receiver<Arc<VideoDiagnostics>>,
        session_diagnostics: watch::Receiver<Arc<SessionDiagnostics>>,
    ) -> Self {
        Self {
            snapshot,
            changes,
            diagnostics,
            chat_diagnostics,
            video_diagnostics,
            session_diagnostics,
        }
    }

    /// The connection of the session and the counts of the audio tracks
    /// it receives, as last sampled. They are sampled only while a
    /// diagnostics view is on show
    /// ([`DiagnosticsControl::set_on_show`](crate::DiagnosticsControl::set_on_show)),
    /// at most every
    /// [`DIAGNOSTICS_INTERVAL`](crate::limits::DIAGNOSTICS_INTERVAL); what
    /// is read otherwise is from the last time one was, or empty. Like the
    /// other diagnostics they are not part of the snapshot.
    #[must_use]
    pub fn session_diagnostics(&self) -> Arc<SessionDiagnostics> {
        Arc::clone(&self.session_diagnostics.borrow())
    }

    /// Waits for a sample of [`Self::session_diagnostics`] newer than the
    /// last one this reader returned from here. `None` once the session
    /// has ended.
    pub async fn session_diagnostics_changed(&mut self) -> Option<Arc<SessionDiagnostics>> {
        self.session_diagnostics.changed().await.ok()?;
        Some(Arc::clone(&self.session_diagnostics.borrow_and_update()))
    }

    /// The diagnostics of the session's video, as last sampled: the
    /// statistics of each share and of each stream the user watches, and
    /// what became of the session's frames. They are not part of the
    /// snapshot, and a change of them is not a change of the state.
    #[must_use]
    pub fn video_diagnostics(&self) -> Arc<VideoDiagnostics> {
        Arc::clone(&self.video_diagnostics.borrow())
    }

    /// Waits for video diagnostics newer than the last ones this reader
    /// returned from here. They change at most every
    /// [`VIDEO_DIAGNOSTICS_INTERVAL`](crate::limits::VIDEO_DIAGNOSTICS_INTERVAL),
    /// and only while the session shares or watches something. `None`
    /// once the session has ended.
    pub async fn video_diagnostics_changed(&mut self) -> Option<Arc<VideoDiagnostics>> {
        self.video_diagnostics.changed().await.ok()?;
        Some(Arc::clone(&self.video_diagnostics.borrow_and_update()))
    }

    /// What the server sent about the chat, files and pictures that the
    /// session did not keep, counted since the session began. Like the
    /// voice diagnostics they are not part of the snapshot.
    #[must_use]
    pub fn chat_diagnostics(&self) -> ChatDiagnostics {
        *self.chat_diagnostics.borrow()
    }

    /// The diagnostics of the session's voice, as last sampled: the
    /// round-trip time and what became of the voice datagrams. They are
    /// not part of the snapshot, and a change of them is not a change of
    /// the state: a view that shows them asks here.
    #[must_use]
    pub fn voice_diagnostics(&self) -> VoiceDiagnostics {
        *self.diagnostics.borrow()
    }

    /// Waits for diagnostics newer than the last ones this reader
    /// returned from here. They change at most every
    /// [`DIAGNOSTICS_INTERVAL`](crate::limits::DIAGNOSTICS_INTERVAL), and
    /// only while the session is in a voice room. `None` once the session
    /// has ended.
    pub async fn voice_diagnostics_changed(&mut self) -> Option<VoiceDiagnostics> {
        self.diagnostics.changed().await.ok()?;
        Some(*self.diagnostics.borrow_and_update())
    }

    /// The state right now. After the session ended it is the last state
    /// it had.
    #[must_use]
    pub fn snapshot(&self) -> Arc<SessionState> {
        Arc::clone(&self.snapshot.borrow())
    }

    /// Waits for a state newer than the last one this reader returned from
    /// here. `None` once the session has ended.
    pub async fn changed(&mut self) -> Option<Arc<SessionState>> {
        self.snapshot.changed().await.ok()?;
        Some(Arc::clone(&self.snapshot.borrow_and_update()))
    }

    /// Waits until the state satisfies `wanted` and returns it. `None`
    /// when the session ended first.
    pub async fn wait_for(
        &mut self,
        mut wanted: impl FnMut(&SessionState) -> bool,
    ) -> Option<Arc<SessionState>> {
        let state = self.snapshot.wait_for(|state| wanted(state)).await.ok()?;
        Some(Arc::clone(&state))
    }

    /// The changes from now on.
    #[must_use]
    pub fn changes(&self) -> ChangeStream {
        ChangeStream {
            receiver: self.changes.resubscribe(),
        }
    }
}

/// What a [`ChangeStream`] yields.
#[derive(Clone, Debug, PartialEq)]
pub enum Update {
    /// The changes of one input.
    Batch(ChangeBatch),
    /// The subscriber fell more than
    /// [`CHANGE_STREAM_CAPACITY`](crate::limits::CHANGE_STREAM_CAPACITY)
    /// batches behind and the oldest ones are gone. Read the snapshot
    /// again; the stream goes on from the oldest batch still held.
    Resync,
}

/// The changes of one session's state, in order.
#[derive(Debug)]
pub struct ChangeStream {
    receiver: broadcast::Receiver<ChangeBatch>,
}

impl ChangeStream {
    /// Waits for the next batch. `None` once the session has ended and
    /// everything it published was read. Cancel-safe.
    pub async fn next(&mut self) -> Option<Update> {
        match self.receiver.recv().await {
            Ok(batch) => Some(Update::Batch(batch)),
            Err(broadcast::error::RecvError::Lagged(_)) => Some(Update::Resync),
            Err(broadcast::error::RecvError::Closed) => None,
        }
    }
}
