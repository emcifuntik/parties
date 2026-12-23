//! A server with a chat, for the tests of the chat, of files and of
//! pictures.
//!
//! Like [`RoomServer`](super::room::RoomServer) it keeps a small world and
//! answers by itself, so that several engines can be in one channel. It
//! answers the requests of the chat as `parties-server`'s `world/chat.rs`
//! does, for the cases the tests exercise:
//!
//! - **Messages.** `SendMessage` checks the text with the rules of the
//!   protocol, the attachments (finished uploads of the sender for that
//!   channel), the reply (a message of the same channel) and slow mode
//!   (`RATE_LIMITED` with the time left); `EditMessage` is the author's;
//!   `DeleteMessage` is the author's; reactions hold one row per member
//!   and emoji; pins are at most fifty a channel. Every change is told to
//!   every session with the event of the protocol, the sender's included.
//! - **Read markers.** `AckRead` moves a marker forward, never back and
//!   not past the newest message. A snapshot carries, per channel, the
//!   newest message, the marker and the mentions behind it.
//! - **History, search, pins** on bulk streams, in the page sizes of the
//!   protocol.
//! - **Files.** `BeginUpload` gives a token; an upload stream carries the
//!   bytes, can be resumed with the offset the server holds, is dropped
//!   when its stream is reset, and is checked against the announced hash.
//!   A download stream sends an attachment from an offset.
//! - **Pictures.** `FetchPicture` by hash, in parts; `UpdateProfile` and
//!   the picture upload stream.
//!
//! Where it knowingly differs from the real server: everybody may see
//! every channel and do everything (no permissions, but for the knob that
//! refuses sends); only the author deletes a message; mentioning everyone
//! needs no permission; there is no daily quota, no file store quota and
//! no retention; nothing is persisted; an upload token never runs out; ids
//! are a counter, not time-sortable; the files are kept in memory.
//!
//! What it does for tests only: knobs that make it misbehave (a page with
//! more messages than asked for, a download with other bytes or more
//! bytes than announced, a picture that is not the one asked for or
//! larger than a picture may be), holds that stop a transfer in the
//! middle until the test lets go, counters of what it was asked, and
//! closing every connection with a close code.

use core::net::SocketAddr;
use core::time::Duration;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use parties_identity::{JoinLink, PublicKey};
use parties_proto::bulk;
use parties_proto::bytes::{Bytes, BytesMut};
use parties_proto::codes::{CloseCode, StreamResetCode};
use parties_proto::frame::FrameCodec;
use parties_proto::limits::{
    HISTORY_PAGE, MAX_PINS_PER_CHANNEL, MAX_REACTIONS_PER_MESSAGE, MAX_REPLY_EXCERPT_CHARS,
    SEARCH_PAGE, TRANSFER_CHUNK_LEN,
};
use parties_proto::stream::StreamType;
use parties_proto::text;
use parties_proto::v2::client_frame::Body;
use parties_proto::v2::{
    self, AuthOk, ChannelKind, ClientFrame, Event, JoinPolicy, JoinRequirements, Member,
    PictureFormat, ReadState, Ready, Response, Role, ServerFrame, ServerSettings, Status,
    StatusCode, download_reply, event, fetch_history::Anchor, response, upload_reply,
};
use parties_transport::handshake::server::{Admission, AdmissionRequest, ServerInfo};
use parties_transport::{
    Connection, FrameReader, FrameWriter, IncomingStream, ReadyFrames, RecvStream, SendStream,
    ServerConfig, ServerEndpoint, ServerIdentity, StreamError,
};
use sha2::{Digest, Sha512};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::{EVERYONE, GENERAL, LOBBY, channel, key, member};

/// A second text channel. Its uploads are capped at one mebibyte.
pub const RANDOM: u64 = 53;

/// Ten more text channels, for the tests that open many chats.
pub const ROOMS: core::ops::Range<u64> = 60..70;

/// The user id of the first member; the next ones follow.
pub const FIRST_USER: u64 = 1_000;

/// The id of the first message; the next ones follow.
pub const FIRST_MESSAGE: u64 = 10_000;

/// How many frames may wait for one session. A test never comes near it.
const OUTBOX: usize = 4_096;

fn lock(world: &Mutex<World>) -> MutexGuard<'_, World> {
    world.lock().unwrap_or_else(PoisonError::into_inner)
}

fn status(code: StatusCode) -> Status {
    Status {
        code: code as i32,
        ..Status::default()
    }
}

struct Session {
    user_id: u64,
    connection: Option<Connection>,
    outbox: mpsc::Sender<ServerFrame>,
}

/// A message as the server keeps it.
struct Stored {
    message: v2::Message,
    /// Who reacted with what, in the order the emoji were first used.
    reactions: Vec<(String, Vec<u64>)>,
}

impl Stored {
    /// The message as one member is sent it.
    fn wire(&self, viewer: u64) -> v2::Message {
        let mut message = self.message.clone();
        message.reactions = self
            .reactions
            .iter()
            .map(|(emoji, users)| v2::Reaction {
                emoji: emoji.clone(),
                count: users.len() as u32,
                me: users.contains(&viewer),
            })
            .collect();
        message
    }
}

/// An upload that no message names yet.
struct Upload {
    attachment_id: u64,
    user_id: u64,
    channel_id: u64,
    name: String,
    size: u64,
    media_type: String,
    sha512: Bytes,
    data: Vec<u8>,
    complete: bool,
}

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

struct World {
    name: String,
    users: Vec<(PublicKey, u64)>,
    members: BTreeMap<u64, Member>,
    sessions: BTreeMap<u64, Session>,
    next_session: u64,
    next_id: u64,
    seq: u64,
    /// The messages of each channel, by id.
    messages: BTreeMap<u64, BTreeMap<u64, Stored>>,
    /// The read markers: (user, channel) to message.
    markers: BTreeMap<(u64, u64), u64>,
    /// Slow mode per channel, and when each member last posted there.
    slow_mode: BTreeMap<u64, Duration>,
    last_post: BTreeMap<(u64, u64), Instant>,
    max_message_chars: u32,
    /// Uploads by token.
    uploads: BTreeMap<Vec<u8>, Upload>,
    /// The files messages name, by attachment id.
    files: BTreeMap<u64, (v2::Attachment, Bytes)>,
    pictures: BTreeMap<Vec<u8>, (PictureFormat, Bytes)>,
    knobs: Knobs,
    asked: Asked,
}

impl World {
    fn broadcast(&mut self, body: event::Body) {
        self.broadcast_but(body, None);
    }

