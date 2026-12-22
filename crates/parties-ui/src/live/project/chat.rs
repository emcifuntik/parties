//! The chat panel: the window of the open chat, as the rows the panel
//! draws.
//!
//! The engine keeps a bounded run of a channel's messages
//! ([`ChatData`]); this turns it into the list the panel shows, whole, each
//! time something changed. The list has at most a few hundred rows.
//!
//! Every text of a message is text of another member: it is shown as it
//! is. The one thing read in it is the place of a mention, which the
//! protocol writes `<@id>` so that a client can show the name the member
//! has now.
//!
//! # Mentions
//!
//! A mention is what the lists of a message say (`v2::Mentions`); the
//! text only holds its place, `<@id>` for a member and `<@&id>` for a
//! role. "Everyone" has no place in the text: the composer writes
//! [`EVERYONE_TEXT`] there, as text. The window shows a place as `@name`
//! ([`shown_text`]), offers who can be named in a channel
//! ([`mention_rows`]), and turns a message that is being changed back
//! into what the composer shows ([`composed`]).
//!
//! # Pictures
//!
//! A file of a message that says it is an image, and is short enough
//! ([`preview_candidate`]), is drawn as a picture once the driver has made
//! a small copy of it ([`Previews`](super::super::source::Previews)); until
//! then its frame is empty, and a file that turned out to be no picture is
//! a file card like any other file. Only the newest images of a chat are
//! candidates ([`preview_hashes`]).
//!
//! That is what "Show images in chat" does while it is on. Off, an image
//! is a file card that offers to show it, and only the images the user
//! asked for are pictures ([`ImagePolicy`]).

use std::collections::BTreeSet;

use parties_core::{
    ChatError, ChatMessage, ChatReaction, Delivery as Sent, PictureHash, TransferKind,
    TransferStatus,
};
use parties_perm::Permissions;
use parties_proto::v2::{self, ChannelKind, system_notice};

use super::super::effect::Draft;
use super::super::limits::{MAX_PREVIEW_FILE_BYTES, MAX_SHOWN_PREVIEWS};
use super::super::source::{ChatData, PartyData, Sources, TransferData};
use super::super::text;
use super::super::view::{Drawer, Picked, ViewState};
use super::admin::resolve;
use super::party::PartyView;
use crate::l10n::{Part, split_stressed, stressed};
use crate::model::{
    Attachment, Avatar, ChannelId, Chat, ChatDrawer, ChatItem, ChatSearch, Delivery, FileKind,
    MentionPicker, MentionRow, MentionTarget, Message, MessageId, MessageSummary, Reaction,
    ReplyDraft, ReplyReference, RoleId, SystemLine, SystemPart, Transfer, Upload, UserId,
    mention_order, name_matches,
};
use crate::msg;

/// What a mention of everyone reads in the text of a message. The
/// protocol gives it no place of its own: the flag of the message is what
/// notifies.
pub(in crate::live) const EVERYONE_TEXT: &str = "@everyone";

/// The media types whose files the window shows as pictures: the ones a
/// server finds in the content of a file, and the ones the window can
/// decode. What the file really is, is read from its bytes once they are
/// here.
pub(in crate::live) const PREVIEW_MEDIA_TYPES: [&str; 4] =
    ["image/png", "image/jpeg", "image/gif", "image/webp"];

/// The reactions of a message the window draws, in the order they were
/// first used: every one somebody still holds, whatever its emoji. A
/// party lets only emoji through (`parties_proto::text::reaction_emoji`),
/// and the fonts of the system draw them.
pub(in crate::live) fn shown_reactions(
    message: &ChatMessage,
) -> impl Iterator<Item = &ChatReaction> {
    message
        .reactions
        .iter()
        .filter(|reaction| reaction.count > 0)
}

