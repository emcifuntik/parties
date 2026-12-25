//! Who a mention can name, while it is written in the composer.

use parties_perm::Permissions;
use parties_proto::v2::{self, ChannelKind};

use super::super::super::source::PartyData;
use super::super::party::PartyView;
use super::super::party_rules::{ChannelRules, PartyRules};
use super::{EVERYONE_TEXT, chat_permissions};
use crate::model::{
    MentionPicker, MentionRow, MentionTarget, RoleId, UserId, mention_order, name_matches,
};
use crate::msg;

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
    let rules = PartyRules::of(data, now_ms);
    let room = data.channels.get(channel).map(|row| ChannelRules::of(row));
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
        let held = rules.held(&rules.member(member), room.as_ref());
        if !held.contains(Permissions::VIEW_CHANNEL) {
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
}
