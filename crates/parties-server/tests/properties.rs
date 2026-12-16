//! Property tests: random sequences of logins, requests of every kind,
//! calls of the host, restarts and the passing of time. After every step:
//!
//! - the database holds exactly what the world holds;
//! - the routing table is what a table built from scratch would be;
//! - every client, having applied the events it was sent, holds what a new
//!   snapshot would tell it, and knows exactly the channels the permission
//!   engine says its member may view;
//! - no event named a channel its receiver was never told about, and no
//!   sequence number went backwards (the mirror refuses both);
//! - the durable state has its shape: positions without gaps, overwrites
//!   that name what exists, one account per key;
//! - the chat every client can read is the chat its events described: no
//!   message it was not sent, none it was sent and cannot read.
//!
//! The checks are in `common::Harness::check` and `check_chat`. A second
//! test runs the same
//! generator with a fixed seed and makes sure it reaches what it is meant to
//! reach: every kind of request both carried out and refused.

mod common;

use std::collections::BTreeMap;

use common::{
    Client, Harness, Login, OWNER_SEED, code, exporter, key, picture_bytes, public_key, secret_of,
    sha512,
};
use parties_identity::LinkStatement;
use parties_perm::{ChannelId, Permissions, RoleId, Timestamp, UserId};
use parties_proto::bytes::Bytes;
use parties_proto::ids::SessionId;
use parties_proto::v2::{self, StatusCode, client_frame::Body, response::Payload};
use parties_server::gate::{RequestKind, served_by_connection};
use parties_server::ids::BanId;
use parties_server::model::IpRange;
use parties_server::world::BanRequest;
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config, TestRunner};

/// The masks requests draw from: single bits, combinations, the bit that
/// bypasses everything, a server-scope bit that an overwrite refuses.
const MASKS: [Permissions; 16] = [
    Permissions::EMPTY,
    Permissions::VIEW_CHANNEL,
    Permissions::CONNECT,
    Permissions::SPEAK,
    Permissions::VIEW_CHANNEL.union(Permissions::CONNECT),
    Permissions::STREAM_SCREEN,
    Permissions::STREAM_CAMERA.union(Permissions::USE_AUX_AUDIO),
    Permissions::SEND_MESSAGES,
    Permissions::MANAGE_CHANNELS,
    Permissions::MANAGE_ROLES,
    Permissions::MANAGE_ROLES.union(Permissions::MANAGE_CHANNELS),
    Permissions::MANAGE_SERVER,
    Permissions::CREATE_JOIN_CODES.union(Permissions::MANAGE_JOIN_CODES),
    Permissions::KICK_MEMBERS,
    Permissions::ADMINISTRATOR,
    Permissions::BYPASS_USER_LIMIT.union(Permissions::SPEAK),
];

/// The seeds of the keys that sign in, besides the owner's.
const MEMBER_SEEDS: std::ops::RangeInclusive<u8> = 2..=7;

/// The seeds of the keys members link to their accounts.
const SPARE_SEEDS: [u8; 3] = [60, 61, 62];

/// The emoji reactions draw from; the last one is not an emoji.
const EMOJI: [&str; 4] = ["\u{1F44D}", "\u{1F389}", "\u{2764}\u{FE0F}", "abc"];

/// The words searches draw from; the last one is not a query.
const WORDS: [&str; 4] = ["alpha", "hello", "nowhere", ""];

#[derive(Clone, Debug)]
enum Credential {
    None,
    Code(u8),
    /// The join code that makes its bearer the owner, when the host issued
    /// one; a wrong code otherwise.
    OwnerCode,
    Garbage,
}

#[derive(Clone, Debug)]
enum Target {
    Role(u8),
    Member(u8),
}

#[derive(Clone, Debug)]
enum Request {
    UpdateProfile {
        valid: bool,
    },
    SetPresence(u8),
    ListKeys,
    LinkKey {
        spare: u8,
        valid: bool,
    },
    UnlinkKey {
        spare: u8,
    },
    JoinVoice {
        channel: u8,
        muted: bool,
        deafened: bool,
    },
    LeaveVoice,
    SetVoiceState {
        muted: Option<bool>,
        deafened: Option<bool>,
    },
    PublishTrack {
        kind: u8,
        linked: u8,
        height: u16,
    },
    UpdateTrack {
        track: u8,
        height: u16,
    },
    UnpublishTrack {
        track: u8,
    },
    Subscribe {
        track: u8,
        audio_only: bool,
    },
    Unsubscribe {
        track: u8,
    },
    CreateChannel {
        kind: u8,
        parent: Option<u8>,
    },
    UpdateChannel {
        channel: u8,
        stale: bool,
        rename: bool,
        parent: Option<Option<u8>>,
        user_limit: Option<u8>,
    },
    DeleteChannel {
        channel: u8,
    },
    ReorderChannels {
        parent: Option<u8>,
        rotate: u8,
        drop_one: bool,
    },
    SetOverwrite {
        channel: u8,
        stale: bool,
        target: Target,
        allow: u8,
        deny: u8,
    },
    DeleteOverwrite {
        channel: u8,
        target: Target,
    },
    Sync {
        channel: u8,
    },
    CreateRole {
        mask: u8,
        limits: bool,
    },
    UpdateRole {
        role: u8,
        stale: bool,
        mask: Option<u8>,
        limits: bool,
    },
    DeleteRole {
        role: u8,
    },
    ReorderRoles {
        rotate: u8,
        drop_one: bool,
    },
    AssignRole {
        member: u8,
        role: u8,
    },
    RevokeRole {
        member: u8,
        role: u8,
    },
    UpdateSettings {
        variant: u8,
        stale: bool,
    },
    CreateJoinCode {
        uses: u8,
        role: Option<u8>,
        lifetime: u16,
    },
    RevokeJoinCode {
        pick: u8,
    },
    FetchServerStats,

    SendMessage {
        channel: u8,
        text: u8,
        reply: Option<u8>,
        attach: bool,
        mention: u8,
    },
    EditMessage {
        message: u8,
        text: u8,
    },
    DeleteMessage {
        message: u8,
    },
    AddReaction {
        message: u8,
        emoji: u8,
    },
    RemoveReaction {
        message: u8,
        emoji: u8,
        of: Option<u8>,
    },
    PinMessage {
        message: u8,
    },
    UnpinMessage {
        message: u8,
    },
    AckRead {
        channel: u8,
        message: u8,
    },
    Typing {
        channel: u8,
    },
    BeginUpload {
        channel: u8,
        size: u8,
        /// What the network part reports afterwards: nothing, completed,
        /// interrupted, cancelled.
        then: u8,
    },

    KickMember {
        member: u8,
    },
    BanMember {
        member: Option<u8>,
        address: Option<u8>,
        with_address: bool,
        seconds: u16,
        revoke: bool,
    },
    UnbanMember {
        pick: u8,
    },
    TimeoutMember {
        member: u8,
        seconds: u32,
    },
    SetNickname {
        member: Option<u8>,
        valid: bool,
    },
    ServerMute {
        member: u8,
        on: bool,
    },
    ServerDeafen {
        member: u8,
        on: bool,
    },
    MoveMember {
        member: u8,
        channel: u8,
    },
    DisconnectMember {
        member: u8,
    },
    RemovePicture {
        member: u8,
    },

    FetchHistory {
        channel: u8,
        anchor: u8,
        message: u8,
        limit: u8,
    },
    SearchMessages {
        channel: Option<u8>,
        word: u8,
    },
    FetchPins {
        channel: u8,
    },
    ListMembers {
        after: u8,
        limit: u8,
        lookup: u8,
    },
    ListBans {
        limit: u8,
    },
    ListJoinCodes {
        inactive: bool,
    },
    FetchAuditLog {
        variant: u8,
    },
    FetchPicture {
        which: u8,
    },
    FetchTrackPreview {
        track: u8,
    },
}