    /// Tells every session but one.
    fn broadcast_but(&mut self, body: event::Body, but: Option<u64>) {
        self.seq += 1;
        let frame: ServerFrame = Event {
            seq: self.seq,
            body: Some(body),
        }
        .into();
        for (session_id, session) in &self.sessions {
            if Some(*session_id) != but {
                // A session that is gone and not yet removed misses nothing.
                let _ = session.outbox.try_send(frame.clone());
            }
        }
    }

    fn send(&self, session_id: u64, frame: ServerFrame) {
        if let Some(session) = self.sessions.get(&session_id) {
            let _ = session.outbox.try_send(frame);
        }
    }

    fn respond(&self, session_id: u64, request_id: u32, payload: Option<response::Payload>) {
        let response = Response {
            request_id,
            status: None,
            payload,
        };
        self.send(session_id, response.into());
    }

    fn refuse(&self, session_id: u64, request_id: u32, refusal: Status) {
        let response = Response {
            request_id,
            status: Some(refusal),
            payload: None,
        };
        self.send(session_id, response.into());
    }

    fn user_of(&self, session_id: u64) -> u64 {
        self.sessions
            .get(&session_id)
            .map_or(0, |session| session.user_id)
    }

    fn channel_of(&self, message_id: u64) -> Option<u64> {
        self.messages
            .iter()
            .find(|(_, messages)| messages.contains_key(&message_id))
            .map(|(channel_id, _)| *channel_id)
    }

    fn stored(&mut self, message_id: u64) -> Option<&mut Stored> {
        let channel_id = self.channel_of(message_id)?;
        self.messages.get_mut(&channel_id)?.get_mut(&message_id)
    }

    fn newest(&self, channel_id: u64) -> u64 {
        self.messages
            .get(&channel_id)
            .and_then(|messages| messages.keys().next_back().copied())
            .unwrap_or(0)
    }

    /// Whether a message notifies a member.
    fn mentions(message: &v2::Message, user_id: u64) -> bool {
        message.author_id != user_id
            && message.mentions.as_ref().is_some_and(|mentions| {
                mentions.everyone
                    || mentions.user_ids.contains(&user_id)
                    || mentions.role_ids.contains(&EVERYONE)
            })
    }

    fn read_states(&self, user_id: u64) -> Vec<ReadState> {
        self.messages
            .iter()
            .filter(|(_, messages)| !messages.is_empty())
            .map(|(channel_id, messages)| {
                let read = self
                    .markers
                    .get(&(user_id, *channel_id))
                    .copied()
                    .unwrap_or(0);
                ReadState {
                    channel_id: *channel_id,
                    last_read_id: read,
                    last_message_id: self.newest(*channel_id),
                    mention_count: messages
                        .range(read + 1..)
                        .filter(|(_, stored)| Self::mentions(&stored.message, user_id))
                        .count() as u32,
                }
            })
            .collect()
    }

    fn ready(&self, user_id: u64) -> Ready {
        let limits = v2::RoleLimits {
            max_upload_size: 16,
            daily_upload_quota: 500,
            ..v2::RoleLimits::default()
        };
        let mut random = channel(RANDOM, ChannelKind::Text, "random");
        random.limit_caps = Some(v2::LimitCaps {
            max_upload_size: Some(1),
            ..v2::LimitCaps::default()
        });
        let mut general = channel(GENERAL, ChannelKind::Text, "general");
        general.slow_mode_seconds = self
            .slow_mode
            .get(&GENERAL)
            .map_or(0, |wait| wait.as_secs() as u32);
        Ready {
            seq: self.seq,
            settings: Some(ServerSettings {
                revision: 1,
                name: self.name.clone(),
                max_message_chars: self.max_message_chars,
                pictures_enabled: true,
                ..ServerSettings::default()
            }),
            owner_id: 1,
            everyone_role_id: EVERYONE,
            me: self.members.get(&user_id).cloned(),
            roles: vec![Role {
                id: EVERYONE,
                name: "@everyone".to_owned(),
                limits: Some(limits),
                ..Role::default()
            }],
            channels: [channel(LOBBY, ChannelKind::Voice, "Lobby"), general, random]
                .into_iter()
                .chain(ROOMS.map(|id| channel(id, ChannelKind::Text, &format!("room {id}"))))
                .collect(),
            limits: Some(limits),
            members: self.members.values().cloned().collect(),
            member_count: self.members.len() as u32,
            read_states: self.read_states(user_id),
            ..Ready::default()
        }
    }

    /// Carries out one request of the control stream.
    fn request(&mut self, session_id: u64, frame: ClientFrame) {
        let id = frame.request_id;
        let user_id = self.user_of(session_id);
        match self.carry_out(session_id, user_id, frame.body) {
            Ok(Some(Answered::Now(payload))) => self.respond(session_id, id, payload),
            // The request answered itself, in the order it wanted.
            Ok(None) => {}
            Ok(Some(Answered::Message(message, wrap))) => {
                let created = event::Body::MessageCreated(v2::MessageCreated {
                    message: Some(message.clone()),
                });
                let payload = Some(wrap(v2::MessageResult {
                    message: Some(message),
                }));
                if self.knobs.respond_first {
                    self.respond(session_id, id, payload);
                    self.broadcast(created);
                } else {
                    self.broadcast(created);
                    self.respond(session_id, id, payload);
                }
            }
            Err(refusal) => self.refuse(session_id, id, refusal),
        }
    }

