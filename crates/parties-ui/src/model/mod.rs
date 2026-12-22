//! What the main window shows, as plain data.
//!
//! Nothing here depends on the toolkit. The client core will produce these
//! values; until it exists, [`crate::fixtures`] does. The views read them
//! through [`crate::view_model::ShellModel`].

mod account;
mod camera;
mod chat;
mod cover;
mod diagnostics;
pub mod emoji;
mod home;
mod hotkeys;
mod inset;
mod key_dialog;
mod layer;
mod list;
mod music;
mod notice;
mod onboarding;
mod party_admin;
pub mod permission_copy;
mod picker;
mod picture;
mod picture_crop;
mod pop_out;
mod profile_card;
mod prompt;
mod settings;
mod share;

pub use self::{
    account::{KeyEntry, KeyKind, Keys, PartyName, Profile},
    camera::{CameraChoice, CameraMenu},
    chat::{
        Attachment, Chat, ChatDrawer, ChatItem, ChatSearch, Delivery, FileKind, MentionPicker,
        MentionQuery, MentionRow, MentionTarget, Message, MessageSummary, Reaction, ReplyDraft,
        ReplyReference, SystemLine, SystemPart, Transfer, Upload, mention_order, name_matches,
    },
    cover::{PicturePart, cover},
    diagnostics::{
        Diagnostics, FreezeKind, FreezeLine, GRAPH_FULL, GRAPH_SAMPLES, Graph, Health, Overlay,
        Reading, ReadingGroup, ShareCard, SpeakerRow, StreamCard, StreamLine, UNKNOWN,
    },
    emoji::{EmojiChoice, EmojiGroup, EmojiPicker, EmojiTarget},
    home::{
        Home, IdentityCard, JoinDialog, JoinHolds, JoinServer, KeyStorage, PartyCard, PartyLink,
        RoomPreview, TrustDialog, TrustKind,
    },
    hotkeys::{HotkeyAction, HotkeyClash, Hotkeys, KeyChord, KeyName, Shortcut},
    inset::{CameraInset, Corner, InsetFrame, InsetMargins},
    key_dialog::{
        HardwareKeyName, KEY_INTERFACE_NEEDED, KeyDialog, KeyFault, KeyLinkState, KeyPin,
        KeyProblem, KeyTask, KeyWait, PartyLinkLine,
    },
    layer::{Dialog, Layer, Popup, WayOut, shown_once},
    list::{ListField, ListOption, OpenList},
    music::{MusicChoice, MusicHeard, MusicMenu},
    notice::{MAX_TOASTS, Reconnecting, Toast, ToastKind},
    onboarding::{
        BackupPhrase, CheckedPhrase, CreateIdentity, KeyHome, Onboarding, PHRASE_WORDS,
        RestoreIdentity, RestoreMethod,
    },
    party_admin::{
        Access, AdminChannel, AuditActor, AuditCategory, AuditEntry, AuditFilter, AuditLog,
        AuditPart, Ban, ChannelOverride, ChannelSettings, CodeEnds, CodeFilter, CodeStatus,
        EffectiveCheck, JoinCodeRow, JoinCodes, JoinPolicy, MemberActions, MemberFilter, MemberKey,
        MemberRow, NewJoinCode, OverrideState, PartyAdmin, PartyMembers, PartySettingsPage,
        PartyStats, Role, RoleColor, RoleHolder, RoleId, RoleKind, Roles,
    },
    picker::{PickMark, PickPurpose, PickRow, Picker},
    picture::{Avatar, Picture},
    picture_crop::{CropRegion, PictureCrop},
    pop_out::{Edge, PopOutPlace, Proportions},
    profile_card::ProfileCard,
    prompt::{
        Confirm, ConfirmAction, CreateChannel, JoinQr, Nickname, NicknameOf, Prompt, RenameChannel,
    },
    settings::{
        AppSettings, AppSwitch, CodecChoice, InputMode, SettingsGroup, SettingsPage,
        StorageSettings, UpdateChannel, UpdateState, Updates, VideoSettings, VoiceSettings,
    },
    share::{ShareKind, SharePicker, ShareSource},
};
use parties_l10n::Language;

use crate::msg;
use crate::theme::LightId;

macro_rules! id_type {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(pub u64);
    };
}