/// The text channel that is open in a party: the one the user chose while
/// it is still there, else the one that was open last, else the one new
/// members land in, else the first.
pub(in crate::live) fn selected_channel(
    sources: &Sources,
    view: &ViewState,
    party: u64,
    data: &PartyData,
) -> Option<u64> {
    let exists = |id: &u64| data.channel(*id, ChannelKind::Text).is_some();
    view.selected_channel
        .get(&party)
        .copied()
        .filter(exists)
        .or_else(|| {
            sources
                .party(party)
                .and_then(|record| record.last_channel)
                .filter(exists)
        })
        .or_else(|| Some(data.settings.default_channel_id).filter(exists))
        .or_else(|| {
            data.channels_of(ChannelKind::Text)
                .first()
                .map(|channel| channel.id)
        })
}

/// The user's effective permissions in a channel: the server's values
/// where it sent them, else resolved here from the roles and overrides the
/// session mirrors. A preview: the server's gate is the rule.
pub(in crate::live) fn chat_permissions(
    data: &PartyData,
    channel: u64,
    now_ms: i64,
) -> Permissions {
    data.sent_permissions(channel).unwrap_or_else(|| {
        resolve(
            data,
            data.own(),
            data.channels.get(channel).map(|row| &**row),
            now_ms,
        )
    })
}

/// The name a message shows for its author. An author the party no longer
/// has, and one the session does not mirror, has no name to show.
pub(in crate::live) fn author_name(data: &PartyData, user_id: u64) -> String {
    match data.member_name(user_id) {
        "" if user_id == 0 => msg::chat_former_member().to_owned(),
        "" => msg::chat_unknown_member().to_owned(),
        name => name.to_owned(),
    }
}

/// The text of a message as the window shows it: the place of a mention,
/// which the wire writes `<@id>` for a member and `<@&id>` for a role,
/// reads `@name` with the name they have now. A mention of somebody the
/// session does not mirror, and anything that only looks like one, stays
/// as it was written.
pub(in crate::live) fn shown_text(text: &str, data: &PartyData) -> String {
    named_places(text, data).0
}

/// [`shown_text`], and who each place it gave a name stands for, in the
/// order of the text.
fn named_places(text: &str, data: &PartyData) -> (String, Vec<(MentionTarget, String)>) {
    let mut shown = String::with_capacity(text.len());
    let mut places = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("<@") {
        let (before, mention) = rest.split_at(at);
        shown.push_str(before);
        let named = mention.find('>').and_then(|end| {
            let inside = &mention[2..end];
            let (target, name) = match inside.strip_prefix('&') {
                Some(role) => {
                    let id: u64 = role.parse().ok()?;
                    let role = data.roles.get(id)?;
                    (MentionTarget::Role(RoleId(id)), role.name.as_str())
                }
                None => {
                    let id: u64 = inside.parse().ok()?;
                    (MentionTarget::Member(UserId(id)), data.member_name(id))
                }
            };
            (!name.is_empty()).then_some((target, name, end + 1))
        });
        match named {
            Some((target, name, len)) => {
                let from = shown.len();
                shown.push('@');
                shown.push_str(name);
                places.push((target, shown[from..].to_owned()));
                rest = &mention[len..];
            }
            None => {
                shown.push_str("<@");
                rest = &mention[2..];
            }
        }
    }
    shown.push_str(rest);
    (shown, places)
}

/// A message of the user as the composer shows it while it is changed:
/// its text with names in the places of its mentions, and for each name
/// who it stands for, so that the text that goes back names the same
/// members. A place whose member the message did not list is kept as a
/// place and notifies nobody, as before.
pub(in crate::live) fn composed(message: &ChatMessage, data: &PartyData) -> Draft {
    let (text, places) = named_places(&message.text, data);
    let mut picked: Vec<Picked> = Vec::new();
    for (target, name) in places {
        let notify = match target {
            MentionTarget::Member(UserId(id)) => message.mentions.user_ids.contains(&id),
            MentionTarget::Role(RoleId(id)) => message.mentions.role_ids.contains(&id),
            MentionTarget::Everyone => message.mentions.everyone,
        };
        if !picked
            .iter()
            .any(|pick| pick.target == target && pick.text == name)
        {
            picked.push(Picked {
                text: name,
                target,
                notify,
            });
        }
    }
    if message.mentions.everyone && message.text.contains(EVERYONE_TEXT) {
        picked.push(Picked {
            text: EVERYONE_TEXT.to_owned(),
            target: MentionTarget::Everyone,
            notify: true,
        });
    }
    Draft { text, picked }
}

