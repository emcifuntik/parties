//! The party in front: its header, rooms, channels, members and the user's
//! own state.

use parties_perm::Permissions;
use parties_proto::v2::{self, ChannelKind, TrackKind, VideoCodec};

use super::super::source::{PartyData, SessionKey, SessionSource, Sources};
use super::super::text;
use super::super::view::{Drawer, ViewState};
use super::{capacity, locked, online_count};
use crate::model::{
    AdminChannel, Avatar, ChannelId, Chat, ChatDrawer, ChatSearch, Member, MemberGroup, MemberKey,
    MemberList, PartyHeader, PartyIcon, Presence, ProfileCard, RoleId, RoomActivity, RoomId,
    RoomMember, RoomRef, RoomStream, SelfState, StreamSource, Streams, TextChannel, UserId,
    VoiceRoom,
};

/// The presence a member's record carries. A value this version does not
/// know reads as offline.
pub(super) fn presence(wire: i32) -> Presence {
    match v2::Presence::try_from(wire) {
        Ok(v2::Presence::Online) => Presence::Online,
        Ok(v2::Presence::Idle) => Presence::Idle,
        Ok(v2::Presence::DoNotDisturb) => Presence::DoNotDisturb,
        Ok(v2::Presence::Offline | v2::Presence::Unspecified) | Err(_) => Presence::Offline,
    }
}

/// The people in a voice room, each once, in the order of their sessions.
pub(super) fn people_in(data: &PartyData, room: u64) -> Vec<u64> {
    let mut people = Vec::new();
    for state in data.voice_states.values() {
        if state.channel_id == room && !people.contains(&state.user_id) {
            people.push(state.user_id);
        }
    }
    people
}

/// What a kind of track is to the window; `None` for a microphone and for
/// the sound of a screen, which are not streams of their own.
fn stream_source(kind: i32) -> Option<StreamSource> {
    match TrackKind::try_from(kind) {
        Ok(TrackKind::Screen) => Some(StreamSource::Screen),
        Ok(TrackKind::Camera) => Some(StreamSource::Camera),
        Ok(TrackKind::AuxAudio) => Some(StreamSource::Music),
        _ => None,
    }
}

/// "1440p, AV1", from what a track says about itself.
fn track_quality(track: &v2::Track) -> String {
    let codec = match VideoCodec::try_from(track.codec) {
        Ok(VideoCodec::Av1) => "AV1",
        Ok(VideoCodec::H265) => "H.265",
        Ok(VideoCodec::H264) => "H.264",
        _ => "",
    };
    match (track.height, codec) {
        (0, codec) => codec.to_owned(),
        (height, "") => format!("{height}p"),
        (height, codec) => format!("{height}p, {codec}"),
    }
}

/// One party, as the window is about to show it.
pub(super) struct PartyView<'a> {
    pub party: u64,
    pub session: SessionKey,
    pub data: &'a PartyData,
    pub view: &'a ViewState,
    pub sources: &'a Sources,
    pub now_ms: i64,
}

impl<'a> PartyView<'a> {
    pub fn new(
        session: &'a SessionSource,
        sources: &'a Sources,
        view: &'a ViewState,
        now_ms: i64,
    ) -> Self {
        Self {
            party: session.party.unwrap_or(0),
            session: session.key,
            data: &session.data,
            view,
            sources,
            now_ms,
        }
    }

    pub fn header(&self) -> PartyHeader {
        let data = self.data;
        PartyHeader {
            name: self.sources.party_name(self.party),
            icon: self
                .sources
                .party(self.party)
                .map_or(PartyIcon::Server, |record| record.icon),
            locked: locked(data),
            owned: data.owner_id != 0 && data.owner_id == data.user_id,
            online: online_count(data),
            capacity: capacity(data),
        }
    }

