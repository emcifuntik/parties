//! The requests of the area "Chat", the ledger of uploads, and retention
//! (`docs/rust-rewrite/03-protocol-v2.md` sections 5.4, 5.6 and 7).
//!
//! Messages live in the database and nowhere else: the world writes one
//! before it tells anyone, and reads one when a member asks. What it holds
//! in memory is the newest message of every channel, for the unread
//! markers, and the uploads that no message names yet.
//!
//! The server never parses the text of a message. Who a message notifies
//! is what its lists of mentions say; the text is kept as sent.
//!
//! | Request | What it does |
//! |---|---|
//! | `SendMessage` | Writes the message and hands it its finished uploads. Slow mode refuses with `RATE_LIMITED` and says when to try again |
//! | `EditMessage` | Replaces the text and the shown mentions of one's own message. Who was notified when it was sent stays |
//! | `DeleteMessage` | Removes the message for good, with its reactions and attachments. A reply to it shows `deleted` from then on |
//! | `AddReaction`, `RemoveReaction` | One row per member and emoji; at most 20 different emoji on a message |
//! | `PinMessage`, `UnpinMessage` | At most 50 pins a channel |
//! | `AckRead` | Moves the member's marker forward, never back, and not past the newest message |
//! | `Typing` | An event for the other sessions that see the channel; nothing is kept |
//! | `BeginUpload` | Reserves an attachment: the record with its token, counted against the member's limits and the file store's quota. A full store refuses the upload; announcing one never removes anything |
//!
//! # Files
//!
//! The bytes of an attachment are not the world's. The network part keeps
//! one file per attachment, named by the attachment's id, receives it on an
//! upload stream and sends it on a download stream. The world keeps the
//! record and decides: [`World::upload_ticket`] says whether an upload
//! stream may carry a token, [`World::upload_completed`] takes the file
//! into the ledger once the network part has every byte and has checked
//! the hash, [`World::download_ticket`] says whether a session may read an
//! attachment. Whenever a record goes, its id is in
//! `Outcome::removed_attachments` and the network part deletes the file.
//!
//! # Retention
//!
//! [`World::tick`] carries the retention settings out once an hour, in
//! steps of a bounded number of rows: messages older than
//! `message_retention_days` go with their attachments, attachments older
//! than `file_retention_days` go and leave their messages, the oldest
//! attachments go while the file store is over the setting
//! `file_storage_quota`, and audit entries older than
//! `audit_retention_days` go. No event is sent for any of it: a client
//! learns of it when it reads history again.
//!
//! Nothing is removed that no setting asks for. A setting at 0 removes
//! nothing, and the host's ceiling on the file store
//! (`[ceilings] max_file_storage_gb`) is no setting: it refuses new uploads
//! and never removes a file, however far over it a store is. Every step
//! that removed something writes an audit entry of the server, in the
//! transaction that removes: which setting, and how much went.

use std::collections::BTreeSet;

use parties_perm::{ChannelId, Permissions, RoleId, Timestamp, UserId, require};
use parties_proto::ids::{AttachmentId, EPOCH_UNIX_MS, MessageId, SEQUENCE_BITS, SessionId};
use parties_proto::limits::{
    CONTENT_HASH_LEN, MAX_ATTACHMENTS_PER_MESSAGE, MAX_MENTIONS_PER_MESSAGE, MAX_PENDING_UPLOADS,
    MAX_PINS_PER_CHANNEL, MAX_REACTIONS_PER_MESSAGE, UPLOAD_TOKEN_LEN,
};
use parties_proto::text;
use parties_proto::transfer::{TransferError, check_begin_upload};
use parties_proto::v2::{self, response::Payload};

use super::World;
use super::access::{Authorized, Reject, Reply, field};
use super::view::{wire_attachment, wire_mentions};
use crate::audit::{AuditAction, AuditChanges, AuditEntry, AuditTarget};
use crate::bounds::{DAY_MS, MIB, RETENTION_BATCH, RETENTION_CATCH_UP_MS, RETENTION_INTERVAL_MS};
use crate::model::{ChannelKind, ChannelState, PendingUpload};
use crate::outcome::Outcome;
use crate::storage::{
    Mentions, MessageHead, NewMessage, StoredAttachment, StoredMessage, SystemNotice, first_id_at,
};

/// The field of the audit entry of a retention step that names the setting
/// the step carried out.
pub const RETENTION_FIELD: &str = "retention";

/// The audit entry of a retention step with what the step removed.
fn counted(mut entry: AuditEntry, removed: &[(&str, u64)]) -> AuditEntry {
    let mut changes = AuditChanges::new();
    for (field, count) in removed {
        changes.set(field, count);
    }
    entry.changes.extend(changes.into_vec());
    entry
}

/// The media type of a file whose uploader named none, and of one in whose
/// content the network part found none.
const UNKNOWN_MEDIA_TYPE: &str = "application/octet-stream";

