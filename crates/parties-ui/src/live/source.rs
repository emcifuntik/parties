//! What the projection reads: the rows of the client database and the state
//! of each session, as plain values.
//!
//! The engine's [`SessionState`] cannot be made outside its crate, so a
//! [`PartyData`] is a copy of the parts the window shows. The copy is cheap:
//! every collection is a [`Table`] that shares its rows with the session.
//! A test builds a `PartyData` by hand.
//!
//! The same holds for the window of a chat ([`ChatData`]) and for a file on
//! its way ([`TransferData`]): the engine's own types cannot be made
//! outside its crate either. A chat is copied without its messages being
//! copied; the transfers of a session are a handful of small rows.
//!
//! Profile pictures are not part of a session's state: the engine hands
//! them out by hash, at once or later. The driver asks, and what it has is
//! [`Pictures`]: every session's data carries the same map, so that the
//! projection finds a picture without asking anybody. The pictures of the
//! images of messages travel the same way ([`Previews`]): the driver has
//! the engine fetch the file, makes a small copy of it off the window's
//! thread, and the projection finds the copy by the hash of the file. An
//! image the user attaches to the message being written has a copy too
//! ([`UploadPictures`]), made from the file on this device: nothing is
//! fetched for it.
//!
//! The statistics of a session's video are not part of its state either
//! ([`VideoData`]): the engine publishes them beside it, and the driver
//! reads them with the state. The pictures of a stream are no source at
//! all: a frame is not state, and has its own way to the screen
//! ([`super::video`]).

use core::time::Duration;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use parties_core::{
    AudioSettings, AudioState, CacheUsage, CameraPreviewState, Chat, ChatMessage, ConnectionState,
    DeviceState, EncoderSurvey, EngineState, FormerNames, MessageKey, Music, PictureHash,
    QueryState, Reach, SessionState, SessionSummary, Share, ShareKind as VideoKind, Table,
    Transfer, TransferKind, TransferStatus, UserAudio, VideoDiagnostics, VideoStream, VoiceIntent,
};
use parties_identity::{Fingerprint, PublicKey};
use parties_perm::{Permissions, RoleLimits};
use parties_proto::v2::{self, ChannelKind};
use parties_store::{
    KeyHome, Keystore, PartyAddress, PartyIcon as StoredIcon, Settings, Store, StoreError,
    Timestamp,
};

use super::diagnostics::DiagnosticsData;
use crate::model::{
    Avatar, KeyEntry, KeyKind, KeyStorage, MemberActions, Onboarding, PartyIcon, PartySettingsPage,
    Picture, RestoreIdentity,
};
use crate::msg;

/// The profile pictures the engine has handed out, by their hash.
pub type Pictures = Arc<BTreeMap<PictureHash, Picture>>;

/// The pictures of the images of messages, by the hash of their file: the
/// small copy the driver made of an image, or `None` for a file that
/// turned out to be no picture the window can show. A file that is not
/// here yet has no row.
pub type Previews = Arc<BTreeMap<PictureHash, Option<Picture>>>;

/// The preview pictures of the streams of a session's room, by track, as
/// the window draws them: what the engine fetched for the tiles the
/// window shows ([`wanted_stills`](super::route::wanted_stills)).
pub type Stills = Arc<BTreeMap<u32, Still>>;

/// The preview picture of a stream, as the window draws it.
#[derive(Clone, Debug, PartialEq)]
pub struct Still {
    /// The newest one the engine holds.
    pub picture: Picture,
    /// The one before it, if there was one: what the tile shows until the
    /// newest is decoded.
    pub before: Option<Picture>,
}

/// The small copies of the images attached to the message being written,
/// by session and by the number of their upload: the driver makes each
/// from the file on this device. An upload that is no picture the window
/// shows, or whose copy is not made yet, has no row; a copy leaves with its
/// upload.
pub type UploadPictures = Arc<BTreeMap<(SessionKey, u64), Picture>>;

/// The window of an open chat: the part of the engine's `Chat` the window
/// shows. Text in its rows is text of other members: shown, never
/// interpreted.
#[derive(Clone, Debug, PartialEq)]
pub struct ChatData {
    pub channel_id: u64,
    /// The messages in the order they were sent, the user's own that were
    /// not delivered last.
    pub messages: Table<MessageKey, ChatMessage>,
    /// The first page arrived.
    pub loaded: bool,
    /// A page is being fetched.
    pub loading: bool,
    /// The channel has messages before the first row.
    pub has_older: bool,
    /// The window does not reach the newest message of the channel.
    pub has_newer: bool,
    /// The members who are typing, the user excluded.
    pub typing: Arc<[u64]>,
    /// The uploads of the message being written, by the number of their
    /// transfer, in the order they were added.
    pub uploads: Vec<u64>,
}