    /// The user's own mute and deafen flags are the session's intent: they
    /// are theirs before the server has said so.
    fn activity(&self, state: &v2::VoiceState, sharing: bool) -> RoomActivity {
        let data = self.data;
        let own = state.session_id == data.server_session_id;
        let member = data.member(state.user_id);
        let deafened = if own {
            data.voice.deafened
        } else {
            state.self_deafened
        } || member.is_some_and(|member| member.server_deafened);
        let muted = if own {
            data.voice.muted
        } else {
            state.self_muted
        } || member.is_some_and(|member| member.server_muted);
        if deafened {
            RoomActivity::Deafened
        } else if muted {
            RoomActivity::Muted
        } else if data.is_speaking(state.user_id) {
            RoomActivity::Speaking
        } else if sharing {
            RoomActivity::SharingScreen
        } else {
            RoomActivity::Listening
        }
    }

    pub fn voice_rooms(&self) -> Vec<VoiceRoom> {
        let data = self.data;
        data.channels_of(ChannelKind::Voice)
            .into_iter()
            .map(|room| {
                let mut streams: Vec<RoomStream> = Vec::new();
                for track in data.tracks.values() {
                    let Some(source) = stream_source(track.kind) else {
                        continue;
                    };
                    if track.channel_id != room.id
                        || streams.iter().any(|stream| {
                            stream.owner == UserId(track.user_id) && stream.source == source
                        })
                    {
                        continue;
                    }
                    streams.push(RoomStream {
                        owner: UserId(track.user_id),
                        source,
                        quality: track_quality(track),
                        // Who watches is not mirrored, and there is no frame
                        // to preview without the video pipeline.
                        watching: 0,
                        preview: None,
                    });
                }
                let mut members: Vec<RoomMember> = Vec::new();
                for state in data.voice_states.values() {
                    if state.channel_id != room.id
                        || members
                            .iter()
                            .any(|member| member.user == UserId(state.user_id))
                    {
                        continue;
                    }
                    let name = data.member_name(state.user_id).to_owned();
                    let sharing = streams.iter().any(|stream| {
                        stream.owner == UserId(state.user_id)
                            && stream.source == StreamSource::Screen
                    });
                    members.push(RoomMember {
                        user: UserId(state.user_id),
                        avatar: Avatar::monogram(&name),
                        name,
                        activity: self.activity(state, sharing),
                    });
                }
                VoiceRoom {
                    id: RoomId(room.id),
                    name: room.name.clone(),
                    topic: room.topic.clone(),
                    members,
                    streams,
                }
            })
            .collect()
    }

    pub fn text_channels(&self) -> Vec<TextChannel> {
        self.data
            .channels_of(ChannelKind::Text)
            .into_iter()
            .map(|channel| TextChannel {
                id: ChannelId(channel.id),
                name: channel.name.clone(),
                unread: self
                    .data
                    .read_states
                    .get(channel.id)
                    .is_some_and(|marker| marker.last_message_id > marker.last_read_id),
            })
            .collect()
    }