/// What an upload stream may carry: the answer of
/// [`World::upload_ticket`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploadTicket {
    /// The attachment the upload becomes. It names the file.
    pub attachment: AttachmentId,
    /// The exact length of the file in bytes.
    pub size: u64,
    /// SHA-512 of the file, as the member announced it. The network part
    /// checks what it received against it.
    pub sha512: [u8; CONTENT_HASH_LEN],
}

/// What a download stream sends: the answer of [`World::download_ticket`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DownloadTicket {
    /// The attachment. It names the file.
    pub attachment: AttachmentId,
    /// The length of the file in bytes.
    pub size: u64,
    /// SHA-512 of the file.
    pub sha512: [u8; CONTENT_HASH_LEN],
}

/// When an identifier was assigned: identifiers carry the time in their
/// upper bits.
const fn assigned_at(id: u64) -> Timestamp {
    Timestamp((id >> SEQUENCE_BITS).saturating_add(EPOCH_UNIX_MS))
}

/// A number of days as milliseconds.
const fn days(days: u32) -> u64 {
    (days as u64).saturating_mul(DAY_MS)
}

/// A number of mebibytes as bytes.
const fn mib(mib: u32) -> u64 {
    (mib as u64).saturating_mul(MIB)
}

impl World {
    // ------------------------------------------------------------------
    // Shared parts
    // ------------------------------------------------------------------

    /// The channel a chat request was authorized in. A category has no
    /// chat.
    fn chat_channel(&self, auth: &Authorized) -> Result<&ChannelState, Reject> {
        let channel = auth
            .channel()
            .and_then(|channel| self.d.channels.get(&channel))
            .ok_or_else(Reject::not_found)?;
        if channel.kind == ChannelKind::Category {
            return Err(Reject::invalid("channel_id: a category has no chat"));
        }
        Ok(channel)
    }

    /// The message a request was authorized for.
    fn named_message(auth: &Authorized) -> Result<MessageHead, Reject> {
        auth.message().ok_or_else(Reject::not_found)
    }

    /// The mentions of a message, as they are stored: without what names
    /// nobody, and refused when they notify more people than the member
    /// may (`MentionEveryone` for everyone and for a role that is not
    /// mentionable).
    fn mentions(
        &self,
        auth: &Authorized,
        mentions: Option<&v2::Mentions>,
    ) -> Result<Mentions, Reject> {
        let Some(mentions) = mentions else {
            return Ok(Mentions::default());
        };
        if mentions.user_ids.len() + mentions.role_ids.len() > MAX_MENTIONS_PER_MESSAGE {
            return Err(Reject::invalid("mentions: more than a message can have"));
        }
        let users: BTreeSet<UserId> = mentions
            .user_ids
            .iter()
            .map(|id| UserId(*id))
            .filter(|user| self.d.members.contains_key(user))
            .collect();
        let roles: BTreeSet<RoleId> = mentions
            .role_ids
            .iter()
            .map(|id| RoleId(*id))
            .filter(|role| self.d.roles.contains_key(role))
            .collect();
        let whole_role = roles
            .iter()
            .filter_map(|role| self.d.roles.get(role))
            .any(|role| !role.mentionable || role.role.id == self.everyone);
        if mentions.everyone || whole_role {
            require(auth.held(), Permissions::MENTION_EVERYONE)?;
        }
        Ok(Mentions {
            users: users.into_iter().collect(),
            roles: roles.into_iter().collect(),
            everyone: mentions.everyone,
        })
    }

    /// Reads a message back as `viewer` is sent it.
    fn stored_message(
        &mut self,
        message: MessageId,
        viewer: Option<UserId>,
    ) -> Result<StoredMessage, Reject> {
        self.read(|storage| storage.message(message, viewer))?
            .ok_or_else(Reject::not_found)
    }

    /// Brings the newest message of a channel up to date after messages
    /// went.
    fn refresh_last_message(&mut self, channel: ChannelId) {
        match self.read(|storage| storage.last_message_in(channel)) {
            Ok(Some(newest)) => {
                self.last_messages.insert(channel, newest);
            }
            Ok(None) => {
                self.last_messages.remove(&channel);
            }
            // The failure is in the outcome. The marker of the channel
            // points at a message that is gone until the next message.
            Err(_) => {}
        }
    }

    // ------------------------------------------------------------------
    // Messages
    // ------------------------------------------------------------------

