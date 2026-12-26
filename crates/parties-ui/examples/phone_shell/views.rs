//! What `phone_shell` shows: the state of every view, and what is pressed to
//! get to it.

use parties_ui::{
    Command, ShellModel,
    fixtures::{self, MESSAGE_SARA, Pictures},
    model::{
        Confirm, FilesComing, KeyStorage, Prompt, Reconnecting, SettingsPage, ShellState,
        TrustKind, UserId, View as Showing,
    },
};

use super::{held::Pose, viewer};

/// The keys of two parties that are none.
const KEY: &str = "amber vessel orbit lunar candle river";
const OTHER_KEY: &str = "copper meadow violet anchor summit falcon";
/// Who shares music into the room of the user in the fixture.
const MUSICIAN: UserId = UserId(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Parties,
    NoParties,
    Party,
    PartyMenu,
    JoinCode,
    JoinCodeMade,
    ConnectionLost,
    Room,
    Channels,
    Chat,
    ChatWriting,
    ChatSheet,
    ChatEmpty,
    ChatFilesComing,
    Picture,
    PictureOfSeveral,
    PictureLoading,
    PictureNotLoaded,
    PictureSaving,
    PictureTurned,
    Members,
    Member,
    MemberMusic,
    MemberMusicMuted,
    You,
    Keys,
    Voice,
    Appearance,
    Muted,
    NoRoom,
    Question,
    Notice,
    RoomStream,
    RoomWatching,
    WatchingFilled,
    WatchingTurned,
    GoingIn,
    GoingInStrip,
    GoingInElsewhere,
    GoingInWriting,
    Unheard,
    UnheardStrip,
    UnheardFilled,
    UnheardWriting,
    Join,
    JoinFound,
    Trust,
    KeyChanged,
    FirstStart,
    Backup,
    Restore,
}

