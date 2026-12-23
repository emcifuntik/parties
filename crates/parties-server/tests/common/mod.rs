//! Helpers shared by the integration tests: a world over a database in
//! memory, clients that sign in and make requests, and for every client a
//! [`Mirror`] that applies what the client is sent, the way a real client
//! would.
//!
//! The mirror is where the visibility rule is checked. It refuses an event
//! that names a channel the client was never told about, and
//! [`Harness::check`] compares every mirror with the snapshot a new session
//! of the same member would get now, and with the channels the permission
//! engine says the member may view. The second comparison uses
//! `parties-perm` directly on the durable state, not the world's own code.
//!
//! The mirror also keeps every chat message it saw being posted, with the
//! edits, pins and reactions it was told about, and drops the messages of a
//! channel it stops seeing. [`Harness::check_chat`] compares that with the
//! history the member can fetch.

// Every test binary uses a different part of this module.
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;

use parties_identity::handshake::{Exporter, PasswordKdfParams};
use parties_identity::{Host, JoinLink, PublicKey, SigningKey};
use parties_perm::{
    ChannelId, ChannelView, MemberView, Permissions, Role, RoleId, ServerView, Timestamp, UserId,
    effective,
};
use parties_proto::bulk::BulkCollector;
use parties_proto::bytes::{Bytes, BytesMut};
use parties_proto::frame::FrameCodec;
use parties_proto::ids::{AttachmentId, SessionId, TrackId};
use parties_proto::snapshot::{ReadyAssembler, ReadyFrames};
use parties_proto::v2::{
    self, HierarchyRule, StatusCode, authenticate::JoinCredential, client_frame::Body, event,
    response::Payload, server_handshake,
};
use parties_server::model::{ChannelKind, Durable};
use parties_server::outcome::{Admitted, Outcome, Refused};
use parties_server::settings::{PublicAddress, WorldConfig};
use parties_server::{Storage, World};
use parties_transport::Refusal;
use parties_transport::handshake::server::AdmissionRequest;
use sha2::{Digest, Sha512};

/// The instant the tests start at: some time in 2026, after the epoch of
/// identifiers.
pub const T0: Timestamp = Timestamp(1_780_000_000_000);

/// One second, in milliseconds.
pub const SECOND: u64 = 1000;

/// The seed of the owner's key in every test.
pub const OWNER_SEED: u8 = 1;

/// The key with a given seed.
pub fn key(seed: u8) -> SigningKey {
    SigningKey::from_seed(&[seed; 32])
}

/// The public key with a given seed.
pub fn public_key(seed: u8) -> PublicKey {
    key(seed).public_key()
}

/// Puts the frames of a snapshot back together, as a client does.
pub fn assemble(frames: &ReadyFrames) -> v2::Ready {
    let mut stream = BytesMut::new();
    for frame in frames.frames() {
        stream.extend_from_slice(frame);
    }
    let mut assembler = ReadyAssembler::new();
    loop {
        let message = FrameCodec::CONTROL
            .decode_message::<v2::ServerHandshake>(&mut stream)
            .expect("every frame decodes")
            .expect("the frames hold a whole snapshot");
        let Some(server_handshake::Kind::Ready(part)) = message.kind else {
            panic!("a snapshot frame holds a Ready");
        };
        if let Some(ready) = assembler.push(part).expect("within the client's limits") {
            assert!(stream.is_empty(), "nothing follows the last frame");
            return ready;
        }
    }
}

/// What one client knows: the snapshot it got, with every event applied.
#[derive(Clone, Debug, PartialEq)]
pub struct Mirror {
    pub user: u64,
    pub seq: u64,
    pub settings: v2::ServerSettings,
    pub owner: u64,
    pub roles: BTreeMap<u64, v2::Role>,
    pub channels: BTreeMap<u64, v2::Channel>,
    pub server_permissions: u64,
    pub channel_permissions: BTreeMap<u64, u64>,
    pub limits: v2::RoleLimits,
    pub voice: BTreeMap<u64, v2::VoiceState>,
    pub tracks: BTreeMap<u32, v2::Track>,
    pub members: BTreeMap<u64, v2::Member>,
    /// The chat messages the client saw being posted, by channel and id,
    /// as the events since then left them. A snapshot carries none.
    pub messages: BTreeMap<u64, BTreeMap<u64, v2::Message>>,
    /// Every event the client was sent, in order.
    pub events: Vec<v2::Event>,
}

/// A message without what a client cannot keep current from events: the
/// copy of the message it answers, and the order of its reactions.
pub fn comparable(mut message: v2::Message) -> v2::Message {
    if let Some(reply) = &mut message.reply_to {
        *reply = v2::ReplyReference {
            message_id: reply.message_id,
            ..Default::default()
        };
    }
    message.reactions.sort_by(|a, b| a.emoji.cmp(&b.emoji));
    message
}

/// "Last seen" is not kept in sync by events when the setting that shows
/// it changes, so the mirror does not compare it.
fn without_last_seen(mut member: v2::Member) -> v2::Member {
    member.last_seen_at_ms = 0;
    member
}

impl Mirror {
    pub fn from_ready(ready: &v2::Ready) -> Self {
        let mirror = Self {
            user: ready
                .me
                .as_ref()
                .expect("the snapshot names its member")
                .user_id,
            seq: ready.seq,
            settings: ready
                .settings
                .clone()
                .expect("the snapshot has the settings"),
            owner: ready.owner_id,
            roles: ready
                .roles
                .iter()
                .map(|role| (role.id, role.clone()))
                .collect(),
            channels: ready
                .channels
                .iter()
                .map(|channel| (channel.id, channel.clone()))
                .collect(),
            server_permissions: ready.server_permissions,
            channel_permissions: ready
                .channel_permissions
                .iter()
                .map(|entry| (entry.channel_id, entry.permissions))
                .collect(),
            limits: ready.limits.expect("the snapshot has the limits"),
            voice: ready
                .voice_states
                .iter()
                .map(|state| (state.session_id, state.clone()))
                .collect(),
            tracks: ready
                .tracks
                .iter()
                .map(|track| (track.id, *track))
                .collect(),
            members: ready
                .members
                .iter()
                .map(|member| (member.user_id, without_last_seen(member.clone())))
                .collect(),
            messages: BTreeMap::new(),
            events: Vec::new(),
        };
        mirror.check_references();
        mirror
    }

