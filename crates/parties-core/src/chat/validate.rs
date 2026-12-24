//! What a message of a server must look like to become a row
//! (`docs/architecture/03-protocol-v2.md` sections 5.6 and 9).
//!
//! A server is not trusted. A message that breaks a rule is not repaired:
//! it is dropped and counted, wherever it came from.

use parties_proto::ids::TimeSortableId;
use parties_proto::limits::{
    CONTENT_HASH_LEN, MAX_ATTACHMENTS_PER_MESSAGE, MAX_MENTIONS_PER_MESSAGE,
    MAX_MESSAGE_CHARS_CEILING, MAX_REACTIONS_PER_MESSAGE, MAX_REPLY_EXCERPT_CHARS,
};
use parties_proto::{text, v2};

use super::{ChatMessage, ChatReaction, Delivery, MessageKey};
use crate::limits::MAX_KNOWN_REACTORS;
use crate::state::SessionState;

/// Who reads the chat: what decides whether a message mentions them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Reader {
    /// The member's user id.
    pub user_id: u64,
    /// The role every member has.
    pub everyone_role_id: u64,
    /// The roles the member holds.
    pub role_ids: Vec<u64>,
}

impl Reader {
    /// The member of a session.
    pub(crate) fn of(state: &SessionState) -> Self {
        Self {
            user_id: state.user_id,
            everyone_role_id: state.everyone_role_id,
            role_ids: state.me.role_ids.clone(),
        }
    }

    /// Whether these mentions name the reader: by name, through a role, or
    /// as everyone. A mention is what the lists say; the text is never
    /// parsed.
    pub(crate) fn mentioned(&self, mentions: Option<&v2::Mentions>) -> bool {
        mentions.is_some_and(|mentions| {
            mentions.everyone
                || mentions.user_ids.contains(&self.user_id)
                || mentions
                    .role_ids
                    .iter()
                    .any(|role| *role == self.everyone_role_id || self.role_ids.contains(role))
        })
    }
}

/// The message a `MessageCreated` is about; `None` for any other event.
pub(crate) fn created(event: &v2::event::Body) -> Option<&v2::Message> {
    match event {
        v2::event::Body::MessageCreated(created) => created.message.as_ref(),
        _ => None,
    }
}

/// Which rule a message breaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Flaw {
    /// The id is 0, or not one a server can assign.
    Id,
    /// The message is of another channel than the one it was sent for.
    Channel,
    /// The text holds U+0000 or more characters than any server allows.
    Text,
    /// More than ten attachments, or one without a name, a media type or a
    /// SHA-512 of the right form.
    Attachments,
    /// More than twenty reactions, one that is no emoji, one twice, or one
    /// nobody made.
    Reactions,
    /// More than fifty mentioned members and roles.
    Mentions,
    /// A reply reference whose excerpt is longer than it may be.
    Reply,
}

/// Checks text a server sent as the text of a message: no U+0000, and no
/// more characters than the highest limit a server can set. The limit of
/// the server's current setting does not apply to messages it holds: the
/// setting may have been lowered since.
fn stored_text(text: &str) -> Result<(), Flaw> {
    // An attachment count of one: text that is only white space is not a
    // flaw of a message that exists.
    text::message(text, MAX_MESSAGE_CHARS_CEILING, 1).map_err(|_| Flaw::Text)
}

fn attachment(attachment: &v2::Attachment) -> Result<(), Flaw> {
    let clean = text::file_name(&attachment.name).is_ok_and(|name| name == attachment.name);
    let typed = text::media_type(&attachment.media_type).is_ok();
    if attachment.id == 0 || !clean || !typed || attachment.sha512.len() != CONTENT_HASH_LEN {
        return Err(Flaw::Attachments);
    }
    Ok(())
}

fn mentions(mentions: Option<&v2::Mentions>) -> Result<(), Flaw> {
    match mentions {
        Some(mentions)
            if mentions.user_ids.len() + mentions.role_ids.len() > MAX_MENTIONS_PER_MESSAGE =>
        {
            Err(Flaw::Mentions)
        }
        _ => Ok(()),
    }
}