#[derive(Clone, Debug)]
enum Op {
    Advance(u32),
    Login {
        seed: u8,
        credential: Credential,
    },
    Disconnect {
        pick: u8,
    },
    Request {
        pick: u8,
        request: Request,
    },
    Timeout {
        member: u8,
        seconds: Option<u16>,
    },
    Mute {
        member: u8,
        on: bool,
    },
    Deafen {
        member: u8,
        on: bool,
    },
    Ban {
        member: Option<u8>,
        address: Option<u8>,
        seconds: Option<u16>,
    },
    Unban {
        pick: u8,
    },
    Restart,
    /// Everyone who is connected and may do so joins the first voice
    /// channel, and one of them shares a camera and a screen: a scene in
    /// which the requests about tracks and subscriptions have something to
    /// act on.
    Gather {
        publisher: u8,
    },
    /// The owner creates a category with a channel inside whose overwrites
    /// differ from the category's: something to sync and to reorder.
    Nest,
    /// Everyone who is connected writes into the first text channel:
    /// messages for the requests about messages to act on.
    Chatter,
    /// A client announces a profile picture and the network part delivers
    /// its bytes.
    Picture {
        pick: u8,
        which: u8,
    },
    /// The host names no owner key any more, takes the owner away and
    /// issues the join code that makes one: a server without an owner.
    Disown,
}

fn target() -> impl Strategy<Value = Target> {
    prop_oneof![
        any::<u8>().prop_map(Target::Role),
        any::<u8>().prop_map(Target::Member)
    ]
}

fn request() -> impl Strategy<Value = Request> {
    let session = prop_oneof![
        any::<bool>().prop_map(|valid| Request::UpdateProfile { valid }),
        (0u8..6).prop_map(Request::SetPresence),
        Just(Request::ListKeys),
        (0u8..3, prop::bool::weighted(0.8))
            .prop_map(|(spare, valid)| Request::LinkKey { spare, valid }),
        (0u8..3).prop_map(|spare| Request::UnlinkKey { spare }),
    ];
    let voice = prop_oneof![
        4 => (any::<u8>(), prop::bool::weighted(0.2), prop::bool::weighted(0.2))
            .prop_map(|(channel, muted, deafened)| Request::JoinVoice { channel, muted, deafened }),
        1 => Just(Request::LeaveVoice),
        1 => (any::<Option<bool>>(), any::<Option<bool>>())
            .prop_map(|(muted, deafened)| Request::SetVoiceState { muted, deafened }),
        3 => (0u8..7, any::<u8>(), prop_oneof![Just(720u16), Just(1080), Just(2160)])
            .prop_map(|(kind, linked, height)| Request::PublishTrack { kind, linked, height }),
        1 => (any::<u8>(), prop_oneof![Just(480u16), Just(1080), Just(4320)])
            .prop_map(|(track, height)| Request::UpdateTrack { track, height }),
        1 => any::<u8>().prop_map(|track| Request::UnpublishTrack { track }),
        2 => (any::<u8>(), any::<bool>())
            .prop_map(|(track, audio_only)| Request::Subscribe { track, audio_only }),
        1 => any::<u8>().prop_map(|track| Request::Unsubscribe { track }),
    ];
    let structure = prop_oneof![
        2 => (0u8..5, any::<Option<u8>>()).prop_map(|(kind, parent)| Request::CreateChannel { kind, parent }),
        2 => (
            any::<u8>(),
            prop::bool::weighted(0.1),
            any::<bool>(),
            any::<Option<Option<u8>>>(),
            any::<Option<u8>>()
        )
            .prop_map(|(channel, stale, rename, parent, user_limit)| Request::UpdateChannel {
                channel,
                stale,
                rename,
                parent,
                user_limit
            }),
        1 => any::<u8>().prop_map(|channel| Request::DeleteChannel { channel }),
        2 => (any::<Option<u8>>(), any::<u8>(), prop::bool::weighted(0.1))
            .prop_map(|(parent, rotate, drop_one)| Request::ReorderChannels { parent, rotate, drop_one }),
        4 => (any::<u8>(), prop::bool::weighted(0.1), target(), 0u8..16, 0u8..16).prop_map(
            |(channel, stale, target, allow, deny)| Request::SetOverwrite {
                channel,
                stale,
                target,
                allow,
                deny
            }
        ),
        1 => (any::<u8>(), target()).prop_map(|(channel, target)| Request::DeleteOverwrite { channel, target }),
        1 => any::<u8>().prop_map(|channel| Request::Sync { channel }),
    ];
    let roles = prop_oneof![
        2 => (0u8..16, any::<bool>()).prop_map(|(mask, limits)| Request::CreateRole { mask, limits }),
        2 => (any::<u8>(), prop::bool::weighted(0.1), prop::option::of(0u8..16), any::<bool>())
            .prop_map(|(role, stale, mask, limits)| Request::UpdateRole { role, stale, mask, limits }),
        1 => any::<u8>().prop_map(|role| Request::DeleteRole { role }),
        1 => (any::<u8>(), prop::bool::weighted(0.1))
            .prop_map(|(rotate, drop_one)| Request::ReorderRoles { rotate, drop_one }),
        3 => (any::<u8>(), any::<u8>()).prop_map(|(member, role)| Request::AssignRole { member, role }),
        1 => (any::<u8>(), any::<u8>()).prop_map(|(member, role)| Request::RevokeRole { member, role }),
    ];
    let server = prop_oneof![
        2 => (0u8..14, prop::bool::weighted(0.1))
            .prop_map(|(variant, stale)| Request::UpdateSettings { variant, stale }),
        2 => (0u8..3, any::<Option<u8>>(), prop_oneof![Just(0u16), Just(60), Just(40_000)])
            .prop_map(|(uses, role, lifetime)| Request::CreateJoinCode { uses, role, lifetime }),
        1 => any::<u8>().prop_map(|pick| Request::RevokeJoinCode { pick }),
        1 => Just(Request::FetchServerStats),
    ];
    let chat = prop_oneof![
        6 => (any::<u8>(), 0u8..8, any::<Option<u8>>(), any::<bool>(), 0u8..8).prop_map(
            |(channel, text, reply, attach, mention)| Request::SendMessage {
                channel,
                text,
                reply,
                attach,
                mention
            }
        ),
        2 => (any::<u8>(), 0u8..8).prop_map(|(message, text)| Request::EditMessage { message, text }),
        1 => any::<u8>().prop_map(|message| Request::DeleteMessage { message }),
        3 => (any::<u8>(), 0u8..8).prop_map(|(message, emoji)| Request::AddReaction { message, emoji }),
        2 => (any::<u8>(), 0u8..8, any::<Option<u8>>())
            .prop_map(|(message, emoji, of)| Request::RemoveReaction { message, emoji, of }),
        2 => any::<u8>().prop_map(|message| Request::PinMessage { message }),
        1 => any::<u8>().prop_map(|message| Request::UnpinMessage { message }),
        1 => (any::<u8>(), any::<u8>()).prop_map(|(channel, message)| Request::AckRead { channel, message }),
        1 => any::<u8>().prop_map(|channel| Request::Typing { channel }),
        3 => (any::<u8>(), 0u8..6, 0u8..4)
            .prop_map(|(channel, size, then)| Request::BeginUpload { channel, size, then }),
    ];
    let moderation = prop_oneof![
        1 => any::<u8>().prop_map(|member| Request::KickMember { member }),
        1 => (
            any::<Option<u8>>(),
            prop::option::of(2u8..8),
            any::<bool>(),
            prop_oneof![Just(0u16), 1u16..600],
            any::<bool>()
        )
            .prop_map(|(member, address, with_address, seconds, revoke)| Request::BanMember {
                member,
                address,
                with_address,
                seconds,
                revoke
            }),
        1 => any::<u8>().prop_map(|pick| Request::UnbanMember { pick }),
        2 => (any::<u8>(), prop_oneof![Just(0u32), 1u32..600, Just(30 * 24 * 3600)])
            .prop_map(|(member, seconds)| Request::TimeoutMember { member, seconds }),
        2 => (any::<Option<u8>>(), prop::bool::weighted(0.8))
            .prop_map(|(member, valid)| Request::SetNickname { member, valid }),
        2 => (any::<u8>(), any::<bool>()).prop_map(|(member, on)| Request::ServerMute { member, on }),
        2 => (any::<u8>(), any::<bool>()).prop_map(|(member, on)| Request::ServerDeafen { member, on }),
        3 => (any::<u8>(), any::<u8>()).prop_map(|(member, channel)| Request::MoveMember { member, channel }),
        2 => any::<u8>().prop_map(|member| Request::DisconnectMember { member }),
        2 => any::<u8>().prop_map(|member| Request::RemovePicture { member }),
    ];
    let bulk = prop_oneof![
        3 => (any::<u8>(), 0u8..4, any::<u8>(), 0u8..5)
            .prop_map(|(channel, anchor, message, limit)| Request::FetchHistory {
                channel,
                anchor,
                message,
                limit
            }),
        2 => (any::<Option<u8>>(), 0u8..4)
            .prop_map(|(channel, word)| Request::SearchMessages { channel, word }),
        1 => any::<u8>().prop_map(|channel| Request::FetchPins { channel }),
        2 => (any::<u8>(), 0u8..4, 0u8..6)
            .prop_map(|(after, limit, lookup)| Request::ListMembers { after, limit, lookup }),
        1 => (0u8..3).prop_map(|limit| Request::ListBans { limit }),
        1 => any::<bool>().prop_map(|inactive| Request::ListJoinCodes { inactive }),
        2 => (0u8..5).prop_map(|variant| Request::FetchAuditLog { variant }),
        2 => (0u8..6).prop_map(|which| Request::FetchPicture { which }),
        2 => any::<u8>().prop_map(|track| Request::FetchTrackPreview { track }),
    ];
    prop_oneof![
        2 => session,
        5 => voice,
        4 => structure,
        3 => roles,
        2 => server,
        6 => chat,
        5 => moderation,
        3 => bulk,
    ]
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        2 => prop_oneof![1u32..2000, 1000u32..700_000, Just(8 * 24 * 3600 * 1000u32)].prop_map(Op::Advance),
        4 => (
            MEMBER_SEEDS,
            prop_oneof![
                3 => Just(Credential::None),
                2 => any::<u8>().prop_map(Credential::Code),
                1 => Just(Credential::OwnerCode),
                1 => Just(Credential::Garbage)
            ]
        )
            .prop_map(|(seed, credential)| Op::Login { seed, credential }),
        1 => any::<u8>().prop_map(|pick| Op::Disconnect { pick }),
        30 => (any::<u8>(), request()).prop_map(|(pick, request)| Op::Request { pick, request }),
        1 => (any::<u8>(), prop::option::of(1u16..600))
            .prop_map(|(member, seconds)| Op::Timeout { member, seconds }),
        1 => (any::<u8>(), any::<bool>()).prop_map(|(member, on)| Op::Mute { member, on }),
        1 => (any::<u8>(), any::<bool>()).prop_map(|(member, on)| Op::Deafen { member, on }),
        1 => (any::<Option<u8>>(), prop::option::of(2u8..8), prop::option::of(1u16..600))
            .prop_map(|(member, address, seconds)| Op::Ban { member, address, seconds }),
        1 => any::<u8>().prop_map(|pick| Op::Unban { pick }),
        1 => Just(Op::Restart),
        2 => any::<u8>().prop_map(|publisher| Op::Gather { publisher }),
        1 => Just(Op::Nest),
        2 => Just(Op::Chatter),
        1 => (any::<u8>(), 0u8..3).prop_map(|(pick, which)| Op::Picture { pick, which }),
        1 => Just(Op::Disown),
    ]
}