id_type!(
    /// A party (the protocol calls it a server).
    PartyId
);
id_type!(
    /// A text channel of the party in view.
    ChannelId
);
id_type!(
    /// A voice room of the party in view.
    RoomId
);
id_type!(
    /// A member of the party in view.
    UserId
);
id_type!(
    /// A chat message.
    MessageId
);

/// Everything the main window shows.
#[derive(Clone, Debug, PartialEq)]
pub struct ShellState {
    pub light: LightId,
    /// Whether glass blurs what is behind it. Without the blur the panels
    /// are only translucent and the floating menus are opaque.
    pub backdrop_blur: bool,
    /// Whether the images of a chat are fetched and shown by themselves
    /// ("Show images in chat" on the Appearance page). Off, an image is a
    /// file card until the user asks to see it.
    pub show_chat_images: bool,
    /// Whether the interface moves less ("Reduce motion" on the Appearance
    /// page): what would slide or grow fades or is there at once. The
    /// window reduces its motion without this while the system asks for it.
    pub reduce_motion: bool,
    /// The language of every text of the window, those in this state too
    /// ([`l10n`](crate::l10n)).
    pub language: Language,
    pub switcher: Switcher,
    /// The first run, while the user has no identity. It takes the place
    /// of every view, and the title bar has no switcher.
    pub onboarding: Option<Onboarding>,
    /// The Home view.
    pub home: Home,
    /// The "Join a party" dialog, while it is open over the window.
    pub join: Option<JoinDialog>,
    /// The check of a party's key, while its dialog is open. It follows the
    /// join dialog; the two are never open together.
    pub trust: Option<TrustDialog>,
    /// The page Settings is on.
    pub settings_page: SettingsPage,
    /// What the Profile page edits.
    pub profile: Profile,
    /// What the Keys page edits.
    pub keys: Keys,
    /// What the Voice and audio page edits.
    pub voice: VoiceSettings,
    /// What the Video and sharing page edits.
    pub video: VideoSettings,
    /// What the Hotkeys page edits.
    pub hotkeys: Hotkeys,
    /// What the App and notifications page edits.
    pub app: AppSettings,
    /// What the Storage page shows and edits.
    pub storage: StorageSettings,
    pub party: PartyHeader,
    /// The page of the party's settings that is open in place of its
    /// channels and chat, if any.
    pub party_settings: Option<PartySettingsPage>,
    /// What the party's settings show and edit.
    pub party_admin: PartyAdmin,
    pub voice_rooms: Vec<VoiceRoom>,
    pub text_channels: Vec<TextChannel>,
    pub selected_channel: ChannelId,
    /// What the middle panel of a party shows.
    pub center: CenterView,
    /// The stream the user watches, if any. The voice room shows it in
    /// place of its tiles.
    pub stream_view: Option<StreamView>,
    pub chat: Chat,
    /// The text in the composer.
    pub draft: String,
    /// The mention the composer is writing, and who it finds. Apart from
    /// the chat: it changes with every key, and the messages do not.
    pub mention: Option<MentionPicker>,
    pub members: MemberList,
    /// The text in the member search field.
    pub member_search: String,
    pub members_panel_open: bool,
    pub me: SelfState,
    /// The menu open above the voice block, if any. One at most.
    pub open_menu: Option<VoiceBlockMenu>,
    /// The menu of the party is open under its header. Never together
    /// with a menu of the voice block.
    pub party_menu_open: bool,
    /// The small dialog over the window, if one is open.
    pub prompt: Option<Prompt>,
    /// A dialog about a key, while it is open.
    pub key_dialog: Option<KeyDialog>,
    /// The "Share your screen" dialog, while it is open.
    pub share: Option<SharePicker>,
    /// The camera menu, while it is open: which camera to turn on.
    pub camera_menu: Option<CameraMenu>,
    /// The music menu, while it is open: what to share as music.
    pub music_menu: Option<MusicMenu>,
    /// How the user hears the music each member shares into the room the
    /// user is in: one row for each of the others who shares music now.
    pub music_heard: Vec<MusicHeard>,
    /// The channel whose menu is open in the channel list. Never together
    /// with another menu.
    pub channel_menu: Option<AdminChannel>,
    /// The party card of Home whose menu is open. Never together with
    /// another menu.
    pub home_menu: Option<PartyId>,
    /// The text of the field that renames the user in this party, while
    /// their own name is being edited in the channel list.
    pub renaming: Option<String>,
    /// The card of a member, open next to their row of the members panel.
    /// Never together with a menu.
    pub profile_card: Option<ProfileCard>,
    /// The client is trying to get back to a party it lost.
    pub reconnecting: Option<Reconnecting>,
    /// Short notices of what just happened, oldest first.
    pub toasts: Vec<Toast>,
    /// The "Adjust your picture" dialog, while it is open.
    pub crop: Option<PictureCrop>,
    /// The list that is open under its field, if any. Never together with
    /// a menu.
    pub open_list: Option<OpenList>,
    /// The diagnostics that are on show: the card of the watched stream,
    /// the card of a share of the user, the overlay. Each is there only
    /// while it is shown.
    pub diagnostics: Diagnostics,
    /// The emoji the user picked last, newest first, at most
    /// [`EmojiPicker::MAX_RECENT`]: the first page of the emoji picker.
    pub recent_emoji: Vec<String>,
    /// The emoji picker while it is open: what it is open for, its page
    /// and what is searched for. The picker is the window's and no core
    /// knows of it: a core leaves this `None`, the window does not read it
    /// from a state it is given, and a snapshot
    /// ([`ShellModel::snapshot`](crate::view_model::ShellModel::snapshot))
    /// says what is open, so that whoever reads the state of the window
    /// sees every layer that lies over it.
    pub emoji_picker: Option<EmojiPicker>,
}

