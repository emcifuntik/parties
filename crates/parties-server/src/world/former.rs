//! The names of former members that travel beside what names them
//! (`docs/architecture/03-protocol-v2.md` section 5.6, "Former members").
//!
//! The names are looked up from the finished wire form, after everything
//! the receiver may not see was left out of it. So a receiver learns the
//! name of somebody who is gone only together with an id that names them,
//! and there is no request that lists former members.

use std::collections::{BTreeMap, BTreeSet};

use parties_perm::UserId;
use parties_proto::ids::MessageId;
use parties_proto::names::{MAX_FORMER_MEMBERS_PER_EVENT, MAX_FORMER_MEMBERS_PER_PAGE};
use parties_proto::v2::{self, system_notice};

use super::World;
use super::access::{Authorized, Reject};
use super::view::wire_mentions;
use crate::storage::Mentions;

/// Whose names the line of a message shows by itself: the author, the
/// author of the message it answers, and who a notice is about.
fn shown_in(message: &v2::Message) -> impl Iterator<Item = u64> {
    let quoted = message.reply_to.as_ref().map(|reply| reply.author_id);
    let noticed = message
        .system
        .and_then(|notice| notice.kind)
        .map(|kind| match kind {
            system_notice::Kind::MemberJoined(joined) => {
                [joined.user_id, joined.join_code_creator_id]
            }
        });
    [Some(message.author_id), quoted]
        .into_iter()
        .flatten()
        .chain(noticed.into_iter().flatten())
}

/// Who a message mentions by name.
fn mentioned_in(mentions: Option<&v2::Mentions>) -> impl Iterator<Item = u64> {
    mentions
        .into_iter()
        .flat_map(|mentions| mentions.user_ids.iter().copied())
}

impl World {
    /// The names of those among `ids` who are no longer members, each once,
    /// in the order they are first named, at most `limit`. When the database
    /// fails there are none: the failure is in the outcome, and what the
    /// names were for is still worth sending.
    fn former_members(
        &mut self,
        ids: impl Iterator<Item = u64>,
        limit: usize,
    ) -> Vec<v2::FormerMember> {
        let mut seen = BTreeSet::new();
        let gone: Vec<UserId> = ids
            .map(UserId)
            .filter(|user| user.0 != 0 && !self.d.members.contains_key(user))
            .filter(|user| seen.insert(*user))
            .take(limit)
            .collect();
        if gone.is_empty() {
            return Vec::new();
        }
        let mut found = self
            .read(|storage| storage.former_names(&gone))
            .unwrap_or_default();
        gone.into_iter()
            .filter_map(|user| {
                Some(v2::FormerMember {
                    user_id: user.0,
                    name: found.remove(&user)?,
                })
            })
            .collect()
    }

    /// Who the quotes of replies mention. The wire has the mentions of a
    /// quoted message nowhere, but its excerpt shows their places.
    fn mentioned_in_quotes(&mut self, messages: &[v2::Message]) -> Vec<u64> {
        let excerpts: BTreeMap<MessageId, &str> = messages
            .iter()
            .filter_map(|message| message.reply_to.as_ref())
            .filter(|reply| reply.excerpt.contains("<@"))
            .map(|reply| (MessageId(reply.message_id), reply.excerpt.as_str()))
            .collect();
        if excerpts.is_empty() {
            return Vec::new();
        }
        let quoted: Vec<MessageId> = excerpts.keys().copied().collect();
        self.read(|storage| storage.mentioned_in(&quoted))
            .unwrap_or_default()
            .into_iter()
            .filter(|(message, user)| {
                let place = format!("<@{}>", user.0);
                excerpts
                    .get(message)
                    .is_some_and(|excerpt| excerpt.contains(&place))
            })
            .map(|(_, user)| user.0)
            .collect()
    }