/// How often each kind of request was carried out and refused.
#[derive(Default)]
struct Coverage {
    /// By the name of the request kind.
    carried_out: BTreeMap<&'static str, u32>,
    refused: BTreeMap<&'static str, u32>,
    logins: (u32, u32),
}

/// Picks one of a list by an index of any size; `None` for an empty list.
fn pick<T: Copy>(list: &[T], index: u8) -> Option<T> {
    if list.is_empty() {
        None
    } else {
        Some(list[usize::from(index) % list.len()])
    }
}

struct Run {
    h: Harness,
    clients: Vec<Client>,
    /// The join codes created so far, as text.
    codes: Vec<String>,
    /// The messages posted so far, with their authors. Deleted ones stay
    /// in the list: a request that names one is refused.
    messages: Vec<(u64, UserId)>,
    /// The secret of the join code that makes its bearer the owner, if the
    /// host issued one.
    owner_code: Option<String>,
    coverage: Coverage,
}

impl Run {
    fn new() -> Self {
        let (h, owner) = Harness::open();
        Self {
            h,
            clients: vec![owner],
            codes: Vec::new(),
            messages: Vec::new(),
            owner_code: None,
            coverage: Coverage::default(),
        }
    }

    /// The client that makes a request: the owner one time in three, when
    /// the server has one and they are connected, so that requests that
    /// need a permission are carried out often enough; otherwise anyone.
    fn actor(&self, index: u8) -> Option<Client> {
        let owner = self.h.durable().owner;
        let connected_owner = self
            .clients
            .iter()
            .copied()
            .find(|client| Some(client.user) == owner);
        match connected_owner {
            Some(owner) if index.is_multiple_of(3) => Some(owner),
            _ => pick(&self.clients, index),
        }
    }

    /// A channel with a chat, most of the time the first text channel, so
    /// that messages meet; now and then any channel.
    fn chat_channel(&self, index: u8) -> u64 {
        if index.is_multiple_of(8) {
            return self.channel(index);
        }
        self.h
            .durable()
            .channels
            .values()
            .find(|channel| channel.kind == parties_server::model::ChannelKind::Text)
            .map_or_else(|| self.channel(index), |channel| channel.id.0)
    }

    fn message(&self, index: u8) -> u64 {
        if index == 255 {
            return 4242;
        }
        // The newer half most of the time: those are the ones still there.
        let newer = &self.messages[self.messages.len() / 2..];
        let from = if index.is_multiple_of(4) {
            &self.messages[..]
        } else {
            newer
        };
        pick(from, index).map_or(0, |(message, _)| message)
    }

    /// A message the client wrote when there is one; otherwise any.
    fn own_message(&self, client: Client, index: u8) -> u64 {
        let own: Vec<(u64, UserId)> = self
            .messages
            .iter()
            .copied()
            .filter(|(_, author)| *author == client.user)
            .collect();
        if index.is_multiple_of(4) {
            return self.message(index);
        }
        own.last()
            .map_or_else(|| self.message(index), |(message, _)| *message)
    }

    /// A member who is in a voice channel when there is one; otherwise
    /// any member.
    fn seated_member(&self, index: u8) -> u64 {
        let seated: Vec<u64> = self
            .clients
            .iter()
            .filter(|client| self.h.world.session_voice_channel(client.session).is_some())
            .map(|client| client.user.0)
            .collect();
        if index.is_multiple_of(4) {
            return self.member(index);
        }
        pick(&seated, index).unwrap_or_else(|| self.member(index))
    }

    /// Any voice channel; now and then any channel.
    fn any_voice_channel(&self, index: u8) -> u64 {
        let voice: Vec<ChannelId> = self
            .h
            .durable()
            .channels
            .values()
            .filter(|channel| channel.kind == parties_server::model::ChannelKind::Voice)
            .map(|channel| channel.id)
            .collect();
        if index.is_multiple_of(8) {
            return self.channel(index);
        }
        pick(&voice, index).map_or_else(|| self.channel(index), |channel| channel.0)
    }

    fn text(&self, variant: u8) -> String {
        match variant {
            0 => String::new(),
            1 => "x".repeat(5000),
            2 => "hello there".to_owned(),
            _ => format!("message {} alpha beta", self.messages.len()),
        }
    }

    fn sync_clients(&mut self) {
        let connected: Vec<SessionId> = self.h.world.sessions().collect();
        self.clients
            .retain(|client| connected.contains(&client.session));
    }

    fn channels(&self) -> Vec<ChannelId> {
        self.h.durable().channels.keys().copied().collect()
    }