    /// Nothing the client holds names a channel it does not know.
    fn check_references(&self) {
        for channel in self.channels.values() {
            self.known_or_none(channel.parent_id, "the parent of a channel");
        }
        self.known_or_none(self.settings.default_channel_id, "the default channel");
        for state in self.voice.values() {
            self.known(state.channel_id, "the channel of a voice state");
        }
        for track in self.tracks.values() {
            self.known(track.channel_id, "the channel of a track");
        }
        assert_eq!(
            self.channel_permissions.keys().collect::<Vec<_>>(),
            self.channels.keys().collect::<Vec<_>>(),
            "permissions are told for exactly the channels the client knows"
        );
    }

    fn known(&self, channel: u64, what: &str) {
        assert!(
            self.channels.contains_key(&channel),
            "{what} is channel {channel}, which user {} was never told about",
            self.user
        );
    }

    fn known_or_none(&self, channel: u64, what: &str) {
        if channel != 0 {
            self.known(channel, what);
        }
    }

    /// Applies one event the way a client does, and refuses one that
    /// mentions a channel the client was never told about.
    pub fn apply(&mut self, event: &v2::Event) {
        assert!(
            event.seq > self.seq,
            "event {} does not come after {}",
            event.seq,
            self.seq
        );
        self.seq = event.seq;
        self.events.push(event.clone());
        match event.body.as_ref().expect("an event has a body") {
            event::Body::MemberJoined(joined) => {
                let member = joined.member.clone().expect("a member");
                self.members
                    .insert(member.user_id, without_last_seen(member));
            }
            event::Body::MemberUpdated(updated) => {
                let member = updated.member.clone().expect("a member");
                self.members
                    .insert(member.user_id, without_last_seen(member));
            }
            event::Body::MemberLeft(left) => {
                assert_ne!(left.user_id, self.user, "nobody is told that they left");
                self.members.remove(&left.user_id);
                // What they wrote stays, without an author.
                for message in self.messages.values_mut().flat_map(BTreeMap::values_mut) {
                    if message.author_id == left.user_id {
                        message.author_id = 0;
                    }
                }
            }
            event::Body::PresenceUpdated(presence) => {
                let member = self
                    .members
                    .get_mut(&presence.user_id)
                    .expect("presence of a known member");
                member.presence = presence.presence;
            }
            event::Body::PermissionsUpdated(permissions) => {
                self.server_permissions = permissions.server_permissions;
                self.limits = permissions.limits.expect("limits");
                for entry in &permissions.channel_permissions {
                    self.known(entry.channel_id, "a channel of PermissionsUpdated");
                    self.channel_permissions
                        .insert(entry.channel_id, entry.permissions);
                }
            }
            event::Body::VoiceStateUpdated(updated) => {
                let state = updated.state.clone().expect("a voice state");
                if state.channel_id == 0 {
                    self.voice.remove(&state.session_id);
                } else {
                    self.known(state.channel_id, "the channel of a voice state");
                    self.voice.insert(state.session_id, state);
                }
            }
            event::Body::TrackPublished(published) => {
                let track = published.track.expect("a track");
                self.known(track.channel_id, "the channel of a published track");
                self.tracks.insert(track.id, track);
            }
            event::Body::TrackUpdated(updated) => {
                let track = updated.track.expect("a track");
                self.known(track.channel_id, "the channel of an updated track");
                assert!(
                    self.tracks.contains_key(&track.id),
                    "an update of a known track"
                );
                self.tracks.insert(track.id, track);
            }
            event::Body::TrackUnpublished(unpublished) => {
                assert!(
                    self.tracks.remove(&unpublished.track_id).is_some(),
                    "the end of a track the client knows"
                );
            }
            event::Body::TrackPreviewChanged(changed) => {
                let track = self
                    .tracks
                    .get_mut(&changed.track_id)
                    .expect("the preview of a known track");
                assert!(
                    changed.version > track.preview_version,
                    "a preview is newer than the one before it"
                );
                track.preview_version = changed.version;
            }
            event::Body::SubscriberChanged(changed) => {
                let track = self
                    .tracks
                    .get(&changed.track_id)
                    .expect("a subscriber of a known track");
                assert_eq!(track.user_id, self.user, "only the publisher is told");
            }
            event::Body::FramesRefused(refused) => {
                let track = self
                    .tracks
                    .get(&refused.track_id)
                    .expect("refused frames of a known track");
                assert_eq!(track.user_id, self.user, "only the publisher is told");
                assert!(refused.count >= 1, "a report of at least one frame");
            }
            event::Body::ChannelCreated(created) => {
                let channel = created.channel.clone().expect("a channel");
                assert!(
                    !self.channels.contains_key(&channel.id),
                    "a channel is created once"
                );
                self.known_or_none(channel.parent_id, "the parent of a new channel");
                // The permissions follow in the next event.
                self.channel_permissions.insert(channel.id, 0);
                self.channels.insert(channel.id, channel);
            }
            event::Body::ChannelUpdated(updated) => {
                assert!(!updated.channels.is_empty());
                for channel in &updated.channels {
                    self.known(channel.id, "an updated channel");
                    self.known_or_none(channel.parent_id, "the parent of an updated channel");
                    self.channels.insert(channel.id, channel.clone());
                }
            }
            event::Body::ChannelDeleted(deleted) => {
                let id = deleted.channel_id;
                self.known(id, "a deleted channel");
                self.channels.remove(&id);
                self.channel_permissions.remove(&id);
                // With the channel goes what was in it.
                self.voice.retain(|_, state| state.channel_id != id);
                self.tracks.retain(|_, track| track.channel_id != id);
                self.messages.remove(&id);
            }
            event::Body::RoleCreated(created) => {
                let role = created.role.clone().expect("a role");
                assert!(
                    self.roles.insert(role.id, role).is_none(),
                    "a role is created once"
                );
            }
            event::Body::RoleUpdated(updated) => {
                for role in &updated.roles {
                    assert!(
                        self.roles.contains_key(&role.id),
                        "an update of a known role"
                    );
                    self.roles.insert(role.id, role.clone());
                }
            }
            event::Body::RoleDeleted(deleted) => {
                assert!(self.roles.remove(&deleted.role_id).is_some());
                // Members who had the role no longer do.
                for member in self.members.values_mut() {
                    member.role_ids.retain(|role| *role != deleted.role_id);
                }
            }
            event::Body::ServerUpdated(updated) => {
                assert!(
                    updated.settings.is_some() || updated.owner_id != 0,
                    "the event says what changed"
                );
                if let Some(settings) = &updated.settings {
                    self.settings = settings.clone();
                }
                if updated.owner_id != 0 {
                    self.owner = updated.owner_id;
                }
            }
            event::Body::JoinCodeChanged(_) => {}
            event::Body::MessageCreated(created) => {
                let message = created.message.clone().expect("a message");
                self.known(message.channel_id, "the channel of a new message");
                assert!(
                    message.reactions.is_empty(),
                    "a new message has no reactions"
                );
                assert!(
                    self.messages
                        .entry(message.channel_id)
                        .or_default()
                        .insert(message.id, message)
                        .is_none(),
                    "a message is posted once"
                );
            }
            event::Body::MessageUpdated(updated) => {
                self.known(updated.channel_id, "the channel of an updated message");
                assert!(
                    updated.edit.is_some() || updated.pinned.is_some(),
                    "the event says what changed"
                );
                if let Some(message) = self.message_mut(updated.channel_id, updated.message_id) {
                    if let Some(edit) = &updated.edit {
                        message.text.clone_from(&edit.text);
                        message.mentions.clone_from(&edit.mentions);
                        message.edited_at_ms = edit.edited_at_ms;
                    }
                    if let Some(pinned) = updated.pinned {
                        message.pinned = pinned;
                    }
                }
            }
            event::Body::MessageDeleted(deleted) => {
                self.known(deleted.channel_id, "the channel of a deleted message");
                if let Some(messages) = self.messages.get_mut(&deleted.channel_id) {
                    messages.remove(&deleted.message_id);
                }
            }
            event::Body::ReactionChanged(changed) => {
                self.known(changed.channel_id, "the channel of a reaction");
                let me = self.user;
                if let Some(message) = self.message_mut(changed.channel_id, changed.message_id) {
                    let reactions = &mut message.reactions;
                    let at = reactions
                        .iter()
                        .position(|reaction| reaction.emoji == changed.emoji);
                    match (at, changed.count) {
                        (Some(at), 0) => {
                            reactions.remove(at);
                        }
                        (None, 0) => {}
                        (Some(at), count) => {
                            reactions[at].count = count;
                            if changed.user_id == me {
                                reactions[at].me = changed.added;
                            }
                        }
                        (None, count) => reactions.push(v2::Reaction {
                            emoji: changed.emoji.clone(),
                            count,
                            me: changed.user_id == me && changed.added,
                        }),
                    }
                }
            }
            event::Body::TypingStarted(typing) => {
                self.known(typing.channel_id, "the channel someone types in");
                assert_ne!(typing.user_id, 0);
            }
            event::Body::Removed(_) => {}
        }
    }

