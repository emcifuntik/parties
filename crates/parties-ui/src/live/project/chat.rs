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

use parties_core::{ChatMessage, ChatReaction, Delivery as Sent, TransferKind, TransferStatus};
use parties_perm::Permissions;
use parties_proto::v2::{self, ChannelKind, system_notice};

use super::super::source::{ChatData, PartyData, Sources, TransferData};
use super::super::text;
use super::super::view::{Drawer, ViewState};
use super::admin::resolve;
use super::party::PartyView;
use crate::model::{
    Attachment, Avatar, ChannelId, Chat, ChatDrawer, ChatItem, ChatSearch, Delivery, Message,
    MessageId, MessageSummary, Reaction, ReactionKind, ReplyDraft, ReplyReference, SystemLine,
    SystemPart, Transfer, Upload,
};

/// The emoji of the two reactions the window knows.
pub(in crate::live) const THUMBS_UP: &str = "\u{1f44d}";
pub(in crate::live) const FIRE: &str = "\u{1f525}";

/// The emoji a kind of reaction is on the wire.
pub(in crate::live) const fn emoji_of(kind: ReactionKind) -> &'static str {
    match kind {
        ReactionKind::ThumbsUp => THUMBS_UP,
        ReactionKind::Fire => FIRE,
    }
}

/// The kind of reaction an emoji is, when the window has one for it. Only
/// the two emoji themselves: a thumb with a skin tone is another emoji.
fn kind_of(emoji: &str) -> Option<ReactionKind> {
    match emoji {
        THUMBS_UP => Some(ReactionKind::ThumbsUp),
        FIRE => Some(ReactionKind::Fire),
        _ => None,
    }
}

/// The reactions of a message the window can draw, in the order they were
/// first used. The model has a symbol for two emoji; a reaction with any
/// other is left out, not drawn as something it is not.
pub(in crate::live) fn shown_reactions(
    message: &ChatMessage,
) -> impl Iterator<Item = (ReactionKind, &ChatReaction)> {
    message
        .reactions
        .iter()
        .filter(|reaction| reaction.count > 0)
        .filter_map(|reaction| Some((kind_of(&reaction.emoji)?, reaction)))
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
        "" if user_id == 0 => "Former member".to_owned(),
        "" => "Unknown member".to_owned(),
        name => name.to_owned(),
    }
}

/// The text of a message as the window shows it: the place of a mention,
/// which the wire writes `<@id>` for a member and `<@&id>` for a role,
/// reads `@name` with the name they have now. A mention of somebody the
/// session does not mirror, and anything that only looks like one, stays
/// as it was written.
pub(in crate::live) fn shown_text(text: &str, data: &PartyData) -> String {
    let mut shown = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("<@") {
        let (before, mention) = rest.split_at(at);
        shown.push_str(before);
        let named = mention.find('>').and_then(|end| {
            let inside = &mention[2..end];
            let name = match inside.strip_prefix('&') {
                Some(role) => {
                    let id: u64 = role.parse().ok()?;
                    data.roles.get(id).map(|role| role.name.as_str())
                }
                None => {
                    let id: u64 = inside.parse().ok()?;
                    Some(data.member_name(id))
                }
            }
            .filter(|name| !name.is_empty())?;
            Some((name, end + 1))
        });
        match named {
            Some((name, len)) => {
                shown.push('@');
                shown.push_str(name);
                rest = &mention[len..];
            }
            None => {
                shown.push_str("<@");
                rest = &mention[2..];
            }
        }
    }
    shown.push_str(rest);
    shown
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
        })
        .collect()
}

/// The start of a message, as a line that quotes it shows it.
fn excerpt(data: &PartyData, message: &ChatMessage) -> String {
    if message.text.is_empty() {
        return match message.attachments.len() {
            0 => String::new(),
            1 => "1 file".to_owned(),
            files => format!("{files} files"),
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
            let mut parts = vec![SystemPart::Name(author_name(data, joined.user_id))];
            if joined.join_code_creator_id == 0 {
                parts.push(SystemPart::Text(" joined".to_owned()));
            } else {
                parts.push(SystemPart::Text(
                    " joined with a join code from ".to_owned(),
                ));
                parts.push(SystemPart::Name(author_name(
                    data,
                    joined.join_code_creator_id,
                )));
            }
            parts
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
            excerpt: "The message was deleted".to_owned(),
        };
    }
    let author = author_name(data, reply.author_id);
    ReplyReference {
        avatar: data.avatar(reply.author_id, &author),
        author,
        excerpt: if reply.excerpt.is_empty() && reply.has_attachments {
            "A file".to_owned()
        } else {
            shown_text(&reply.excerpt, data)
        },
    }
}

/// One message of the window as the panel draws it.
fn message_row(data: &PartyData, message: &ChatMessage) -> Message {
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
        // Every file is a file card: the engine has no preview of an image
        // without downloading it, and the window does not download what
        // the user did not ask for.
        attachments: message
            .attachments
            .iter()
            .map(|attachment| Attachment::File {
                id: attachment.id,
                name: attachment.name.clone(),
                size: text::size(attachment.size),
                download: download_of(data, attachment.id).map_or(Transfer::Idle, transfer_state),
            })
            .collect(),
        reactions: shown_reactions(message)
            .map(|(kind, reaction)| Reaction {
                kind,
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
    }
}

/// The rows of the panel: the messages in the order they were sent, a rule
/// with the name of the day above the first message of each day, and the
/// "new messages" rule above the first message of somebody else that came
/// after `read_line`.
pub(in crate::live) fn items(
    data: &PartyData,
    chat: &ChatData,
    read_line: Option<u64>,
    now_ms: i64,
) -> Vec<ChatItem> {
    let mut items = Vec::with_capacity(chat.messages.len() + 4);
    let mut day = None;
    let mut ruled = read_line.is_none();
    for message in chat.messages.values() {
        let row = match &message.system {
            Some(notice) => match system_line(data, message, notice) {
                Some(line) => ChatItem::System(line),
                None => continue,
            },
            None => ChatItem::from(message_row(data, message)),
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