    /// `SendMessage`.
    pub(super) fn send_message(
        &mut self,
        auth: &Authorized,
        request: &v2::SendMessage,
    ) -> Result<Reply, Reject> {
        let now = self.now;
        let user = auth.user();
        let state = self.chat_channel(auth)?;
        let channel = state.id;
        let slow_mode = u64::from(state.slow_mode_seconds) * 1000;

        // The attachments: finished uploads of this member for this
        // channel.
        if request.attachment_ids.len() > MAX_ATTACHMENTS_PER_MESSAGE {
            return Err(Reject::invalid("attachment_ids: more than ten"));
        }
        let attachments: Vec<AttachmentId> = request
            .attachment_ids
            .iter()
            .map(|id| AttachmentId(*id))
            .collect();
        if attachments.iter().collect::<BTreeSet<_>>().len() != attachments.len() {
            return Err(Reject::invalid("attachment_ids: a file is named twice"));
        }
        if !attachments.is_empty() {
            require(auth.held(), Permissions::ATTACH_FILES)?;
        }
        for attachment in &attachments {
            let upload = self
                .d
                .uploads
                .get(attachment)
                .filter(|upload| upload.uploader == user && upload.channel == channel)
                .ok_or_else(Reject::not_found)?;
            if !upload.complete {
                return Err(Reject::precondition(
                    "attachment_ids: an upload is not complete",
                ));
            }
        }

        let max_chars = text::max_message_chars(self.d.settings.max_message_chars);
        text::message(&request.text, max_chars, attachments.len())
            .map_err(|error| Reject::invalid(&format!("text: {error}")))?;
        let mentions = self.mentions(auth, request.mentions.as_ref())?;

        let reply_to = match request.reply_to_id {
            0 => None,
            id => {
                // The reply shows the start of the original, to its author
                // first of all.
                require(auth.held(), Permissions::READ_MESSAGE_HISTORY)?;
                let original = self
                    .read(|storage| storage.message_head(MessageId(id)))?
                    .filter(|original| original.channel == channel)
                    .ok_or_else(Reject::not_found)?;
                Some(original.id)
            }
        };

        // Slow mode counts from the member's last message in the channel.
        if slow_mode > 0 && !auth.held().contains(Permissions::BYPASS_SLOW_MODE) {
            let last = self.read(|storage| storage.last_message_of(channel, user))?;
            let free_at = last.map_or(0, |last| assigned_at(last.0).0.saturating_add(slow_mode));
            if free_at > now.0 {
                return Err(Reject::slow_down(free_at - now.0));
            }
        }

        let id = MessageId(self.next_id());
        self.persist(|tx| {
            tx.insert_message(&NewMessage {
                id,
                channel,
                author: Some(user),
                text: &request.text,
                reply_to,
                mentions: &mentions,
                attachments: &attachments,
                system: None,
            })
        })?;
        for attachment in &attachments {
            self.d.uploads.remove(attachment);
            self.carried.remove(attachment);
        }
        if !attachments.is_empty() {
            self.deadline = None;
        }
        self.last_messages.insert(channel, id);

        let message = self.stored_message(id, None)?;
        self.emit_message_created(&message);
        Ok(Reply::Message(Box::new(message), Payload::SendMessage))
    }

    /// Writes a message of the server into a channel and tells the
    /// sessions that see it. A failure is in the outcome: what the notice
    /// is about has happened either way.
    pub(super) fn post_notice(&mut self, channel: ChannelId, notice: SystemNotice) {
        let id = MessageId(self.next_id());
        let written = self.persist(|tx| {
            tx.insert_message(&NewMessage {
                id,
                channel,
                author: None,
                text: "",
                reply_to: None,
                mentions: &Mentions::default(),
                attachments: &[],
                system: Some(notice),
            })
        });
        if written.is_err() {
            return;
        }
        self.last_messages.insert(channel, id);
        if let Ok(message) = self.stored_message(id, None) {
            self.emit_message_created(&message);
        }
    }

    /// `EditMessage`: the text and the shown mentions of one's own
    /// message.
    pub(super) fn edit_message(
        &mut self,
        auth: &Authorized,
        request: &v2::EditMessage,
    ) -> Result<Reply, Reject> {
        let user = auth.user();
        let head = Self::named_message(auth)?;
        if head.author != Some(user) {
            return Err(Reject::not_allowed("only its author edits a message"));
        }
        let current = self.stored_message(head.id, Some(user))?;
        let max_chars = text::max_message_chars(self.d.settings.max_message_chars);
        text::message(&request.text, max_chars, current.attachments.len())
            .map_err(|error| Reject::invalid(&format!("text: {error}")))?;
        let mentions = self.mentions(auth, request.mentions.as_ref())?;
        if current.text == request.text && current.mentions == mentions {
            return Ok(Reply::Message(Box::new(current), Payload::EditMessage));
        }
        let now = self.now;
        self.persist(|tx| tx.edit_message(head.id, &request.text, &mentions, now))?;
        self.emit_message_updated(
            head.channel,
            head.id,
            Some(v2::MessageEdit {
                text: request.text.clone(),
                mentions: Some(wire_mentions(&mentions)),
                edited_at_ms: now.0,
            }),
            None,
        );
        let message = self.stored_message(head.id, Some(user))?;
        Ok(Reply::Message(Box::new(message), Payload::EditMessage))
    }