    fn roles(&self) -> Vec<RoleId> {
        self.h.durable().roles.keys().copied().collect()
    }

    fn members(&self) -> Vec<UserId> {
        self.h.durable().members.keys().copied().collect()
    }

    fn channel(&self, index: u8) -> u64 {
        // Now and then an id that does not exist.
        if index == 255 {
            return 4242;
        }
        pick(&self.channels(), index).map_or(0, |channel| channel.0)
    }

    /// A voice channel, most of the time the first one, so that sessions
    /// meet; now and then any channel.
    fn voice_channel(&self, index: u8) -> u64 {
        let voice: Vec<ChannelId> = self
            .h
            .durable()
            .channels
            .values()
            .filter(|channel| channel.kind == parties_server::model::ChannelKind::Voice)
            .map(|channel| channel.id)
            .collect();
        match index % 8 {
            0 => self.channel(index),
            1 | 2 => pick(&voice, index).map_or_else(|| self.channel(index), |channel| channel.0),
            _ => voice
                .first()
                .map_or_else(|| self.channel(index), |channel| channel.0),
        }
    }

    /// A channel inside a category when there is one; now and then any
    /// channel.
    fn nested_channel(&self, index: u8) -> u64 {
        let nested: Vec<ChannelId> = self
            .h
            .durable()
            .channels
            .values()
            .filter(|channel| channel.parent.is_some())
            .map(|channel| channel.id)
            .collect();
        if index.is_multiple_of(4) {
            return self.channel(index);
        }
        pick(&nested, index).map_or_else(|| self.channel(index), |channel| channel.0)
    }

    fn role(&self, index: u8) -> u64 {
        if index == 255 {
            return 4242;
        }
        pick(&self.roles(), index).map_or(0, |role| role.0)
    }

    fn member(&self, index: u8) -> u64 {
        if index == 255 {
            return 4242;
        }
        pick(&self.members(), index).map_or(0, |member| member.0)
    }

    fn revision(&self, channel: u64, stale: bool) -> u64 {
        let revision = self
            .h
            .durable()
            .channels
            .get(&ChannelId(channel))
            .map_or(0, |channel| channel.revision);
        revision + u64::from(stale)
    }

    fn tracks(&self) -> Vec<u32> {
        let mut tracks: Vec<u32> = self
            .h
            .world
            .routing()
            .tracks()
            .map(|(id, _)| id.0)
            .collect();
        tracks.sort_unstable();
        tracks
    }

    fn track(&self, index: u8) -> u32 {
        if index == 255 {
            return 4242;
        }
        pick(&self.tracks(), index).unwrap_or(0)
    }

    /// A track of the client itself when it has one that fits, so that the
    /// requests about one's own tracks are carried out now and then;
    /// otherwise any track.
    fn own_track(&self, client: Client, index: u8, video: bool) -> u32 {
        let routing = self.h.world.routing();
        let mut own: Vec<u32> = routing
            .tracks()
            .filter(|(_, route)| route.owner == client.session && (!video || route.kind.is_video()))
            .map(|(id, _)| id.0)
            .collect();
        own.sort_unstable();
        pick(&own, index).unwrap_or_else(|| self.track(index))
    }

    /// A video track of someone else in the client's voice channel when
    /// there is one; otherwise any track.
    fn watchable_track(&self, client: Client, index: u8) -> u32 {
        let routing = self.h.world.routing();
        let channel = self.h.world.session_voice_channel(client.session);
        let mut others: Vec<u32> = routing
            .tracks()
            .filter(|(_, route)| {
                route.owner != client.session
                    && route.kind.is_video()
                    && Some(route.channel) == channel
            })
            .map(|(id, _)| id.0)
            .collect();
        others.sort_unstable();
        if index.is_multiple_of(4) {
            return self.track(index);
        }
        pick(&others, index).unwrap_or_else(|| self.track(index))
    }

    fn overwrite_target(&self, target: &Target) -> Option<v2::overwrite::Target> {
        Some(match target {
            Target::Role(index) => v2::overwrite::Target::RoleId(self.role(*index)),
            Target::Member(index) => v2::overwrite::Target::UserId(self.member(*index)),
        })
    }

