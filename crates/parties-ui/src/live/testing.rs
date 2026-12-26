//! Sources made by hand, for the tests of the projection and of routing.

use std::collections::BTreeMap;
use std::sync::Arc;

use parties_core::video::Codec;
use parties_core::{
    AppliedSettings, ChatMessage, ConnectionState, Delivery, FormerNames, MessageKey, Share,
    ShareKind as VideoKind, SharePhase, ShareSettings, ShareSource, SyntheticPattern, Table,
    TransferKind, TransferStatus, VideoStream, VoiceIntent, WatchState,
};
use parties_identity::{Host, JoinLink, PublicKey, SigningKey};
use parties_perm::Permissions;
use parties_proto::v2::{self, ChannelKind};
use parties_store::{PartyAddress, Settings};

use super::effect::{Connected, Effect, KeyAsk, KeyOutcome, Outcome};
use super::route::settle;
use super::source::{
    ChatData, ClientData, IdentityData, PartyData, PartyRecord, SessionKey, SessionSource, Sources,
    TransferData, VideoData,
};
use super::view::ViewState;
use crate::model::{KeyStorage, PartyIcon};

/// 2026-03-14 12:00:00 UTC, in milliseconds since the Unix epoch.
pub const NOW: i64 = 1_773_446_400_000 + 12 * 3_600_000;

/// The user of the tests.
pub const ME: u64 = 7;
pub const JONAS: u64 = 8;
pub const EVERYONE: u64 = 100;
pub const LOBBY: u64 = 50;
pub const GENERAL: u64 = 51;
/// The session id the server gave the user's connection.
pub const MY_SESSION: u64 = 70;

pub fn key(seed: u8) -> PublicKey {
    SigningKey::from_seed(&[seed; 32]).public_key()
}

/// A join code of the party of [`party_data`], whole: its address, the
/// hash of its key and `secret`. With `secret` as `None`, the code that
/// only says where the party is.
pub fn join_code(secret: Option<&str>) -> JoinLink {
    JoinLink::new(
        Host::parse("night.example.org").expect("a host"),
        7800,
        secret.map(|secret| secret.parse().expect("a secret")),
        key(1),
    )
    .expect("a code")
}

/// That code as the party answers `CreateJoinCode` with it.
pub fn created_code(secret: &str) -> String {
    join_code(Some(secret)).to_code().as_str().to_owned()
}

pub fn member(user_id: u64, name: &str) -> v2::Member {
    v2::Member {
        user_id,
        display_name: name.to_owned(),
        presence: v2::Presence::Online as i32,
        joined_at_ms: 1_760_000_000_000,
        ..v2::Member::default()
    }
}

pub fn channel(id: u64, kind: ChannelKind, name: &str) -> v2::Channel {
    v2::Channel {
        id,
        revision: 1,
        kind: kind as i32,
        name: name.to_owned(),
        ..v2::Channel::default()
    }
}

pub fn role(id: u64, name: &str, position: u32, permissions: Permissions) -> v2::Role {
    v2::Role {
        id,
        revision: 1,
        name: name.to_owned(),
        position,
        permissions: permissions.bits(),
        ..v2::Role::default()
    }
}

pub fn voice_state(session_id: u64, user_id: u64, channel_id: u64) -> v2::VoiceState {
    v2::VoiceState {
        session_id,
        user_id,
        channel_id,
        ..v2::VoiceState::default()
    }
}

/// A message the party holds, written by `author` a minute per id after
/// 11:00 of the day of [`NOW`].
pub fn message(id: u64, author: u64, text: &str) -> ChatMessage {
    ChatMessage {
        key: MessageKey::of_id(id).expect("an id a server can assign"),
        channel_id: GENERAL,
        author_id: author,
        sent_at_ms: u64::try_from(NOW - 3_600_000).unwrap() + id * 60_000,
        text: text.to_owned(),
        reply_to: None,
        attachments: Vec::new(),
        reactions: Vec::new(),
        mentions: v2::Mentions::default(),
        mentions_me: false,
        edited_at_ms: 0,
        pinned: false,
        system: None,
        delivery: Delivery::Sent,
    }
}

/// The record of a file that says it is a picture of `kind`, `size` bytes
/// long, with a hash of its own.
pub fn image(id: u64, kind: &str, size: u64) -> v2::Attachment {
    v2::Attachment {
        id,
        name: format!("picture-{id}"),
        size,
        media_type: kind.to_owned(),
        sha512: vec![u8::try_from(id % 251).unwrap(); 64].into(),
        width: 0,
        height: 0,
    }
}