// --- Title bar ---

/// The view the window is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Home,
    Settings,
    Party(PartyId),
}

/// The switcher in the title bar: Home, Settings, then the parties.
#[derive(Clone, Debug, PartialEq)]
pub struct Switcher {
    pub view: View,
    pub parties: Vec<PartyTab>,
    /// The party the client is connected to. It stays lit on every view.
    pub connected: Option<PartyId>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PartyTab {
    pub id: PartyId,
    pub name: String,
    pub icon: PartyIcon,
    /// The picture the party chose for itself; `None` draws `icon`.
    pub picture: Option<Picture>,
    /// False while the party cannot be reached; its tile is dimmed.
    pub reachable: bool,
}

/// The built-in pictures a party can use as its tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartyIcon {
    Moon,
    Film,
    Shield,
    Server,
}

// --- Left panel ---

#[derive(Clone, Debug, PartialEq)]
pub struct PartyHeader {
    pub name: String,
    pub icon: PartyIcon,
    /// The picture the party chose for itself; `None` draws `icon`.
    pub picture: Option<Picture>,
    /// The party only admits members with a join code.
    pub locked: bool,
    /// The user owns the party. An owner cannot leave it.
    pub owned: bool,
    /// What the user may see and do in its settings.
    pub access: Access,
    pub online: u32,
    pub capacity: u32,
}

/// What the middle panel of a party shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CenterView {
    /// The chat of the selected text channel.
    #[default]
    Chat,
    /// The voice room the user is in.
    Room,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VoiceRoom {
    pub id: RoomId,
    pub name: String,
    /// One line about the room, shown in its header.
    pub topic: String,
    pub members: Vec<RoomMember>,
    /// What is being shared into the room.
    pub streams: Vec<RoomStream>,
}

/// The stream the user watches, and how.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamView {
    /// Who shares it: the stream is a [`RoomStream`] of the user's room.
    pub owner: UserId,
    /// What it is: the screen or the camera of its owner, who may share
    /// both.
    pub source: StreamSource,
    /// How loud its sound plays, in percent: 0 to
    /// [`StreamView::VOLUME_MAX`], 100 as it was sent.
    pub volume: i32,
    /// Whether the stream has sound the user can hear: a screen or a
    /// window somebody else shares with its sound. Without it the volume
    /// and the mute have nothing to act on.
    pub has_sound: bool,
    /// The user muted the sound of this stream for themselves.
    pub muted: bool,
    /// The diagnostics card is open.
    pub diagnostics_open: bool,
    /// The stream fills the whole screen: the window draws nothing but the
    /// stream, and the shell has made it as large as its monitor.
    pub fullscreen: bool,
    /// Why the stream has no picture right now, ready to show in its
    /// place: "This device cannot decode H.265 right now. The stream will
    /// switch." Empty while nothing is wrong.
    pub problem: String,
    /// The camera of the stream's owner, as a small picture in a corner of
    /// the stream: there while the stream is their screen and they have a
    /// camera on as well.
    pub camera: Option<CameraInset>,
    /// The stream is in a window of its own: the main window says so where
    /// the stream would be, and draws no picture of it.
    pub popped_out: bool,
    pub stats: StreamStats,
}