    fn body(&mut self, client: Client, request: &Request) -> Body {
        match request {
            Request::UpdateProfile { valid } => Body::UpdateProfile(v2::UpdateProfile {
                display_name: Some(if *valid {
                    format!("Name {}", client.seed)
                } else {
                    String::new()
                }),
                picture_sha512: None,
            }),
            Request::SetPresence(presence) => Body::SetPresence(v2::SetPresence {
                presence: i32::from(*presence),
            }),
            Request::ListKeys => Body::ListKeys(v2::ListKeys {}),
            Request::LinkKey { spare, valid } => {
                let spare = SPARE_SEEDS[usize::from(*spare)];
                // An invalid proof is one made for another connection.
                let connection = if *valid { client.seed } else { client.seed ^ 1 };
                let proof = LinkStatement::new(
                    &exporter(connection),
                    &self.h.world.config().server_identity,
                    &public_key(client.seed),
                    &public_key(spare),
                )
                .and_then(|statement| statement.sign_with_new_key(&key(spare)))
                .expect("a proof");
                Body::LinkKey(v2::LinkKey {
                    key: Some(v2::IdentityKey {
                        algorithm: v2::KeyAlgorithm::Ed25519 as i32,
                        public_key: Bytes::copy_from_slice(public_key(spare).as_bytes()),
                    }),
                    proof: Bytes::copy_from_slice(proof.as_bytes()),
                    webauthn: None,
                    label: "spare".to_owned(),
                })
            }
            Request::UnlinkKey { spare } => {
                // A spare key of the member who asks when they have one,
                // so that the request is carried out now and then.
                let own = public_key(client.seed);
                let linked = self.h.durable().members[&client.user]
                    .keys
                    .iter()
                    .map(|held| held.key)
                    .find(|held| *held != own);
                let named = linked.unwrap_or_else(|| public_key(SPARE_SEEDS[usize::from(*spare)]));
                Body::UnlinkKey(v2::UnlinkKey {
                    key: Some(v2::IdentityKey {
                        algorithm: v2::KeyAlgorithm::Ed25519 as i32,
                        public_key: Bytes::copy_from_slice(named.as_bytes()),
                    }),
                })
            }
            Request::JoinVoice {
                channel,
                muted,
                deafened,
            } => Body::JoinVoice(v2::JoinVoice {
                channel_id: self.voice_channel(*channel),
                decode_codecs: vec![v2::VideoCodec::Av1 as i32],
                self_muted: *muted,
                self_deafened: *deafened,
            }),
            Request::LeaveVoice => Body::LeaveVoice(v2::LeaveVoice {}),
            Request::SetVoiceState { muted, deafened } => Body::SetVoiceState(v2::SetVoiceState {
                self_muted: *muted,
                self_deafened: *deafened,
            }),
            Request::PublishTrack {
                kind,
                linked,
                height,
            } => Body::PublishTrack(v2::PublishTrack {
                kind: i32::from(*kind),
                linked_track_id: self.own_track(client, *linked, true),
                codec: v2::VideoCodec::Av1 as i32,
                width: 1280,
                height: u32::from(*height),
            }),
            Request::UpdateTrack { track, height } => Body::UpdateTrack(v2::UpdateTrack {
                track_id: self.own_track(client, *track, true),
                codec: v2::VideoCodec::H264 as i32,
                width: 640,
                height: u32::from(*height),
            }),
            Request::UnpublishTrack { track } => Body::UnpublishTrack(v2::UnpublishTrack {
                track_id: self.own_track(client, *track, false),
            }),
            Request::Subscribe { track, audio_only } => Body::Subscribe(v2::Subscribe {
                track_id: self.watchable_track(client, *track),
                audio_only: *audio_only,
            }),
            Request::Unsubscribe { track } => Body::Unsubscribe(v2::Unsubscribe {
                track_id: self.track(*track),
            }),
            Request::CreateChannel { kind, parent } => Body::CreateChannel(v2::CreateChannel {
                kind: i32::from(*kind),
                parent_id: parent.map_or(0, |parent| self.channel(parent)),
                name: format!("channel {}", self.h.durable().channels.len()),
                ..Default::default()
            }),
            Request::UpdateChannel {
                channel,
                stale,
                rename,
                parent,
                user_limit,
            } => {
                let channel = self.channel(*channel);
                Body::UpdateChannel(v2::UpdateChannel {
                    channel_id: channel,
                    base_revision: self.revision(channel, *stale),
                    name: rename.then(|| format!("renamed {}", self.h.now.0 % 1000)),
                    topic: None,
                    parent_id: parent.map(|parent| parent.map_or(0, |parent| self.channel(parent))),
                    user_limit: user_limit.map(|limit| u32::from(limit % 3)),
                    limit_caps: None,
                    slow_mode_seconds: None,
                })
            }
            Request::DeleteChannel { channel } => Body::DeleteChannel(v2::DeleteChannel {
                channel_id: self.channel(*channel),
            }),
            Request::ReorderChannels {
                parent,
                rotate,
                drop_one,
            } => {
                let parent = parent.map_or(0, |parent| self.channel(parent));
                // What the client sees of that parent, rotated.
                let mirror = self.h.mirror(client);
                let mut seen: Vec<(u32, u64)> = self
                    .h
                    .durable()
                    .channels
                    .values()
                    .filter(|channel| channel.parent.map_or(0, |parent| parent.0) == parent)
                    .filter(|channel| mirror.channels.contains_key(&channel.id.0))
                    .map(|channel| (channel.position, channel.id.0))
                    .collect();
                seen.sort_unstable();
                let mut order: Vec<u64> = seen.into_iter().map(|(_, id)| id).collect();
                if !order.is_empty() {
                    let by = usize::from(*rotate) % order.len();
                    order.rotate_left(by);
                }
                if *drop_one {
                    order.pop();
                }
                Body::ReorderChannels(v2::ReorderChannels {
                    parent_id: parent,
                    channel_ids: order,
                })
            }
            Request::SetOverwrite {
                channel,
                stale,
                target,
                allow,
                deny,
            } => {
                let channel = self.channel(*channel);
                Body::SetOverwrite(v2::SetOverwrite {
                    channel_id: channel,
                    base_revision: self.revision(channel, *stale),
                    overwrite: Some(v2::Overwrite {
                        allow: MASKS[usize::from(*allow)].bits(),
                        deny: MASKS[usize::from(*deny)].bits(),
                        target: self.overwrite_target(target),
                    }),
                })
            }
            Request::DeleteOverwrite { channel, target } => {
                let channel = self.channel(*channel);
                Body::DeleteOverwrite(v2::DeleteOverwrite {
                    channel_id: channel,
                    base_revision: self.revision(channel, false),
                    target: self.overwrite_target(target).map(|target| match target {
                        v2::overwrite::Target::RoleId(role) => {
                            v2::delete_overwrite::Target::RoleId(role)
                        }
                        v2::overwrite::Target::UserId(user) => {
                            v2::delete_overwrite::Target::UserId(user)
                        }
                    }),
                })
            }
            Request::Sync { channel } => {
                let channel = self.nested_channel(*channel);
                Body::SyncChannelPermissions(v2::SyncChannelPermissions {
                    channel_id: channel,
                    base_revision: self.revision(channel, false),
                })
            }
            Request::CreateRole { mask, limits } => Body::CreateRole(v2::CreateRole {
                name: format!("role {}", self.h.durable().roles.len()),
                permissions: MASKS[usize::from(*mask)].bits(),
                limits: limits.then(|| v2::RoleLimits {
                    max_video_height: 2160,
                    max_published_video_tracks: 4,
                    ..Default::default()
                }),
                ..Default::default()
            }),
            Request::UpdateRole {
                role,
                stale,
                mask,
                limits,
            } => {
                let role = self.role(*role);
                let revision = self
                    .h
                    .durable()
                    .roles
                    .get(&RoleId(role))
                    .map_or(0, |role| role.revision);
                Body::UpdateRole(v2::UpdateRole {
                    role_id: role,
                    base_revision: revision + u64::from(*stale),
                    color: Some(0x0011_2233),
                    permissions: mask.map(|mask| MASKS[usize::from(mask)].bits()),
                    limits: limits.then(|| v2::RoleLimits {
                        max_video_height: 1440,
                        max_published_video_tracks: 1,
                        ..Default::default()
                    }),
                    ..Default::default()
                })
            }
            Request::DeleteRole { role } => Body::DeleteRole(v2::DeleteRole {
                role_id: self.role(*role),
            }),
            Request::ReorderRoles { rotate, drop_one } => {
                let mut ranked: Vec<(u32, u64)> = self
                    .h
                    .durable()
                    .roles
                    .values()
                    .filter(|role| role.role.position != 0)
                    .map(|role| (role.role.position, role.role.id.0))
                    .collect();
                ranked.sort_unstable();
                let mut order: Vec<u64> = ranked.into_iter().map(|(_, id)| id).collect();
                // Rotating the lowest few keeps the request within what a
                // member of middling rank may do.
                let low = order.len().min(3);
                if low > 0 {
                    order[..low].rotate_left(usize::from(*rotate) % low);
                }
                if *drop_one {
                    order.pop();
                }
                Body::ReorderRoles(v2::ReorderRoles { role_ids: order })
            }
            Request::AssignRole { member, role } => Body::AssignRole(v2::AssignRole {
                user_id: self.member(*member),
                role_id: self.role(*role),
            }),
            Request::RevokeRole { member, role } => Body::RevokeRole(v2::RevokeRole {
                user_id: self.member(*member),
                role_id: self.role(*role),
            }),
            Request::UpdateSettings { variant, stale } => {
                let base_revision = self.h.durable().settings.revision + u64::from(*stale);
                let mut update = v2::UpdateServerSettings {
                    base_revision,
                    ..Default::default()
                };
                match variant {
                    0 => update.join_policy = Some(v2::JoinPolicy::Open as i32),
                    1 => update.join_policy = Some(v2::JoinPolicy::JoinCode as i32),
                    2 => update.join_policy = Some(v2::JoinPolicy::Approval as i32),
                    3 => {
                        update.new_members = Some(v2::NewMemberPolicy {
                            period_ms: 300_000,
                            require_role: false,
                            restricted: (Permissions::SPEAK | Permissions::STREAM_SCREEN).bits(),
                        });
                    }
                    4 => {
                        update.new_members = Some(v2::NewMemberPolicy {
                            period_ms: 0,
                            require_role: true,
                            restricted: (Permissions::CONNECT | Permissions::VIEW_CHANNEL).bits(),
                        });
                    }
                    5 => update.new_members = Some(v2::NewMemberPolicy::default()),
                    6 => {
                        update.default_channel_id =
                            Some(self.channel(base_revision.to_le_bytes()[0]))
                    }
                    7 => update.afk_channel_id = Some(self.channel(base_revision.to_le_bytes()[0])),
                    8 => {
                        update.limit_caps = Some(v2::LimitCaps {
                            max_published_video_tracks: Some(1),
                            ..Default::default()
                        });
                    }
                    9 => update.limit_caps = Some(v2::LimitCaps::default()),
                    10 => update.max_sessions_per_member = Some(1 + u32::from(*stale)),
                    11 => {
                        update.speaker_limit = Some(u32::try_from(base_revision % 4).unwrap_or(0))
                    }
                    // A new text channel starts with slow mode, or without.
                    12 => {
                        update.default_slow_mode_seconds =
                            Some(u32::try_from(base_revision % 2).unwrap_or(0) * 30);
                    }
                    _ => update.max_message_chars = Some(9000 - 5000 * u32::from(*stale)),
                }
                Body::UpdateServerSettings(update)
            }
            Request::CreateJoinCode {
                uses,
                role,
                lifetime,
            } => Body::CreateJoinCode(v2::CreateJoinCode {
                label: String::new(),
                max_uses: u32::from(*uses),
                lifetime_seconds: u32::from(*lifetime),
                role_ids: role.map(|role| self.role(role)).into_iter().collect(),
            }),
            Request::RevokeJoinCode { pick: index } => {
                let codes: Vec<u64> = self
                    .h
                    .durable()
                    .join_codes
                    .keys()
                    .map(|code| code.0)
                    .collect();
                Body::RevokeJoinCode(v2::RevokeJoinCode {
                    join_code_id: pick(&codes, *index).unwrap_or(4242),
                })
            }
            Request::FetchServerStats => Body::FetchServerStats(v2::FetchServerStats {}),

            Request::SendMessage {
                channel,
                text,
                reply,
                attach,
                mention,
            } => {
                // A finished upload of the client, with the channel it was
                // announced for.
                let upload = self
                    .h
                    .durable()
                    .uploads
                    .values()
                    .find(|upload| upload.uploader == client.user && upload.complete)
                    .filter(|_| *attach)
                    .map(|upload| (upload.id.0, upload.channel.0));
                let mentions = match mention {
                    0 => Some(v2::Mentions {
                        user_ids: vec![self.member(*channel), 4242],
                        ..Default::default()
                    }),
                    1 => Some(v2::Mentions {
                        role_ids: vec![self.role(*channel)],
                        ..Default::default()
                    }),
                    2 => Some(v2::Mentions {
                        everyone: true,
                        ..Default::default()
                    }),
                    _ => None,
                };
                Body::SendMessage(v2::SendMessage {
                    channel_id: upload.map_or_else(|| self.chat_channel(*channel), |(_, at)| at),
                    text: self.text(*text),
                    reply_to_id: reply.map_or(0, |reply| self.message(reply)),
                    attachment_ids: upload.map(|(id, _)| id).into_iter().collect(),
                    mentions,
                })
            }
            Request::EditMessage { message, text } => Body::EditMessage(v2::EditMessage {
                message_id: self.own_message(client, *message),
                text: self.text(*text),
                mentions: None,
            }),
            Request::DeleteMessage { message } => Body::DeleteMessage(v2::DeleteMessage {
                message_id: self.message(*message),
            }),
            Request::AddReaction { message, emoji } => Body::AddReaction(v2::AddReaction {
                message_id: self.message(*message),
                emoji: EMOJI[if *emoji == 7 {
                    3
                } else {
                    usize::from(*emoji) % 3
                }]
                .to_owned(),
            }),
            Request::RemoveReaction { message, emoji, of } => {
                Body::RemoveReaction(v2::RemoveReaction {
                    message_id: self.message(*message),
                    emoji: EMOJI[if *emoji == 7 {
                        3
                    } else {
                        usize::from(*emoji) % 3
                    }]
                    .to_owned(),
                    user_id: of.map_or(0, |of| self.member(of)),
                })
            }
            Request::PinMessage { message } => Body::PinMessage(v2::PinMessage {
                message_id: self.message(*message),
            }),
            Request::UnpinMessage { message } => Body::UnpinMessage(v2::UnpinMessage {
                message_id: self.message(*message),
            }),
            Request::AckRead { channel, message } => Body::AckRead(v2::AckRead {
                channel_id: self.chat_channel(*channel),
                message_id: self.message(*message),
            }),
            Request::Typing { channel } => Body::Typing(v2::Typing {
                channel_id: self.chat_channel(*channel),
            }),
            Request::BeginUpload { channel, size, .. } => Body::BeginUpload(v2::BeginUpload {
                channel_id: self.chat_channel(*channel),
                name: "dir/file name.txt".to_owned(),
                size: match size {
                    0 => 60 * 1024 * 1024,
                    size => u64::from(*size) * 100,
                },
                media_type: "text/plain".to_owned(),
                // Now and then a hash of the wrong length.
                sha512: Bytes::from(vec![5; if *size == 1 { 20 } else { 64 }]),
                width: 0,
                height: 0,
            }),

            Request::KickMember { member } => Body::KickMember(v2::KickMember {
                user_id: self.member(*member),
            }),
            Request::BanMember {
                member,
                address,
                with_address,
                seconds,
                revoke,
            } => Body::BanMember(v2::BanMember {
                user_id: member.map_or(0, |member| self.member(member)),
                address_range: address
                    .map(|seed| IpRange::single(common::address(seed).ip()).to_wire()),
                with_address: *with_address,
                duration_seconds: u32::from(*seconds),
                revoke_join_codes: *revoke,
            }),
            Request::UnbanMember { pick: index } => {
                let bans: Vec<u64> = self.h.durable().bans.keys().map(|ban| ban.0).collect();
                Body::UnbanMember(v2::UnbanMember {
                    ban_id: pick(&bans, *index).unwrap_or(4242),
                })
            }
            Request::TimeoutMember { member, seconds } => Body::TimeoutMember(v2::TimeoutMember {
                user_id: self.member(*member),
                duration_seconds: *seconds,
            }),
            Request::SetNickname { member, valid } => Body::SetNickname(v2::SetNickname {
                user_id: member.map_or(0, |member| self.member(member)),
                nickname: if *valid {
                    format!("Nick {}", self.h.now.0 % 7)
                } else {
                    "n".repeat(40)
                },
            }),
            Request::ServerMute { member, on } => Body::ServerMute(v2::ServerMute {
                user_id: self.seated_member(*member),
                muted: *on,
            }),
            Request::ServerDeafen { member, on } => Body::ServerDeafen(v2::ServerDeafen {
                user_id: self.seated_member(*member),
                deafened: *on,
            }),
            Request::MoveMember { member, channel } => Body::MoveMember(v2::MoveMember {
                user_id: self.seated_member(*member),
                channel_id: self.any_voice_channel(*channel),
                session_id: 0,
            }),
            Request::DisconnectMember { member } => Body::DisconnectMember(v2::DisconnectMember {
                user_id: self.seated_member(*member),
                session_id: 0,
            }),
            Request::RemovePicture { member } => {
                // A member who has a picture when there is one.
                let pictured: Vec<u64> = self
                    .h
                    .durable()
                    .members
                    .values()
                    .filter(|member| member.picture.is_some())
                    .map(|member| member.id.0)
                    .collect();
                Body::RemovePicture(v2::RemovePicture {
                    user_id: pick(&pictured, *member).unwrap_or_else(|| self.member(*member)),
                })
            }

            Request::FetchHistory {
                channel,
                anchor,
                message,
                limit,
            } => {
                use v2::fetch_history::Anchor;
                let message = self.message(*message);
                Body::FetchHistory(v2::FetchHistory {
                    channel_id: self.chat_channel(*channel),
                    anchor: match anchor {
                        0 => None,
                        1 => Some(Anchor::BeforeId(message)),
                        2 => Some(Anchor::AfterId(message)),
                        _ => Some(Anchor::AroundId(message)),
                    },
                    limit: u32::from(*limit) * 2,
                })
            }
            Request::SearchMessages { channel, word } => Body::SearchMessages(v2::SearchMessages {
                query: WORDS[usize::from(*word)].to_owned(),
                channel_id: channel.map_or(0, |channel| self.chat_channel(channel)),
                author_id: if word.is_multiple_of(2) {
                    0
                } else {
                    client.user.0
                },
                has_attachment: false,
                before_id: 0,
                limit: 3,
            }),
            Request::FetchPins { channel } => Body::FetchPins(v2::FetchPins {
                // Any channel half of the time: a category has no pins.
                channel_id: if channel.is_multiple_of(2) {
                    self.channel(*channel)
                } else {
                    self.chat_channel(*channel)
                },
            }),
            Request::ListMembers {
                after,
                limit,
                lookup,
            } => Body::ListMembers(v2::ListMembers {
                after_id: self.member(*after),
                limit: u32::from(*limit),
                query: match lookup {
                    3 => "member".to_owned(),
                    4 => "bad\u{202e}query".to_owned(),
                    _ => String::new(),
                },
                role_id: 0,
                user_ids: match lookup {
                    0 => vec![self.member(*after), 4242],
                    1 => (1..=101).collect(),
                    _ => Vec::new(),
                },
            }),
            Request::ListBans { limit } => Body::ListBans(v2::ListBans {
                before_id: 0,
                limit: u32::from(*limit),
            }),
            Request::ListJoinCodes { inactive } => Body::ListJoinCodes(v2::ListJoinCodes {
                include_inactive: *inactive,
                ..Default::default()
            }),
            Request::FetchAuditLog { variant } => {
                let mut request = v2::FetchAuditLog {
                    limit: 5,
                    ..Default::default()
                };
                match variant {
                    0 => {}
                    1 => request.action = v2::AuditAction::RoleCreated as i32,
                    2 => request.actor_id = client.user.0,
                    3 => {
                        request.target = Some(v2::AuditTarget {
                            kind: v2::AuditTargetKind::Channel as i32,
                            ..Default::default()
                        });
                    }
                    _ => request.anchor = Some(v2::fetch_audit_log::Anchor::AfterId(1)),
                }
                Body::FetchAuditLog(request)
            }
            Request::FetchPicture { which } => Body::FetchPicture(v2::FetchPicture {
                sha512: match which {
                    0 => Vec::new(),
                    1 => vec![Bytes::from_static(&[1; 10])],
                    which => (0..*which)
                        .map(|which| Bytes::from(sha512(&picture_bytes(which % 3))))
                        .collect(),
                },
            }),
            Request::FetchTrackPreview { track } => {
                Body::FetchTrackPreview(v2::FetchTrackPreview {
                    track_id: self.watchable_track(client, *track),
                })
            }
        }
    }