impl ChatData {
    /// The parts of a chat the window shows.
    pub fn of(chat: &Chat) -> Self {
        Self {
            channel_id: chat.channel_id,
            messages: chat.messages.clone(),
            loaded: chat.loaded,
            loading: chat.loading.is_some(),
            has_older: chat.has_older,
            has_newer: chat.has_newer,
            typing: Arc::clone(&chat.typing),
            uploads: chat.uploads.iter().map(|id| id.get()).collect(),
        }
    }

    /// A chat whose first page arrived and held nothing.
    pub fn empty(channel_id: u64) -> Self {
        Self {
            channel_id,
            messages: Table::default(),
            loaded: true,
            loading: false,
            has_older: false,
            has_newer: false,
            typing: Arc::from([]),
            uploads: Vec::new(),
        }
    }

    /// The row with this key, as the window numbers it
    /// (`MessageKey::get`).
    pub fn message(&self, key: u64) -> Option<&ChatMessage> {
        // A key of the server is found at once; one this client made is
        // among the few rows at the end.
        match MessageKey::of_id(key) {
            Some(key) => self.messages.get(key).map(|row| &**row),
            None => self
                .newest_first()
                .take_while(|row| row.key.is_local())
                .find(|row| row.key.get() == key),
        }
    }

    /// The rows from the newest to the oldest.
    pub fn newest_first(&self) -> impl Iterator<Item = &ChatMessage> {
        self.messages
            .ids_in(..)
            .rev()
            .filter_map(|key| self.messages.get(key))
            .map(|row| &**row)
    }

    /// The id of the newest message of the server in the window.
    pub fn newest_id(&self) -> Option<u64> {
        self.newest_first().find_map(|row| row.key.server_id())
    }
}

/// An upload or a download of a session, as the window shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransferData {
    /// The number of the transfer in its session.
    pub id: u64,
    pub kind: TransferKind,
    /// The name of the file. Data, not a path.
    pub name: String,
    /// The length of the file in bytes; 0 while an upload has not been
    /// read.
    pub size: u64,
    pub transferred: u64,
    pub status: TransferStatus,
    /// What the party found the file to be (`type/subtype`), once it has
    /// all of an upload; empty until then, and for a download. A word of
    /// the party: it chooses the sign of the file and nothing else.
    pub media_type: String,
}

impl TransferData {
    /// The parts of a transfer the window shows.
    pub fn of(transfer: &Transfer) -> Self {
        Self {
            id: transfer.id.get(),
            kind: transfer.kind,
            name: transfer.name.clone(),
            size: transfer.size,
            transferred: transfer.transferred,
            status: transfer.status.clone(),
            media_type: transfer
                .attachment
                .as_ref()
                .map(|attachment| attachment.media_type.clone())
                .unwrap_or_default(),
        }
    }

    /// How far the transfer is, in percent.
    pub fn percent(&self) -> u8 {
        if self.size == 0 {
            return 0;
        }
        let done = u128::from(self.transferred.min(self.size)) * 100 / u128::from(self.size);
        u8::try_from(done).unwrap_or(100)
    }
}

/// The statistics of a session's video, as the engine last published them,
/// with what the driver remembers of them between two samples.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VideoData {
    /// Per share and per watched stream what its pipeline measured, and
    /// the counters of the session.
    pub diagnostics: Arc<VideoDiagnostics>,
    /// How often each watched stream froze in the last five minutes, by
    /// track id. The engine counts freezes from the start of a stream; the
    /// driver keeps when the count moved
    /// ([`FreezeWindow`](super::video::FreezeWindow)).
    pub recent_freezes: BTreeMap<u32, u32>,
    /// The preview pictures of the streams of the room, as far as the
    /// engine holds them.
    pub stills: Stills,
}

/// The id of a session in its engine, as a number: what
/// `parties_core::SessionId::get` gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionKey(pub u32);

/// Everything the projection reads besides the view state.
#[derive(Clone, Debug)]
pub struct Sources {
    /// The rows of the client database the window shows.
    pub client: ClientData,
    /// The sessions of the engine, in the order they were connected.
    pub sessions: Vec<SessionSource>,
    /// The session that has the microphone: the one in a voice room. The
    /// voice block, mute, deafen, "Leave", the hotkeys, the tray and the
    /// controls of a share act on it, whichever party is in front.
    pub microphone: Option<SessionKey>,
    /// The audio of the engine: one microphone and one pair of speakers,
    /// whatever the number of sessions.
    pub audio: AudioData,
    /// What the saved parties the engine is not connected to answered to
    /// the server query, by the id of their record: asked only while Home
    /// is on show. A party that was not asked, or of which nothing is
    /// known any more, has no row. The name in an answer is text of a
    /// server: shown, never interpreted.
    pub reach: BTreeMap<u64, Reach>,
    /// What the engine keeps of pictures on disk: how many files, how
    /// many bytes, and the limit. `None` for an engine that keeps none.
    pub kept: Option<CacheUsage>,
    /// What the driver sampled for the diagnostics: the newest sample and
    /// the values of the last minute. Empty while no diagnostics are on
    /// show: nothing is sampled then.
    pub diagnostics: Arc<DiagnosticsData>,
    /// Where the camera preview of the engine stands: off, opening its
    /// camera, running, or failed with the reason.
    pub camera_preview: CameraPreviewState,
    /// The encoder a share would get on this machine, for each codec that
    /// can be preferred. `None` until the engine has looked, which it is
    /// asked to once, when the window starts.
    pub encoders: Option<Arc<EncoderSurvey>>,
}