    /// The text channel that is open: the one the user chose while it is
    /// still there, else the one new members land in, else the first.
    pub fn selected_channel(&self) -> Option<u64> {
        let data = self.data;
        let exists = |id: &u64| data.channel(*id, ChannelKind::Text).is_some();
        self.view
            .selected_channel
            .get(&self.party)
            .copied()
            .filter(exists)
            .or_else(|| {
                self.sources
                    .party(self.party)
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

    /// The voice room the user is in.
    pub fn own_room(&self) -> Option<&'a v2::Channel> {
        self.data
            .own_room()
            .and_then(|room| self.data.channel(room, ChannelKind::Voice))
    }

    /// Whether the party has this channel.
    pub fn has(&self, channel: AdminChannel) -> bool {
        match channel {
            AdminChannel::Voice(RoomId(id)) => self.data.channel(id, ChannelKind::Voice).is_some(),
            AdminChannel::Text(ChannelId(id)) => self.data.channel(id, ChannelKind::Text).is_some(),
        }
    }

    /// The chat panel: the channel it is on. Its messages have no source
    /// yet.
    pub fn chat(&self) -> Chat {
        let channel = self
            .selected_channel()
            .and_then(|id| self.data.channel(id, ChannelKind::Text));
        let mut chat = Chat::new(
            ChannelId(channel.map_or(0, |channel| channel.id)),
            channel.map_or("", |channel| channel.name.as_str()),
            channel.map_or("", |channel| channel.topic.as_str()),
            // No message has a source yet: nothing is listed, answered,
            // edited, pinned, found or attached.
            Vec::new(),
        );
        // The lists of the header open and close; they have nothing to
        // show, and a search has no result to give.
        chat.drawer = match self.view.chat_drawer {
            Some(Drawer::Pinned) => Some(ChatDrawer::Pinned(Vec::new())),
            Some(Drawer::Search) => Some(ChatDrawer::Search(ChatSearch {
                query: self.view.chat_search.clone(),
                results: None,
            })),
            None => None,
        };
        chat
    }

    /// The room a member is in, and whether they share a screen there.
    fn whereabouts(&self, user: u64) -> Option<(&'a v2::Channel, bool)> {
        let data = self.data;
        let state = data
            .voice_states
            .values()
            .find(|state| state.user_id == user)?;
        let room = data.channel(state.channel_id, ChannelKind::Voice)?;
        let sharing = data.tracks.values().any(|track| {
            track.user_id == user
                && track.channel_id == room.id
                && track.kind == TrackKind::Screen as i32
        });
        Some((room, sharing))
    }

    /// The presence the window shows for a member: the user's own is never
    /// offline while they are connected.
    fn presence_of(&self, member: &v2::Member) -> Presence {
        let shown = presence(member.presence);
        if member.user_id == self.data.user_id && shown == Presence::Offline {
            Presence::Online
        } else {
            shown
        }
    }

    /// One line of state under a member's name.
    fn status(&self, member: &v2::Member) -> String {
        if let Some((room, sharing)) = self.whereabouts(member.user_id) {
            return if sharing {
                "Sharing a screen".to_owned()
            } else {
                format!("In {}", room.name)
            };
        }
        match self.presence_of(member) {
            Presence::Online => String::new(),
            Presence::Idle => "Idle".to_owned(),
            Presence::DoNotDisturb => "Do not disturb".to_owned(),
            Presence::Offline if member.last_seen_at_ms != 0 => format!(
                "Last seen {}",
                text::ago(
                    self.now_ms,
                    i64::try_from(member.last_seen_at_ms).unwrap_or(i64::MAX)
                )
            ),
            Presence::Offline => String::new(),
        }
    }

    /// Every member the session mirrors, the user included, by name and
    /// id.
    pub fn everyone(&self) -> Vec<&'a v2::Member> {
        let data = self.data;
        let mut members: Vec<&v2::Member> = data.members.values().map(|member| &**member).collect();
        if !data.members.contains(data.user_id) {
            members.push(&data.me);
        }
        members.sort_by_cached_key(|member| {
            (PartyData::name_of(member).to_lowercase(), member.user_id)
        });
        members
    }

    fn member(&self, member: &v2::Member) -> Member {
        let name = PartyData::name_of(member).to_owned();
        Member {
            user: UserId(member.user_id),
            avatar: Avatar::monogram(&name),
            name,
            presence: self.presence_of(member),
            status: self.status(member),
            speaking: self.data.is_speaking(member.user_id),
        }
    }

    /// The members panel: one group per role that lists its holders apart,
    /// highest first, then everyone else who is online, then who is not.
    pub fn member_list(&self) -> MemberList {
        let data = self.data;
        let everyone = self.everyone();
        let hoisted: Vec<&v2::Role> = data
            .roles_by_rank()
            .into_iter()
            .filter(|role| role.hoisted && role.id != data.everyone_role_id)
            .collect();
        // The group of an online member: the highest of their roles that
        // lists its holders apart.
        let group_of = |member: &v2::Member| {
            hoisted
                .iter()
                .position(|role| member.role_ids.contains(&role.id))
        };
        let online = |member: &&&v2::Member| self.presence_of(member) != Presence::Offline;
        let mut groups = Vec::new();
        for (index, role) in hoisted.iter().enumerate() {
            let members: Vec<Member> = everyone
                .iter()
                .filter(online)
                .filter(|member| group_of(member) == Some(index))
                .map(|member| self.member(member))
                .collect();
            if !members.is_empty() {
                groups.push(MemberGroup {
                    title: role.name.clone(),
                    count: Some(count(members.len())),
                    members,
                });
            }
        }
        let others: Vec<Member> = everyone
            .iter()
            .filter(online)
            .filter(|member| group_of(member).is_none())
            .map(|member| self.member(member))
            .collect();
        let online_total = online_count(data);
        if !others.is_empty() {
            groups.push(MemberGroup {
                title: "Online".to_owned(),
                count: Some(count(others.len())),
                members: others,
            });
        }
        let offline: Vec<Member> = everyone
            .iter()
            .filter(|member| self.presence_of(member) == Presence::Offline)
            .map(|member| self.member(member))
            .collect();
        // A large party sends only the members who are online: the rest are
        // counted, not listed.
        let offline_total = data
            .member_count
            .saturating_sub(online_total)
            .max(count(offline.len()));
        let hidden = offline_total.saturating_sub(count(offline.len()));
        if offline_total > 0 {
            groups.push(MemberGroup {
                title: "Offline".to_owned(),
                count: Some(offline_total),
                members: offline,
            });
        }
        MemberList { groups, hidden }
    }

    pub fn me(&self) -> SelfState {
        let data = self.data;
        let own = data.own();
        let name = PartyData::name_of(own).to_owned();
        let mut streams = Streams::default();
        for track in data.tracks.values() {
            if track.session_id == data.server_session_id
                && let Some(source) = stream_source(track.kind)
            {
                streams.set(source, true);
            }
        }
        SelfState {
            user: UserId(data.user_id),
            avatar: Avatar::monogram(&name),
            name,
            presence: self.presence_of(own),
            room: self.own_room().map(|room| RoomRef {
                id: RoomId(room.id),
                name: room.name.clone(),
            }),
            latency_ms: data.latency_ms(),
            muted: data.voice.muted,
            deafened: data.voice.deafened,
            streams,
        }
    }

    /// Whether the user may mute, kick or ban this member, as far as the
    /// client can tell: the server's gate is the rule.
    fn can_moderate(&self, member: &v2::Member) -> bool {
        let data = self.data;
        member.user_id != data.user_id
            && member.user_id != data.owner_id
            && (data.may(Permissions::KICK_MEMBERS)
                || data.may(Permissions::BAN_MEMBERS)
                || data.may(Permissions::MUTE_MEMBERS))
    }

    /// The card of a member the session mirrors.
    pub fn profile_card(&self, user: u64) -> Option<ProfileCard> {
        let data = self.data;
        let member = data.member(user)?;
        let name = PartyData::name_of(member).to_owned();
        let shown = self.presence_of(member);
        let status = match (self.whereabouts(user), shown) {
            (Some((room, _)), _) => format!("{}, in {}", shown.label(), room.name),
            (None, Presence::Offline) if member.last_seen_at_ms != 0 => format!(
                "Offline, last seen {}",
                text::ago(
                    self.now_ms,
                    i64::try_from(member.last_seen_at_ms).unwrap_or(i64::MAX)
                )
            ),
            (None, shown) => shown.label().to_owned(),
        };
        let heard = self.sources.audio.user(self.session, user);
        let (volume, muted_for_me) = (super::volume_percent(heard.volume), heard.muted);
        Some(ProfileCard {
            user: UserId(user),
            avatar: Avatar::monogram(&name),
            name,
            presence: shown,
            is_self: user == data.user_id,
            role: data.top_role(member).map(|role| RoleId(role.id)),
            status,
            member_since: joined(member),
            // A member's record does not carry their key.
            key: MemberKey::Software,
            fingerprint: String::new(),
            joined_with: String::new(),
            volume,
            muted_for_me,
            server_muted: member.server_muted,
            can_moderate: self.can_moderate(member),
        })
    }
}

/// When a member joined: "14 Mar 2026"; empty when the record does not say.
pub(super) fn joined(member: &v2::Member) -> String {
    if member.joined_at_ms == 0 {
        String::new()
    } else {
        text::date(i64::try_from(member.joined_at_ms).unwrap_or(i64::MAX))
    }
}

pub(super) fn count(len: usize) -> u32 {
    u32::try_from(len).unwrap_or(u32::MAX)
}