    /// What the network part does with an upload that was just announced.
    fn carry_upload(&mut self, client: Client, token: &[u8], then: u8) {
        let Ok(token) = <[u8; 16]>::try_from(token) else {
            panic!("an upload token has 16 bytes");
        };
        if then == 0 {
            return;
        }
        let (ticket, outcome) = self
            .h
            .world
            .upload_ticket(client.session, &token, self.h.now);
        self.h.absorb(outcome);
        let Ok(ticket) = ticket else {
            return;
        };
        let outcome = match then {
            1 => {
                let (file, outcome) =
                    self.h
                        .world
                        .upload_completed(ticket.attachment, "text/plain", self.h.now);
                file.expect("an upload that was just carried completes");
                outcome
            }
            2 => self
                .h
                .world
                .upload_interrupted(ticket.attachment, self.h.now),
            _ => self.h.world.upload_cancelled(ticket.attachment, self.h.now),
        };
        self.h.absorb(outcome);
    }

    fn apply(&mut self, op: &Op) {
        match op {
            Op::Advance(millis) => self.h.advance(u64::from(*millis)),
            Op::Login { seed, credential } => {
                let login = Login {
                    name: format!("Member {seed}"),
                    join_code: match credential {
                        Credential::None => None,
                        Credential::Code(index) => {
                            pick(&(0..self.codes.len()).collect::<Vec<_>>(), *index)
                                .map(|index| secret_of(&self.codes[index]))
                        }
                        Credential::OwnerCode => Some(
                            self.owner_code
                                .clone()
                                .unwrap_or_else(|| "00000-00000".to_owned()),
                        ),
                        Credential::Garbage => Some("ZZZZZ-ZZZZZ".to_owned()),
                    },
                    ..Login::default()
                };
                let ownerless = self.h.durable().owner.is_none();
                let with_owner_code =
                    matches!(credential, Credential::OwnerCode) && self.owner_code.is_some();
                match self.h.login(*seed, &login) {
                    Ok(client) => {
                        self.coverage.logins.0 += 1;
                        self.clients.push(client);
                        // The owner's join code makes its bearer the owner
                        // of a server that has none, once.
                        if with_owner_code && ownerless {
                            assert_eq!(self.h.durable().owner, Some(client.user));
                            assert_eq!(self.h.durable().owner_code, None);
                            self.owner_code = None;
                        }
                    }
                    Err(_) => self.coverage.logins.1 += 1,
                }
                if self.h.durable().owner.is_some() {
                    assert_eq!(self.h.durable().owner_code, None);
                }
            }
            Op::Disconnect { pick: index } => {
                // The owner stays, so that there is always someone who can
                // change things.
                let others: Vec<Client> = self
                    .clients
                    .iter()
                    .copied()
                    .filter(|client| client.seed != OWNER_SEED)
                    .collect();
                if let Some(client) = pick(&others, *index) {
                    self.h.disconnect(client);
                }
            }
            Op::Request {
                pick: index,
                request,
            } => {
                let Some(client) = self.actor(*index) else {
                    return;
                };
                let body = self.body(client, request);
                let kind = RequestKind::of(&body);
                let response = if kind.is_bulk() {
                    self.h.bulk(client, body)
                } else {
                    self.h.request(client, body)
                };
                let status = code(&response);
                assert_ne!(
                    status,
                    StatusCode::Internal,
                    "{kind:?} failed: {:?}",
                    response.status
                );
                let counter = if status == StatusCode::Ok {
                    &mut self.coverage.carried_out
                } else {
                    &mut self.coverage.refused
                };
                *counter.entry(kind.name()).or_default() += 1;
                match response.payload {
                    Some(Payload::CreateJoinCode(result)) => self.codes.push(result.code),
                    Some(Payload::SendMessage(result)) => {
                        if let Some(message) = result.message {
                            self.messages.push((message.id, client.user));
                        }
                    }
                    Some(Payload::BeginUpload(result)) => {
                        if let Request::BeginUpload { then, .. } = request {
                            self.carry_upload(client, &result.token, *then);
                        }
                    }
                    _ => {}
                }
            }
            Op::Timeout { member, seconds } => {
                let user = UserId(self.member(*member));
                let until =
                    seconds.map(|seconds| Timestamp(self.h.now.0 + u64::from(seconds) * 1000));
                let (_, outcome) = self.h.world.set_timeout(user, until, "", self.h.now);
                self.h.absorb(outcome);
            }
            Op::Mute { member, on } => {
                let user = UserId(self.member(*member));
                let (_, outcome) = self.h.world.set_server_mute(user, *on, "", self.h.now);
                self.h.absorb(outcome);
            }
            Op::Deafen { member, on } => {
                let user = UserId(self.member(*member));
                let (_, outcome) = self.h.world.set_server_deafen(user, *on, "", self.h.now);
                self.h.absorb(outcome);
            }
            Op::Ban {
                member,
                address,
                seconds,
            } => {
                let request = BanRequest {
                    user: member.map(|member| UserId(self.member(member))),
                    address_range: address.map(|seed| IpRange::single(common::address(seed).ip())),
                    with_address: member.is_some_and(|member| member.is_multiple_of(2)),
                    expires_at: seconds
                        .map(|seconds| Timestamp(self.h.now.0 + u64::from(seconds) * 1000)),
                    reason: "property".to_owned(),
                    revoke_join_codes: member.is_some_and(|member| member.is_multiple_of(3)),
                };
                let (_, outcome) = self.h.world.ban(request, self.h.now);
                self.h.absorb(outcome);
            }
            Op::Unban { pick: index } => {
                let bans: Vec<BanId> = self.h.durable().bans.keys().copied().collect();
                if let Some(ban) = pick(&bans, *index) {
                    let (result, outcome) = self.h.world.unban(ban, "", self.h.now);
                    result.expect("a ban that exists is lifted");
                    self.h.absorb(outcome);
                }
            }
            Op::Gather { publisher } => {
                let voice = self
                    .h
                    .durable()
                    .channels
                    .values()
                    .find(|channel| channel.kind == parties_server::model::ChannelKind::Voice)
                    .map(|channel| channel.id.0);
                if let Some(channel) = voice {
                    // Whoever may not join, or see the channel, stays out.
                    for client in self.clients.clone() {
                        self.h.request(
                            client,
                            Body::JoinVoice(v2::JoinVoice {
                                channel_id: channel,
                                ..Default::default()
                            }),
                        );
                    }
                    if let Some(client) = pick(&self.clients, *publisher) {
                        for kind in [
                            v2::TrackKind::Camera,
                            v2::TrackKind::Screen,
                            v2::TrackKind::Voice,
                        ] {
                            self.h.request(
                                client,
                                Body::PublishTrack(v2::PublishTrack {
                                    kind: kind as i32,
                                    codec: v2::VideoCodec::Av1 as i32,
                                    width: 1280,
                                    height: 720,
                                    ..Default::default()
                                }),
                            );
                        }
                    }
                }
            }
            Op::Nest => {
                let owner = self
                    .clients
                    .iter()
                    .copied()
                    .find(|client| client.seed == OWNER_SEED);
                if let Some(owner) = owner {
                    let count = self.h.durable().channels.len();
                    let response = self.h.request(
                        owner,
                        Body::CreateChannel(v2::CreateChannel {
                            kind: v2::ChannelKind::Category as i32,
                            name: format!("area {count}"),
                            ..Default::default()
                        }),
                    );
                    if let Some(v2::response::Payload::CreateChannel(result)) = response.payload
                        && let Some(category) = result.channel
                    {
                        let response = self.h.request(
                            owner,
                            Body::CreateChannel(v2::CreateChannel {
                                kind: v2::ChannelKind::Voice as i32,
                                parent_id: category.id,
                                name: format!("inside {count}"),
                                ..Default::default()
                            }),
                        );
                        if let Some(v2::response::Payload::CreateChannel(result)) = response.payload
                            && let Some(inside) = result.channel
                        {
                            let everyone = self.h.everyone();
                            self.h.request(
                                owner,
                                Body::SetOverwrite(v2::SetOverwrite {
                                    channel_id: inside.id,
                                    base_revision: inside.revision,
                                    overwrite: Some(v2::Overwrite {
                                        allow: 0,
                                        deny: Permissions::EMBED_LINKS.bits(),
                                        target: Some(v2::overwrite::Target::RoleId(everyone.0)),
                                    }),
                                }),
                            );
                        }
                    }
                }
            }
            Op::Chatter => {
                let Some(channel) = self
                    .h
                    .durable()
                    .channels
                    .values()
                    .find(|channel| channel.kind == parties_server::model::ChannelKind::Text)
                    .map(|channel| channel.id.0)
                else {
                    return;
                };
                // Whoever may not write there says nothing.
                for client in self.clients.clone() {
                    let response = self.h.request(
                        client,
                        Body::SendMessage(v2::SendMessage {
                            channel_id: channel,
                            text: format!("chatter of {} alpha", client.seed),
                            ..Default::default()
                        }),
                    );
                    if let Some(Payload::SendMessage(result)) = response.payload
                        && let Some(message) = result.message
                    {
                        self.messages.push((message.id, client.user));
                    }
                }
            }
            Op::Picture { pick: index, which } => {
                let Some(client) = pick(&self.clients, *index) else {
                    return;
                };
                let data = picture_bytes(*which);
                let response = self.h.request(
                    client,
                    Body::UpdateProfile(v2::UpdateProfile {
                        display_name: None,
                        picture_sha512: Some(Bytes::from(sha512(&data))),
                    }),
                );
                if let Some(Payload::UpdateProfile(result)) = response.payload
                    && result.picture_wanted
                {
                    self.h.store_picture(client, &data);
                }
            }
            Op::Disown => {
                let mut config = self.h.world.config().clone();
                config.owner_key = None;
                let h = std::mem::replace(&mut self.h, Harness::new());
                self.h = h.restart_with(config);
                let (reset, outcome) = self.h.world.reset_owner("", self.h.now);
                self.h.absorb(outcome);
                assert!(reset.is_ok(), "{reset:?}");
                assert_eq!(self.h.durable().owner, None);
                self.owner_code = None;
                self.after_restart();
            }
            Op::Restart => {
                let before = self.h.durable().clone();
                let h = std::mem::replace(&mut self.h, Harness::new());
                self.h = h.restart();
                assert_eq!(
                    self.h.durable(),
                    &after_restart(before, &self.h),
                    "a restart loses nothing"
                );
                self.after_restart();
            }
        }
        self.sync_clients();
        self.h.check();
        self.h.check_chat();
    }