/// What the engine's server query knows of the saved parties, by the id
/// the window holds their record by.
pub fn reach_of(state: &QueryState) -> BTreeMap<u64, Reach> {
    state
        .parties
        .iter()
        .filter_map(|(party, reach)| Some((party_id(*party)?, reach.clone())))
        .collect()
}

/// The audio of the engine, as the window shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioData {
    /// What the user set on the Voice and audio page. The engine keeps it
    /// between runs.
    pub settings: AudioSettings,
    /// The microphones: what there is, what was chosen, what runs.
    pub input: DeviceState,
    /// The speakers and headphones.
    pub output: DeviceState,
    /// How the user hears single members, by session and user id. Only
    /// what differs from the default is held.
    pub users: BTreeMap<(SessionKey, u64), UserAudio>,
    /// How the user hears the sound of the stream a member shares, by
    /// session and user id of that member: apart from their voice. Only
    /// what differs from the default is held.
    pub streams: BTreeMap<(SessionKey, u64), UserAudio>,
    /// How the user hears the music a member shares, by session and user
    /// id of that member: apart from their voice. Only what differs from
    /// the default is held.
    pub music: BTreeMap<(SessionKey, u64), UserAudio>,
    /// The level of the microphone, between 0 (the bottom of the meter)
    /// and 1. It has its own path into the window; here it is what a whole
    /// projection carries so that it agrees with that path.
    pub level: f32,
    /// The microphone test is on: the user hears their own microphone.
    pub microphone_test: bool,
    /// The test sound plays right now.
    pub output_test: bool,
}

impl AudioData {
    /// No device, the settings of a new installation, silence.
    pub fn silent() -> Self {
        Self {
            settings: AudioSettings::default(),
            input: DeviceState::default(),
            output: DeviceState::default(),
            users: BTreeMap::new(),
            streams: BTreeMap::new(),
            music: BTreeMap::new(),
            level: 0.0,
            microphone_test: false,
            output_test: false,
        }
    }

    /// The parts of the engine's audio the window shows.
    pub fn of(state: &AudioState, level: f32) -> Self {
        Self {
            settings: state.settings,
            input: state.input.clone(),
            output: state.output.clone(),
            users: state
                .users
                .iter()
                .map(|((session, user), audio)| ((SessionKey(session.get()), *user), *audio))
                .collect(),
            streams: state
                .streams
                .iter()
                .map(|((session, user), audio)| ((SessionKey(session.get()), *user), *audio))
                .collect(),
            music: state
                .music
                .iter()
                .map(|((session, user), audio)| ((SessionKey(session.get()), *user), *audio))
                .collect(),
            level,
            microphone_test: state.microphone_test,
            output_test: state.output_test,
        }
    }

    /// The engine's audio with what the window set and the engine has
    /// not been told yet: the settings, the chosen devices, the microphone
    /// test and how single members are heard stay as `set` has them; what
    /// only the engine knows (the devices there are, the ones that run,
    /// what went wrong, whether the test sound plays) is the engine's.
    #[must_use]
    pub fn keeping_what_was_set(mut self, set: &Self) -> Self {
        self.settings = set.settings;
        self.microphone_test = set.microphone_test;
        for (state, set) in [
            (&mut self.input, &set.input),
            (&mut self.output, &set.output),
        ] {
            state.choice.clone_from(&set.choice);
            state.wanted_name.clone_from(&set.wanted_name);
        }
        self.users.clone_from(&set.users);
        self.streams.clone_from(&set.streams);
        self.music.clone_from(&set.music);
        self
    }

    /// How the user hears a member: what was set, or the default.
    pub fn user(&self, session: SessionKey, user: u64) -> UserAudio {
        self.users
            .get(&(session, user))
            .copied()
            .unwrap_or_default()
    }

    /// How the user hears the sound of the stream a member shares: what
    /// was set, or the default.
    pub fn stream(&self, session: SessionKey, user: u64) -> UserAudio {
        self.streams
            .get(&(session, user))
            .copied()
            .unwrap_or_default()
    }

