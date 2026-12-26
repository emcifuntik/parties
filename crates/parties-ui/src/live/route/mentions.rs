//! Who a message mentions: the list of the composer, what goes out for the
//! names in its text, and what an edited message keeps.
//!
//! The composer tells which mention is being written
//! ([`Command::SetMentionQuery`]); the projection lists who it finds. A
//! row that is taken puts `@name` into the text and is remembered
//! ([`ViewState::picked`]): the text shows a name, and what goes out names
//! a member. [`written`] makes the second from the first when the message
//! is sent: each remembered name that still stands in the text becomes the
//! place the protocol writes, and its member is listed as mentioned. A
//! name the user typed by hand is text and notifies nobody.

use parties_core::ChatMessage;
use parties_proto::v2;

use super::super::effect::ChatKey;
use super::super::limits::MAX_PICKED_MENTIONS;
use super::super::project::{EVERYONE_TEXT, mention_rows};
use super::super::source::PartyData;
use super::super::view::{MentionAsk, Picked, ViewState};
use crate::commands::Command;
use crate::model::{MentionPicker, MentionQuery, MentionTarget, RoleId, UserId};
use crate::msg;

/// The mentions an edited message keeps of those it had: the ones whose
/// place is still in `text`, which is the text as it goes out. One whose
/// place the user took out no longer notifies. "Everyone" has no place of
/// its own: it is kept while the word the composer wrote for it is still
/// there, and for a message that never had the word.
pub fn kept_mentions(text: &str, row: &ChatMessage) -> v2::Mentions {
    let had = &row.mentions;
    v2::Mentions {
        user_ids: had
            .user_ids
            .iter()
            .copied()
            .filter(|id| text.contains(&format!("<@{id}>")))
            .collect(),
        role_ids: had
            .role_ids
            .iter()
            .copied()
            .filter(|id| text.contains(&format!("<@&{id}>")))
            .collect(),
        everyone: had.everyone
            && (text.contains(EVERYONE_TEXT) || !row.text.contains(EVERYONE_TEXT)),
    }
}

/// What goes out for the text of the composer: each mention that was
/// taken from the list and still stands in the text, as a whole word,
/// becomes the place the protocol writes (`<@id>` for a member, `<@&id>`
/// for a role), and who it names is listed. "Everyone" stays the word it
/// is, and sets the flag.
///
/// Where two names could stand, the longer one does; of two members who
/// go by the same name, each takes a place in the order they were taken
/// from the list. A name that is in the text and was not taken from the
/// list is text.
pub fn written(draft: &str, picked: &[Picked]) -> (String, v2::Mentions) {
    let mut text = String::with_capacity(draft.len());
    let mut mentions = v2::Mentions::default();
    let mut placed = vec![false; picked.len()];
    let mut rest = draft;
    while let Some(at) = rest.find('@') {
        text.push_str(&rest[..at]);
        let here = &rest[at..];
        let stands = |pick: &Picked| {
            here.strip_prefix(pick.text.as_str())
                .is_some_and(|after| !after.starts_with(char::is_alphanumeric))
        };
        let longest = picked
            .iter()
            .filter(|pick| stands(pick))
            .map(|pick| pick.text.len())
            .max();
        let same = || {
            picked
                .iter()
                .enumerate()
                .filter(|(_, pick)| Some(pick.text.len()) == longest && stands(pick))
        };
        let chosen = same()
            .find(|(index, _)| !placed[*index])
            .or_else(|| same().next_back());
        let Some((index, pick)) = chosen else {
            text.push('@');
            rest = &here[1..];
            continue;
        };
        placed[index] = true;
        match pick.target {
            MentionTarget::Member(UserId(id)) => {
                text.push_str(&format!("<@{id}>"));
                if pick.notify && !mentions.user_ids.contains(&id) {
                    mentions.user_ids.push(id);
                }
            }
            MentionTarget::Role(RoleId(id)) => {
                text.push_str(&format!("<@&{id}>"));
                if pick.notify && !mentions.role_ids.contains(&id) {
                    mentions.role_ids.push(id);
                }
            }
            MentionTarget::Everyone => {
                text.push_str(&pick.text);
                mentions.everyone |= pick.notify;
            }
        }
        rest = &here[pick.text.len()..];
    }
    text.push_str(rest);
    (text, mentions)
}

/// The mentions of `more` added to `kept`, each member and role once.
pub(super) fn with_mentions(mut kept: v2::Mentions, more: v2::Mentions) -> v2::Mentions {
    for id in more.user_ids {
        if !kept.user_ids.contains(&id) {
            kept.user_ids.push(id);
        }
    }
    for id in more.role_ids {
        if !kept.role_ids.contains(&id) {
            kept.role_ids.push(id);
        }
    }
    kept.everyone |= more.everyone;
    kept
}

/// The mention list of the composer: which mention is being written,
/// moving its choice, taking a row, closing it. They need the chat and
/// not its window.
pub(super) fn mention(
    view: &mut ViewState,
    chat: ChatKey,
    data: &PartyData,
    command: Command,
    now_ms: i64,
) {
    match command {
        Command::SetMentionQuery(query) => {
            // The composer sends what stands before the caret: more than a
            // name is long is no mention, whoever sends it.
            view.mention = query
                .filter(|query| query.text.chars().count() <= MentionQuery::MAX_CHARS)
                .map(|query| MentionAsk {
                    query,
                    selected: 0,
                    closed: false,
                });
        }
        Command::MoveMention(by) => {
            if let Some(ask) = view.mention.as_mut().filter(|ask| !ask.closed) {
                let rows = mention_rows(data, chat.channel, &ask.query.text, now_ms);
                ask.selected = MentionPicker {
                    query: ask.query.clone(),
                    rows,
                    selected: ask.selected,
                }
                .stepped(by);
            }
        }
        Command::PickMention(place) => {
            let Some(ask) = view.mention.take().filter(|ask| !ask.closed) else {
                return;
            };
            let rows = mention_rows(data, chat.channel, &ask.query.text, now_ms);
            let place = place.unwrap_or_else(|| ask.selected.min(rows.len().saturating_sub(1)));
            let Some(row) = rows.get(place) else {
                return;
            };
            let pick = Picked {
                text: format!("@{}", row.name),
                target: row.target,
                notify: true,
            };
            // What is no longer in the text is not remembered either.
            let draft = &view.draft;
            view.picked.retain(|held| draft.contains(&held.text));
            let held = view
                .picked
                .iter()
                .position(|held| held.text == pick.text && held.target == pick.target);
            match held {
                Some(place) => view.picked[place].notify = true,
                None if view.picked.len() >= MAX_PICKED_MENTIONS => {
                    view.failed(msg::chat_error_mentions(), now_ms);
                    return;
                }
                None => view.picked.push(pick),
            }
            let (draft, caret) = ask.query.complete(&view.draft, &row.name);
            view.draft = draft;
            // The mention is written: what stands there now is the name,
            // and its list is closed.
            view.mention = Some(MentionAsk {
                query: MentionQuery::written(&row.name, caret),
                selected: 0,
                closed: true,
            });
        }
        Command::CloseMentions => {
            if let Some(ask) = &mut view.mention {
                ask.closed = true;
            }
        }
        _ => {}
    }
}