    /// After a restart: the member with the first key comes back at once
    /// when they still can, and a server without an owner, whose host names
    /// none, has a join code that makes one: the code of before the
    /// restart when there was one, which is still good.
    fn after_restart(&mut self) {
        self.clients = self
            .h
            .login(OWNER_SEED, &Login::named("Owner"))
            .into_iter()
            .collect();
        if self.h.durable().owner.is_some() || self.h.world.config().owner_key.is_some() {
            self.owner_code = None;
            return;
        }
        match &self.owner_code {
            Some(kept) => assert!(
                self.h
                    .world
                    .owner_code_is_open(&kept.parse().expect("a secret")),
                "an unused code survives a restart"
            ),
            None => self.owner_code = Some(self.h.issue_owner_code()),
        }
    }
}

/// What a restart leaves of the durable state: all of it. One thing is
/// decided again at every start: where the host names an owner key, the
/// owner is the account that holds it. Here the host names the first key
/// or, after it disowned the server, none, and then the recorded owner
/// stays.
fn after_restart(
    before: parties_server::model::Durable,
    h: &Harness,
) -> parties_server::model::Durable {
    let named = h.world.config().owner_key;
    assert!(named.is_none() || named == Some(public_key(OWNER_SEED)));
    before
}

fn run(ops: &[Op]) -> Coverage {
    let mut run = Run::new();
    for op in ops {
        run.apply(op);
    }
    // Whatever happened, the server can be restarted and is the same.
    let before = run.h.durable().clone();
    let h = run.h.restart();
    assert_eq!(h.durable(), &after_restart(before, &h));
    assert!(h.world.storage().is_consistent().expect("checks run"));
    run.coverage
}