    fn message_mut(&mut self, channel: u64, message: u64) -> Option<&mut v2::Message> {
        self.messages.get_mut(&channel)?.get_mut(&message)
    }

    /// The kinds of the events received since `from`, by name.
    pub fn kinds_since(&self, from: usize) -> Vec<&'static str> {
        self.events[from..].iter().map(event_name).collect()
    }
}

/// The name of an event's kind.
pub fn event_name(event: &v2::Event) -> &'static str {
    match event.body.as_ref().expect("an event has a body") {
        event::Body::MemberJoined(_) => "MemberJoined",
        event::Body::MemberUpdated(_) => "MemberUpdated",
        event::Body::MemberLeft(_) => "MemberLeft",
        event::Body::PresenceUpdated(_) => "PresenceUpdated",
        event::Body::PermissionsUpdated(_) => "PermissionsUpdated",
        event::Body::VoiceStateUpdated(_) => "VoiceStateUpdated",
        event::Body::TrackPublished(_) => "TrackPublished",
        event::Body::TrackUpdated(_) => "TrackUpdated",
        event::Body::TrackUnpublished(_) => "TrackUnpublished",
        event::Body::SubscriberChanged(_) => "SubscriberChanged",
        event::Body::FramesRefused(_) => "FramesRefused",
        event::Body::TrackPreviewChanged(_) => "TrackPreviewChanged",
        event::Body::ChannelCreated(_) => "ChannelCreated",
        event::Body::ChannelUpdated(_) => "ChannelUpdated",
        event::Body::ChannelDeleted(_) => "ChannelDeleted",
        event::Body::RoleCreated(_) => "RoleCreated",
        event::Body::RoleUpdated(_) => "RoleUpdated",
        event::Body::RoleDeleted(_) => "RoleDeleted",
        event::Body::ServerUpdated(_) => "ServerUpdated",
        event::Body::JoinCodeChanged(_) => "JoinCodeChanged",
        event::Body::MessageCreated(_) => "MessageCreated",
        event::Body::MessageUpdated(_) => "MessageUpdated",
        event::Body::MessageDeleted(_) => "MessageDeleted",
        event::Body::ReactionChanged(_) => "ReactionChanged",
        event::Body::TypingStarted(_) => "TypingStarted",
        event::Body::Removed(_) => "Removed",
    }
}

/// A signed-in client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Client {
    pub seed: u8,
    pub session: SessionId,
    pub user: UserId,
}

/// What a login presents.
#[derive(Clone, Debug, Default)]
pub struct Login {
    pub name: String,
    pub join_code: Option<String>,
    pub password_proof: Option<Vec<u8>>,
    pub level_counter: u64,
    pub picture: Vec<u8>,
    pub address: Option<SocketAddr>,
}

impl Login {
    pub fn named(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            ..Self::default()
        }
    }

    /// Presents a join code: of a whole code, as `CreateJoinCode` answers
    /// it, the secret, which is what a login sends; any other text as it
    /// is.
    pub fn with_code(mut self, code: &str) -> Self {
        self.join_code = Some(secret_of(code));
        self
    }

    pub fn at_address(mut self, address: &str) -> Self {
        self.address = Some(address.parse().expect("a socket address"));
        self
    }
}

/// The exporter of the connection a seed signs in on. Each login in the
/// tests is its own connection, but a fixed value per seed is enough.
pub fn exporter(seed: u8) -> Exporter {
    Exporter::from_bytes([seed ^ 0xA5; 32])
}

/// The address a seed connects from unless a login says otherwise.
pub fn address(seed: u8) -> SocketAddr {
    SocketAddr::from(([198, 51, 100, seed], 40_000 + u16::from(seed)))
}