    fn carry_out(
        &mut self,
        session_id: u64,
        user_id: u64,
        body: Option<Body>,
    ) -> Result<Option<Answered>, Status> {
        let now = Instant::now();
        let max_chars = text::max_message_chars(self.max_message_chars);
        match body {
            Some(Body::SendMessage(send)) => {
                if let Some(code) = self.knobs.refuse_send {
                    return Err(status(code));
                }
                if send.attachment_ids.len() > 10 {
                    return Err(status(StatusCode::Invalid));
                }
                // The attachments: finished uploads of this member for
                // this channel.
                let mut tokens = Vec::new();
                for attachment_id in &send.attachment_ids {
                    let found = self.uploads.iter().find(|(_, upload)| {
                        upload.attachment_id == *attachment_id
                            && upload.user_id == user_id
                            && upload.channel_id == send.channel_id
                    });
                    let Some((token, upload)) = found else {
                        return Err(status(StatusCode::NotFound));
                    };
                    if !upload.complete {
                        return Err(status(StatusCode::FailedPrecondition));
                    }
                    tokens.push(token.clone());
                }
                text::message(&send.text, max_chars, tokens.len())
                    .map_err(|_| status(StatusCode::Invalid))?;
                let mentions = send.mentions.clone().unwrap_or_default();
                if mentions.user_ids.len() + mentions.role_ids.len() > 50 {
                    return Err(status(StatusCode::Invalid));
                }
                let reply_to = match send.reply_to_id {
                    0 => None,
                    original => {
                        let stored = self
                            .messages
                            .get(&send.channel_id)
                            .and_then(|messages| messages.get(&original))
                            .ok_or_else(|| status(StatusCode::NotFound))?;
                        Some(v2::ReplyReference {
                            message_id: original,
                            author_id: stored.message.author_id,
                            excerpt: stored
                                .message
                                .text
                                .chars()
                                .take(MAX_REPLY_EXCERPT_CHARS)
                                .collect(),
                            deleted: false,
                            has_attachments: !stored.message.attachments.is_empty(),
                        })
                    }
                };
                // Slow mode counts from the member's last message in the
                // channel.
                if let Some(wait) = self.slow_mode.get(&send.channel_id)
                    && let Some(last) = self.last_post.get(&(user_id, send.channel_id))
                    && let Some(left) = wait.checked_sub(now.duration_since(*last))
                    && !left.is_zero()
                {
                    return Err(Status {
                        retry_after_ms: left.as_millis().max(1) as u32,
                        ..status(StatusCode::RateLimited)
                    });
                }
                let mut attachments = Vec::new();
                for token in tokens {
                    if let Some(upload) = self.uploads.remove(&token) {
                        let attachment = v2::Attachment {
                            id: upload.attachment_id,
                            name: upload.name,
                            size: upload.size,
                            media_type: upload.media_type,
                            sha512: upload.sha512,
                            width: 0,
                            height: 0,
                        };
                        self.files.insert(
                            attachment.id,
                            (attachment.clone(), Bytes::from(upload.data)),
                        );
                        attachments.push(attachment);
                    }
                }
                self.next_id += 1;
                let message = v2::Message {
                    id: self.next_id,
                    channel_id: send.channel_id,
                    author_id: user_id,
                    text: send.text,
                    reply_to,
                    attachments,
                    mentions: Some(mentions),
                    ..v2::Message::default()
                };
                self.messages.entry(send.channel_id).or_default().insert(
                    message.id,
                    Stored {
                        message: message.clone(),
                        reactions: Vec::new(),
                    },
                );
                self.last_post.insert((user_id, send.channel_id), now);
                Ok(Some(Answered::Message(
                    message,
                    response::Payload::SendMessage,
                )))
            }
            Some(Body::EditMessage(edit)) => {
                let stored = self
                    .stored(edit.message_id)
                    .ok_or_else(|| status(StatusCode::NotFound))?;
                if stored.message.author_id != user_id {
                    return Err(status(StatusCode::PermissionDenied));
                }
                text::message(&edit.text, max_chars, stored.message.attachments.len())
                    .map_err(|_| status(StatusCode::Invalid))?;
                let mentions = edit.mentions.clone().unwrap_or_default();
                stored.message.text.clone_from(&edit.text);
                stored.message.mentions = Some(mentions.clone());
                stored.message.edited_at_ms += 1;
                let edited_at_ms = stored.message.edited_at_ms;
                let message = stored.wire(user_id);
                self.broadcast(event::Body::MessageUpdated(v2::MessageUpdated {
                    channel_id: message.channel_id,
                    message_id: message.id,
                    edit: Some(v2::MessageEdit {
                        text: edit.text,
                        mentions: Some(mentions),
                        edited_at_ms,
                    }),
                    pinned: None,
                }));
                Ok(Some(Answered::Now(Some(response::Payload::EditMessage(
                    v2::MessageResult {
                        message: Some(message),
                    },
                )))))
            }
            Some(Body::DeleteMessage(delete)) => {
                let channel_id = self
                    .channel_of(delete.message_id)
                    .ok_or_else(|| status(StatusCode::NotFound))?;
                let own = self
                    .stored(delete.message_id)
                    .is_some_and(|stored| stored.message.author_id == user_id);
                if !own {
                    return Err(status(StatusCode::PermissionDenied));
                }
                if let Some(stored) = self
                    .messages
                    .get_mut(&channel_id)
                    .and_then(|messages| messages.remove(&delete.message_id))
                {
                    for attachment in stored.message.attachments {
                        self.files.remove(&attachment.id);
                    }
                }
                self.broadcast(event::Body::MessageDeleted(v2::MessageDeleted {
                    channel_id,
                    message_id: delete.message_id,
                }));
                Ok(Some(Answered::Now(None)))
            }
            Some(Body::PinMessage(v2::PinMessage { message_id })) => {
                self.set_pinned(message_id, true)
            }
            Some(Body::UnpinMessage(v2::UnpinMessage { message_id })) => {
                self.set_pinned(message_id, false)
            }
            Some(Body::AddReaction(add)) => {
                text::reaction_emoji(&add.emoji).map_err(|_| status(StatusCode::Invalid))?;
                let stored = self
                    .stored(add.message_id)
                    .ok_or_else(|| status(StatusCode::NotFound))?;
                let place = stored
                    .reactions
                    .iter()
                    .position(|(emoji, _)| *emoji == add.emoji);
                let users = match place {
                    Some(place) => &mut stored.reactions[place].1,
                    None if stored.reactions.len() >= MAX_REACTIONS_PER_MESSAGE => {
                        return Err(status(StatusCode::LimitExceeded));
                    }
                    None => {
                        stored.reactions.push((add.emoji.clone(), Vec::new()));
                        let last = stored.reactions.len() - 1;
                        &mut stored.reactions[last].1
                    }
                };
                if users.contains(&user_id) {
                    return Ok(Some(Answered::Now(None)));
                }
                users.push(user_id);
                let count = users.len() as u32;
                let channel_id = stored.message.channel_id;
                self.broadcast(event::Body::ReactionChanged(v2::ReactionChanged {
                    channel_id,
                    message_id: add.message_id,
                    emoji: add.emoji,
                    user_id,
                    added: true,
                    count,
                }));
                Ok(Some(Answered::Now(None)))
            }
            Some(Body::RemoveReaction(remove)) => {
                text::reaction_emoji(&remove.emoji).map_err(|_| status(StatusCode::Invalid))?;
                let whose = match remove.user_id {
                    0 => user_id,
                    other => other,
                };
                let stored = self
                    .stored(remove.message_id)
                    .ok_or_else(|| status(StatusCode::NotFound))?;
                let channel_id = stored.message.channel_id;
                let Some(place) = stored
                    .reactions
                    .iter()
                    .position(|(emoji, users)| *emoji == remove.emoji && users.contains(&whose))
                else {
                    return Ok(Some(Answered::Now(None)));
                };
                stored.reactions[place].1.retain(|user| *user != whose);
                let count = stored.reactions[place].1.len() as u32;
                if count == 0 {
                    stored.reactions.remove(place);
                }
                self.broadcast(event::Body::ReactionChanged(v2::ReactionChanged {
                    channel_id,
                    message_id: remove.message_id,
                    emoji: remove.emoji,
                    user_id: whose,
                    added: false,
                    count,
                }));
                Ok(Some(Answered::Now(None)))
            }
            Some(Body::AckRead(ack)) => {
                self.asked
                    .acks
                    .push((user_id, ack.channel_id, ack.message_id));
                if let Some(code) = self.knobs.refuse_ack {
                    return Err(status(code));
                }
                // Forward only, and not past the newest message.
                let marker = ack.message_id.min(self.newest(ack.channel_id));
                if marker != 0 {
                    let held = self.markers.entry((user_id, ack.channel_id)).or_default();
                    *held = (*held).max(marker);
                }
                Ok(Some(Answered::Now(None)))
            }
            Some(Body::Typing(typing)) => {
                self.asked.typing.push((user_id, typing.channel_id));
                // For the other sessions that see the channel.
                self.broadcast_but(
                    event::Body::TypingStarted(v2::TypingStarted {
                        channel_id: typing.channel_id,
                        user_id,
                    }),
                    Some(session_id),
                );
                Ok(Some(Answered::Now(None)))
            }
            Some(Body::BeginUpload(begin)) => {
                if let Some(code) = self.knobs.refuse_upload {
                    return Err(status(code));
                }
                let name = text::file_name(&begin.name)
                    .map_err(|_| status(StatusCode::Invalid))?
                    .into_owned();
                if begin.sha512.len() != 64 {
                    return Err(status(StatusCode::Invalid));
                }
                let limit: u64 = if begin.channel_id == RANDOM { 1 } else { 16 };
                if begin.size > limit * 1024 * 1024 {
                    return Err(status(StatusCode::LimitExceeded));
                }
                let pending = self
                    .uploads
                    .values()
                    .filter(|upload| upload.user_id == user_id)
                    .count();
                if pending >= 10 {
                    return Err(status(StatusCode::LimitExceeded));
                }
                self.next_id += 1;
                // Sixteen bytes nobody else has.
                let mut token = self.next_id.to_be_bytes().to_vec();
                token.extend_from_slice(&[0xA5; 8]);
                self.uploads.insert(
                    token.clone(),
                    Upload {
                        attachment_id: self.next_id,
                        user_id,
                        channel_id: begin.channel_id,
                        name,
                        size: begin.size,
                        media_type: if begin.media_type.is_empty() {
                            "application/octet-stream".to_owned()
                        } else {
                            begin.media_type
                        },
                        sha512: begin.sha512,
                        data: Vec::new(),
                        complete: false,
                    },
                );
                Ok(Some(Answered::Now(Some(response::Payload::BeginUpload(
                    v2::BeginUploadResult {
                        token: token.into(),
                    },
                )))))
            }
            Some(Body::UpdateProfile(update)) => {
                let mut wanted = false;
                if let Some(hash) = update.picture_sha512 {
                    // The member shows a picture once the server holds it.
                    wanted = !hash.is_empty() && !self.pictures.contains_key(hash.as_ref());
                    if !wanted {
                        self.set_picture(user_id, hash);
                    }
                }
                Ok(Some(Answered::Now(Some(response::Payload::UpdateProfile(
                    v2::UpdateProfileResult {
                        picture_wanted: wanted,
                    },
                )))))
            }
            // Everything else is acknowledged.
            _ => Ok(Some(Answered::Now(None))),
        }
    }