    /// How the user hears the music a member shares: what was set, or
    /// the default.
    pub fn music(&self, session: SessionKey, user: u64) -> UserAudio {
        self.music
            .get(&(session, user))
            .copied()
            .unwrap_or_default()
    }
}

impl Sources {
    /// No identity, no party, no session.
    pub fn empty() -> Self {
        Self {
            client: ClientData::empty(),
            sessions: Vec::new(),
            microphone: None,
            audio: AudioData::silent(),
            reach: BTreeMap::new(),
            kept: None,
            diagnostics: Arc::default(),
            camera_preview: CameraPreviewState::Off,
            encoders: None,
        }
    }

    /// The session of a party, by the id of its record.
    pub fn session_of(&self, party: u64) -> Option<&SessionSource> {
        self.sessions
            .iter()
            .find(|session| session.party == Some(party))
    }

    /// The session that has the microphone, with the id of its party's
    /// record.
    pub fn microphone_session(&self) -> Option<(u64, &SessionSource)> {
        let key = self.microphone?;
        let session = self.sessions.iter().find(|session| session.key == key)?;
        Some((session.party?, session))
    }

    /// The record of a party.
    pub fn party(&self, party: u64) -> Option<&PartyRecord> {
        self.client.parties.iter().find(|record| record.id == party)
    }

    /// The picture a party chose for itself. Known through a session: a
    /// party the client is not signed in to is drawn with its icon, since
    /// nothing of a party is read from disk without its key
    /// (`parties_core::cache`).
    pub fn party_picture(&self, party: u64) -> Option<Picture> {
        self.session_of(party)?.data.party_picture()
    }

    /// The name the window shows for a party: what its server calls itself
    /// while connected, else the name on record.
    pub fn party_name(&self, party: u64) -> String {
        if let Some(session) = self.session_of(party)
            && !session.data.settings.name.is_empty()
        {
            return session.data.settings.name.clone();
        }
        self.party(party)
            .map(|record| record.name.clone())
            .unwrap_or_default()
    }
}

/// One session of the engine.
#[derive(Clone, Debug)]
pub struct SessionSource {
    pub key: SessionKey,
    /// The record of the party in the client database, as the window's
    /// `PartyId` holds it.
    pub party: Option<u64>,
    pub data: PartyData,
}

impl SessionSource {
    /// The session `summary` names, as it was read, with the copies of
    /// the images attached in it (`uploads` holds those of every session).
    pub fn of(
        summary: &SessionSummary,
        read: SessionRead,
        pictures: (&Pictures, &Previews),
        uploads: &UploadPictures,
    ) -> Self {
        let key = SessionKey(summary.id.get());
        let mut data = PartyData::of(&read.state, read.rtt, read.video, pictures);
        data.upload_pictures = uploads
            .range((key, u64::MIN)..=(key, u64::MAX))
            .map(|((_, upload), picture)| (*upload, picture.clone()))
            .collect();
        Self {
            key,
            party: read.state.party.or(summary.party).and_then(party_id),
            data,
        }
    }
}

/// The id of a party's record as the window holds it. The database counts
/// from 1; an id that is not positive is no id.
pub fn party_id(id: parties_store::PartyId) -> Option<u64> {
    u64::try_from(id.get()).ok().filter(|id| *id != 0)
}

/// What the driver reads of one session in one go: its state, and what the
/// engine publishes beside it.
#[derive(Clone, Debug)]
pub struct SessionRead {
    pub state: Arc<SessionState>,
    /// The round-trip time of the connection.
    pub rtt: Option<Duration>,
    /// The statistics of its video.
    pub video: VideoData,
}

/// The sessions of `engine` that `read` can give.
pub fn sessions_of(
    engine: &EngineState,
    pictures: (&Pictures, &Previews),
    uploads: &UploadPictures,
    mut read: impl FnMut(&SessionSummary) -> Option<SessionRead>,
) -> Vec<SessionSource> {
    engine
        .sessions
        .iter()
        .filter_map(|summary| {
            Some(SessionSource::of(
                summary,
                read(summary)?,
                pictures,
                uploads,
            ))
        })
        .collect()
}