/// Turns a message of a server into a row.
///
/// `channel_id` is the channel the message was asked for or announced in,
/// when there is one: a message of another channel is not taken.
///
/// # Errors
///
/// The [`Flaw`] of a message that breaks a rule.
pub(crate) fn message(
    wire: v2::Message,
    channel_id: Option<u64>,
    reader: &Reader,
) -> Result<ChatMessage, Flaw> {
    let key = MessageKey::of_id(wire.id).ok_or(Flaw::Id)?;
    if wire.channel_id == 0 || channel_id.is_some_and(|channel| channel != wire.channel_id) {
        return Err(Flaw::Channel);
    }
    stored_text(&wire.text)?;
    if wire.attachments.len() > MAX_ATTACHMENTS_PER_MESSAGE {
        return Err(Flaw::Attachments);
    }
    wire.attachments.iter().try_for_each(attachment)?;
    mentions(wire.mentions.as_ref())?;
    if let Some(reply) = &wire.reply_to
        && (reply.excerpt.chars().count() > MAX_REPLY_EXCERPT_CHARS || reply.excerpt.contains('\0'))
    {
        return Err(Flaw::Reply);
    }

    if wire.reactions.len() > MAX_REACTIONS_PER_MESSAGE {
        return Err(Flaw::Reactions);
    }
    let mut reactions: Vec<ChatReaction> = Vec::with_capacity(wire.reactions.len());
    for reaction in wire.reactions {
        let twice = reactions.iter().any(|seen| seen.emoji == reaction.emoji);
        if twice || reaction.count == 0 || text::reaction_emoji(&reaction.emoji).is_err() {
            return Err(Flaw::Reactions);
        }
        reactions.push(ChatReaction {
            users: if reaction.me {
                vec![reader.user_id]
            } else {
                Vec::new()
            },
            emoji: reaction.emoji,
            count: reaction.count,
            me: reaction.me,
        });
    }

    let mentions_me = wire.author_id != reader.user_id && reader.mentioned(wire.mentions.as_ref());
    Ok(ChatMessage {
        key,
        channel_id: wire.channel_id,
        author_id: wire.author_id,
        sent_at_ms: TimeSortableId::from_raw(wire.id).map_or(0, TimeSortableId::unix_ms),
        text: wire.text,
        reply_to: wire.reply_to,
        attachments: wire.attachments,
        reactions,
        mentions: wire.mentions.unwrap_or_default(),
        mentions_me,
        edited_at_ms: wire.edited_at_ms,
        pinned: wire.pinned,
        system: wire.system,
        delivery: Delivery::Sent,
    })
}

/// Applies an edit of the text to a row. Returns whether the row changed.
///
/// # Errors
///
/// The [`Flaw`] of an edit that breaks a rule; the row is as it was.
pub(crate) fn edit(
    row: &mut ChatMessage,
    edit: &v2::MessageEdit,
    reader: &Reader,
) -> Result<bool, Flaw> {
    stored_text(&edit.text)?;
    mentions(edit.mentions.as_ref())?;
    let mentions = edit.mentions.clone().unwrap_or_default();
    if row.text == edit.text && row.mentions == mentions && row.edited_at_ms == edit.edited_at_ms {
        return Ok(false);
    }
    row.text.clone_from(&edit.text);
    row.mentions_me = row.author_id != reader.user_id && reader.mentioned(Some(&mentions));
    row.mentions = mentions;
    row.edited_at_ms = edit.edited_at_ms;
    Ok(true)
}

/// Applies a change of one reaction to a row: `user_id` added or took back
/// `emoji`, which `count` members now react with. Returns whether the row
/// changed.
///
/// # Errors
///
/// [`Flaw::Reactions`] for a reaction that is no emoji, or one more than a
/// message may have; the row is as it was.
pub(crate) fn react(
    row: &mut ChatMessage,
    emoji: &str,
    user_id: u64,
    added: bool,
    count: u32,
    reader: &Reader,
) -> Result<bool, Flaw> {
    text::reaction_emoji(emoji).map_err(|_| Flaw::Reactions)?;
    let own = user_id == reader.user_id;
    let Some(place) = row.reactions.iter().position(|seen| seen.emoji == emoji) else {
        if count == 0 {
            return Ok(false);
        }
        if row.reactions.len() >= MAX_REACTIONS_PER_MESSAGE {
            return Err(Flaw::Reactions);
        }
        row.reactions.push(ChatReaction {
            emoji: emoji.to_owned(),
            count,
            me: own && added,
            users: if added && user_id != 0 {
                vec![user_id]
            } else {
                Vec::new()
            },
        });
        return Ok(true);
    };
    if count == 0 {
        row.reactions.remove(place);
        return Ok(true);
    }
    let reaction = &mut row.reactions[place];
    let before = (reaction.count, reaction.me, reaction.users.len());
    reaction.count = count;
    if own {
        reaction.me = added;
    }
    let known = reaction.users.iter().position(|user| *user == user_id);
    match (added, known) {
        (true, None) if user_id != 0 && reaction.users.len() < MAX_KNOWN_REACTORS => {
            reaction.users.push(user_id);
        }
        (false, Some(index)) => {
            reaction.users.remove(index);
        }
        _ => {}
    }
    Ok(before != (reaction.count, reaction.me, reaction.users.len()))
}