    fn set_pinned(&mut self, message_id: u64, pinned: bool) -> Result<Option<Answered>, Status> {
        let channel_id = self
            .channel_of(message_id)
            .ok_or_else(|| status(StatusCode::NotFound))?;
        let pins = self.messages.get(&channel_id).map_or(0, |messages| {
            messages
                .values()
                .filter(|stored| stored.message.pinned)
                .count()
        });
        let Some(stored) = self.stored(message_id) else {
            return Err(status(StatusCode::NotFound));
        };
        if stored.message.pinned == pinned {
            return Ok(Some(Answered::Now(None)));
        }
        if pinned && pins >= MAX_PINS_PER_CHANNEL {
            return Err(status(StatusCode::LimitExceeded));
        }
        stored.message.pinned = pinned;
        self.broadcast(event::Body::MessageUpdated(v2::MessageUpdated {
            channel_id,
            message_id,
            edit: None,
            pinned: Some(pinned),
        }));
        Ok(Some(Answered::Now(None)))
    }

    /// Gives a member a picture hash, or none, and says so.
    fn set_picture(&mut self, user_id: u64, hash: Bytes) {
        let Some(member) = self.members.get_mut(&user_id) else {
            return;
        };
        if member.picture_sha512 == hash {
            return;
        }
        member.picture_sha512 = hash;
        let member = member.clone();
        self.broadcast(event::Body::MemberUpdated(v2::MemberUpdated {
            member: Some(member),
        }));
    }