/// The state of one server, as its session mirrors it. Text in the rows is
/// text of the server: shown, never interpreted.
#[derive(Clone, Debug)]
pub struct PartyData {
    pub connection: ConnectionState,
    pub server_key: PublicKey,
    pub address: PartyAddress,
    pub user_id: u64,
    /// The id the server gave this connection among the member's sessions.
    pub server_session_id: u64,
    pub settings: Arc<v2::ServerSettings>,
    pub owner_id: u64,
    pub everyone_role_id: u64,
    pub me: Arc<v2::Member>,
    pub roles: Table<u64, v2::Role>,
    pub channels: Table<u64, v2::Channel>,
    pub members: Table<u64, v2::Member>,
    pub members_partial: bool,
    pub member_count: u32,
    pub former: FormerNames,
    pub voice_states: Table<u64, v2::VoiceState>,
    pub tracks: Table<u32, v2::Track>,
    /// The video streams of the voice room the user is in, by track id:
    /// who shares what, what its publisher announced, whether the user
    /// watches it. The user's own shares are among them.
    pub streams: Table<u32, VideoStream>,
    /// What the user shares, by kind: at most a screen and a camera.
    pub shares: Table<VideoKind, Share>,
    /// The music the user shares into the room, from the moment it was
    /// asked for.
    pub music: Option<Arc<Music>>,
    /// The statistics of the session's video.
    pub video: VideoData,
    pub read_states: Table<u64, v2::ReadState>,
    pub server_permissions: Permissions,
    pub channel_permissions: Arc<BTreeMap<u64, Permissions>>,
    /// The limits of the user's roles on video where the user shares: in
    /// the channel of the user's room, under its caps, and server-wide out
    /// of a room.
    pub video_limits: RoleLimits,
    pub voice: VoiceIntent,
    /// The sessions of the user's voice room that are speaking right now,
    /// by the id the server gave each connection.
    pub speaking: Arc<BTreeSet<u64>>,
    /// The round-trip time of the connection, as the transport estimates
    /// it; `None` while the session is not connected.
    pub rtt: Option<Duration>,
    /// The chats that are open, by channel id.
    pub chats: BTreeMap<u64, ChatData>,
    /// The uploads and downloads of the session, by their number.
    pub transfers: BTreeMap<u64, TransferData>,
    /// The profile pictures the engine has handed out: the same map for
    /// every session.
    pub pictures: Pictures,
    /// The pictures of the images of messages the driver has made: the
    /// same map for every session.
    pub previews: Previews,
    /// The copies of the images attached to the message being written in
    /// this session, by the number of their upload.
    pub upload_pictures: BTreeMap<u64, Picture>,
}

impl PartyData {
    /// The parts of a session's state the window shows, with the
    /// round-trip time of its voice diagnostics, the statistics of its
    /// video and the pictures the engine has handed out.
    pub fn of(
        state: &SessionState,
        rtt: Option<Duration>,
        video: VideoData,
        (pictures, previews): (&Pictures, &Previews),
    ) -> Self {
        Self {
            connection: state.connection.clone(),
            server_key: state.server_key,
            address: state.address.clone(),
            user_id: state.user_id,
            server_session_id: state.server_session_id,
            settings: Arc::clone(&state.settings),
            owner_id: state.owner_id,
            everyone_role_id: state.everyone_role_id,
            me: Arc::clone(&state.me),
            roles: state.roles.clone(),
            channels: state.channels.clone(),
            members: state.members.clone(),
            members_partial: state.members_partial,
            member_count: state.member_count,
            former: state.former.clone(),
            voice_states: state.voice_states.clone(),
            tracks: state.tracks.clone(),
            streams: state.streams.clone(),
            shares: state.shares.clone(),
            music: state.music.clone(),
            video,
            read_states: state.read_states.clone(),
            server_permissions: state.server_permissions,
            channel_permissions: Arc::clone(&state.channel_permissions),
            video_limits: state
                .voice_states
                .get(state.server_session_id)
                .map(|own| own.channel_id)
                .filter(|room| *room != 0)
                .map_or(state.limits, |room| state.limits_in(room)),
            voice: state.voice.clone(),
            speaking: Arc::clone(&state.speaking),
            rtt,
            chats: state
                .chats
                .values()
                .map(|chat| (chat.channel_id, ChatData::of(chat)))
                .collect(),
            transfers: state
                .transfers
                .values()
                .map(|transfer| (transfer.id.get(), TransferData::of(transfer)))
                .collect(),
            pictures: Arc::clone(pictures),
            previews: Arc::clone(previews),
            upload_pictures: BTreeMap::new(),
        }
    }

    /// The picture of a member, when the engine has handed it out.
    pub fn picture_of(&self, user_id: u64) -> Option<Picture> {
        let member = self.member(user_id)?;
        let hash = PictureHash::from_slice(&member.picture_sha512)?;
        self.pictures.get(&hash).cloned()
    }

    /// The picture the party chose for itself, when it has one and the
    /// engine has handed it out.
    pub fn party_picture(&self) -> Option<Picture> {
        let hash = PictureHash::from_slice(&self.settings.picture_sha512)?;
        self.pictures.get(&hash).cloned()
    }

    /// How a member is drawn: their picture, or the first letter of
    /// `name`.
    pub fn avatar(&self, user_id: u64, name: &str) -> Avatar {
        Avatar::monogram(name).with_picture(self.picture_of(user_id))
    }