/// A world with clients.
pub struct Harness {
    pub world: World,
    pub now: Timestamp,
    pub mirrors: BTreeMap<SessionId, Mirror>,
    /// The sessions the world asked to close, with the close code.
    pub closed: Vec<(SessionId, parties_proto::codes::CloseCode)>,
    /// The last routing table the world published through an outcome.
    pub published_routing: Option<std::sync::Arc<parties_server::routing::RoutingTable>>,
    /// The sessions that were told their member was removed, with what
    /// they were told.
    pub removals: Vec<(SessionId, v2::Removed)>,
    /// The attachments whose files the world asked to delete.
    pub removed_attachments: Vec<AttachmentId>,
    next_request: u32,
}

/// The bytes of a small picture in the tests, by a number.
pub fn picture_bytes(which: u8) -> Vec<u8> {
    vec![which; 100 + usize::from(which)]
}

/// SHA-512 of some bytes.
pub fn sha512(data: &[u8]) -> Vec<u8> {
    Sha512::digest(data).to_vec()
}

/// The address the host of every test world configured as its public one.
pub const PUBLIC_HOST: &str = "party.example.org";

/// The configuration of every test world: the owner's key is the key with
/// [`OWNER_SEED`], and the server is reached at [`PUBLIC_HOST`] on the port
/// it listens on.
pub fn config() -> WorldConfig {
    let mut config = WorldConfig::new(public_key(200));
    config.owner_key = Some(public_key(OWNER_SEED));
    config.public_address = Some(PublicAddress {
        host: Host::parse(PUBLIC_HOST).expect("a host"),
        port: None,
    });
    config
}

/// What a whole join code holds.
pub fn whole_code(text: &str) -> JoinLink {
    JoinLink::parse_code(text).unwrap_or_else(|error| panic!("a whole join code: {error}"))
}

/// What a login sends of a join code: the secret of a whole code, without
/// its separator. A text that is no whole code stays as it is.
pub fn secret_of(text: &str) -> String {
    JoinLink::parse_code(text)
        .ok()
        .and_then(|whole| {
            whole
                .join_code()
                .map(|secret| secret.expose_compact().as_str().to_owned())
        })
        .unwrap_or_else(|| text.to_owned())
}

impl Harness {
    /// A new server whose owner is configured and has not signed in yet.
    pub fn new() -> Self {
        Self::with(config())
    }

    pub fn with(config: WorldConfig) -> Self {
        Self::over(
            Storage::open_in_memory().expect("a database in memory"),
            config,
        )
    }

    /// A world over a database the test opened itself.
    pub fn over(storage: Storage, config: WorldConfig) -> Self {
        let world = World::open(storage, config, T0).expect("a world");
        Self {
            world,
            now: T0,
            mirrors: BTreeMap::new(),
            closed: Vec::new(),
            published_routing: None,
            removals: Vec::new(),
            removed_attachments: Vec::new(),
            next_request: 1,
        }
    }

    /// A new server with the owner signed in and the join policy "open",
    /// so that the tests that are not about admission can add members at
    /// will.
    pub fn open() -> (Self, Client) {
        let mut harness = Self::new();
        let owner = harness.join(OWNER_SEED, "Owner");
        let revision = harness.world.durable().settings.revision;
        harness.ok(
            owner,
            Body::UpdateServerSettings(v2::UpdateServerSettings {
                base_revision: revision,
                join_policy: Some(v2::JoinPolicy::Open as i32),
                ..Default::default()
            }),
        );
        (harness, owner)
    }

    /// Closes the world and opens it again over the same database, as a
    /// restart does. Every session is gone.
    pub fn restart(self) -> Self {
        let now = self.now;
        self.restart_at(now)
    }

    /// A restart after the host changed its configuration.
    pub fn restart_with(self, config: WorldConfig) -> Self {
        let now = self.now;
        let next_request = self.next_request;
        let mut harness = Self::over_at(self.world.into_storage(), config, now);
        harness.next_request = next_request;
        harness
    }

    fn over_at(storage: Storage, config: WorldConfig, now: Timestamp) -> Self {
        let world = World::open(storage, config, now).expect("the world opens again");
        Self {
            world,
            now,
            mirrors: BTreeMap::new(),
            closed: Vec::new(),
            published_routing: None,
            removals: Vec::new(),
            removed_attachments: Vec::new(),
            next_request: 1,
        }
    }

    /// A restart after which the clock of the host shows `now`, which may
    /// be earlier than before.
    pub fn restart_at(self, now: Timestamp) -> Self {
        let config = self.world.config().clone();
        let storage = self.world.into_storage();
        let world = World::open(storage, config, now).expect("the world opens again");
        Self {
            world,
            now,
            mirrors: BTreeMap::new(),
            closed: Vec::new(),
            published_routing: None,
            removals: Vec::new(),
            removed_attachments: Vec::new(),
            next_request: self.next_request,
        }
    }

    /// Moves the clock and lets the world carry out what became due.
    pub fn advance(&mut self, millis: u64) {
        self.now = Timestamp(self.now.0 + millis);
        let outcome = self.world.tick(self.now);
        self.absorb(outcome);
    }

    /// Takes in what a call caused: every recipient's mirror applies its
    /// events, closed sessions lose their mirror.
    pub fn absorb(&mut self, outcome: Outcome) {
        assert!(
            outcome.storage_error.is_none(),
            "the database failed: {:?}",
            outcome.storage_error
        );
        for delivery in &outcome.events {
            assert!(!delivery.recipients.is_empty(), "an event has a recipient");
            assert!(
                delivery.recipients.is_sorted() && {
                    let distinct: BTreeSet<_> = delivery.recipients.iter().collect();
                    distinct.len() == delivery.recipients.len()
                },
                "recipients are in ascending order, each once"
            );
            for recipient in &delivery.recipients {
                self.mirrors
                    .get_mut(recipient)
                    .expect("an event goes to a session that is connected")
                    .apply(&delivery.event);
                if let Some(event::Body::Removed(removed)) = &delivery.event.body {
                    assert!(
                        outcome
                            .closes
                            .iter()
                            .any(|close| close.session == *recipient),
                        "a session that is told it was removed is closed"
                    );
                    self.removals.push((*recipient, removed.clone()));
                }
            }
        }
        for close in &outcome.closes {
            self.mirrors.remove(&close.session);
            self.closed.push((close.session, close.code));
        }
        self.removed_attachments
            .extend(outcome.removed_attachments.iter().copied());
        if let Some(routing) = outcome.routing {
            self.published_routing = Some(routing);
        }
    }