    /// Answers one bulk request with the frames of its stream.
    fn bulk(&mut self, user_id: u64, frame: &ClientFrame) -> Vec<Response> {
        let id = frame.request_id;
        let page = match &frame.body {
            Some(Body::FetchHistory(fetch)) => {
                self.asked.history.push(*fetch);
                let limit = HISTORY_PAGE.resolve(fetch.limit) as usize;
                let empty = BTreeMap::new();
                let messages = self.messages.get(&fetch.channel_id).unwrap_or(&empty);
                let ids: Vec<u64> = match fetch.anchor {
                    None => messages.keys().rev().take(limit).rev().copied().collect(),
                    Some(Anchor::BeforeId(before)) => last(messages, before, limit),
                    Some(Anchor::AfterId(after)) => messages
                        .range(after + 1..)
                        .take(limit)
                        .map(|(id, _)| *id)
                        .collect(),
                    Some(Anchor::AroundId(around)) => {
                        if !messages.contains_key(&around) {
                            return vec![bulk::failure(id, status(StatusCode::NotFound))];
                        }
                        let older = limit / 2;
                        let mut ids = last(messages, around, older);
                        let newer = limit - ids.len();
                        ids.extend(messages.range(around..).take(newer).map(|(id, _)| *id));
                        ids
                    }
                };
                let first = ids.first().copied();
                let last = ids.last().copied();
                let mut page: Vec<v2::Message> = ids
                    .iter()
                    .filter_map(|id| messages.get(id))
                    .map(|stored| stored.wire(user_id))
                    .collect();
                // A server that gets its page size wrong.
                for extra in 0..self.knobs.history_extra {
                    page.push(v2::Message {
                        id: 5_000_000 + extra as u64,
                        channel_id: fetch.channel_id,
                        author_id: 1,
                        text: "one too many".to_owned(),
                        ..v2::Message::default()
                    });
                }
                response::Payload::FetchHistory(v2::HistoryPage {
                    messages: page,
                    reached_start: first
                        .is_none_or(|first| messages.range(..first).next().is_none()),
                    reached_end: last
                        .is_none_or(|last| messages.range(last + 1..).next().is_none()),
                })
            }
            Some(Body::SearchMessages(search)) => {
                let limit = SEARCH_PAGE.resolve(search.limit) as usize;
                let words: Vec<String> = search
                    .query
                    .split_whitespace()
                    .map(str::to_lowercase)
                    .collect();
                let mut found: Vec<&Stored> = self
                    .messages
                    .iter()
                    .filter(|(channel_id, _)| {
                        search.channel_id == 0 || **channel_id == search.channel_id
                    })
                    .flat_map(|(_, messages)| messages.values())
                    .filter(|stored| {
                        let message = &stored.message;
                        let text = message.text.to_lowercase();
                        words.iter().all(|word| text.contains(word))
                            && (search.author_id == 0 || message.author_id == search.author_id)
                            && (!search.has_attachment || !message.attachments.is_empty())
                            && (search.before_id == 0 || message.id < search.before_id)
                    })
                    .collect();
                // Newest first.
                found.sort_by_key(|stored| core::cmp::Reverse(stored.message.id));
                let reached_end = found.len() <= limit;
                found.truncate(limit);
                response::Payload::SearchMessages(v2::SearchPage {
                    messages: found.iter().map(|stored| stored.wire(user_id)).collect(),
                    reached_end,
                })
            }
            Some(Body::FetchPins(pins)) => {
                let empty = BTreeMap::new();
                let messages = self.messages.get(&pins.channel_id).unwrap_or(&empty);
                response::Payload::FetchPins(v2::PinsPage {
                    messages: messages
                        .values()
                        .rev()
                        .filter(|stored| stored.message.pinned)
                        .map(|stored| stored.wire(user_id))
                        .collect(),
                })
            }
            Some(Body::FetchPicture(fetch)) => {
                self.asked.pictures.push(fetch.sha512.clone());
                let mut parts = Vec::new();
                for (index, hash) in fetch.sha512.iter().enumerate() {
                    let index = index as u32;
                    match self.pictures.get(hash.as_ref()) {
                        Some((format, data)) if self.knobs.wrong_picture => {
                            // The right size and the right format, and
                            // not the picture.
                            let mut other = data.to_vec();
                            if let Some(byte) = other.last_mut() {
                                *byte ^= 0xFF;
                            }
                            parts.extend(bulk::picture_parts(index, *format, &Bytes::from(other)));
                        }
                        Some((format, data)) if self.knobs.huge_picture => {
                            let mut cut = bulk::picture_parts(index, *format, data);
                            if let Some(first) = cut.first_mut() {
                                first.size = 10 * 1024 * 1024;
                            }
                            parts.extend(cut);
                        }
                        Some((format, data)) => {
                            parts.extend(bulk::picture_parts(index, *format, data));
                        }
                        None => parts.push(bulk::missing_picture(index)),
                    }
                }
                response::Payload::FetchPicture(v2::PicturePage { parts })
            }
            _ => return vec![bulk::failure(id, status(StatusCode::Invalid))],
        };
        bulk::split(id, page).expect("the page fits its frames")
    }
}

/// The ids of the `count` messages just before `before`, oldest first.
fn last(messages: &BTreeMap<u64, Stored>, before: u64, count: usize) -> Vec<u64> {
    let mut ids: Vec<u64> = messages
        .range(..before)
        .rev()
        .take(count)
        .map(|(id, _)| *id)
        .collect();
    ids.reverse();
    ids
}

/// How a request is answered.
enum Answered {
    /// With this result.
    Now(Option<response::Payload>),
    /// With the message it made, which every session is told about too:
    /// the knob decides which comes first.
    Message(v2::Message, fn(v2::MessageResult) -> response::Payload),
}

/// A server with a chat. See the module documentation.
pub struct ChatServer {
    endpoint: Arc<ServerEndpoint>,
    pub address: SocketAddr,
    pub key: PublicKey,
    world: Arc<Mutex<World>>,
    accepting: JoinHandle<()>,
}

impl ChatServer {
    /// Starts a server with the identity key of `seed`.
    pub fn start(seed: u8, name: &str) -> Self {
        let identity =
            ServerIdentity::self_signed(Arc::new(key(seed))).expect("a certificate of the key");
        let public_key = *identity.public_key();
        let endpoint = Arc::new(
            ServerEndpoint::bind(
                SocketAddr::from(([127, 0, 0, 1], 0)),
                identity,
                ServerConfig::default(),
            )
            .expect("a loopback socket"),
        );
        let address = endpoint.local_addr().expect("the bound address");
        let world = Arc::new(Mutex::new(World {
            name: name.to_owned(),
            users: Vec::new(),
            members: BTreeMap::new(),
            sessions: BTreeMap::new(),
            next_session: 70,
            next_id: FIRST_MESSAGE - 1,
            seq: 10,
            messages: BTreeMap::new(),
            markers: BTreeMap::new(),
            slow_mode: BTreeMap::new(),
            last_post: BTreeMap::new(),
            max_message_chars: 0,
            uploads: BTreeMap::new(),
            files: BTreeMap::new(),
            pictures: BTreeMap::new(),
            knobs: Knobs::default(),
            asked: Asked::default(),
        }));
        let open = JoinRequirements {
            policy: JoinPolicy::Open.into(),
            ..JoinRequirements::default()
        };
        let info = ServerInfo::new(name, open).expect("a short name fits HelloAck");
        let accepting = tokio::spawn(accept(Arc::clone(&endpoint), Arc::clone(&world), info));
        Self {
            endpoint,
            address,
            key: public_key,
            world,
            accepting,
        }
    }

    /// A join link to the server.
    pub fn link(&self) -> JoinLink {
        format!(
            "parties://{}#h={}",
            self.address,
            parties_identity::KeyHash::of(&self.key)
        )
        .parse()
        .expect("a join link")
    }

    /// Changes how the server misbehaves and where it stops.
    pub fn knobs(&self, change: impl FnOnce(&mut Knobs)) {
        change(&mut lock(&self.world).knobs);
    }