/// The window of a chat that holds `rows` and reaches the newest message.
pub fn chat(channel: u64, rows: Vec<ChatMessage>) -> ChatData {
    ChatData {
        messages: rows.into_iter().map(|row| (row.key, row)).collect(),
        ..ChatData::empty(channel)
    }
}

/// An upload of the draft of #general, or the download of an attachment.
pub fn transfer(id: u64, kind: TransferKind, status: TransferStatus) -> TransferData {
    TransferData {
        id,
        kind,
        name: format!("file-{id}.bin"),
        size: 2048,
        transferred: 512,
        status,
        media_type: String::new(),
    }
}

/// A stream of the user's room that somebody else shares: live, 720 pixels
/// high, H.264, not watched.
pub fn stream(track_id: u32, user_id: u64, kind: VideoKind) -> VideoStream {
    VideoStream {
        track_id,
        kind,
        user_id,
        session_id: 80 + u64::from(track_id),
        own: false,
        codec: Some(Codec::H264),
        width: 1280,
        height: 720,
        live: true,
        audio_track: None,
        pictures: false,
        viewers: None,
        watch: WatchState::NotWatching,
        preview_version: 0,
        preview: None,
    }
}

/// The streams of the user's room.
pub fn streams(rows: Vec<VideoStream>) -> Table<u32, VideoStream> {
    rows.into_iter().map(|row| (row.track_id, row)).collect()
}

/// A share of the user that is live on `track`, with the settings a share
/// of its kind starts with, and its row among the streams of the room.
pub fn share(kind: VideoKind, track: u32) -> (Share, VideoStream) {
    let settings = ShareSettings::of(kind);
    (
        Share {
            kind,
            source: ShareSource::Synthetic(SyntheticPattern {
                kind,
                width: 1280,
                height: 720,
                fps: 30,
                detail: 0,
            }),
            settings,
            applied: AppliedSettings {
                fps: settings.fps,
                bitrate_bps: settings.bitrate_bps,
                max_height: 1080,
            },
            phase: SharePhase::Live,
            track_id: Some(track),
            sound: parties_core::ShareSound::Off,
            keeping_up: parties_core::KeepingUp::default(),
        },
        VideoStream {
            own: true,
            session_id: MY_SESSION,
            viewers: Some(0),
            ..stream(track, ME, kind)
        },
    )
}

/// Puts the user into the Lobby with these shares of their own and these
/// streams of others.
pub fn in_lobby(data: &mut PartyData, shares: Vec<(VideoKind, u32)>, others: Vec<VideoStream>) {
    let mut states: Vec<v2::VoiceState> = data
        .voice_states
        .values()
        .map(|state| v2::VoiceState::clone(state))
        .filter(|state| state.session_id != MY_SESSION)
        .collect();
    states.push(voice_state(MY_SESSION, ME, LOBBY));
    let mut rows = others;
    let mut own = Vec::new();
    for (kind, track) in shares {
        let (share, row) = share(kind, track);
        own.push((kind, share));
        rows.push(row);
    }
    // A member who shares is in the room.
    for row in &rows {
        if !states.iter().any(|state| state.user_id == row.user_id) {
            states.push(voice_state(row.session_id, row.user_id, LOBBY));
        }
    }
    data.voice_states = table(states, |state| state.session_id);
    data.shares = own.into_iter().collect();
    data.streams = streams(rows);
}

/// A table of `rows`, whatever order they come in.
pub fn table<V>(rows: Vec<V>, id: impl Fn(&V) -> u64) -> Table<u64, V> {
    rows.into_iter().map(|row| (id(&row), row)).collect()
}