    /// One login, as the transport hands it over after it has verified the
    /// signature.
    pub fn login(&mut self, seed: u8, login: &Login) -> Result<Client, Refusal> {
        self.login_as(seed, login, false)
    }

    /// One login that presented the local token of this run from a
    /// loopback address, as the network part hands it over after it has
    /// checked both: a local session.
    pub fn login_local(&mut self, seed: u8, login: &Login) -> Result<Client, Refusal> {
        self.login_as(seed, login, true)
    }

    fn login_as(&mut self, seed: u8, login: &Login, local: bool) -> Result<Client, Refusal> {
        let credential = match (&login.join_code, &login.password_proof) {
            (Some(code), _) => Some(JoinCredential::JoinCode(code.clone())),
            (None, Some(proof)) => Some(JoinCredential::PasswordProof(Bytes::from(proof.clone()))),
            (None, None) => None,
        };
        let request = AdmissionRequest {
            remote_address: login.address.unwrap_or_else(|| address(seed)),
            user_key: public_key(seed),
            exporter: exporter(seed),
            hello: v2::Hello::default(),
            authenticate: v2::Authenticate {
                display_name: login.name.clone(),
                identity_level_counter: login.level_counter,
                join_credential: credential,
                picture_sha512: Bytes::from(login.picture.clone()),
                ..Default::default()
            },
            attempt: 1,
        };
        let decided = if local {
            self.world.admit_local(&request, self.now)
        } else {
            self.world.admit(&request, self.now)
        };
        match decided {
            Ok(Admitted {
                ok,
                ready,
                session,
                user,
                outcome,
            }) => {
                assert_eq!(ok.session_id, session.0);
                assert_eq!(ok.user_id, user.0);
                let ready = assemble(&ready);
                // The session exists from here on. What the login caused
                // before it was registered went to the others only; what
                // came after (a replaced session leaving, for one) reaches
                // it too, with sequence numbers above its snapshot's.
                self.mirrors.insert(session, Mirror::from_ready(&ready));
                self.absorb(outcome);
                Ok(Client {
                    seed,
                    session,
                    user,
                })
            }
            Err(Refused { refusal, outcome }) => {
                self.absorb(outcome);
                Err(refusal)
            }
        }
    }

    /// A login that is expected to be admitted.
    pub fn join(&mut self, seed: u8, name: &str) -> Client {
        self.login(seed, &Login::named(name))
            .unwrap_or_else(|refusal| panic!("{name} is admitted, not refused with {refusal:?}"))
    }

    /// One request of a client. The events it caused are applied before
    /// the response is returned, as a connection writes them.
    pub fn request(&mut self, client: Client, body: Body) -> v2::Response {
        self.request_with_reason(client, body, "")
    }

    pub fn request_with_reason(
        &mut self,
        client: Client,
        body: Body,
        reason: &str,
    ) -> v2::Response {
        let request_id = self.next_request;
        self.next_request += 1;
        let handled = self.world.handle(
            client.session,
            v2::ClientFrame {
                request_id,
                reason: reason.to_owned(),
                body: Some(body),
            },
            self.now,
        );
        assert_eq!(handled.response.request_id, request_id);
        self.absorb(handled.outcome);
        handled.response
    }

    /// One bulk request of a client: the frames of its stream, put together
    /// the way a client does. A request that does not belong on a bulk
    /// stream is answered with one frame, which is returned as it is.
    pub fn bulk(&mut self, client: Client, body: Body) -> v2::Response {
        let request_id = self.next_request;
        self.next_request += 1;
        let frame = v2::ClientFrame {
            request_id,
            reason: String::new(),
            body: Some(body),
        };
        let collector = BulkCollector::new(&frame);
        let handled = self.world.handle_bulk(client.session, frame, self.now);
        self.absorb(handled.outcome);
        assert!(!handled.frames.is_empty(), "a bulk stream has a frame");
        match collector {
            Ok(mut collector) => {
                for frame in handled.frames {
                    collector
                        .push(frame)
                        .expect("the frames are the page of the request, within its limit");
                }
                collector.finish().expect("a result")
            }
            Err(_) => {
                assert_eq!(handled.frames.len(), 1, "a refusal is one frame");
                handled.frames.into_iter().next().expect("one frame")
            }
        }
    }

    /// A bulk request that is expected to be answered with its page.
    pub fn page(&mut self, client: Client, body: Body) -> Payload {
        let response = self.bulk(client, body);
        assert_eq!(
            code(&response),
            StatusCode::Ok,
            "the bulk request is answered: {:?}",
            response.status
        );
        response.payload.expect("a page")
    }

    /// A bulk request that is expected to be refused with `expected`.
    pub fn bulk_refused(&mut self, client: Client, body: Body, expected: StatusCode) {
        let response = self.bulk(client, body);
        assert_eq!(code(&response), expected, "{:?}", response.status);
        assert!(response.payload.is_none(), "a refusal carries no page");
    }

    /// The newest messages of a channel, oldest first, as `client` reads
    /// them.
    pub fn history(&mut self, client: Client, channel: ChannelId) -> Vec<v2::Message> {
        match self.page(
            client,
            Body::FetchHistory(v2::FetchHistory {
                channel_id: channel.0,
                limit: 100,
                ..Default::default()
            }),
        ) {
            Payload::FetchHistory(page) => page.messages,
            other => panic!("FetchHistory answers with a history page, not {other:?}"),
        }
    }

    /// Posts a message and returns it.
    pub fn send(&mut self, client: Client, channel: ChannelId, text: &str) -> v2::Message {
        self.send_with(
            client,
            v2::SendMessage {
                channel_id: channel.0,
                text: text.to_owned(),
                ..Default::default()
            },
        )
    }

    pub fn send_with(&mut self, client: Client, request: v2::SendMessage) -> v2::Message {
        match self.ok(client, Body::SendMessage(request)) {
            Some(Payload::SendMessage(result)) => result.message.expect("the message"),
            other => panic!("SendMessage answers with the message, not {other:?}"),
        }
    }