    /// What the server was asked so far.
    pub fn asked(&self) -> Asked {
        lock(&self.world).asked.clone()
    }

    /// Sets the longest message the server takes; a client learns of it
    /// with its next snapshot.
    pub fn set_max_message_chars(&self, chars: u32) {
        lock(&self.world).max_message_chars = chars;
    }

    /// Turns slow mode on in a channel.
    pub fn set_slow_mode(&self, channel_id: u64, wait: Duration) {
        lock(&self.world).slow_mode.insert(channel_id, wait);
    }

    /// Posts a message as a member who is not connected, and tells every
    /// session. Returns its id.
    pub fn post(&self, channel_id: u64, author_id: u64, text: &str) -> u64 {
        self.post_with(channel_id, author_id, text, v2::Mentions::default())
    }

    /// Posts a message with mentions.
    pub fn post_with(
        &self,
        channel_id: u64,
        author_id: u64,
        text: &str,
        mentions: v2::Mentions,
    ) -> u64 {
        let mut world = lock(&self.world);
        world.next_id += 1;
        let message = v2::Message {
            id: world.next_id,
            channel_id,
            author_id,
            text: text.to_owned(),
            mentions: Some(mentions),
            ..v2::Message::default()
        };
        world.messages.entry(channel_id).or_default().insert(
            message.id,
            Stored {
                message: message.clone(),
                reactions: Vec::new(),
            },
        );
        let id = message.id;
        world.broadcast(event::Body::MessageCreated(v2::MessageCreated {
            message: Some(message),
        }));
        id
    }

    /// Fills a channel with messages while nobody is told: what a client
    /// finds when it reads the history. Returns their ids, oldest first.
    pub fn seed(&self, channel_id: u64, author_id: u64, count: usize) -> Vec<u64> {
        let mut world = lock(&self.world);
        (0..count)
            .map(|index| {
                world.next_id += 1;
                let message = v2::Message {
                    id: world.next_id,
                    channel_id,
                    author_id,
                    text: format!("message {index}"),
                    ..v2::Message::default()
                };
                let id = message.id;
                world.messages.entry(channel_id).or_default().insert(
                    id,
                    Stored {
                        message,
                        reactions: Vec::new(),
                    },
                );
                id
            })
            .collect()
    }

    /// Removes a message while nobody is told: what happened while a
    /// client was away.
    pub fn forget(&self, channel_id: u64, message_id: u64) {
        if let Some(messages) = lock(&self.world).messages.get_mut(&channel_id) {
            messages.remove(&message_id);
        }
    }

    /// Sends an event, whatever it holds, to every session.
    pub fn broadcast(&self, body: event::Body) {
        lock(&self.world).broadcast(body);
    }

    /// The ids of the messages of a channel, oldest first.
    pub fn messages(&self, channel_id: u64) -> Vec<u64> {
        lock(&self.world)
            .messages
            .get(&channel_id)
            .map(|messages| messages.keys().copied().collect())
            .unwrap_or_default()
    }

    /// The read marker of a member in a channel.
    pub fn marker(&self, user_id: u64, channel_id: u64) -> u64 {
        lock(&self.world)
            .markers
            .get(&(user_id, channel_id))
            .copied()
            .unwrap_or(0)
    }

    /// The uploads no message names: how many bytes of each the server
    /// holds, and whether it is complete.
    pub fn uploads(&self) -> Vec<(u64, bool)> {
        lock(&self.world)
            .uploads
            .values()
            .map(|upload| (upload.data.len() as u64, upload.complete))
            .collect()
    }

    /// The bytes of the file a message names.
    pub fn file(&self, attachment_id: u64) -> Option<Bytes> {
        lock(&self.world)
            .files
            .get(&attachment_id)
            .map(|(_, data)| data.clone())
    }

    /// Stores a file as if a message named it, and returns its record:
    /// what a test downloads.
    pub fn add_file(&self, name: &str, data: Bytes) -> v2::Attachment {
        let mut world = lock(&self.world);
        world.next_id += 1;
        let attachment = v2::Attachment {
            id: world.next_id,
            name: name.to_owned(),
            size: data.len() as u64,
            media_type: "application/octet-stream".to_owned(),
            sha512: Bytes::copy_from_slice(&Sha512::digest(&data)),
            width: 0,
            height: 0,
        };
        world
            .files
            .insert(attachment.id, (attachment.clone(), data));
        attachment
    }

    /// Stores a picture and gives it to a member, as if the member had
    /// uploaded it. Returns its hash.
    pub fn give_picture(&self, user_id: u64, format: PictureFormat, data: Bytes) -> Bytes {
        let hash = Bytes::copy_from_slice(&Sha512::digest(&data));
        let mut world = lock(&self.world);
        world.pictures.insert(hash.to_vec(), (format, data));
        world.set_picture(user_id, hash.clone());
        hash
    }

    /// The picture hash the server has for a member.
    pub fn picture_of(&self, user_id: u64) -> Bytes {
        lock(&self.world)
            .members
            .get(&user_id)
            .map(|member| member.picture_sha512.clone())
            .unwrap_or_default()
    }

    /// Adds a member who never connects.
    pub fn add_member(&self, user_id: u64, name: &str) {
        let mut world = lock(&self.world);
        world.members.insert(user_id, member(user_id, name));
        let joined = world.members.get(&user_id).cloned();
        world.broadcast(event::Body::MemberJoined(v2::MemberJoined {
            member: joined,
        }));
    }

    /// Closes every connection with a close code.
    pub fn close_all(&self, code: CloseCode) {
        let connections: Vec<Connection> = lock(&self.world)
            .sessions
            .values()
            .filter_map(|session| session.connection.clone())
            .collect();
        for connection in connections {
            connection.close(code);
        }
    }

    /// Stops the server.
    pub async fn shutdown(self) {
        self.accepting.abort();
        self.endpoint.shutdown().await;
    }
}

type Admitted = (u64, u64, mpsc::Receiver<ServerFrame>);

