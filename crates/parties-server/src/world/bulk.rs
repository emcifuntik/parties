//! The requests of the area "Bulk": the ones that read a lot and travel on
//! a stream of their own (`docs/rust-rewrite/03-protocol-v2.md` sections
//! 5.4 and 7).
//!
//! Every function here returns the whole page of its request. `World::
//! handle_bulk` splits it into frames with `parties_proto::bulk::split`, so
//! that no frame is larger than a bulk frame may be.
//!
//! A page never holds more entries than its request allows: the limit
//! asked, or the default and the maximum of `parties_proto::limits`. Whether
//! there is more is something the page says itself, so every listing reads
//! one entry more than it returns.
//!
//! | Request | What the page holds |
//! |---|---|
//! | `FetchHistory` | Messages of one channel, oldest first, around an anchor |
//! | `SearchMessages` | Messages that hold every word, newest first, from the channels the member may read |
//! | `FetchPins` | The pinned messages of a channel |
//! | `ListMembers` | The member directory in pages, or members by id |
//! | `ListBans` | The bans, newest first |
//! | `ListJoinCodes` | The member's own join codes, or with `ManageJoinCodes` everyone's |
//! | `FetchAuditLog` | Audit entries, filtered |
//! | `FetchPicture` | Profile pictures by hash, in parts of 32 KiB, read from the database |

use core::ops::Bound;
use std::collections::BTreeSet;

use parties_perm::{ChannelId, Permissions, RoleId, Timestamp, UserId};
use parties_proto::bulk::{missing_picture, picture_parts};
use parties_proto::bytes::Bytes;
use parties_proto::ids::{AuditEntryId, MessageId};
use parties_proto::limits::{
    AUDIT_PAGE, BAN_PAGE, HISTORY_PAGE, JOIN_CODE_PAGE, MAX_MEMBER_LOOKUP, MAX_PICTURES_PER_FETCH,
    MEMBER_PAGE, PageLimit, SEARCH_PAGE,
};
use parties_proto::text;
use parties_proto::v2::{self, fetch_audit_log, fetch_history, response::Payload};

use super::World;
use super::access::{Authorized, Reject, field};
use crate::audit::AuditAction;
use crate::ids::BanId;
use crate::model::{ChannelKind, JoinCodeStatus, MemberState, PictureHash};
use crate::storage::{Anchor, AuditQuery, SearchQuery};

/// How many entries a page holds at most.
fn page_len(limit: PageLimit, asked: u32) -> usize {
    usize::try_from(limit.resolve(asked)).unwrap_or(usize::MAX)
}

/// An id a request names, where 0 stands for none.
fn named<T>(id: u64, wrap: impl FnOnce(u64) -> T) -> Option<T> {
    (id != 0).then(|| wrap(id))
}

/// Cuts a listing that read one entry more than its page holds, and says
/// whether the listing ended.
fn cut<T>(mut entries: Vec<T>, limit: usize) -> (Vec<T>, bool) {
    let reached_end = entries.len() <= limit;
    entries.truncate(limit);
    (entries, reached_end)
}

impl World {
    /// The channel a request was authorized in, when it has a chat.
    fn chat_of(&self, auth: &Authorized) -> Result<ChannelId, Reject> {
        let channel = auth
            .channel()
            .and_then(|channel| self.d.channels.get(&channel))
            .ok_or_else(Reject::not_found)?;
        if channel.kind == ChannelKind::Category {
            return Err(Reject::invalid("channel_id: a category has no chat"));
        }
        Ok(channel.id)
    }

    /// `FetchHistory`.
    pub(super) fn fetch_history(
        &mut self,
        auth: &Authorized,
        request: &v2::FetchHistory,
    ) -> Result<Payload, Reject> {
        let channel = self.chat_of(auth)?;
        let anchor = match request.anchor {
            None => Anchor::Newest,
            Some(fetch_history::Anchor::BeforeId(id)) => Anchor::Before(MessageId(id)),
            Some(fetch_history::Anchor::AfterId(id)) => Anchor::After(MessageId(id)),
            Some(fetch_history::Anchor::AroundId(id)) => Anchor::Around(MessageId(id)),
        };
        let limit = page_len(HISTORY_PAGE, request.limit);
        let viewer = Some(auth.user());
        let history = self
            .read(|storage| storage.history(channel, anchor, limit, viewer))?
            .ok_or_else(Reject::not_found)?;
        Ok(Payload::FetchHistory(v2::HistoryPage {
            messages: self.messages_for(auth.session(), &history.messages),
            reached_start: history.reached_start,
            reached_end: history.reached_end,
        }))
    }