impl StreamView {
    /// The loudest the sound of a stream plays, in percent: twice as it
    /// was sent, as for a member's voice.
    pub const VOLUME_MAX: i32 = 200;
}

/// The numbers of a stream as it arrives, ready to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamStats {
    pub fps: u32,
    /// "8.2 Mbps", "3 ms", "0.0 %", "2.1 ms", "24 ms".
    pub bitrate: String,
    pub jitter: String,
    pub loss: String,
    pub decode: String,
    pub rtt: String,
    /// How the pictures keep time with the sound of the stream: "+3 ms"
    /// for pictures that come 3 ms after their sound, "-12 ms" for ones
    /// that come before it. Empty for a stream whose pictures follow no
    /// sound (it has none, it is muted, nothing is played): the card then
    /// has no such row.
    pub sync: String,
    /// What is known of recent freezes: "2 freezes in the last 5 min". Empty
    /// when there were none.
    pub freezes: String,
}

/// A stream shared into a voice room.
#[derive(Clone, Debug, PartialEq)]
pub struct RoomStream {
    /// Who shares it; a member of the room.
    pub owner: UserId,
    pub source: StreamSource,
    /// Its format, ready to show: "1440p, 60 fps, AV1".
    pub quality: String,
    /// How many people watch it, where that is known: a party tells
    /// only the one who shares who watches. `None` for a stream of
    /// somebody else, which then shows no number rather than a zero.
    pub watching: Option<u32>,
    /// What holds the stream below what its owner set, ready to show:
    /// "Sent at 1080p: the limit of your roles". Empty when nothing does,
    /// and for a stream of somebody else: only the one who shares is told.
    /// A share whose sound could not be had says so here too: "Shared
    /// without sound: it cannot be captured here".
    pub note: String,
    /// The stream has sound: a screen or a window shared with it.
    pub sound: bool,
    /// A recent frame, for the tile of the stream: the preview picture
    /// its owner's client sends when the stream starts and once a minute
    /// after that. It fills the tile, and what does not fit its shape is
    /// cut off ([`cover`]). `None` until the first one arrived, and for
    /// the user's own stream, whose tile shows what is captured.
    pub preview: Option<Picture>,
    /// The preview picture from before this one, where there was one:
    /// the tile goes on showing it until the new one is decoded, so that
    /// a tile does not go empty for a moment whenever its still changes.
    pub preview_before: Option<Picture>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RoomMember {
    pub user: UserId,
    pub name: String,
    pub avatar: Avatar,
    pub activity: RoomActivity,
}

/// What a member of a voice room is doing, as the channel list marks it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RoomActivity {
    #[default]
    Listening,
    Speaking,
    SharingScreen,
    Muted,
    Deafened,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextChannel {
    pub id: ChannelId,
    pub name: String,
    pub unread: bool,
    /// How many unread messages of the channel mention the user. The list
    /// shows the number in place of the dot.
    pub mentions: u32,
}

impl TextChannel {
    /// The most a row of the list counts: beyond it the row says "99+".
    pub const MAX_COUNTED_MENTIONS: u32 = 99;