async fn accept(endpoint: Arc<ServerEndpoint>, world: Arc<Mutex<World>>, info: ServerInfo) {
    while let Some(incoming) = endpoint.accept().await {
        let world = Arc::clone(&world);
        let info = info.clone();
        tokio::spawn(async move {
            let admitted: Arc<Mutex<Option<Admitted>>> = Arc::default();
            let mut policy = {
                let world = Arc::clone(&world);
                let admitted = Arc::clone(&admitted);
                move |request: AdmissionRequest| {
                    let world = Arc::clone(&world);
                    let admitted = Arc::clone(&admitted);
                    async move {
                        let mut world = lock(&world);
                        let known = world
                            .users
                            .iter()
                            .find(|(key, _)| *key == request.user_key)
                            .map(|(_, user_id)| *user_id);
                        let user_id = known.unwrap_or_else(|| {
                            let user_id = FIRST_USER + world.users.len() as u64;
                            world.users.push((request.user_key, user_id));
                            let name = request.authenticate.display_name.clone();
                            world.members.insert(user_id, member(user_id, &name));
                            user_id
                        });
                        // The picture the member signs in with: wanted
                        // when the server does not hold it.
                        let hash = request.authenticate.picture_sha512.clone();
                        let picture_wanted =
                            !hash.is_empty() && !world.pictures.contains_key(hash.as_ref());
                        if !hash.is_empty() && !picture_wanted {
                            world.set_picture(user_id, hash);
                        }
                        world.next_session += 1;
                        let session_id = world.next_session;
                        let ok = AuthOk {
                            user_id,
                            session_id,
                            picture_wanted,
                        };
                        let ready = ReadyFrames::split(world.ready(user_id))
                            .expect("the snapshot fits its frames");
                        let (outbox, frames) = mpsc::channel(OUTBOX);
                        world.sessions.insert(
                            session_id,
                            Session {
                                user_id,
                                connection: None,
                                outbox,
                            },
                        );
                        *admitted.lock().expect("the admission") =
                            Some((session_id, user_id, frames));
                        if known.is_none() {
                            let joined = world.members.get(&user_id).cloned();
                            world.broadcast_but(
                                event::Body::MemberJoined(v2::MemberJoined { member: joined }),
                                Some(session_id),
                            );
                        }
                        Admission::admit(ok, ready)
                    }
                }
            };
            let handshake = incoming.accept().handshake(&info, &mut policy).await;
            let taken = admitted.lock().expect("the admission").take();
            let (Ok(session), Some((session_id, user_id, frames))) = (handshake, taken) else {
                return;
            };
            if let Some(listed) = lock(&world).sessions.get_mut(&session_id) {
                listed.connection = Some(session.connection.clone());
            }
            serve(
                &world,
                session_id,
                user_id,
                session.connection,
                session.control_tx,
                session.control_rx,
                frames,
            )
            .await;
            lock(&world).sessions.remove(&session_id);
        });
    }
}

async fn serve(
    world: &Arc<Mutex<World>>,
    session_id: u64,
    user_id: u64,
    connection: Connection,
    mut tx: FrameWriter<ServerFrame>,
    mut rx: FrameReader<ClientFrame>,
    mut frames: mpsc::Receiver<ServerFrame>,
) {
    loop {
        tokio::select! {
            frame = rx.next() => match frame {
                Ok(Some(frame)) => lock(world).request(session_id, frame),
                Ok(None) | Err(_) => return,
            },
            Some(frame) = frames.recv() => {
                if tx.send(&frame).await.is_err() {
                    return;
                }
            }
            stream = connection.accept_stream() => match stream {
                Ok(stream) => {
                    let world = Arc::clone(world);
                    let connection = connection.clone();
                    tokio::spawn(async move {
                        // A stream that fails is its client's to report.
                        let _ = stream_of(&world, user_id, &connection, stream).await;
                    });
                }
                Err(_) => return,
            },
        }
    }
}

/// What a client writes on a transfer stream: a frame, then bytes.
struct Inbound {
    stream: RecvStream,
    buffer: BytesMut,
}

impl Inbound {
    async fn frame<M: parties_proto::prost::Message + Default>(
        &mut self,
    ) -> Result<Option<M>, StreamError> {
        loop {
            if let Ok(Some(message)) = FrameCodec::TRANSFER.decode_message::<M>(&mut self.buffer) {
                return Ok(Some(message));
            }
            match self.stream.read_chunk(4096).await? {
                Some(chunk) => self.buffer.extend_from_slice(&chunk),
                None => return Ok(None),
            }
        }
    }

    async fn bytes(&mut self, max: usize) -> Result<Option<Bytes>, StreamError> {
        if !self.buffer.is_empty() {
            let len = self.buffer.len().min(max);
            return Ok(Some(self.buffer.split_to(len).freeze()));
        }
        self.stream.read_chunk(max).await
    }
}

async fn reply<M: parties_proto::prost::Message>(
    send: &mut SendStream,
    message: &M,
) -> Result<(), StreamError> {
    let mut frame = BytesMut::new();
    FrameCodec::TRANSFER
        .encode(message, &mut frame)
        .expect("a reply fits a transfer frame");
    send.write_all(&frame).await
}