/// Who a mention in a channel can name, for what was typed behind the
/// `@`: best first, at most as many as the list shows.
///
/// - The members who can read the channel, the user aside: found by the
///   name they go by in the party and by the name they gave themselves,
///   whatever the case ([`name_matches`]).
/// - The roles: the ones anybody may mention, and every role for who may
///   mention everyone (`MentionEveryone`, as the party's gate has it).
/// - Everyone, for who may mention everyone.
///
/// The permissions are a preview from what the session mirrors: the party
/// decides when the message arrives.
pub(in crate::live) fn mention_rows(
    data: &PartyData,
    channel: u64,
    typed: &str,
    now_ms: i64,
) -> Vec<MentionRow> {
    let typed = typed.to_lowercase();
    let room = data.channels.get(channel).map(|row| &**row);
    let mut rows = Vec::new();

    let mut members: Vec<&v2::Member> = data
        .members
        .values()
        .map(|member| &**member)
        .filter(|member| member.user_id != data.user_id)
        .filter(|member| {
            let name = PartyData::name_of(member);
            !name.is_empty()
                && (name_matches(name, &typed) || name_matches(&member.display_name, &typed))
        })
        .collect();
    members.sort_by_key(|member| {
        (
            mention_order(PartyData::name_of(member), &typed),
            member.user_id,
        )
    });
    for member in members {
        if rows.len() >= MentionPicker::MAX_ROWS {
            return rows;
        }
        // Resolved only for who the text found, best first, until the
        // list is full: not for the whole party with every key.
        if !resolve(data, member, room, now_ms).contains(Permissions::VIEW_CHANNEL) {
            continue;
        }
        let name = PartyData::name_of(member);
        rows.push(MentionRow {
            target: MentionTarget::Member(UserId(member.user_id)),
            name: name.to_owned(),
            detail: if member.nickname.is_empty() || member.nickname == member.display_name {
                String::new()
            } else {
                member.display_name.clone()
            },
            avatar: Some(data.avatar(member.user_id, name)),
        });
    }

    let whole = chat_permissions(data, channel, now_ms).contains(Permissions::MENTION_EVERYONE);
    let mut roles: Vec<&v2::Role> = data
        .roles
        .values()
        .map(|role| &**role)
        .filter(|role| {
            role.id != data.everyone_role_id
                && (role.mentionable || whole)
                && !role.name.is_empty()
                && name_matches(&role.name, &typed)
        })
        .collect();
    roles.sort_by_key(|role| (mention_order(&role.name, &typed), role.id));
    for role in roles {
        if rows.len() >= MentionPicker::MAX_ROWS {
            return rows;
        }
        rows.push(MentionRow {
            target: MentionTarget::Role(RoleId(role.id)),
            name: role.name.clone(),
            detail: msg::mention_role().to_owned(),
            avatar: None,
        });
    }

    let everyone = &EVERYONE_TEXT[1..];
    if whole && rows.len() < MentionPicker::MAX_ROWS && name_matches(everyone, &typed) {
        rows.push(MentionRow {
            target: MentionTarget::Everyone,
            name: everyone.to_owned(),
            detail: msg::mention_everyone().to_owned(),
            avatar: None,
        });
    }
    rows
}