/// The configuration of the property test: `cases` sequences, or as many as
/// `PROPTEST_CASES` says, for a longer hunt. No file of failures is written
/// into the source tree.
fn config(cases: u32) -> Config {
    let cases = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(cases);
    Config {
        cases,
        failure_persistence: None,
        ..Config::default()
    }
}

proptest! {
    #![proptest_config(config(48))]

    #[test]
    fn no_sequence_of_calls_makes_storage_views_or_routing_disagree_with_the_world(
        ops in prop::collection::vec(op(), 1..70)
    ) {
        run(&ops);
    }
}

#[test]
fn the_generator_reaches_every_kind_of_request_both_ways() {
    let mut runner = TestRunner::deterministic();
    let strategy = prop::collection::vec(op(), 80..120);
    let mut carried_out: BTreeMap<&'static str, u32> = BTreeMap::new();
    let mut refused: BTreeMap<&'static str, u32> = BTreeMap::new();
    let mut logins = (0, 0);
    for _ in 0..80 {
        let ops = strategy
            .new_tree(&mut runner)
            .expect("a sequence")
            .current();
        let coverage = run(&ops);
        for (kind, count) in coverage.carried_out {
            *carried_out.entry(kind).or_default() += count;
        }
        for (kind, count) in coverage.refused {
            *refused.entry(kind).or_default() += count;
        }
        logins.0 += coverage.logins.0;
        logins.1 += coverage.logins.1;
    }
    assert!(
        logins.0 > 20 && logins.1 > 5,
        "logins admitted and refused: {logins:?}"
    );
    let mut missing = Vec::new();
    for &kind in RequestKind::ALL {
        if served_by_connection(kind) {
            continue;
        }
        let name = kind.name();
        let done = carried_out.get(name).copied().unwrap_or(0);
        let not_done = refused.get(name).copied().unwrap_or(0);
        if done == 0 {
            missing.push(format!(
                "{name} was never carried out (refused {not_done} times)"
            ));
        }
        // These cannot be refused: they act on the session itself or list
        // what the member may see, and nothing they carry can be wrong.
        if matches!(
            kind,
            RequestKind::ListKeys | RequestKind::LeaveVoice | RequestKind::ListJoinCodes
        ) {
            continue;
        }
        if not_done == 0 {
            missing.push(format!(
                "{name} was never refused (carried out {done} times)"
            ));
        }
    }
    assert!(missing.is_empty(), "{missing:#?}");
}