    /// Announces a file and carries the upload through, as the network part
    /// does once every byte has arrived.
    pub fn upload(
        &mut self,
        client: Client,
        channel: ChannelId,
        name: &str,
        size: u64,
    ) -> v2::Attachment {
        let token = match self.ok(
            client,
            Body::BeginUpload(v2::BeginUpload {
                channel_id: channel.0,
                name: name.to_owned(),
                size,
                media_type: "text/plain".to_owned(),
                sha512: Bytes::from(vec![7; 64]),
                ..Default::default()
            }),
        ) {
            Some(Payload::BeginUpload(result)) => {
                <[u8; 16]>::try_from(&result.token[..]).expect("a token of 16 bytes")
            }
            other => panic!("BeginUpload answers with a token, not {other:?}"),
        };
        let (ticket, outcome) = self.world.upload_ticket(client.session, &token, self.now);
        self.absorb(outcome);
        let ticket = ticket.expect("the upload may proceed");
        assert_eq!(ticket.size, size);
        let (file, outcome) =
            self.world
                .upload_completed(ticket.attachment, "text/plain", self.now);
        self.absorb(outcome);
        file.expect("the upload completes")
    }

    /// Hands the world a picture the client announced, as the network part
    /// does when the picture upload stream ends.
    pub fn store_picture(&mut self, client: Client, data: &[u8]) {
        let hash = parties_server::model::PictureHash::from_slice(&sha512(data)).expect("a hash");
        let (result, outcome) = self.world.picture_stored(
            client.session,
            hash,
            parties_server::model::PictureType::Png,
            data,
            self.now,
        );
        self.absorb(outcome);
        result.expect("the picture is stored");
    }

    /// A request that is expected to be carried out.
    pub fn ok(&mut self, client: Client, body: Body) -> Option<Payload> {
        let response = self.request(client, body);
        assert_eq!(
            code(&response),
            StatusCode::Ok,
            "the request is carried out: {:?}",
            response.status
        );
        response.payload
    }

    /// A request that is expected to be refused with `expected`.
    pub fn refused(&mut self, client: Client, body: Body, expected: StatusCode) -> v2::Status {
        let response = self.request(client, body);
        assert_eq!(
            code(&response),
            expected,
            "the request is refused: {:?}",
            response.status
        );
        response.status.expect("a refusal has a status")
    }

    /// The connection of a client closed.
    pub fn disconnect(&mut self, client: Client) {
        let outcome = self.world.session_ended(client.session, self.now);
        self.mirrors.remove(&client.session);
        self.absorb(outcome);
    }

    pub fn mirror(&self, client: Client) -> &Mirror {
        self.mirrors
            .get(&client.session)
            .expect("the client is connected")
    }

    /// How many events a client has received: a mark for
    /// [`Mirror::kinds_since`].
    pub fn mark(&self, client: Client) -> usize {
        self.mirror(client).events.len()
    }

    pub fn durable(&self) -> &Durable {
        self.world.durable()
    }

    pub fn everyone(&self) -> RoleId {
        self.durable().everyone().expect("@everyone").role.id
    }

    /// The role with a name.
    pub fn role(&self, name: &str) -> RoleId {
        self.durable()
            .roles
            .values()
            .find(|role| role.name == name)
            .unwrap_or_else(|| panic!("there is a role called {name}"))
            .role
            .id
    }

    /// The channel with a name.
    pub fn channel(&self, name: &str) -> ChannelId {
        self.durable()
            .channels
            .values()
            .find(|channel| channel.name == name)
            .unwrap_or_else(|| panic!("there is a channel called {name}"))
            .id
    }

    pub fn revision(&self, channel: ChannelId) -> u64 {
        self.durable().channels[&channel].revision
    }

    // ------------------------------------------------------------------
    // Short forms of common requests, made by the owner or whoever is
    // given
    // ------------------------------------------------------------------

    /// Creates a role with a mask; `ReorderRoles` is not needed for the
    /// tests that use it: the new role is directly above `@everyone`.
    pub fn create_role(&mut self, by: Client, name: &str, permissions: Permissions) -> RoleId {
        match self.ok(
            by,
            Body::CreateRole(v2::CreateRole {
                name: name.to_owned(),
                permissions: permissions.bits(),
                ..Default::default()
            }),
        ) {
            Some(Payload::CreateRole(result)) => RoleId(result.role.expect("the role").id),
            other => panic!("CreateRole answers with the role, not {other:?}"),
        }
    }

    pub fn assign(&mut self, by: Client, to: Client, role: RoleId) {
        self.ok(
            by,
            Body::AssignRole(v2::AssignRole {
                user_id: to.user.0,
                role_id: role.0,
            }),
        );
    }

    pub fn create_channel(
        &mut self,
        by: Client,
        kind: v2::ChannelKind,
        name: &str,
        parent: Option<ChannelId>,
    ) -> ChannelId {
        let response = self.request(
            by,
            Body::CreateChannel(v2::CreateChannel {
                kind: kind as i32,
                parent_id: parent.map_or(0, |parent| parent.0),
                name: name.to_owned(),
                ..Default::default()
            }),
        );
        assert_eq!(code(&response), StatusCode::Ok, "{:?}", response.status);
        self.channel(name)
    }

    /// Sets the overwrite of a channel for a role.
    pub fn overwrite_role(
        &mut self,
        by: Client,
        channel: ChannelId,
        role: RoleId,
        allow: Permissions,
        deny: Permissions,
    ) {
        let base_revision = self.revision(channel);
        self.ok(
            by,
            Body::SetOverwrite(v2::SetOverwrite {
                channel_id: channel.0,
                base_revision,
                overwrite: Some(v2::Overwrite {
                    allow: allow.bits(),
                    deny: deny.bits(),
                    target: Some(v2::overwrite::Target::RoleId(role.0)),
                }),
            }),
        );
    }

    pub fn join_voice(&mut self, client: Client, channel: ChannelId) {
        self.ok(
            client,
            Body::JoinVoice(v2::JoinVoice {
                channel_id: channel.0,
                decode_codecs: vec![v2::VideoCodec::H264 as i32],
                ..Default::default()
            }),
        );
    }

    pub fn publish(
        &mut self,
        client: Client,
        kind: v2::TrackKind,
        linked: Option<TrackId>,
    ) -> TrackId {
        match self.ok(
            client,
            Body::PublishTrack(v2::PublishTrack {
                kind: kind as i32,
                linked_track_id: linked.map_or(0, |linked| linked.0),
                ..Default::default()
            }),
        ) {
            Some(Payload::PublishTrack(result)) => TrackId(result.track.expect("the track").id),
            other => panic!("PublishTrack answers with the track, not {other:?}"),
        }
    }