    /// The former members a page of messages names. Who the lines show
    /// comes before who their texts mention.
    pub(super) fn former_in_messages(&mut self, messages: &[v2::Message]) -> Vec<v2::FormerMember> {
        let quoted = self.mentioned_in_quotes(messages);
        let shown = messages.iter().flat_map(shown_in);
        let mentioned = messages
            .iter()
            .flat_map(|message| mentioned_in(message.mentions.as_ref()));
        self.former_members(
            shown.chain(mentioned).chain(quoted),
            MAX_FORMER_MEMBERS_PER_PAGE,
        )
    }

    /// The former members a page of join codes names: who made them and who
    /// used them.
    pub(super) fn former_in_codes(&mut self, codes: &[v2::JoinCode]) -> Vec<v2::FormerMember> {
        self.named_by_codes(codes, MAX_FORMER_MEMBERS_PER_PAGE)
    }

    /// The former members one join code names, as its event carries them.
    pub(super) fn former_in_code(&mut self, code: &v2::JoinCode) -> Vec<v2::FormerMember> {
        self.named_by_codes(core::slice::from_ref(code), MAX_FORMER_MEMBERS_PER_EVENT)
    }

    fn named_by_codes(&mut self, codes: &[v2::JoinCode], limit: usize) -> Vec<v2::FormerMember> {
        let creators = codes.iter().map(|code| code.creator_id);
        let users = codes
            .iter()
            .flat_map(|code| code.redeemed_by.iter().copied());
        self.former_members(creators.chain(users), limit)
    }

    /// The former members bans name: who was banned and by whom.
    pub(super) fn former_in_bans(&mut self, bans: &[v2::Ban]) -> Vec<v2::FormerMember> {
        self.former_members(
            bans.iter().flat_map(|ban| [ban.actor_id, ban.user_id]),
            MAX_FORMER_MEMBERS_PER_PAGE,
        )
    }

    /// The former members audit entries name: who acted, and the member an
    /// entry is about.
    pub(super) fn former_in_entries(
        &mut self,
        entries: &[v2::AuditEntry],
    ) -> Vec<v2::FormerMember> {
        let targets = entries
            .iter()
            .filter_map(|entry| entry.target.as_ref())
            .filter(|target| target.kind == v2::AuditTargetKind::Member as i32)
            .map(|target| target.id);
        let actors = entries.iter().map(|entry| entry.actor_id);
        self.former_members(actors.chain(targets), MAX_FORMER_MEMBERS_PER_PAGE)
    }

    /// A message as the result of the request that wrote it.
    pub(super) fn message_result(&mut self, message: Option<v2::Message>) -> v2::MessageResult {
        v2::MessageResult {
            former_members: self.former_in_messages(message.as_slice()),
            message,
        }
    }

    /// The mentions of a message after an edit: what the request names, as
    /// for a new message, and the former members it names whom the message
    /// mentioned `before`. Their place is still in the text, and without
    /// them nobody would be told whose name belongs there.
    pub(super) fn edited_mentions(
        &self,
        auth: &Authorized,
        asked: Option<&v2::Mentions>,
        before: &Mentions,
    ) -> Result<Mentions, Reject> {
        let mut mentions = self.mentions(auth, asked)?;
        let kept = before
            .users
            .iter()
            .filter(|user| !self.d.members.contains_key(user))
            .filter(|user| mentioned_in(asked).any(|id| id == user.0));
        mentions.users.extend(kept);
        mentions.users.sort_unstable();
        Ok(mentions)
    }

    /// The edit of a message, as its event carries it.
    pub(super) fn message_edit(&mut self, text: &str, mentions: &Mentions) -> v2::MessageEdit {
        let mentions = wire_mentions(mentions);
        v2::MessageEdit {
            text: text.to_owned(),
            former_members: self
                .former_members(mentioned_in(Some(&mentions)), MAX_FORMER_MEMBERS_PER_EVENT),
            mentions: Some(mentions),
            edited_at_ms: self.now.0,
        }
    }
}