    /// `DeleteMessage`: one's own, or with `ManageMessages` anyone's. Only
    /// the second is recorded in the audit log.
    pub(super) fn delete_message(
        &mut self,
        auth: &Authorized,
        reason: &str,
    ) -> Result<Reply, Reject> {
        let head = Self::named_message(auth)?;
        let own = head.author == Some(auth.user());
        if !own {
            require(auth.held(), Permissions::MANAGE_MESSAGES)?;
        }
        let files = self.read(|storage| storage.attachments_of_message(head.id))?;
        let entry = (!own).then(|| {
            let mut changes = AuditChanges::new();
            changes.set("channel_id", head.channel.0);
            changes.set("author_id", head.author.map_or(0, |author| author.0));
            self.audit_by(
                auth,
                AuditAction::MessageDeleted,
                AuditTarget::Message(head.id),
                changes,
                reason,
            )
        });
        self.persist(|tx| {
            tx.delete_message(head.id)?;
            entry.as_ref().map_or(Ok(()), |entry| tx.audit(entry))
        })?;
        self.removed_attachments.extend(files);
        if self.last_messages.get(&head.channel) == Some(&head.id) {
            self.refresh_last_message(head.channel);
        }
        self.emit_message_deleted(head.channel, head.id);
        Ok(Reply::Empty)
    }

    /// `PinMessage` and `UnpinMessage`.
    pub(super) fn set_pinned(
        &mut self,
        auth: &Authorized,
        pinned: bool,
        reason: &str,
    ) -> Result<Reply, Reject> {
        let head = Self::named_message(auth)?;
        if head.pinned == pinned {
            return Ok(Reply::Empty);
        }
        if pinned {
            let pins = self.read(|storage| storage.pin_count(head.channel))?;
            if pins >= MAX_PINS_PER_CHANNEL {
                return Err(Reject::limit("the channel has as many pins as it can"));
            }
        }
        let mut changes = AuditChanges::new();
        changes.set("channel_id", head.channel.0);
        let action = if pinned {
            AuditAction::MessagePinned
        } else {
            AuditAction::MessageUnpinned
        };
        let entry = self.audit_by(auth, action, AuditTarget::Message(head.id), changes, reason);
        self.persist(|tx| {
            tx.set_pinned(head.id, pinned)?;
            tx.audit(&entry)
        })?;
        self.emit_message_updated(head.channel, head.id, None, Some(pinned));
        Ok(Reply::Empty)
    }

    // ------------------------------------------------------------------
    // Reactions
    // ------------------------------------------------------------------

    /// `AddReaction`. An emoji the message does not have yet needs
    /// `AddReactions`; joining one that is there needs `AddReactions` or
    /// `SendMessages`, so that a member who can only read cannot react.
    pub(super) fn add_reaction(
        &mut self,
        auth: &Authorized,
        request: &v2::AddReaction,
    ) -> Result<Reply, Reject> {
        let user = auth.user();
        let head = Self::named_message(auth)?;
        text::reaction_emoji(&request.emoji)
            .map_err(|error| Reject::invalid(&format!("emoji: {error}")))?;
        let (count, mine, distinct) =
            self.read(|storage| storage.reaction_state(head.id, &request.emoji, user))?;
        if mine {
            return Ok(Reply::Empty);
        }
        let held = auth.held();
        if count == 0 || !held.contains(Permissions::SEND_MESSAGES) {
            require(held, Permissions::ADD_REACTIONS)?;
        }
        if count == 0 && distinct >= MAX_REACTIONS_PER_MESSAGE {
            return Err(Reject::limit(
                "the message has as many different reactions as it can",
            ));
        }
        self.persist(|tx| tx.add_reaction(head.id, &request.emoji, user))?;
        self.emit_reaction(
            head.channel,
            head.id,
            &request.emoji,
            user,
            true,
            count.saturating_add(1),
        );
        Ok(Reply::Empty)
    }

    /// `RemoveReaction`: one's own, or with `ManageMessages` someone
    /// else's.
    pub(super) fn remove_reaction(
        &mut self,
        auth: &Authorized,
        request: &v2::RemoveReaction,
    ) -> Result<Reply, Reject> {
        let head = Self::named_message(auth)?;
        text::reaction_emoji(&request.emoji)
            .map_err(|error| Reject::invalid(&format!("emoji: {error}")))?;
        let user = match request.user_id {
            0 => auth.user(),
            id => UserId(id),
        };
        if user != auth.user() {
            require(auth.held(), Permissions::MANAGE_MESSAGES)?;
        }
        let (count, theirs, _) =
            self.read(|storage| storage.reaction_state(head.id, &request.emoji, user))?;
        if !theirs {
            return Ok(Reply::Empty);
        }
        self.persist(|tx| tx.remove_reaction(head.id, &request.emoji, user))?;
        self.emit_reaction(
            head.channel,
            head.id,
            &request.emoji,
            user,
            false,
            count.saturating_sub(1),
        );
        Ok(Reply::Empty)
    }

    // ------------------------------------------------------------------
    // Read markers and typing
    // ------------------------------------------------------------------