    /// The user's effective permissions in a channel as the server sent
    /// them; `None` for a channel it has sent none for yet.
    pub fn sent_permissions(&self, channel_id: u64) -> Option<Permissions> {
        self.channel_permissions.get(&channel_id).copied()
    }

    /// A member of the directory, the user's own record included.
    pub fn member(&self, user_id: u64) -> Option<&v2::Member> {
        match self.members.get(user_id) {
            Some(member) => Some(member),
            None if user_id == self.user_id => Some(&self.me),
            None => None,
        }
    }

    /// The user's own record: the row of the directory when it has one (it
    /// is the one events keep current), else the record of the snapshot.
    pub fn own(&self) -> &v2::Member {
        self.members
            .get(self.user_id)
            .map_or(&*self.me, |member| &**member)
    }

    /// The name a member goes by in this party.
    pub fn name_of(member: &v2::Member) -> &str {
        SessionState::member_name(member)
    }

    /// The name to show for an id: the one a member has now, or the last one
    /// of somebody who is gone. Empty when neither is known.
    pub fn member_name(&self, user_id: u64) -> &str {
        self.member(user_id)
            .map(Self::name_of)
            .or_else(|| self.former.get(user_id))
            .unwrap_or("")
    }

    /// The channels of one kind in the order a list shows them: by
    /// position, then by id.
    pub fn channels_of(&self, kind: ChannelKind) -> Vec<&v2::Channel> {
        let mut channels: Vec<&v2::Channel> = self
            .channels
            .values()
            .filter(|channel| channel.kind == kind as i32)
            .map(|channel| &**channel)
            .collect();
        channels.sort_by_key(|channel| (channel.position, channel.id));
        channels
    }

    /// A channel of one kind, by id.
    pub fn channel(&self, id: u64, kind: ChannelKind) -> Option<&v2::Channel> {
        self.channels
            .get(id)
            .filter(|channel| channel.kind == kind as i32)
            .map(|channel| &**channel)
    }

    /// Whether a member speaks right now: any of their connections in the
    /// user's voice room does.
    pub fn is_speaking(&self, user_id: u64) -> bool {
        !self.speaking.is_empty()
            && self
                .voice_states
                .values()
                .any(|state| state.user_id == user_id && self.speaking.contains(&state.session_id))
    }

    /// The round-trip time in whole milliseconds.
    pub fn latency_ms(&self) -> Option<u32> {
        self.rtt
            .map(|rtt| u32::try_from(rtt.as_millis()).unwrap_or(u32::MAX))
    }

    /// The voice channel this connection is in, as the server says.
    pub fn own_room(&self) -> Option<u64> {
        self.voice_states
            .get(self.server_session_id)
            .map(|state| state.channel_id)
            .filter(|channel| *channel != 0)
    }

    /// The video streams of the user's room in the order the window lists
    /// them: by who shares, a screen before a camera, then by track. The
    /// order depends on the rows and not on when they arrived.
    pub fn room_streams(&self) -> Vec<&VideoStream> {
        let mut streams: Vec<&VideoStream> = self.streams.values().map(|row| &**row).collect();
        streams.sort_by_key(|stream| (stream.user_id, stream.kind, stream.track_id));
        streams
    }

    /// The stream of a member that the window names: by who shares it and
    /// what it is, their screen or their camera. A second connection of
    /// the member that shares the same kind is the same stream to the
    /// window: the first by track.
    pub fn stream(&self, user_id: u64, kind: VideoKind) -> Option<&VideoStream> {
        self.room_streams()
            .into_iter()
            .find(|stream| stream.user_id == user_id && stream.kind == kind)
    }

    /// Whether the session is connected and in a voice room: the only
    /// place where something is shared or watched.
    pub fn in_room(&self) -> bool {
        self.connection.is_connected() && self.own_room().is_some()
    }

    /// Whether the user has a permission server-wide, as the server
    /// computed it.
    pub fn may(&self, permission: Permissions) -> bool {
        self.server_permissions.contains(permission)
            || self.server_permissions.contains(Permissions::ADMINISTRATOR)
            || (self.owner_id != 0 && self.owner_id == self.user_id)
    }

    /// Whether the user is the owner of the party.
    pub fn owned(&self) -> bool {
        self.owner_id != 0 && self.owner_id == self.user_id
    }

    /// The rank of a member among those who are not the owner: the highest
    /// position among their roles, 0 with only `everyone`.
    fn rank(&self, member: Option<&v2::Member>) -> u32 {
        member
            .and_then(|member| self.top_role(member))
            .map_or(0, |role| role.position)
    }

    /// Whether the user outranks `member` (rules H1, H5 and H7 of the
    /// permissions): nobody outranks the owner or themselves, the owner
    /// outranks everybody else, and anybody else needs a strictly higher
    /// rank. Administrators are bound by it too.
    pub fn outranks(&self, member: &v2::Member) -> bool {
        if member.user_id == self.owner_id || member.user_id == self.user_id {
            return false;
        }
        self.owned() || self.rank(self.member(self.user_id)) > self.rank(Some(member))
    }