/// The hash a file of a message is known by when the window may show it
/// as a picture: it says it is an image of a kind the window decodes, it
/// is not longer than the window fetches by itself, and its record names
/// a file. What the server says about the file decides only whether it is
/// fetched; what it is, is read from its bytes.
pub(in crate::live) fn preview_candidate(attachment: &v2::Attachment) -> Option<PictureHash> {
    let image = PREVIEW_MEDIA_TYPES.contains(&attachment.media_type.as_str());
    let fits = attachment.size != 0 && attachment.size <= MAX_PREVIEW_FILE_BYTES;
    (image && fits && attachment.id != 0)
        .then(|| PictureHash::from_slice(&attachment.sha512))
        .flatten()
}

/// Which images of a party the window shows as pictures: all of them, by
/// themselves, as "Show images in chat" has it, or only the ones the user
/// asked for.
#[derive(Clone, Copy, Debug)]
pub(in crate::live) struct ImagePolicy<'a> {
    /// The setting is on: an image is fetched and shown without being
    /// asked for.
    pub by_themselves: bool,
    /// The party the chat is in.
    pub party: u64,
    /// What the user asked to see ([`ViewState::revealed`]).
    pub asked: &'a [(u64, PictureHash)],
}

impl<'a> ImagePolicy<'a> {
    /// The policy for the chats of `party`, from the setting and from what
    /// the user asked to see.
    pub fn of(sources: &Sources, view: &'a ViewState, party: u64) -> Self {
        Self {
            by_themselves: sources.client.settings.appearance.show_chat_images,
            party,
            asked: &view.revealed,
        }
    }

    /// Whether the image with this hash is shown as a picture.
    fn shows(&self, hash: &PictureHash) -> bool {
        self.by_themselves || self.asked.contains(&(self.party, *hash))
    }
}

/// The images of a chat that are shown as pictures, newest first, each
/// file once: at most [`MAX_SHOWN_PREVIEWS`].
pub(in crate::live) fn preview_files<'a>(
    chat: &'a ChatData,
    policy: &ImagePolicy<'_>,
) -> Vec<(PictureHash, &'a v2::Attachment)> {
    let mut seen = BTreeSet::new();
    chat.newest_first()
        .flat_map(|row| &row.attachments)
        .filter_map(|file| Some((preview_candidate(file)?, file)))
        .filter(|(hash, _)| policy.shows(hash))
        .filter(|(hash, _)| seen.insert(*hash))
        .take(MAX_SHOWN_PREVIEWS)
        .collect()
}

/// The hashes of [`preview_files`].
fn preview_hashes(chat: &ChatData, policy: &ImagePolicy<'_>) -> BTreeSet<PictureHash> {
    preview_files(chat, policy)
        .into_iter()
        .map(|(hash, _)| hash)
        .collect()
}

/// A file of a message as the panel draws it: a picture when it is one of
/// the images that are shown (`shown`) and its picture is there or on its
/// way; a file card otherwise. `offered` says that images are not shown by
/// themselves: the card of one that could be shown then offers to.
fn attachment_row(
    data: &PartyData,
    attachment: &v2::Attachment,
    shown: &BTreeSet<PictureHash>,
    offered: bool,
) -> Attachment {
    let id = attachment.id;
    let name = attachment.name.clone();
    let size = text::size(attachment.size);
    let download = download_of(data, id).map_or(Transfer::Idle, transfer_state);
    let candidate = preview_candidate(attachment);
    let picture = candidate
        .filter(|hash| shown.contains(hash))
        .map(|hash| data.previews.get(&hash));
    match picture {
        // On its way: the frame is there, so that nothing moves when the
        // picture arrives.
        Some(None) => Attachment::Image {
            id,
            name,
            size,
            picture: None,
            download,
        },
        Some(Some(Some(picture))) => Attachment::Image {
            id,
            name,
            size,
            picture: Some(picture.clone()),
            download,
        },
        // No image, too long, too old, not asked for, or not what it said
        // it was.
        None | Some(Some(None)) => Attachment::File {
            id,
            // What the party found in the file, before its name.
            kind: FileKind::of(&name, &attachment.media_type),
            name,
            size,
            download,
            // One that was asked for and turned out to be no picture is
            // not offered again.
            can_show: offered && candidate.is_some() && picture.is_none(),
        },
    }
}