    /// Creates a join code and returns its ten symbols.
    /// The host issues the join code that makes its bearer the owner; its
    /// secret, as a login sends it.
    pub fn issue_owner_code(&mut self) -> String {
        let (secret, outcome) = self.world.issue_owner_code(self.now);
        self.absorb(outcome);
        secret
            .expect("a join code for the owner")
            .expose_compact()
            .as_str()
            .to_owned()
    }

    pub fn create_code(
        &mut self,
        by: Client,
        request: v2::CreateJoinCode,
    ) -> (v2::JoinCode, String) {
        match self.ok(by, Body::CreateJoinCode(request)) {
            Some(Payload::CreateJoinCode(result)) => {
                (result.join_code.expect("the join code"), result.code)
            }
            other => panic!("CreateJoinCode answers with the code, not {other:?}"),
        }
    }

    // ------------------------------------------------------------------
    // Invariants
    // ------------------------------------------------------------------

    /// What must hold after every call.
    pub fn check(&self) {
        let d = self.world.durable();

        // Storage and world agree.
        let stored = self
            .world
            .storage()
            .load()
            .expect("the database loads")
            .expect("the database holds a server");
        assert_eq!(&stored, d, "the database holds what the world holds");
        check_durable(d);

        // The routing table is what the state says it is.
        assert!(
            self.world
                .routing()
                .same_routes(&self.world.routing_from_scratch()),
            "the routing table is up to date"
        );
        check_routing(&self.world);

        // Every client knows what a new session of its member would be
        // told, and sees exactly the channels its member may view.
        let connected: BTreeSet<SessionId> = self.world.sessions().collect();
        assert_eq!(
            connected,
            self.mirrors.keys().copied().collect(),
            "the world knows the sessions that are connected"
        );
        for (session, mirror) in &self.mirrors {
            let snapshot = self.world.snapshot(*session).expect("a connected session");
            let mut expected = Mirror::from_ready(&snapshot);
            expected.events.clone_from(&mirror.events);
            expected.messages.clone_from(&mirror.messages);
            assert_eq!(mirror.owner, expected.owner, "session {session}: the owner");
            // No message of a channel the client does not see.
            for channel in mirror.messages.keys() {
                assert!(
                    mirror.channels.contains_key(channel),
                    "session {session} holds messages of channel {channel}, which it does not see"
                );
            }
            assert!(mirror.seq <= expected.seq);
            expected.seq = mirror.seq;
            // Field by field, so that a difference is named.
            assert_eq!(
                mirror.settings, expected.settings,
                "session {session}: settings"
            );
            assert_eq!(mirror.roles, expected.roles, "session {session}: roles");
            assert_eq!(
                mirror.channels, expected.channels,
                "session {session}: channels"
            );
            assert_eq!(
                (
                    mirror.server_permissions,
                    &mirror.channel_permissions,
                    mirror.limits
                ),
                (
                    expected.server_permissions,
                    &expected.channel_permissions,
                    expected.limits
                ),
                "session {session}: permissions and limits"
            );
            assert_eq!(
                mirror.voice, expected.voice,
                "session {session}: voice states"
            );
            assert_eq!(mirror.tracks, expected.tracks, "session {session}: tracks");
            for (user, member) in &expected.members {
                assert_eq!(
                    mirror.members.get(user),
                    Some(member),
                    "session {session}: member {user}"
                );
            }
            assert_eq!(
                mirror, &expected,
                "session {session} holds what a snapshot would tell it"
            );

            let user = UserId(mirror.user);
            let viewable = viewable(d, user, self.now);
            assert_eq!(
                mirror.channels.keys().copied().collect::<BTreeSet<_>>(),
                viewable.keys().map(|channel| channel.0).collect(),
                "session {session} sees exactly the channels user {user:?} may view"
            );
            for (channel, held) in &viewable {
                assert_eq!(mirror.channel_permissions[&channel.0], held.bits());
            }
            assert_eq!(
                self.world.session_channels(*session),
                viewable.keys().copied().collect::<Vec<_>>()
            );
        }
    }
}

impl Harness {
    /// The chat as every client knows it is the chat it can read: every
    /// message a client saw being posted, and still sees the channel of, is
    /// in the history it fetches, as the events left it; and the history
    /// holds no message since the first of those that the client was not
    /// sent.
    pub fn check_chat(&mut self) {
        let needed = Permissions::VIEW_CHANNEL | Permissions::READ_MESSAGE_HISTORY;
        let clients: Vec<(SessionId, UserId)> = self
            .mirrors
            .iter()
            .map(|(session, mirror)| (*session, UserId(mirror.user)))
            .collect();
        for (session, user) in clients {
            let client = Client {
                seed: 0,
                session,
                user,
            };
            let readable = viewable(self.world.durable(), user, self.now);
            let known: Vec<(u64, Vec<v2::Message>)> = self.mirrors[&session]
                .messages
                .iter()
                .map(|(channel, messages)| (*channel, messages.values().cloned().collect()))
                .collect();
            for (channel, known) in known {
                let Some(first) = known.first().map(|message| message.id) else {
                    continue;
                };
                let held = readable
                    .get(&ChannelId(channel))
                    .copied()
                    .unwrap_or(Permissions::EMPTY);
                if !held.contains(needed) {
                    self.bulk_refused(
                        client,
                        Body::FetchHistory(v2::FetchHistory {
                            channel_id: channel,
                            ..Default::default()
                        }),
                        if held.contains(Permissions::VIEW_CHANNEL) {
                            StatusCode::PermissionDenied
                        } else {
                            StatusCode::NotFound
                        },
                    );
                    continue;
                }
                // Everything from the first known message on, in pages.
                let mut fetched = Vec::new();
                let mut after = first - 1;
                loop {
                    let Payload::FetchHistory(page) = self.page(
                        client,
                        Body::FetchHistory(v2::FetchHistory {
                            channel_id: channel,
                            anchor: Some(v2::fetch_history::Anchor::AfterId(after)),
                            limit: 100,
                        }),
                    ) else {
                        panic!("FetchHistory answers with a history page");
                    };
                    if let Some(last) = page.messages.last() {
                        after = last.id;
                    }
                    let done = page.reached_end || page.messages.is_empty();
                    fetched.extend(page.messages);
                    if done {
                        break;
                    }
                }
                let fetched: Vec<v2::Message> = fetched.into_iter().map(comparable).collect();
                let known: Vec<v2::Message> = known.into_iter().map(comparable).collect();
                assert_eq!(
                    fetched, known,
                    "session {session}: the history of channel {channel} is what the events said"
                );
            }
        }
    }
}