    /// What the user may do to `member`, as far as the session can tell:
    /// to themselves, change their own nickname; to anybody they outrank,
    /// what their permissions allow. The party checks again.
    pub fn actions_on(&self, member: &v2::Member) -> MemberActions {
        if member.user_id == self.user_id {
            return MemberActions {
                nickname: self.may(Permissions::CHANGE_NICKNAME),
                ..MemberActions::default()
            };
        }
        let below = self.outranks(member);
        MemberActions {
            roles: below && self.may(Permissions::MANAGE_ROLES),
            nickname: below && self.may(Permissions::MANAGE_NICKNAMES),
            mute: below && self.may(Permissions::MUTE_MEMBERS),
            kick: below && self.may(Permissions::KICK_MEMBERS),
            ban: below && self.may(Permissions::BAN_MEMBERS),
        }
    }

    /// The pages of the party settings the user may open: each needs the
    /// permission its changes need, or its list does.
    pub fn settings_pages(&self) -> Vec<PartySettingsPage> {
        let needs = |page: PartySettingsPage| match page {
            PartySettingsPage::Overview => Permissions::MANAGE_SERVER,
            PartySettingsPage::Channels => {
                Permissions::MANAGE_CHANNELS.union(Permissions::MANAGE_ROLES)
            }
            PartySettingsPage::Roles => Permissions::MANAGE_ROLES,
            PartySettingsPage::Members => Permissions::MANAGE_ROLES
                .union(Permissions::MANAGE_NICKNAMES)
                .union(Permissions::MUTE_MEMBERS)
                .union(Permissions::KICK_MEMBERS)
                .union(Permissions::BAN_MEMBERS),
            PartySettingsPage::JoinCodes => {
                Permissions::CREATE_JOIN_CODES.union(Permissions::MANAGE_JOIN_CODES)
            }
            PartySettingsPage::Bans => Permissions::BAN_MEMBERS,
            PartySettingsPage::AuditLog => Permissions::VIEW_AUDIT_LOG,
        };
        PartySettingsPage::ALL
            .into_iter()
            .filter(|page| needs(*page).iter().any(|permission| self.may(permission)))
            .collect()
    }

    /// The roles in the order the role list shows them: highest position
    /// first, `everyone` last.
    pub fn roles_by_rank(&self) -> Vec<&v2::Role> {
        let mut roles: Vec<&v2::Role> = self.roles.values().map(|role| &**role).collect();
        roles.sort_by_key(|role| {
            (
                role.id == self.everyone_role_id,
                core::cmp::Reverse(role.position),
                role.id,
            )
        });
        roles
    }

    /// The highest role a member holds besides `everyone`.
    pub fn top_role(&self, member: &v2::Member) -> Option<&v2::Role> {
        member
            .role_ids
            .iter()
            .filter(|id| **id != self.everyone_role_id)
            .filter_map(|id| self.roles.get(*id))
            .map(|role| &**role)
            .max_by_key(|role| (role.position, core::cmp::Reverse(role.id)))
    }
}

/// The rows of the client database the window shows.
#[derive(Clone, Debug, PartialEq)]
pub struct ClientData {
    /// The identity; `None` before the first run is over.
    pub identity: Option<IdentityData>,
    /// The parties, in the order of the list.
    pub parties: Vec<PartyRecord>,
    /// Every setting the database keeps.
    pub settings: Settings,
    /// The user's own profile picture, as the database keeps it.
    pub picture: Option<OwnPicture>,
}

/// The user's own profile picture.
#[derive(Clone, Debug, PartialEq)]
pub struct OwnPicture {
    pub picture: Picture,
    /// "JPEG, 41 KB": what the Profile page says about the file.
    pub detail: String,
}

impl ClientData {
    /// A database with nothing in it.
    pub fn empty() -> Self {
        Self {
            identity: None,
            parties: Vec::new(),
            settings: Settings::default(),
            picture: None,
        }
    }