/// How far a file is, as the window says it.
fn transfer_state(transfer: &TransferData) -> Transfer {
    match &transfer.status {
        TransferStatus::Queued
        | TransferStatus::Preparing
        | TransferStatus::Waiting
        | TransferStatus::Active => Transfer::Running(transfer.percent()),
        TransferStatus::Done => Transfer::Done,
        TransferStatus::Failed(_) => Transfer::Failed,
    }
}

/// The download of an attachment, when one was asked for: the last one.
pub(in crate::live) fn download_of(data: &PartyData, attachment: u64) -> Option<&TransferData> {
    data.transfers.values().rev().find(|transfer| {
        transfer.kind
            == TransferKind::Download {
                attachment_id: attachment,
            }
    })
}

/// The files of the message being written.
pub(in crate::live) fn uploads(data: &PartyData, chat: &ChatData) -> Vec<Upload> {
    chat.uploads
        .iter()
        .filter_map(|id| data.transfers.get(id))
        .map(|transfer| Upload {
            id: transfer.id,
            name: transfer.name.clone(),
            // An upload has no size until its file was read.
            size: if transfer.size == 0 {
                String::new()
            } else {
                text::size(transfer.size)
            },
            state: transfer_state(transfer),
            // By its name, and by what the party found in it once it has
            // the file.
            kind: FileKind::of(&transfer.name, &transfer.media_type),
            picture: data.upload_pictures.get(&transfer.id).cloned(),
        })
        .collect()
}

/// The start of a message, as a line that quotes it shows it.
fn excerpt(data: &PartyData, message: &ChatMessage) -> String {
    if message.text.is_empty() {
        return match message.attachments.len() {
            0 => String::new(),
            files => msg::chat_files(files),
        };
    }
    shown_text(&message.text, data)
        .chars()
        .take(ReplyDraft::EXCERPT_MAX)
        .collect()
}

/// When a message was sent, in milliseconds since the Unix epoch.
fn sent_at(message: &ChatMessage) -> i64 {
    i64::try_from(message.sent_at_ms).unwrap_or(i64::MAX)
}

/// What the bar above the composer says about the message being answered.
pub(in crate::live) fn reply_draft(data: &PartyData, message: &ChatMessage) -> ReplyDraft {
    ReplyDraft {
        message: MessageId(message.key.get()),
        author: author_name(data, message.author_id),
        excerpt: excerpt(data, message),
    }
}

/// A message as a list of the header shows it.
fn summary(data: &PartyData, message: &ChatMessage, now_ms: i64) -> MessageSummary {
    let author = author_name(data, message.author_id);
    MessageSummary {
        message: MessageId(message.key.get()),
        avatar: data.avatar(message.author_id, &author),
        author,
        time: text::day_or_clock(now_ms, sent_at(message)),
        excerpt: excerpt(data, message),
    }
}

/// The line a party wrote itself. `None` for a kind this version does not
/// know: nothing is shown for it.
fn system_line(
    data: &PartyData,
    message: &ChatMessage,
    notice: &v2::SystemNotice,
) -> Option<SystemLine> {
    let parts = match notice.kind? {
        system_notice::Kind::MemberJoined(joined) => {
            let member = stressed(&author_name(data, joined.user_id));
            split_stressed(&if joined.join_code_creator_id == 0 {
                msg::chat_joined(&member)
            } else {
                let creator = author_name(data, joined.join_code_creator_id);
                msg::chat_joined_with_code(&member, &stressed(&creator))
            })
            .into_iter()
            .map(|part| match part {
                Part::Stressed(name) => SystemPart::Name(name),
                Part::Plain(text) => SystemPart::Text(text),
            })
            .collect()
        }
    };
    Some(SystemLine {
        parts,
        time: text::clock(sent_at(message)),
    })
}