impl View {
    pub const ALL: [Self; 51] = [
        Self::Parties,
        Self::NoParties,
        Self::Party,
        Self::PartyMenu,
        Self::JoinCode,
        Self::JoinCodeMade,
        Self::ConnectionLost,
        Self::Room,
        Self::Channels,
        Self::Chat,
        Self::ChatWriting,
        Self::ChatSheet,
        Self::ChatEmpty,
        Self::ChatFilesComing,
        Self::Picture,
        Self::PictureOfSeveral,
        Self::PictureLoading,
        Self::PictureNotLoaded,
        Self::PictureSaving,
        Self::PictureTurned,
        Self::Members,
        Self::Member,
        Self::MemberMusic,
        Self::MemberMusicMuted,
        Self::You,
        Self::Keys,
        Self::Voice,
        Self::Appearance,
        Self::Muted,
        Self::NoRoom,
        Self::Question,
        Self::Notice,
        Self::RoomStream,
        Self::RoomWatching,
        Self::WatchingFilled,
        Self::WatchingTurned,
        Self::GoingIn,
        Self::GoingInStrip,
        Self::GoingInElsewhere,
        Self::GoingInWriting,
        Self::Unheard,
        Self::UnheardStrip,
        Self::UnheardFilled,
        Self::UnheardWriting,
        Self::Join,
        Self::JoinFound,
        Self::Trust,
        Self::KeyChanged,
        Self::FirstStart,
        Self::Backup,
        Self::Restore,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Parties => "parties",
            Self::NoParties => "no-parties",
            Self::Party => "party",
            Self::PartyMenu => "party-menu",
            Self::JoinCode => "join-code",
            Self::JoinCodeMade => "join-code-made",
            Self::ConnectionLost => "connection-lost",
            Self::Room => "room",
            Self::Channels => "channels",
            Self::Chat => "chat",
            Self::ChatWriting => "chat-writing",
            Self::ChatSheet => "chat-sheet",
            Self::ChatEmpty => "chat-empty",
            Self::ChatFilesComing => "chat-files-coming",
            Self::Picture => "picture",
            Self::PictureOfSeveral => "picture-of-several",
            Self::PictureLoading => "picture-loading",
            Self::PictureNotLoaded => "picture-not-loaded",
            Self::PictureSaving => "picture-saving",
            Self::PictureTurned => "picture-turned",
            Self::Members => "members",
            Self::Member => "member",
            Self::MemberMusic => "member-music",
            Self::MemberMusicMuted => "member-music-muted",
            Self::You => "you",
            Self::Keys => "keys",
            Self::Voice => "voice",
            Self::Appearance => "appearance",
            Self::Muted => "muted",
            Self::NoRoom => "no-room",
            Self::Question => "question",
            Self::Notice => "notice",
            Self::RoomStream => "room-stream",
            Self::RoomWatching => "room-watching",
            Self::WatchingFilled => "watching-filled",
            Self::WatchingTurned => "watching-turned",
            Self::GoingIn => "going-in",
            Self::GoingInStrip => "going-in-strip",
            Self::GoingInElsewhere => "going-in-elsewhere",
            Self::GoingInWriting => "going-in-writing",
            Self::Unheard => "unheard",
            Self::UnheardStrip => "unheard-strip",
            Self::UnheardFilled => "unheard-filled",
            Self::UnheardWriting => "unheard-writing",
            Self::Join => "join",
            Self::JoinFound => "join-found",
            Self::Trust => "trust",
            Self::KeyChanged => "key-changed",
            Self::FirstStart => "first-start",
            Self::Backup => "backup",
            Self::Restore => "restore",
        }
    }

    pub fn state(self, pictures: &Pictures) -> ShellState {
        if matches!(self, Self::Parties | Self::NoParties) {
            let mut state = fixtures::glass_home(pictures);
            if self == Self::NoParties {
                state.home.parties.clear();
            }
            return state;
        }
        let state = self.getting_in(pictures);
        if let Some(state) = state.or_else(|| self.in_voice(pictures)) {
            return state;
        }
        let mut state = fixtures::glass_shell(pictures);
        // With every row the menu can have: an owner cannot leave.
        state.party.owned = false;
        match self {
            Self::Room => state
                .voice_rooms
                .iter_mut()
                .for_each(|room| room.streams.clear()),
            Self::RoomStream => return fixtures::glass_stream_previews(pictures),
            Self::RoomWatching | Self::WatchingFilled | Self::WatchingTurned => {
                return watching(pictures);
            }
            Self::PartyMenu => return after(state, &[Command::TogglePartyMenu]),
            Self::JoinCode => return after(state, &[Command::CreatePartyJoinCode]),
            Self::JoinCodeMade => {
                return after(
                    state,
                    &[Command::CreatePartyJoinCode, Command::AcceptPrompt],
                );
            }
            Self::ConnectionLost => {
                state.reconnecting = Some(Reconnecting {
                    party_id: state.switcher.connected,
                    party: state.party.name.clone(),
                    attempt: 1,
                    next_try: String::new(),
                    rejoin: state.me.room.as_ref().map(|room| room.name.clone()),
                });
            }
            // The key is kept on the phone, which has the words of it.
            Self::Keys => state.home.identity.key = KeyStorage::Device,
            Self::Muted => state.me.muted = true,
            Self::NoRoom => state.me.room = None,
            Self::Question => {
                state.prompt = Some(Prompt::Confirm(Confirm::leave(&state.party.name)));
            }
            Self::Notice => {
                state.toasts = fixtures::glass_notices(pictures).toasts;
                state.toasts.truncate(1);
            }
            Self::ChatEmpty => {
                state.chat.items.clear();
                state.chat.has_older = false;
            }
            Self::ChatFilesComing => state.chat.files_coming = FilesComing::Here,
            Self::MemberMusic => return fixtures::glass_music(pictures),
            Self::MemberMusicMuted => {
                let mutes = Command::SetMusicMuted(MUSICIAN, true);
                return after(fixtures::glass_music(pictures), &[mutes]);
            }
            Self::PictureOfSeveral => viewer::give_several(&mut state),
            _ => {}
        }
        state
    }

    /// The state of somebody who is on the way into a voice room, or whom
    /// nobody hears there.
    fn in_voice(self, pictures: &Pictures) -> Option<ShellState> {
        let party = || fixtures::glass_shell(pictures);
        let streams = || fixtures::glass_stream_previews(pictures);
        Some(match self {
            Self::GoingIn => fixtures::going_in(streams()),
            Self::GoingInStrip | Self::GoingInWriting => fixtures::going_in(party()),
            Self::GoingInElsewhere => fixtures::going_in_elsewhere(party()),
            Self::Unheard => fixtures::unheard(streams()),
            Self::UnheardStrip | Self::UnheardWriting => fixtures::unheard(party()),
            Self::UnheardFilled => fixtures::unheard(watching(pictures)),
            _ => return None,
        })
    }

    /// The state of a page by which somebody gets into the application or into
    /// a party.
    fn getting_in(self, pictures: &Pictures) -> Option<ShellState> {
        let mut state = match self {
            Self::Join => fixtures::glass_home(pictures),
            Self::JoinFound => fixtures::glass_join(pictures),
            Self::Trust => fixtures::glass_trust(pictures),
            Self::KeyChanged => fixtures::glass_key_changed(pictures),
            Self::FirstStart => fixtures::glass_welcome(pictures),
            Self::Backup => fixtures::glass_backup(pictures),
            Self::Restore => fixtures::glass_restore(pictures),
            _ => return None,
        };
        // The client gives the key of a party as six words.
        match state.trust.as_mut().map(|trust| &mut trust.kind) {
            Some(TrustKind::FirstContact { fingerprint, .. }) => KEY.clone_into(fingerprint),
            Some(TrustKind::KeyChanged {
                known, presented, ..
            }) => {
                KEY.clone_into(known);
                OTHER_KEY.clone_into(presented);
            }
            _ => {}
        }
        Some(state)
    }

    /// What every view starts from, whatever was before it: the settings, with
    /// no party in front. From there the state of a view leads to a page of
    /// its own, and nothing is left of the pages and the sheet of the view
    /// before but what the tab of the user has open.
    pub fn before(pictures: &Pictures) -> ShellState {
        let mut state = fixtures::glass_home(pictures);
        state.switcher.connected = None;
        state.switcher.view = Showing::Settings;
        state.settings_page = SettingsPage::Profile;
        state
    }

    /// What is pressed, one after another, to get there from the page the
    /// state opens. A tab that is pressed twice shows its first page, whatever
    /// the view before left open in it.
    pub const fn presses(self) -> &'static [&'static str] {
        match self {
            Self::Room
            | Self::NoRoom
            | Self::RoomStream
            | Self::RoomWatching
            | Self::WatchingTurned
            | Self::GoingIn
            | Self::Unheard => &["phone-tab-room"],
            Self::WatchingFilled | Self::UnheardFilled => &["phone-tab-room", "phone-stream-fill"],
            Self::Channels => &["phone-tab-chat"],
            // The channel the fixture has open.
            Self::Chat
            | Self::ChatSheet
            | Self::ChatEmpty
            | Self::ChatFilesComing
            | Self::Picture
            | Self::PictureOfSeveral
            | Self::PictureLoading
            | Self::PictureNotLoaded
            | Self::PictureSaving
            | Self::PictureTurned => &["phone-tab-chat", "phone-chat-2"],
            Self::ChatWriting | Self::GoingInWriting | Self::UnheardWriting => {
                &["phone-tab-chat", "phone-chat-2", "phone-composer-input"]
            }
            Self::Members => &["phone-open-members"],
            Self::Member => &["phone-open-members", "phone-member-4"],
            Self::MemberMusic | Self::MemberMusicMuted => &["phone-open-members", "phone-member-2"],
            Self::You => &["phone-tab-you", "phone-tab-you"],
            Self::Keys => &["phone-tab-you", "phone-tab-you", "phone-you-keys"],
            Self::Voice => &["phone-tab-you", "phone-tab-you", "phone-you-voice"],
            Self::Appearance => &["phone-tab-you", "phone-tab-you", "phone-you-appearance"],
            Self::Join => &["phone-join"],
            _ => &[],
        }
    }

    /// What a long press there would send.
    pub fn rests_on(self) -> Option<Command> {
        (self == Self::ChatSheet).then_some(Command::OpenMessageMenu(MESSAGE_SARA))
    }

    /// Something that is in the window only once it is there: a picture without
    /// it would show another page under this name.
    pub const fn shows(self) -> &'static str {
        match self {
            Self::Parties => "phone-party-list",
            Self::NoParties => "phone-no-parties",
            Self::Party | Self::Muted | Self::Notice => "phone-party",
            Self::PartyMenu => "phone-party-menu",
            Self::JoinCode => "phone-code-draft",
            Self::JoinCodeMade => "phone-code-made",
            Self::ConnectionLost => "phone-connection-lost",
            Self::Room | Self::RoomWatching => "phone-controls",
            Self::RoomStream => "phone-stills",
            Self::Channels => "phone-channel-list",
            Self::Chat | Self::ChatWriting => "phone-messages",
            Self::ChatSheet => "phone-message-sheet",
            Self::ChatEmpty => "phone-chat-empty",
            Self::ChatFilesComing => "phone-uploads-coming",
            // It goes by itself after three seconds: a picture without what
            // lies over the picture is none of this view.
            Self::Picture | Self::PictureSaving | Self::PictureTurned => "phone-viewer-save",
            Self::PictureOfSeveral => "phone-viewer-steps",
            Self::PictureLoading => "phone-viewer-loading",
            Self::PictureNotLoaded => "phone-viewer-problem",
            Self::Members => "phone-member-list",
            Self::Member => "phone-member",
            Self::MemberMusic | Self::MemberMusicMuted => "phone-member-music",
            Self::You => "phone-you-rows",
            Self::Keys => "phone-keys-list",
            Self::Voice => "phone-voice",
            Self::Appearance => "phone-looks",
            Self::NoRoom => "phone-no-room",
            Self::Question => "phone-question",
            Self::WatchingFilled | Self::WatchingTurned => "phone-stream-ground",
            Self::GoingIn | Self::Unheard => "phone-voice-notice",
            Self::GoingInStrip | Self::GoingInElsewhere | Self::UnheardStrip => "phone-voice-strip",
            Self::GoingInWriting | Self::UnheardWriting => "phone-head-mic",
            Self::UnheardFilled => "phone-stream-unheard",
            Self::Join | Self::JoinFound => "phone-join-page",
            Self::Trust => "phone-check-key",
            Self::KeyChanged => "phone-key-changed",
            Self::FirstStart => "phone-first-start",
            Self::Backup => "phone-write-down",
            Self::Restore => "phone-restore",
        }
    }

    /// Whether what it shows is on a sheet: over any other view there is none.
    pub const fn is_sheet(self) -> bool {
        matches!(
            self,
            Self::PartyMenu
                | Self::JoinCode
                | Self::JoinCodeMade
                | Self::ChatSheet
                | Self::Member
                | Self::MemberMusic
                | Self::MemberMusicMuted
                | Self::Question
        )
    }

    /// How the phone is held once it is there.
    pub const fn pose(self) -> Pose {
        match self {
            Self::WatchingTurned | Self::PictureTurned => Pose::Turned,
            Self::ChatWriting | Self::GoingInWriting | Self::UnheardWriting | Self::Join => {
                Pose::Writing
            }
            _ => Pose::Upright,
        }
    }
}

/// Somebody watches a stream in the room.
fn watching(pictures: &Pictures) -> ShellState {
    let mut state = fixtures::glass_stream_previews(pictures);
    state.stream_view = fixtures::glass_stream_camera(pictures).stream_view;
    state
}

/// `state` after `commands`, as the core of the fixtures answers them.
fn after(state: ShellState, commands: &[Command]) -> ShellState {
    let model = ShellModel::new(state);
    for command in commands {
        model.dispatch(command.clone());
    }
    model.snapshot()
}