    /// `AckRead`: the marker moves forward to the message named, and not
    /// past the newest message of the channel. The database keeps the
    /// greater of the old and the new marker.
    pub(super) fn ack_read(
        &mut self,
        auth: &Authorized,
        request: v2::AckRead,
    ) -> Result<Reply, Reject> {
        let channel = self.chat_channel(auth)?.id;
        let newest = self
            .last_messages
            .get(&channel)
            .map_or(0, |newest| newest.0);
        let marker = request.message_id.min(newest);
        if marker == 0 {
            return Ok(Reply::Empty);
        }
        let user = auth.user();
        self.persist(|tx| tx.put_read_state(user, channel, MessageId(marker)))?;
        Ok(Reply::Empty)
    }

    /// `Typing`.
    pub(super) fn typing(&mut self, auth: &Authorized) -> Result<Reply, Reject> {
        let channel = self.chat_channel(auth)?.id;
        self.emit_typing(channel, auth.user(), auth.session());
        Ok(Reply::Empty)
    }

    // ------------------------------------------------------------------
    // Uploads
    // ------------------------------------------------------------------

    /// The most the file store may hold before a new upload is refused,
    /// in bytes: the smaller of the setting and the host's ceiling. `None`
    /// when neither is set.
    fn file_quota(&self) -> Option<u64> {
        match (
            self.d.settings.file_storage_quota,
            self.config.max_file_storage,
        ) {
            (0, 0) => None,
            (0, ceiling) => Some(mib(ceiling)),
            (quota, 0) => Some(mib(quota)),
            (quota, ceiling) => Some(mib(quota.min(ceiling))),
        }
    }

    /// `BeginUpload`: reserves an attachment. The size is counted against
    /// the member's upload limit and daily quota in that channel, against
    /// the uploads the member has under way, and against the file store's
    /// quota. A store without room refuses the upload: announcing one
    /// removes nothing, so no member makes room for a file of theirs with
    /// the files of others.
    pub(super) fn begin_upload(
        &mut self,
        auth: &Authorized,
        request: &v2::BeginUpload,
    ) -> Result<Reply, Reject> {
        let now = self.now;
        let user = auth.user();
        let state = self.chat_channel(auth)?;
        let channel = state.id;
        let limits = self
            .perm(user)
            .ok_or_else(|| Reject::precondition("the session has no member"))?
            .limits_in(state);

        let name = field("name", text::file_name(&request.name))?;
        let media_type = if request.media_type.is_empty() {
            UNKNOWN_MEDIA_TYPE.to_owned()
        } else {
            text::media_type(&request.media_type)
                .map_err(|error| Reject::invalid(&format!("media_type: {error}")))?;
            request.media_type.clone()
        };
        check_begin_upload(request, mib(limits.max_upload_size)).map_err(|error| match error {
            TransferError::BadSize { .. } => Reject::limit("size: above the member's upload limit"),
            _ => Reject::invalid("sha512: not a SHA-512"),
        })?;
        let sha512 = <[u8; CONTENT_HASH_LEN]>::try_from(request.sha512.as_ref())
            .map_err(|_| Reject::invalid("sha512: not a SHA-512"))?;

        let pending = self
            .d
            .uploads
            .values()
            .filter(|upload| upload.uploader == user)
            .count();
        if pending >= MAX_PENDING_UPLOADS {
            return Err(Reject::limit(
                "the member has as many uploads under way as they can",
            ));
        }
        let since = Timestamp(now.0.saturating_sub(DAY_MS));
        let today = self.read(|storage| storage.uploaded_bytes_since(user, since))?;
        if today.saturating_add(request.size) > mib(limits.daily_upload_quota) {
            return Err(Reject::limit("size: above the member's daily upload quota"));
        }
        if let Some(quota) = self.file_quota() {
            let held = self.read(|storage| storage.file_bytes())?;
            if held.saturating_add(request.size) > quota {
                return Err(Reject::limit("the file store is full"));
            }
        }

        let mut token = [0; UPLOAD_TOKEN_LEN];
        getrandom::fill(&mut token).map_err(|_| Reject::internal())?;
        let upload = PendingUpload {
            id: AttachmentId(self.next_id()),
            channel,
            uploader: user,
            name,
            size: request.size,
            media_type,
            sha512,
            width: request.width,
            height: request.height,
            token,
            complete: false,
            created_at: now,
            touched_at: now,
        };
        self.persist(|tx| tx.put_upload(&upload))?;
        self.d.uploads.insert(upload.id, upload);
        self.deadline = None;
        Ok(Reply::from(Payload::BeginUpload(v2::BeginUploadResult {
            token: token.to_vec().into(),
        })))
    }

    /// Drops the record of an upload that no message names. The network
    /// part removes the file.
    fn drop_upload(&mut self, upload: AttachmentId) -> Result<(), Reject> {
        self.persist(|tx| tx.delete_attachment(upload))?;
        self.d.uploads.remove(&upload);
        self.carried.remove(&upload);
        self.removed_attachments.push(upload);
        self.deadline = None;
        Ok(())
    }