/// The line above an answer.
fn reply_reference(data: &PartyData, reply: &v2::ReplyReference) -> ReplyReference {
    if reply.deleted {
        return ReplyReference {
            author: String::new(),
            avatar: Avatar::monogram(""),
            excerpt: msg::chat_quoted_deleted().to_owned(),
        };
    }
    let author = author_name(data, reply.author_id);
    ReplyReference {
        avatar: data.avatar(reply.author_id, &author),
        author,
        excerpt: if reply.excerpt.is_empty() && reply.has_attachments {
            msg::chat_quoted_file().to_owned()
        } else {
            shown_text(&reply.excerpt, data)
        },
    }
}

/// Why a message of the user in `channel_id` was not delivered: what the
/// party said, read with what the window knows of the channel and of the
/// user ([`text::not_sent_text`]).
pub(in crate::live) fn why_not_sent(
    data: &PartyData,
    channel_id: u64,
    error: &ChatError,
    now_ms: i64,
) -> String {
    let slow_mode = data
        .channel(channel_id, ChannelKind::Text)
        .is_some_and(|channel| channel.slow_mode_seconds != 0);
    let timed_out = data.member(data.user_id).is_some_and(|me| {
        me.timeout_until_ms != 0 && u64::try_from(now_ms).unwrap_or(0) < me.timeout_until_ms
    });
    text::not_sent_text(error, slow_mode, timed_out)
}

/// One message of the window as the panel draws it. `shown` are the
/// images of the chat that are drawn as pictures, and `offered` says that
/// the others offer to be. `why` says why one was not delivered.
fn message_row(
    data: &PartyData,
    message: &ChatMessage,
    shown: &BTreeSet<PictureHash>,
    offered: bool,
    why: &dyn Fn(&ChatError) -> String,
) -> Message {
    let author = author_name(data, message.author_id);
    Message {
        id: MessageId(message.key.get()),
        avatar: data.avatar(message.author_id, &author),
        author,
        time: text::clock(sent_at(message)),
        text: shown_text(&message.text, data),
        reply_to: message
            .reply_to
            .as_ref()
            .map(|reply| reply_reference(data, reply)),
        attachments: message
            .attachments
            .iter()
            .map(|attachment| attachment_row(data, attachment, shown, offered))
            .collect(),
        reactions: shown_reactions(message)
            .map(|reaction| Reaction {
                emoji: reaction.emoji.clone(),
                count: reaction.count,
                mine: reaction.me,
            })
            .collect(),
        mine: message.author_id == data.user_id && data.user_id != 0,
        edited: message.edited_at_ms != 0,
        pinned: message.pinned,
        delivery: match message.delivery {
            Sent::Sent => Delivery::Sent,
            Sent::Sending => Delivery::Sending,
            Sent::Failed(_) => Delivery::Failed,
        },
        // Why, as the party or the engine said it: the line under the
        // message says more than "Not sent".
        failure: match &message.delivery {
            Sent::Failed(error) => why(error),
            Sent::Sent | Sent::Sending => String::new(),
        },
        mentions_me: message.mentions_me,
    }
}

/// The rows of the panel: the messages in the order they were sent, a rule
/// with the name of the day above the first message of each day, and the
/// "new messages" rule above the first message of somebody else that came
/// after `read_line`. `images` says which images are pictures.
pub(in crate::live) fn items(
    data: &PartyData,
    chat: &ChatData,
    images: &ImagePolicy<'_>,
    read_line: Option<u64>,
    now_ms: i64,
) -> Vec<ChatItem> {
    let mut items = Vec::with_capacity(chat.messages.len() + 4);
    let shown = preview_hashes(chat, images);
    let mut day = None;
    let mut ruled = read_line.is_none();
    for message in chat.messages.values() {
        let row = match &message.system {
            Some(notice) => match system_line(data, message, notice) {
                Some(line) => ChatItem::System(line),
                None => continue,
            },
            None => ChatItem::from(message_row(
                data,
                message,
                &shown,
                !images.by_themselves,
                &|error| why_not_sent(data, chat.channel_id, error, now_ms),
            )),
        };
        let at = sent_at(message);
        if day != Some(text::day_of(at)) {
            day = Some(text::day_of(at));
            items.push(ChatItem::DayDivider(text::day_label(now_ms, at)));
        }
        if !ruled
            && message.author_id != data.user_id
            && message
                .key
                .server_id()
                .is_some_and(|id| read_line.is_some_and(|read| id > read))
        {
            ruled = true;
            items.push(ChatItem::NewMessages);
        }
        items.push(row);
    }
    items
}