#[cfg(test)]
mod tests {
    use parties_proto::bytes::Bytes;

    use super::*;

    const ME: u64 = 7;

    fn reader() -> Reader {
        Reader {
            user_id: ME,
            everyone_role_id: 100,
            role_ids: vec![101],
        }
    }

    fn wire(id: u64) -> v2::Message {
        v2::Message {
            id,
            channel_id: 51,
            author_id: 8,
            text: "hello".to_owned(),
            ..v2::Message::default()
        }
    }

    fn file(id: u64) -> v2::Attachment {
        v2::Attachment {
            id,
            name: "notes.txt".to_owned(),
            size: 12,
            media_type: "text/plain".to_owned(),
            sha512: Bytes::from(vec![7; CONTENT_HASH_LEN]),
            ..v2::Attachment::default()
        }
    }

    #[test]
    fn a_message_becomes_a_row() {
        let mut message = wire(900);
        message.attachments = vec![file(1)];
        message.reactions = vec![v2::Reaction {
            emoji: "👍".to_owned(),
            count: 2,
            me: true,
        }];
        message.mentions = Some(v2::Mentions {
            role_ids: vec![101],
            ..v2::Mentions::default()
        });
        let row = super::message(message, Some(51), &reader()).unwrap();
        assert_eq!(row.key.server_id(), Some(900));
        assert_eq!(row.delivery, Delivery::Sent);
        assert!(row.mentions_me);
        assert_eq!(row.reactions[0].users, [ME]);
        assert_eq!(row.attachments.len(), 1);
    }

    #[test]
    fn the_own_message_does_not_mention_its_author() {
        let mut message = wire(900);
        message.author_id = ME;
        message.mentions = Some(v2::Mentions {
            everyone: true,
            ..v2::Mentions::default()
        });
        assert!(
            !super::message(message, None, &reader())
                .unwrap()
                .mentions_me
        );
    }

    #[test]
    fn validation_holds_at_the_limits() {
        let ok = |message: v2::Message| super::message(message, Some(51), &reader());

        // Ids: 0 and the keys of this client are not the server's.
        assert_eq!(ok(wire(0)).unwrap_err(), Flaw::Id);
        assert_eq!(ok(wire(1 << 63)).unwrap_err(), Flaw::Id);
        assert!(ok(wire((1 << 63) - 1)).is_ok());

        // Another channel.
        let mut other = wire(1);
        other.channel_id = 52;
        assert_eq!(ok(other).unwrap_err(), Flaw::Channel);

        // Text: the ceiling of every server, and U+0000.
        let ceiling = MAX_MESSAGE_CHARS_CEILING as usize;
        let mut long = wire(1);
        long.text = "é".repeat(ceiling);
        assert!(ok(long.clone()).is_ok());
        long.text.push('x');
        assert_eq!(ok(long).unwrap_err(), Flaw::Text);
        let mut nul = wire(1);
        nul.text = "a\0b".to_owned();
        assert_eq!(ok(nul).unwrap_err(), Flaw::Text);
        // A message of the server has no text at all.
        let mut empty = wire(1);
        empty.text.clear();
        assert!(ok(empty).is_ok());

        // Attachments: ten, and what each must have.
        let mut files = wire(1);
        files.attachments = (1..=10).map(file).collect();
        assert!(ok(files.clone()).is_ok());
        files.attachments.push(file(11));
        assert_eq!(ok(files).unwrap_err(), Flaw::Attachments);
        for broken in [
            v2::Attachment {
                name: "../etc/passwd".to_owned(),
                ..file(1)
            },
            v2::Attachment {
                media_type: "nonsense".to_owned(),
                ..file(1)
            },
            v2::Attachment {
                sha512: Bytes::from_static(&[1, 2, 3]),
                ..file(1)
            },
            v2::Attachment { id: 0, ..file(1) },
        ] {
            let mut message = wire(1);
            message.attachments = vec![broken];
            assert_eq!(ok(message).unwrap_err(), Flaw::Attachments);
        }

        // Reactions: twenty different emoji.
        let emoji = |n: u32| char::from_u32(0x1F600 + n).unwrap().to_string();
        let mut reactions = wire(1);
        reactions.reactions = (0..20)
            .map(|n| v2::Reaction {
                emoji: emoji(n),
                count: 1,
                me: false,
            })
            .collect();
        assert!(ok(reactions.clone()).is_ok());
        reactions.reactions.push(v2::Reaction {
            emoji: emoji(20),
            count: 1,
            me: false,
        });
        assert_eq!(ok(reactions).unwrap_err(), Flaw::Reactions);
        for broken in [
            v2::Reaction {
                emoji: "text".to_owned(),
                count: 1,
                me: false,
            },
            v2::Reaction {
                emoji: emoji(0),
                count: 0,
                me: false,
            },
        ] {
            let mut message = wire(1);
            message.reactions = vec![broken];
            assert_eq!(ok(message).unwrap_err(), Flaw::Reactions);
        }

        // Mentions: fifty members and roles together.
        let mut mentions = wire(1);
        mentions.mentions = Some(v2::Mentions {
            user_ids: (1..=30).collect(),
            role_ids: (1..=20).collect(),
            everyone: false,
        });
        assert!(ok(mentions.clone()).is_ok());
        mentions.mentions.as_mut().unwrap().role_ids.push(21);
        assert_eq!(ok(mentions).unwrap_err(), Flaw::Mentions);

        // The excerpt of a reply: a hundred characters.
        let mut reply = wire(1);
        reply.reply_to = Some(v2::ReplyReference {
            message_id: 1,
            excerpt: "x".repeat(MAX_REPLY_EXCERPT_CHARS),
            ..v2::ReplyReference::default()
        });
        assert!(ok(reply.clone()).is_ok());
        reply.reply_to.as_mut().unwrap().excerpt.push('x');
        assert_eq!(ok(reply).unwrap_err(), Flaw::Reply);
    }