    /// The stream that carried an upload ended without completing it: the
    /// ten minutes of an idle upload count from now.
    pub(super) fn release_upload(&mut self, upload: AttachmentId) {
        if self.carried.remove(&upload).is_none() {
            return;
        }
        let Some(mut record) = self.d.uploads.get(&upload).cloned() else {
            return;
        };
        record.touched_at = self.now;
        // A failure is in the outcome; memory keeps the old time, which
        // only makes the upload run out sooner.
        if self.persist(|tx| tx.put_upload(&record)).is_ok() {
            self.d.uploads.insert(upload, record);
        }
        self.deadline = None;
    }

    /// Drops the uploads that ran out of time.
    pub(super) fn expire_uploads(&mut self) {
        let now = self.now;
        let over: Vec<AttachmentId> = self
            .d
            .uploads
            .values()
            .filter(|upload| self.upload_expiry(upload).is_some_and(|at| at <= now))
            .map(|upload| upload.id)
            .collect();
        for upload in over {
            // A failure is in the outcome; the upload is tried again with
            // the next thing that becomes due.
            let _ = self.drop_upload(upload);
        }
    }

    fn upload_ticket_inner(
        &mut self,
        session: SessionId,
        token: &[u8; UPLOAD_TOKEN_LEN],
    ) -> Result<UploadTicket, Reject> {
        let user = self.session_user(session).ok_or_else(Reject::not_found)?;
        // A token of someone else names nothing.
        let mut upload = self
            .d
            .uploads
            .values()
            .find(|upload| upload.uploader == user && !upload.complete && upload.token == *token)
            .cloned()
            .ok_or_else(Reject::not_found)?;
        let held = self
            .perm(user)
            .zip(self.d.channels.get(&upload.channel))
            .map_or(Permissions::EMPTY, |(perm, channel)| {
                perm.in_channel(channel, self.now)
            });
        require(held, Permissions::VIEW_CHANNEL | Permissions::ATTACH_FILES)?;
        upload.touched_at = self.now;
        self.persist(|tx| tx.put_upload(&upload))?;
        let ticket = UploadTicket {
            attachment: upload.id,
            size: upload.size,
            sha512: upload.sha512,
        };
        self.carried.insert(upload.id, session);
        self.d.uploads.insert(upload.id, upload);
        self.deadline = None;
        Ok(ticket)
    }

    /// An upload stream of `session` opened with `token`: whether it may
    /// carry the file, and which file it is. From now on the upload is
    /// carried by a stream of that session and does not run out of time,
    /// until the network part reports how the stream ended:
    /// [`World::upload_completed`], [`World::upload_interrupted`] or
    /// [`World::upload_cancelled`]. A session that ends interrupts its
    /// uploads by itself.
    ///
    /// # Errors
    ///
    /// The status of the `refused` reply: `NOT_FOUND` for a token that
    /// names no upload of this member that is still open,
    /// `PERMISSION_DENIED` when the member may no longer attach files in
    /// the channel, `INTERNAL` when the database failed.
    pub fn upload_ticket(
        &mut self,
        session: SessionId,
        token: &[u8; UPLOAD_TOKEN_LEN],
        now: Timestamp,
    ) -> (Result<UploadTicket, v2::Status>, Outcome) {
        self.begin(now);
        let result = self.upload_ticket_inner(session, token);
        (result.map_err(Reject::into_status), self.finish())
    }

    fn upload_completed_inner(
        &mut self,
        attachment: AttachmentId,
        media_type: &str,
    ) -> Result<v2::Attachment, Reject> {
        let mut upload = self
            .d
            .uploads
            .get(&attachment)
            .cloned()
            .ok_or_else(Reject::not_found)?;
        upload.complete = true;
        upload.touched_at = self.now;
        upload.media_type = if text::media_type(media_type).is_ok() {
            media_type.to_owned()
        } else {
            UNKNOWN_MEDIA_TYPE.to_owned()
        };
        self.persist(|tx| tx.put_upload(&upload))?;
        let file = wire_attachment(&StoredAttachment {
            id: upload.id,
            name: upload.name.clone(),
            size: upload.size,
            media_type: upload.media_type.clone(),
            sha512: upload.sha512,
            width: upload.width,
            height: upload.height,
        });
        self.carried.remove(&attachment);
        self.d.uploads.insert(attachment, upload);
        self.deadline = None;
        Ok(file)
    }

    /// Every byte of an upload arrived, and the network part has checked
    /// that the file has the announced length and hash. `media_type` is
    /// what the network part found in the content; text that is no media
    /// type is recorded as `application/octet-stream`. The upload can be
    /// named in a message from now on, for an hour.
    ///
    /// Returns the attachment for `UploadCompleted`.
    ///
    /// # Errors
    ///
    /// The status of the `refused` reply: `NOT_FOUND` when the record is
    /// gone (the channel was deleted meanwhile, the member was removed);
    /// the network part then deletes the file. `INTERNAL` when the
    /// database failed.
    pub fn upload_completed(
        &mut self,
        attachment: AttachmentId,
        media_type: &str,
        now: Timestamp,
    ) -> (Result<v2::Attachment, v2::Status>, Outcome) {
        self.begin(now);
        let result = self.upload_completed_inner(attachment, media_type);
        (result.map_err(Reject::into_status), self.finish())
    }