/// A small party, connected: the user and Jonas, `everyone`, a voice room
/// and a text channel. The owner is somebody else.
pub fn party_data(name: &str) -> PartyData {
    PartyData {
        connection: ConnectionState::Connected,
        server_key: key(1),
        address: PartyAddress::new(Host::parse("night.example.org").unwrap(), 7800).unwrap(),
        user_id: ME,
        server_session_id: MY_SESSION,
        settings: Arc::new(v2::ServerSettings {
            revision: 3,
            name: name.to_owned(),
            ..v2::ServerSettings::default()
        }),
        owner_id: 1,
        everyone_role_id: EVERYONE,
        me: Arc::new(member(ME, "Mila")),
        roles: table(
            vec![role(
                EVERYONE,
                "everyone",
                0,
                Permissions::VIEW_CHANNEL
                    | Permissions::CONNECT
                    | Permissions::SPEAK
                    | Permissions::SEND_MESSAGES
                    | Permissions::ATTACH_FILES,
            )],
            |role| role.id,
        ),
        channels: table(
            vec![
                channel(LOBBY, ChannelKind::Voice, "Lobby"),
                channel(GENERAL, ChannelKind::Text, "general"),
            ],
            |channel| channel.id,
        ),
        members: table(vec![member(ME, "Mila"), member(JONAS, "Jonas")], |member| {
            member.user_id
        }),
        members_partial: false,
        member_count: 2,
        former: FormerNames::default(),
        voice_states: Table::default(),
        tracks: Table::default(),
        streams: Table::default(),
        shares: Table::default(),
        music: None,
        video: VideoData::default(),
        read_states: Table::default(),
        server_permissions: Permissions::VIEW_CHANNEL
            | Permissions::CONNECT
            | Permissions::SPEAK
            | Permissions::SEND_MESSAGES
            | Permissions::ATTACH_FILES,
        channel_permissions: Arc::new(BTreeMap::new()),
        video_limits: parties_perm::RoleLimits::EVERYONE_DEFAULT,
        voice: VoiceIntent::default(),
        speaking: Arc::default(),
        rtt: None,
        chats: BTreeMap::new(),
        transfers: BTreeMap::new(),
        pictures: Arc::default(),
        previews: Arc::default(),
        upload_pictures: BTreeMap::new(),
    }
}

pub fn record(id: u64, name: &str) -> PartyRecord {
    PartyRecord {
        id,
        name: name.to_owned(),
        address: format!("{}.example.org:7800", name.to_lowercase().replace(' ', "-")),
        icon: PartyIcon::Server,
        last_connected_ms: None,
        pinned_ms: None,
        last_channel: None,
        nickname: None,
    }
}

pub fn session(key: u32, party: u64, data: PartyData) -> SessionSource {
    SessionSource {
        key: SessionKey(key),
        party: Some(party),
        data,
    }
}

/// A client with an identity, the name "Mila", and these parties; a party
/// with data has a session.
pub fn sources(parties: Vec<(u64, &str, Option<PartyData>)>) -> Sources {
    let mut settings = Settings::default();
    settings.account.display_name = "Mila".to_owned();
    let mut sessions = Vec::new();
    let mut records = Vec::new();
    for (index, (id, name, data)) in parties.into_iter().enumerate() {
        records.push(record(id, name));
        if let Some(data) = data {
            sessions.push(session(u32::try_from(index).unwrap() + 1, id, data));
        }
    }
    Sources {
        client: ClientData {
            identity: Some(IdentityData {
                fingerprint: Some(key(9).fingerprint()),
                secret_missing: false,
                storage: KeyStorage::Device,
                keys: Vec::new(),
            }),
            parties: records,
            settings,
            picture: None,
        },
        sessions,
        // Without one the voice follows the party in front: a test that
        // has rooms in two parties says which has it.
        microphone: None,
        on_the_way: None,
        audio: super::source::AudioData::silent(),
        reach: BTreeMap::new(),
        kept: None,
        diagnostics: Arc::default(),
        camera_preview: parties_core::CameraPreviewState::Off,
        encoders: None,
    }
}

/// One connected party with the id 1, "Night Shift".
pub fn one_party() -> Sources {
    sources(vec![(1, "Night Shift", Some(party_data("Night Shift")))])
}

/// The data of the only session of `sources`, to change it.
pub fn data(sources: &mut Sources) -> &mut PartyData {
    &mut sources.sessions[0].data
}

/// The six words of a key somebody is asked about.
pub const KEY_WORDS: &str = "amber vessel orbit lunar candle river";

/// The engine waits for the user to accept the key with [`KEY_WORDS`].
pub fn trust_needed() -> Connected {
    Connected::TrustNeeded {
        words: KEY_WORDS.to_owned(),
        address: "night.example.org:7800".to_owned(),
        name: String::new(),
    }
}

/// The connect of the join dialog that was begun last ended.
pub fn join_ended(view: &mut ViewState, sources: &Sources, result: Connected) -> Vec<Effect> {
    let number = view.joining.last();
    settle(view, sources, Outcome::Join { number, result }, NOW)
}

/// What a press asks for when it asks a key: `ask`, with the id of the
/// request that is under way in `view` since.
pub fn asks(view: &ViewState, ask: KeyAsk) -> Vec<Effect> {
    let request = view.keys.request().expect("a key is being asked");
    vec![Effect::AskKey { request, ask }]
}

/// Something comes of the request that is under way.
pub fn came(view: &mut ViewState, sources: &Sources, came: KeyOutcome) {
    let request = view.keys.request().expect("a key is being asked");
    let more = settle(view, sources, Outcome::Key { request, came }, NOW);
    assert!(more.is_empty(), "{more:?}");
}