    #[test]
    fn an_edit_replaces_text_and_mentions() {
        let mut row = super::message(wire(1), None, &reader()).unwrap();
        let change = v2::MessageEdit {
            text: "hello <@7>".to_owned(),
            mentions: Some(v2::Mentions {
                user_ids: vec![ME],
                ..v2::Mentions::default()
            }),
            edited_at_ms: 5,
            former_members: Vec::new(),
        };
        assert_eq!(edit(&mut row, &change, &reader()), Ok(true));
        assert!(row.mentions_me);
        assert_eq!((row.text.as_str(), row.edited_at_ms), ("hello <@7>", 5));
        assert_eq!(edit(&mut row, &change, &reader()), Ok(false));

        let broken = v2::MessageEdit {
            text: "\0".to_owned(),
            ..change
        };
        assert_eq!(edit(&mut row, &broken, &reader()), Err(Flaw::Text));
        assert_eq!(row.text, "hello <@7>");
    }

    #[test]
    fn reactions_follow_their_events() {
        let mut row = super::message(wire(1), None, &reader()).unwrap();
        let me = reader();
        // Jonas reacts, then the user joins him.
        assert_eq!(react(&mut row, "👍", 8, true, 1, &me), Ok(true));
        assert_eq!(react(&mut row, "👍", ME, true, 2, &me), Ok(true));
        assert_eq!(
            row.reactions,
            [ChatReaction {
                emoji: "👍".to_owned(),
                count: 2,
                me: true,
                users: vec![8, ME],
            }]
        );
        // The same event again changes nothing.
        assert_eq!(react(&mut row, "👍", ME, true, 2, &me), Ok(false));
        // The user takes it back; then the last one goes and the emoji
        // with it.
        assert_eq!(react(&mut row, "👍", ME, false, 1, &me), Ok(true));
        assert!(!row.reactions[0].me);
        assert_eq!(react(&mut row, "👍", 8, false, 0, &me), Ok(true));
        assert!(row.reactions.is_empty());
        // Taking back what is not there, and what is no emoji.
        assert_eq!(react(&mut row, "👍", 8, false, 0, &me), Ok(false));
        assert_eq!(
            react(&mut row, "nope", 8, true, 1, &me),
            Err(Flaw::Reactions)
        );
    }

    #[test]
    fn a_message_takes_no_twenty_first_reaction() {
        let mut row = super::message(wire(1), None, &reader()).unwrap();
        let me = reader();
        for n in 0..20 {
            let emoji = char::from_u32(0x1F600 + n).unwrap().to_string();
            assert_eq!(react(&mut row, &emoji, 8, true, 1, &me), Ok(true));
        }
        assert_eq!(react(&mut row, "👍", 8, true, 1, &me), Err(Flaw::Reactions));
        assert_eq!(row.reactions.len(), 20);
    }
}