    /// Reads the rows, and whether `keystore` has the key of the identity.
    ///
    /// # Errors
    ///
    /// A [`StoreError`] when a row cannot be read.
    pub fn load(store: &Store, keystore: &dyn Keystore) -> Result<Self, StoreError> {
        let identity = store.identity()?.map(|identity| IdentityData {
            fingerprint: identity.primary.fingerprint(),
            // Whatever keeps the key brings it back: its phrase, its
            // passkey, its hardware key.
            secret_missing: matches!(
                store.secret(keystore, identity.primary.id),
                Err(StoreError::SecretMissing | StoreError::KeyLocked)
            ),
            storage: match identity.primary.home {
                KeyHome::Device => KeyStorage::Device,
                KeyHome::Passkey => KeyStorage::Passkey,
                KeyHome::HardwareKey => KeyStorage::HardwareKey,
            },
            keys: identity
                .keys()
                .filter_map(|key| {
                    let kind = match key.home {
                        // The key of this device is the identity card, not
                        // a row of the list.
                        KeyHome::Device => return None,
                        KeyHome::Passkey => KeyKind::Passkey,
                        KeyHome::HardwareKey => KeyKind::HardwareKey,
                    };
                    Some(StoredKey {
                        id: u32::try_from(key.id.get()).ok()?,
                        kind,
                        label: key.label.clone(),
                        added_at_ms: key.added_at.unix_millis(),
                        last_used_at_ms: key.last_used_at.map(Timestamp::unix_millis),
                    })
                })
                .collect(),
        });
        let parties = store
            .parties()?
            .into_iter()
            .filter_map(|party| {
                Some(PartyRecord {
                    id: party_id(party.id)?,
                    name: party.name,
                    address: party.address.to_string(),
                    icon: match party.icon {
                        StoredIcon::Server => PartyIcon::Server,
                        StoredIcon::Moon => PartyIcon::Moon,
                        StoredIcon::Film => PartyIcon::Film,
                        StoredIcon::Shield => PartyIcon::Shield,
                    },
                    last_connected_ms: party.last_connected_at.map(Timestamp::unix_millis),
                    pinned_ms: party.pin.as_ref().map(|pin| pin.pinned_at.unix_millis()),
                    last_channel: party.last_channel,
                    nickname: party.nickname,
                })
            })
            .collect();
        // A picture that cannot be read is no picture: the rest of the
        // window does not wait for it.
        let picture = store.profile_picture().ok().flatten().map(|stored| {
            let format = match stored.info.picture_type {
                parties_store::PictureType::Jpeg => "JPEG",
                parties_store::PictureType::Png => "PNG",
            };
            OwnPicture {
                detail: format!(
                    "{format}, {}",
                    super::text::size(u64::try_from(stored.info.len).unwrap_or(u64::MAX))
                ),
                picture: Picture::from_bytes(stored.bytes),
            }
        });
        Ok(Self {
            identity,
            parties,
            settings: store.settings()?,
            picture,
        })
    }
}

/// The identity, as the window shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdentityData {
    /// The fingerprint of the key the client signs in with; `None` for a
    /// key whose fingerprint this version cannot compute (a credential
    /// that signs inside its hardware key).
    pub fingerprint: Option<Fingerprint>,
    /// The key is not at hand: the keystore has no entry for a key that
    /// lives on this device or in a passkey, or the hardware key was not
    /// asked in this run of the client.
    pub secret_missing: bool,
    pub storage: KeyStorage,
    /// The passkeys and hardware keys of the identity.
    pub keys: Vec<StoredKey>,
}

/// One passkey or hardware key of the identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredKey {
    pub id: u32,
    pub kind: KeyKind,
    pub label: String,
    pub added_at_ms: i64,
    pub last_used_at_ms: Option<i64>,
}

impl IdentityData {
    /// The step the window opens with when the key is not at hand: what
    /// keeps the key brings it back.
    pub fn locked_step(&self) -> Option<Onboarding> {
        if !self.secret_missing {
            return None;
        }
        let fingerprint = self
            .fingerprint
            .as_ref()
            .map(super::text::short_fingerprint)
            .unwrap_or_default();
        Some(Onboarding::Restore(match self.storage {
            KeyStorage::Device => RestoreIdentity::missing(fingerprint),
            KeyStorage::Passkey => RestoreIdentity::locked(fingerprint, KeyKind::Passkey),
            KeyStorage::HardwareKey => RestoreIdentity::locked(fingerprint, KeyKind::HardwareKey),
        }))
    }
}

impl StoredKey {
    /// The row of the Keys page for this key.
    pub fn entry(&self, now_ms: i64) -> KeyEntry {
        let added = super::text::date(self.added_at_ms);
        let detail = match self.last_used_at_ms {
            Some(used) => msg::key_added_used(&added, &super::text::ago(now_ms, used)),
            None => msg::key_added(&added),
        };
        KeyEntry {
            id: self.id,
            kind: self.kind,
            name: self.label.clone(),
            detail,
        }
    }
}

/// One party of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartyRecord {
    /// The id of the record: the window's `PartyId`.
    pub id: u64,
    pub name: String,
    /// Host and port, as the party was added.
    pub address: String,
    pub icon: PartyIcon,
    pub last_connected_ms: Option<i64>,
    /// When the key the client trusts for the party was pinned, if one
    /// is.
    pub pinned_ms: Option<i64>,
    /// The text channel that was open there last.
    pub last_channel: Option<u64>,
    /// The name the user goes by there, when they set one.
    pub nickname: Option<String>,
}