    /// `SearchMessages`: in the channel named, or in every channel where
    /// the member holds `ViewChannel` and `ReadMessageHistory`.
    pub(super) fn search_messages(
        &mut self,
        auth: &Authorized,
        request: &v2::SearchMessages,
    ) -> Result<Payload, Reject> {
        let user = auth.user();
        let words = field("query", text::search_query(&request.query))?;
        let channels = match auth.channel() {
            // The gate has tested both permissions there.
            Some(_) => vec![self.chat_of(auth)?],
            None => {
                let perm = self
                    .perm(user)
                    .ok_or_else(|| Reject::precondition("the session has no member"))?;
                let needed = Permissions::VIEW_CHANNEL | Permissions::READ_MESSAGE_HISTORY;
                self.d
                    .channels
                    .values()
                    .filter(|channel| channel.kind != ChannelKind::Category)
                    .filter(|channel| perm.in_channel(channel, self.now).contains(needed))
                    .map(|channel| channel.id)
                    .collect()
            }
        };
        let query = SearchQuery {
            words,
            channels,
            author: named(request.author_id, UserId),
            has_attachment: request.has_attachment,
            before: named(request.before_id, MessageId),
            limit: page_len(SEARCH_PAGE, request.limit),
        };
        let (messages, reached_end) = self.read(|storage| storage.search(&query, Some(user)))?;
        Ok(Payload::SearchMessages(v2::SearchPage {
            messages: self.messages_for(auth.session(), &messages),
            reached_end,
        }))
    }

    /// `FetchPins`.
    pub(super) fn fetch_pins(&mut self, auth: &Authorized) -> Result<Payload, Reject> {
        let channel = self.chat_of(auth)?;
        let viewer = Some(auth.user());
        let pins = self.read(|storage| storage.pins(channel, viewer))?;
        Ok(Payload::FetchPins(v2::PinsPage {
            messages: self.messages_for(auth.session(), &pins),
        }))
    }

    /// `ListMembers`: the directory in ascending order of ids, filtered,
    /// or exactly the members named.
    pub(super) fn list_members(&self, request: &v2::ListMembers) -> Result<Payload, Reject> {
        let wire = |member: &MemberState| self.wire_member(member, self.presence_of(member.id));
        if !request.user_ids.is_empty() {
            if request.user_ids.len() > MAX_MEMBER_LOOKUP {
                return Err(Reject::invalid("user_ids: more than a lookup can name"));
            }
            let named: BTreeSet<UserId> = request.user_ids.iter().map(|id| UserId(*id)).collect();
            return Ok(Payload::ListMembers(v2::MemberPage {
                members: named
                    .iter()
                    .filter_map(|user| self.d.members.get(user))
                    .map(wire)
                    .collect(),
                reached_end: true,
            }));
        }

        let query = match request.query.as_str() {
            "" => None,
            query => Some(field("query", text::search_query(query))?.to_lowercase()),
        };
        let role = named(request.role_id, RoleId).filter(|role| *role != self.everyone);
        let limit = page_len(MEMBER_PAGE, request.limit);
        let after = (Bound::Excluded(UserId(request.after_id)), Bound::Unbounded);
        let found: Vec<&MemberState> = self
            .d
            .members
            .range(after)
            .map(|(_, member)| member)
            .filter(|member| role.is_none_or(|role| member.has_role(role)))
            .filter(|member| {
                query.as_deref().is_none_or(|query| {
                    member.display_name.to_lowercase().contains(query)
                        || member.nickname.to_lowercase().contains(query)
                })
            })
            .take(limit.saturating_add(1))
            .collect();
        let (found, reached_end) = cut(found, limit);
        Ok(Payload::ListMembers(v2::MemberPage {
            members: found.into_iter().map(wire).collect(),
            reached_end,
        }))
    }

    /// `ListBans`: newest first. A ban that ran out is not listed: it is
    /// removed when it ends.
    pub(super) fn list_bans(&self, request: &v2::ListBans) -> Payload {
        let limit = page_len(BAN_PAGE, request.limit);
        let before = named(request.before_id, BanId).unwrap_or(BanId(u64::MAX));
        let bans: Vec<v2::Ban> = self
            .d
            .bans
            .range(..before)
            .rev()
            .take(limit.saturating_add(1))
            .map(|(_, ban)| ban.to_wire())
            .collect();
        let (bans, reached_end) = cut(bans, limit);
        Payload::ListBans(v2::BanPage { bans, reached_end })
    }