/// The status code of a response; a response without a status is OK.
pub fn code(response: &v2::Response) -> StatusCode {
    response.status.as_ref().map_or(StatusCode::Ok, |status| {
        StatusCode::try_from(status.code).expect("a known status code")
    })
}

/// The hierarchy rule a refusal names.
pub fn rule(status: &v2::Status) -> HierarchyRule {
    HierarchyRule::try_from(status.rule).expect("a known rule")
}

/// The channels a member may view with what they hold there, computed with
/// the permission engine alone.
pub fn viewable(d: &Durable, user: UserId, now: Timestamp) -> BTreeMap<ChannelId, Permissions> {
    let everyone = &d.everyone().expect("@everyone").role;
    let server = ServerView {
        owner_id: d.owner.unwrap_or(UserId(u64::MAX)),
        everyone,
        limit_caps: d.settings.limit_caps,
        new_members: d.settings.new_members,
    };
    let member = &d.members[&user];
    let roles: Vec<&Role> = member
        .roles
        .iter()
        .map(|role| &d.roles[role].role)
        .collect();
    let view = MemberView {
        user_id: user,
        roles: &roles,
        joined_at: member.joined_at,
        timeout_until: member.timeout_until,
        speak_grant: None,
    };
    d.channels
        .values()
        .filter_map(|channel| {
            let held = effective(
                &view,
                &server,
                Some(&ChannelView {
                    id: channel.id,
                    overwrites: &channel.overwrites,
                    limit_caps: channel.limit_caps,
                }),
                now,
            );
            held.contains(Permissions::VIEW_CHANNEL)
                .then_some((channel.id, held))
        })
        .collect()
}

/// The shape every durable state has.
pub fn check_durable(d: &Durable) {
    // Roles: one `@everyone` at position 0, the others at 1, 2, 3, ...
    let mut positions: Vec<u32> = d.roles.values().map(|role| role.role.position).collect();
    positions.sort_unstable();
    assert_eq!(
        positions,
        (0..u32::try_from(d.roles.len()).expect("few roles")).collect::<Vec<_>>(),
        "role positions are 0, 1, 2, ... without a gap"
    );
    let everyone = d.everyone().expect("@everyone").role.id;

    // Channels: categories at the top level, positions without a gap.
    let mut parents: BTreeSet<Option<ChannelId>> = BTreeSet::from([None]);
    for channel in d.channels.values() {
        parents.insert(channel.parent);
        if let Some(parent) = channel.parent {
            assert_eq!(d.channels[&parent].kind, ChannelKind::Category);
            assert_ne!(
                channel.kind,
                ChannelKind::Category,
                "categories do not nest"
            );
        }
        let mut targets = BTreeSet::new();
        for overwrite in &channel.overwrites {
            assert!(!overwrite.is_empty(), "an empty overwrite is not stored");
            assert!(
                targets.insert(overwrite.target()),
                "one overwrite per target"
            );
            match overwrite.target() {
                parties_perm::OverwriteTarget::Role(role) => {
                    assert!(
                        d.roles.contains_key(&role),
                        "an overwrite names a role there is"
                    );
                }
                parties_perm::OverwriteTarget::Member(user) => {
                    assert!(d.members.contains_key(&user));
                }
            }
        }
        assert!(
            channel
                .overwrites
                .is_sorted_by_key(parties_perm::Overwrite::target)
        );
    }
    for parent in parents {
        let positions: Vec<u32> = d.children(parent).iter().map(|c| c.position).collect();
        assert_eq!(
            positions,
            (0..u32::try_from(positions.len()).expect("few channels")).collect::<Vec<_>>(),
            "channel positions of {parent:?} are 0, 1, 2, ... without a gap"
        );
    }

    // Members: roles that exist, keys that belong to one account.
    let mut keys = BTreeSet::new();
    for member in d.members.values() {
        assert!(!member.keys.is_empty(), "an account has a key");
        for key in &member.keys {
            assert!(keys.insert(key.key), "a key belongs to one account");
        }
        assert!(member.roles.is_sorted());
        for role in &member.roles {
            assert!(d.roles.contains_key(role), "a member has roles there are");
            assert_ne!(*role, everyone, "@everyone is implied");
        }
        if let Some(picture) = &member.picture {
            assert!(
                d.pictures.contains_key(picture),
                "a member's picture is held"
            );
        }
    }
    if let Some(picture) = &d.settings.picture {
        assert!(
            d.pictures.contains_key(picture),
            "the picture of the server is held"
        );
    }
    for picture in d.pictures.keys() {
        assert!(
            d.settings.picture.as_ref() == Some(picture)
                || d.members
                    .values()
                    .any(|member| member.picture.as_ref() == Some(picture)),
            "a picture nobody refers to is dropped"
        );
    }
    if let Some(owner) = d.owner {
        assert!(d.members.contains_key(&owner), "the owner is a member");
    }
    for code in d.join_codes.values() {
        for role in &code.roles {
            assert!(
                d.roles.contains_key(role),
                "a join code grants roles there are"
            );
        }
        assert!(code.uses() <= code.max_uses);
    }
    if let Some(channel) = d.settings.default_channel {
        assert!(
            d.channels.contains_key(&channel),
            "the settings name channels there are"
        );
    }
}

/// What every routing table satisfies, whatever the state.
pub fn check_routing(world: &World) {
    let routing = world.routing();
    for (track, route) in routing.tracks() {
        assert_eq!(
            world.session_user(route.owner),
            Some(route.owner_user),
            "track {track} is owned by a connected session"
        );
        assert_eq!(
            world.session_voice_channel(route.owner),
            Some(route.channel)
        );
        assert!(route.recipients.is_sorted());
        for recipient in route.recipients.iter() {
            assert_ne!(*recipient, route.owner, "nobody receives their own track");
            assert_eq!(
                world.session_voice_channel(*recipient),
                Some(route.channel),
                "a recipient is in the channel of the track"
            );
        }
    }
}

/// The parameters of a join password in the tests: the weakest the bounds
/// allow, so that deriving a key is quick.
pub fn kdf_params() -> PasswordKdfParams {
    PasswordKdfParams::new(
        PasswordKdfParams::MIN_MEMORY_KIB,
        PasswordKdfParams::MIN_ITERATIONS,
        1,
        &[9; 16],
    )
    .expect("parameters within the bounds")
}