    /// The stream that carried an upload ended before the file was whole,
    /// without cancelling it: the connection was lost, the stream was
    /// reset with a code other than `CANCELLED`. The upload can be resumed
    /// with its token for ten minutes from now.
    pub fn upload_interrupted(&mut self, attachment: AttachmentId, now: Timestamp) -> Outcome {
        self.begin(now);
        self.release_upload(attachment);
        self.finish()
    }

    /// An upload was cancelled, or its content failed the checks of the
    /// network part (a wrong hash, more bytes than announced). The record
    /// goes, the token is spent, and the id is in
    /// `Outcome::removed_attachments`. Does nothing for an upload a
    /// message already names.
    pub fn upload_cancelled(&mut self, attachment: AttachmentId, now: Timestamp) -> Outcome {
        self.begin(now);
        if self.d.uploads.contains_key(&attachment) {
            // A failure is in the outcome; the upload then runs out of
            // time by itself.
            let _ = self.drop_upload(attachment);
        }
        self.finish()
    }

    fn download_ticket_inner(
        &mut self,
        session: SessionId,
        attachment: AttachmentId,
    ) -> Result<DownloadTicket, Reject> {
        let user = self.session_user(session).ok_or_else(Reject::not_found)?;
        let file = self
            .read(|storage| storage.stored_file(attachment))?
            .ok_or_else(Reject::not_found)?;
        let held = self
            .perm(user)
            .zip(self.d.channels.get(&file.channel))
            .map_or(Permissions::EMPTY, |(perm, channel)| {
                perm.in_channel(channel, self.now)
            });
        // What the member may not read does not exist for them.
        if !held.contains(Permissions::VIEW_CHANNEL | Permissions::READ_MESSAGE_HISTORY) {
            return Err(Reject::not_found());
        }
        Ok(DownloadTicket {
            attachment: file.id,
            size: file.size,
            sha512: file.sha512,
        })
    }

    /// A download stream of `session` asks for an attachment: whether the
    /// session may read it, and what the file is. An attachment is
    /// readable once a message names it, by the members who hold
    /// `ViewChannel` and `ReadMessageHistory` in the message's channel.
    /// The offset of the request is the network part's to check against
    /// the size.
    ///
    /// # Errors
    ///
    /// The status of the `refused` reply: `NOT_FOUND` for an attachment
    /// that does not exist, that no message names, or that the member may
    /// not read; `INTERNAL` when the database failed.
    pub fn download_ticket(
        &mut self,
        session: SessionId,
        attachment: AttachmentId,
        now: Timestamp,
    ) -> (Result<DownloadTicket, v2::Status>, Outcome) {
        self.begin(now);
        let result = self.download_ticket_inner(session, attachment);
        (result.map_err(Reject::into_status), self.finish())
    }

    // ------------------------------------------------------------------
    // Retention
    // ------------------------------------------------------------------

    /// Whether the server has something to remove by age or by size: a
    /// retention setting that is not 0. The host's ceiling on the file
    /// store is none: it only refuses uploads.
    pub(super) fn has_retention(&self) -> bool {
        self.d.settings.has_retention()
    }

    /// The audit entry of one retention step: an action of the server on
    /// itself, which names the setting that asked for it. What the step
    /// removed is added once it is known ([`counted`]).
    fn retention_entry(&mut self, setting: &str) -> AuditEntry {
        let mut changes = AuditChanges::new();
        changes.set(RETENTION_FIELD, setting);
        self.audit_entry(
            None,
            AuditAction::ServerUpdated,
            AuditTarget::Server,
            changes,
            "",
        )
    }

    /// Removes the oldest attachments that messages name until the file
    /// store holds at most `target` bytes, which is the setting
    /// `file_storage_quota`, and records what it removed in the audit log.
    /// Returns whether it is still over: what is left are uploads no
    /// message names yet, or the step reached its bound.
    fn trim_file_store(&mut self, target: u64) -> Result<bool, Reject> {
        let mut held = self.read(|storage| storage.file_bytes())?;
        if held <= target {
            return Ok(false);
        }
        let oldest = self.read(|storage| storage.oldest_attachments(RETENTION_BATCH))?;
        let mut removed = Vec::new();
        let mut freed = 0u64;
        for (attachment, size) in oldest {
            if held <= target {
                break;
            }
            held = held.saturating_sub(size);
            freed = freed.saturating_add(size);
            removed.push(attachment);
        }
        if !removed.is_empty() {
            let entry = counted(
                self.retention_entry("file_storage_quota"),
                &[
                    ("removed_attachments", removed.len() as u64),
                    ("removed_bytes", freed),
                ],
            );
            self.persist(|tx| {
                removed
                    .iter()
                    .try_for_each(|attachment| tx.delete_attachment(*attachment))?;
                tx.audit(&entry)
            })?;
            self.removed_attachments.extend(removed);
        }
        Ok(held > target)
    }