    /// What the row says about its unread mentions: "3", "99+"; `None`
    /// when there are none.
    pub fn mention_badge(&self) -> Option<String> {
        match self.mentions {
            0 => None,
            count if count > Self::MAX_COUNTED_MENTIONS => {
                Some(format!("{}+", Self::MAX_COUNTED_MENTIONS))
            }
            count => Some(count.to_string()),
        }
    }
}

// --- Members ---

#[derive(Clone, Debug, PartialEq)]
pub struct MemberList {
    pub groups: Vec<MemberGroup>,
    /// Members of the last group that are not listed ("Show 21 more").
    pub hidden: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MemberGroup {
    pub title: String,
    /// The number next to the title; `None` shows no number.
    pub count: Option<u32>,
    pub members: Vec<Member>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Member {
    pub user: UserId,
    pub name: String,
    pub avatar: Avatar,
    pub presence: Presence,
    /// One line of state: "In General", "Sharing a screen", "Last seen yesterday".
    pub status: String,
    pub speaking: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presence {
    Online,
    Idle,
    DoNotDisturb,
    Offline,
}

impl Presence {
    /// A short name for element ids.
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Online => "online",
            Self::Idle => "idle",
            Self::DoNotDisturb => "do-not-disturb",
            Self::Offline => "offline",
        }
    }

    /// The name the presence menu and the profile line show.
    pub fn label(self) -> &'static str {
        match self {
            Self::Online => msg::presence_online(),
            Self::Idle => msg::presence_idle(),
            Self::DoNotDisturb => msg::presence_do_not_disturb(),
            Self::Offline => msg::presence_offline(),
        }
    }
}

// --- The user ---

#[derive(Clone, Debug, PartialEq)]
pub struct SelfState {
    pub user: UserId,
    pub name: String,
    pub avatar: Avatar,
    pub presence: Presence,
    /// The voice room the user is in: in the party in front, or in
    /// another one ([`RoomRef::party`]). The voice block, mute, deafen,
    /// "Leave" and the Stream menu act on it.
    pub room: Option<RoomRef>,
    /// The latency, the flags and the streams of the user's voice: of the
    /// party of [`Self::room`], or of the party in front outside a room.
    pub latency_ms: Option<u32>,
    pub muted: bool,
    pub deafened: bool,
    /// A moderator muted the user: they cannot unmute themselves.
    pub server_muted: bool,
    /// A moderator deafened the user: they cannot undeafen themselves.
    pub server_deafened: bool,
    pub streams: Streams,
}

impl SelfState {
    /// The voice room the user is in, when it is a room of the party in
    /// front: the one its room list marks and its middle shows.
    pub fn room_here(&self) -> Option<&RoomRef> {
        self.room.as_ref().filter(|room| room.party.is_none())
    }

    /// What the voice block says under the user's name: the room they
    /// are in, with its party when that is not the party in front, or
    /// their presence.
    pub fn place(&self) -> String {
        match &self.room {
            Some(RoomRef {
                name,
                party: Some(party),
                ..
            }) => msg::voice_in_room_of_party(name, party),
            Some(room) => msg::voice_in_room(&room.name),
            None => self.presence.label().to_owned(),
        }
    }

    /// The line under the call controls while a moderator holds the
    /// microphone or the sound off.
    pub fn held_by_moderator(&self) -> Option<&'static str> {
        match (self.server_muted, self.server_deafened) {
            (true, true) => Some(msg::voice_held_both()),
            (true, false) => Some(msg::voice_held_mute()),
            (false, true) => Some(msg::voice_held_deafen()),
            (false, false) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RoomRef {
    pub id: RoomId,
    pub name: String,
    /// The name of the party the room is in, when that is not the party in
    /// front.
    pub party: Option<String>,
}

/// Which of the user's stream sources are live.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Streams {
    pub screen: bool,
    pub camera: bool,
    pub music: bool,
}

impl Streams {
    pub const fn is_live(self, source: StreamSource) -> bool {
        match source {
            StreamSource::Screen => self.screen,
            StreamSource::Camera => self.camera,
            StreamSource::Music => self.music,
        }
    }

    pub fn set(&mut self, source: StreamSource, live: bool) {
        match source {
            StreamSource::Screen => self.screen = live,
            StreamSource::Camera => self.camera = live,
            StreamSource::Music => self.music = live,
        }
    }

    pub fn live_count(self) -> usize {
        StreamSource::ALL
            .into_iter()
            .filter(|source| self.is_live(*source))
            .count()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamSource {
    Screen,
    Camera,
    Music,
}

impl StreamSource {
    pub const ALL: [StreamSource; 3] = [Self::Screen, Self::Camera, Self::Music];

    /// A short name for element ids.
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Screen => "screen",
            Self::Camera => "camera",
            Self::Music => "music",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Screen => msg::stream_screen(),
            Self::Camera => msg::stream_camera(),
            Self::Music => msg::stream_music(),
        }
    }
}

/// The menus that open upwards from the voice block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceBlockMenu {
    Stream,
    Presence,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_count_what_is_live() {
        let mut streams = Streams::default();
        assert_eq!(streams.live_count(), 0);
        streams.set(StreamSource::Screen, true);
        streams.set(StreamSource::Music, true);
        assert_eq!(streams.live_count(), 2);
        assert!(streams.is_live(StreamSource::Music));
        assert!(!streams.is_live(StreamSource::Camera));
    }
}