    /// `ListJoinCodes`: newest first. Without `ManageJoinCodes` a member
    /// sees their own codes, whatever the request asks for.
    pub(super) fn list_join_codes(
        &self,
        auth: &Authorized,
        request: &v2::ListJoinCodes,
    ) -> Payload {
        let now = self.now;
        let user = auth.user();
        let all = auth.held().contains(Permissions::MANAGE_JOIN_CODES);
        let creator = named(request.creator_id, UserId);
        let limit = page_len(JOIN_CODE_PAGE, request.limit);
        let before = match request.before_id {
            0 => u64::MAX,
            id => id,
        };
        let codes: Vec<v2::JoinCode> = self
            .d
            .join_codes
            .values()
            .rev()
            .filter(|code| code.id.0 < before)
            .filter(|code| all || code.creator == user)
            .filter(|code| creator.is_none_or(|creator| code.creator == creator))
            .filter(|code| request.include_inactive || code.status(now) == JoinCodeStatus::Active)
            .take(limit.saturating_add(1))
            .map(|code| self.wire_join_code(code))
            .collect();
        let (join_codes, reached_end) = cut(codes, limit);
        Payload::ListJoinCodes(v2::JoinCodePage {
            join_codes,
            reached_end,
        })
    }

    /// `FetchAuditLog`.
    pub(super) fn fetch_audit_log(
        &mut self,
        request: &v2::FetchAuditLog,
    ) -> Result<Payload, Reject> {
        let action = match AuditAction::try_from(request.action) {
            Ok(AuditAction::Unspecified) => None,
            Ok(action) => Some(action),
            // An action this version does not know has no entries.
            Err(_) => {
                return Ok(Payload::FetchAuditLog(v2::AuditPage {
                    entries: Vec::new(),
                    reached_end: true,
                }));
            }
        };
        let (before, after) = match request.anchor {
            None => (None, None),
            Some(fetch_audit_log::Anchor::BeforeId(id)) => (Some(AuditEntryId(id)), None),
            Some(fetch_audit_log::Anchor::AfterId(id)) => (None, Some(AuditEntryId(id))),
        };
        let target = request
            .target
            .as_ref()
            .filter(|target| target.kind != v2::AuditTargetKind::Unspecified as i32);
        let query = AuditQuery {
            before,
            after,
            actor: named(request.actor_id, UserId),
            action,
            target_kind: target.map(|target| target.kind),
            target_id: target.and_then(|target| named(target.id, |id| id)),
            since: named(request.since_ms, Timestamp),
            until: named(request.until_ms, Timestamp),
            limit: page_len(AUDIT_PAGE, request.limit),
        };
        let (entries, reached_end) = self.read(|storage| storage.audit_page(&query))?;
        Ok(Payload::FetchAuditLog(v2::AuditPage {
            entries: entries.iter().map(|entry| entry.to_wire()).collect(),
            reached_end,
        }))
    }

    /// `FetchPicture`: the pictures the server holds, by hash, each as its
    /// parts in order. A hash the server does not hold gets one part that
    /// says so.
    pub(super) fn fetch_picture(&mut self, request: &v2::FetchPicture) -> Result<Payload, Reject> {
        if request.sha512.is_empty() || request.sha512.len() > MAX_PICTURES_PER_FETCH {
            return Err(Reject::invalid("sha512: between 1 and 16 hashes"));
        }
        let mut parts = Vec::new();
        for (index, hash) in request.sha512.iter().enumerate() {
            let index = u32::try_from(index).unwrap_or(u32::MAX);
            let hash = PictureHash::from_slice(hash)
                .ok_or_else(|| Reject::invalid("sha512: not a SHA-512"))?;
            // Only what the directory refers to is handed out.
            let held = if self.d.pictures.contains_key(&hash) {
                self.read(|storage| storage.picture_data(&hash))?
            } else {
                None
            };
            match held {
                Some((format, data)) => {
                    parts.extend(picture_parts(index, format.to_wire(), &Bytes::from(data)));
                }
                None => parts.push(missing_picture(index)),
            }
        }
        Ok(Payload::FetchPicture(v2::PicturePage { parts }))
    }
}