impl PartyView<'_> {
    /// The mention the composer is writing, with who it finds in the
    /// channel on show. A list the user closed finds nobody.
    pub fn mention(&self) -> Option<MentionPicker> {
        let ask = self.view.mention.as_ref()?;
        let channel = self
            .selected_channel()
            .and_then(|id| self.data.channel(id, ChannelKind::Text))?;
        let rows = if ask.closed {
            Vec::new()
        } else {
            mention_rows(self.data, channel.id, &ask.query.text, self.now_ms)
        };
        Some(MentionPicker {
            query: ask.query.clone(),
            selected: ask.selected.min(rows.len().saturating_sub(1)),
            rows,
        })
    }

    /// The chat panel: the channel it is on, and the window of its chat
    /// once the engine has opened it.
    pub fn chat(&self) -> Chat {
        let data = self.data;
        let view = self.view;
        let channel = self
            .selected_channel()
            .and_then(|id| data.channel(id, ChannelKind::Text));
        let window = channel.and_then(|channel| data.chats.get(&channel.id));
        // What the window remembers is about the chat it shows.
        let seen = view
            .chat_seen
            .filter(|seen| Some(seen.chat.channel) == channel.map(|channel| channel.id));
        let mut chat = Chat::new(
            ChannelId(channel.map_or(0, |channel| channel.id)),
            channel.map_or("", |channel| channel.name.as_str()),
            channel.map_or("", |channel| channel.topic.as_str()),
            window.map_or_else(Vec::new, |window| {
                items(
                    data,
                    window,
                    &ImagePolicy::of(self.sources, view, self.party),
                    seen.and_then(|seen| seen.read_line),
                    self.now_ms,
                )
            }),
        );
        if let (Some(channel), Some(window)) = (channel, window) {
            chat.has_older = window.has_older;
            chat.typing = window
                .typing
                .iter()
                .map(|user| data.member_name(*user))
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .collect();
            // One switch for two permissions: who may delete the messages
            // of others sees the actions of a moderator. Pinning needs its
            // own permission besides, which the party checks.
            chat.can_moderate = chat_permissions(data, channel.id, self.now_ms)
                .contains(Permissions::MANAGE_MESSAGES);
            chat.uploads = uploads(data, window);
            chat.menu = view
                .message_menu
                .filter(|key| window.message(*key).is_some())
                .map(MessageId);
            chat.replying.clone_from(&view.replying);
            chat.editing = view.editing.map(MessageId);
            chat.highlighted = view
                .highlighted
                .filter(|id| window.message(*id).is_some())
                .map(MessageId);
        }
        let summaries = |rows: &[ChatMessage]| -> Vec<MessageSummary> {
            rows.iter()
                .map(|row| summary(data, row, self.now_ms))
                .collect()
        };
        chat.drawer = match view.chat_drawer {
            // Until the party has listed its pins, the ones the window
            // holds stand in for them.
            Some(Drawer::Pinned) => Some(ChatDrawer::Pinned(match &view.chat_pins {
                Some(pins) => summaries(pins),
                None => window.map_or_else(Vec::new, |window| {
                    window
                        .newest_first()
                        .filter(|row| row.pinned)
                        .map(|row| summary(data, row, self.now_ms))
                        .collect()
                }),
            })),
            Some(Drawer::Search) => Some(ChatDrawer::Search(ChatSearch {
                query: view.chat_search.clone(),
                results: view.chat_found.as_deref().map(summaries),
            })),
            None => None,
        };
        chat
    }
}