    /// Carries the retention settings out, one bounded step of each. A
    /// step that reached its bound is followed by the next one a second
    /// later; otherwise the settings are carried out again in an hour. A
    /// failure is in the outcome and the step is tried again then. A step
    /// that removed something writes an audit entry with what it removed.
    pub(super) fn run_retention(&mut self) {
        let now = self.now;
        let settings = self.d.settings.clone();
        let before = |age: u32| first_id_at(Timestamp(now.0.saturating_sub(days(age))));
        let mut more = false;

        if settings.message_retention_days != 0 {
            let before = before(settings.message_retention_days);
            let entry = self.retention_entry("message_retention_days");
            let step = self
                .read(|storage| storage.attachments_of_messages_before(before, RETENTION_BATCH))
                .and_then(|files| {
                    let removed = self.persist(|tx| {
                        let removed = tx.delete_messages_before(before, RETENTION_BATCH)?;
                        if removed > 0 {
                            tx.audit(&counted(
                                entry,
                                &[
                                    ("removed_messages", removed as u64),
                                    ("removed_attachments", files.len() as u64),
                                ],
                            ))?;
                        }
                        Ok(removed)
                    })?;
                    Ok((files, removed))
                });
            if let Ok((files, removed)) = step {
                self.removed_attachments.extend(files);
                more |= removed >= RETENTION_BATCH;
                if removed > 0 {
                    // The newest message of a quiet channel may be gone.
                    if let Ok(newest) = self.read(|storage| storage.last_message_ids()) {
                        self.last_messages = newest;
                    }
                }
            }
        }
        if settings.file_retention_days != 0 {
            let before = before(settings.file_retention_days);
            let entry = self.retention_entry("file_retention_days");
            let step = self
                .read(|storage| storage.attachments_before(before, RETENTION_BATCH))
                .and_then(|files| {
                    if files.is_empty() {
                        return Ok(files);
                    }
                    let entry = counted(entry, &[("removed_attachments", files.len() as u64)]);
                    self.persist(|tx| {
                        files
                            .iter()
                            .try_for_each(|attachment| tx.delete_attachment(*attachment))?;
                        tx.audit(&entry)
                    })?;
                    Ok(files)
                });
            if let Ok(files) = step {
                more |= files.len() >= RETENTION_BATCH;
                self.removed_attachments.extend(files);
            }
        }
        // The setting, and only the setting: the host's ceiling refuses
        // uploads and removes nothing, so a store that is over it (after
        // an import, or after the host lowered it) keeps every file.
        if settings.file_storage_quota != 0 {
            // Still over after a step: either the step reached its bound,
            // or what is left are uploads under way, which run out by
            // themselves. Only the first is worth another step.
            let before = self.removed_attachments.len();
            if self
                .trim_file_store(mib(settings.file_storage_quota))
                .unwrap_or(false)
            {
                more |= self.removed_attachments.len() - before >= RETENTION_BATCH;
            }
        }
        if settings.audit_retention_days != 0 {
            let before = before(settings.audit_retention_days);
            let entry = self.retention_entry("audit_retention_days");
            let step = self.persist(|tx| {
                let removed = tx.delete_audit_before(before, RETENTION_BATCH)?;
                if removed > 0 {
                    tx.audit(&counted(
                        entry,
                        &[("removed_audit_entries", removed as u64)],
                    ))?;
                }
                Ok(removed)
            });
            if let Ok(removed) = step {
                more |= removed >= RETENTION_BATCH;
            }
        }

        let wait = if more {
            RETENTION_CATCH_UP_MS
        } else {
            RETENTION_INTERVAL_MS
        };
        self.retention_due = Timestamp(now.0.saturating_add(wait));
        self.deadline = None;
    }

    /// The retention settings changed: they are carried out with the next
    /// call that comes later than this one.
    pub(super) fn retention_changed(&mut self) {
        self.retention_due = Timestamp(self.now.0.saturating_add(1));
        self.deadline = None;
    }

    /// What a channel takes with it when it is deleted: the files of its
    /// messages and the uploads announced for it. Call before the channel
    /// row goes; the rows of the messages and attachments go with it.
    pub(super) fn channel_files(
        &mut self,
        channel: ChannelId,
    ) -> Result<Vec<AttachmentId>, Reject> {
        self.read(|storage| storage.attachments_of_channel(channel))
    }

    /// Forgets the chat of a channel that was deleted. `files` is what
    /// [`World::channel_files`] returned.
    pub(super) fn forget_chat(&mut self, channel: ChannelId, files: Vec<AttachmentId>) {
        self.last_messages.remove(&channel);
        for file in &files {
            self.d.uploads.remove(file);
            self.carried.remove(file);
        }
        self.removed_attachments.extend(files);
        self.deadline = None;
    }
}