/// Waits while a hold applies and the connection lasts. Returns whether
/// the connection is still there.
async fn held(
    world: &Mutex<World>,
    connection: &Connection,
    applies: impl Fn(&Knobs) -> bool,
) -> bool {
    loop {
        if connection.close_reason().is_some() {
            return false;
        }
        if !applies(&lock(world).knobs) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Serves one stream a client opened.
async fn stream_of(
    world: &Mutex<World>,
    user_id: u64,
    connection: &Connection,
    stream: IncomingStream,
) -> Result<(), StreamError> {
    let Ok((stream_type, mut send, recv)) = stream.accept().await else {
        return Ok(());
    };
    match stream_type {
        StreamType::Bulk => {
            let mut reader = FrameReader::<ClientFrame>::new(recv, FrameCodec::BULK);
            let Ok(Some(request)) = reader.next().await else {
                return Ok(());
            };
            let frames = lock(world).bulk(user_id, &request);
            let mut writer = FrameWriter::<Response>::new(send, FrameCodec::BULK);
            for frame in &frames {
                if writer.send(frame).await.is_err() {
                    return Ok(());
                }
            }
            writer.stream_mut().finish()
        }
        StreamType::Upload => {
            let mut inbound = Inbound {
                stream: recv,
                buffer: BytesMut::new(),
            };
            let Some(header) = inbound.frame::<v2::UploadHeader>().await? else {
                return Ok(());
            };
            let token = header.token.to_vec();
            // Whether the token names an upload of this member, and how
            // much of it is held.
            let opened = {
                let mut world = lock(world);
                let asked_resume = header.resume;
                let offset = world
                    .uploads
                    .get_mut(&token)
                    .filter(|upload| upload.user_id == user_id && !upload.complete)
                    .map(|upload| {
                        if !asked_resume {
                            upload.data.clear();
                        }
                        (upload.data.len() as u64, upload.size)
                    });
                if let Some((offset, _)) = offset
                    && asked_resume
                {
                    world.asked.upload_resumes.push(offset);
                }
                offset
            };
            let Some((offset, size)) = opened else {
                let refused: v2::UploadReply = v2::UploadReply {
                    kind: Some(upload_reply::Kind::Refused(status(StatusCode::NotFound))),
                };
                reply(&mut send, &refused).await?;
                send.finish()?;
                inbound.stream.stop(StreamResetCode::NotAllowed);
                return Ok(());
            };
            reply(
                &mut send,
                &v2::UploadReply::from(v2::UploadAccepted { offset }),
            )
            .await?;

            let mut received = offset;
            let ended = loop {
                let hold = |knobs: &Knobs| knobs.hold_upload_at.is_some_and(|at| received >= at);
                if !held(world, connection, hold).await {
                    break Err(None);
                }
                if received >= size {
                    // One byte more than announced is refused as it
                    // arrives.
                    match inbound.bytes(1).await {
                        Ok(None) => break Ok(()),
                        Ok(Some(_)) => {
                            inbound.stream.stop(StreamResetCode::TooLarge);
                            break Err(Some(StreamResetCode::TooLarge));
                        }
                        Err(StreamError::Reset(code)) => break Err(Some(code)),
                        Err(_) => break Err(None),
                    }
                }
                let left = usize::try_from(size - received).unwrap_or(TRANSFER_CHUNK_LEN);
                match inbound.bytes(left.min(TRANSFER_CHUNK_LEN)).await {
                    Ok(Some(chunk)) => {
                        received += chunk.len() as u64;
                        if let Some(upload) = lock(world).uploads.get_mut(&token) {
                            upload.data.extend_from_slice(&chunk);
                        }
                    }
                    // The stream ended early: not a file, and not
                    // cancelled either.
                    Ok(None) => break Err(None),
                    Err(StreamError::Reset(code)) => break Err(Some(code)),
                    Err(_) => break Err(None),
                }
            };
            match ended {
                Ok(()) => {
                    // The bytes against the hash that was announced.
                    let completed = {
                        let mut world = lock(world);
                        let checked = world.uploads.get_mut(&token).map(|upload| {
                            let matches =
                                Sha512::digest(&upload.data).as_slice() == upload.sha512.as_ref();
                            upload.complete = matches;
                            matches.then(|| v2::Attachment {
                                id: upload.attachment_id,
                                name: upload.name.clone(),
                                size: upload.size,
                                media_type: upload.media_type.clone(),
                                sha512: upload.sha512.clone(),
                                width: 0,
                                height: 0,
                            })
                        });
                        if matches!(checked, Some(None)) {
                            world.uploads.remove(&token);
                        }
                        checked.flatten()
                    };
                    let answer = match completed {
                        Some(attachment) => v2::UploadReply::from(v2::UploadCompleted {
                            attachment: Some(attachment),
                        }),
                        None => v2::UploadReply {
                            kind: Some(upload_reply::Kind::Refused(status(StatusCode::Invalid))),
                        },
                    };
                    reply(&mut send, &answer).await?;
                    send.finish()
                }
                // Cancelled, or more than announced: the upload goes.
                Err(Some(code)) => {
                    let mut world = lock(world);
                    world.uploads.remove(&token);
                    if code == StreamResetCode::Cancelled {
                        world.asked.uploads_cancelled += 1;
                    }
                    Ok(())
                }
                // Interrupted: what arrived is kept for a resume.
                Err(None) => Ok(()),
            }
        }
        StreamType::Download => {
            let mut inbound = Inbound {
                stream: recv,
                buffer: BytesMut::new(),
            };
            let Some(header) = inbound.frame::<v2::DownloadHeader>().await? else {
                return Ok(());
            };
            let (file, knobs) = {
                let mut world = lock(world);
                world.asked.download_offsets.push(header.offset);
                (
                    world.files.get(&header.attachment_id).cloned(),
                    world.knobs.clone(),
                )
            };
            let refusal = match &file {
                None => Some(StatusCode::NotFound),
                Some((attachment, _)) if header.offset > attachment.size => {
                    Some(StatusCode::Invalid)
                }
                Some(_) => None,
            };
            let (Some((attachment, data)), None) = (file, refusal) else {
                let refused = v2::DownloadReply {
                    kind: Some(download_reply::Kind::Refused(status(
                        refusal.unwrap_or(StatusCode::NotFound),
                    ))),
                };
                reply(&mut send, &refused).await?;
                return send.finish();
            };
            let accepted = v2::DownloadReply::from(v2::DownloadAccepted {
                size: attachment.size,
                offset: header.offset,
                sha512: attachment.sha512.clone(),
            });
            reply(&mut send, &accepted).await?;
            let mut data = data.to_vec();
            if knobs.corrupt_download
                && let Some(byte) = data.last_mut()
            {
                *byte ^= 0xFF;
            }
            data.extend(core::iter::repeat_n(0x55, knobs.download_extra));
            let mut position = usize::try_from(header.offset).unwrap_or(usize::MAX);
            while position < data.len() {
                let sent = position as u64;
                let hold = |knobs: &Knobs| knobs.hold_download_at.is_some_and(|at| sent >= at);
                if !held(world, connection, hold).await {
                    return Ok(());
                }
                // Small pieces, so that a hold stops close to its mark.
                let end = data.len().min(position + 16 * 1024);
                send.write_all(&data[position..end]).await?;
                position = end;
            }
            send.finish()
        }
        StreamType::PictureUpload => {
            let mut inbound = Inbound {
                stream: recv,
                buffer: BytesMut::new(),
            };
            let Some(header) = inbound.frame::<v2::PictureUploadHeader>().await? else {
                return Ok(());
            };
            let mut data = Vec::new();
            while let Some(chunk) = inbound.bytes(TRANSFER_CHUNK_LEN).await? {
                data.extend_from_slice(&chunk);
                if data.len() > 128 * 1024 {
                    inbound.stream.stop(StreamResetCode::TooLarge);
                    return Ok(());
                }
            }
            let good = data.len() == header.size as usize
                && Sha512::digest(&data).as_slice() == header.sha512.as_ref();
            let answer = if good {
                let format = PictureFormat::try_from(header.format).unwrap_or_default();
                let mut world = lock(world);
                world
                    .pictures
                    .insert(header.sha512.to_vec(), (format, Bytes::from(data)));
                world.asked.pictures_uploaded += 1;
                world.set_picture(user_id, header.sha512);
                v2::UploadReply::from(v2::UploadCompleted { attachment: None })
            } else {
                v2::UploadReply {
                    kind: Some(upload_reply::Kind::Refused(status(StatusCode::Invalid))),
                }
            };
            reply(&mut send, &answer).await?;
            send.finish()
        }
        StreamType::Control | StreamType::VideoFrame => Ok(()),
    }
}
