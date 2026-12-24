//! What `phone_shell` shows: the state of every view, and what is pressed to
//! get to it.

use parties_ui::{
    Command, ShellModel,
    fixtures::{self, MESSAGE_SARA, Pictures},
    model::{Confirm, Prompt, Reconnecting, ShellState, TrustKind},
};

use super::held::Pose;

/// The keys of two parties that are none.
const KEY: &str = "amber vessel orbit lunar candle river";
const OTHER_KEY: &str = "copper meadow violet anchor summit falcon";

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
    You,
    Muted,
    NoRoom,
    Question,
    Notice,
    RoomStream,
    RoomWatching,
    WatchingFilled,
    WatchingTurned,
    Join,
    JoinFound,
    Trust,
    KeyChanged,
    FirstStart,
    Backup,
    Restore,
}

impl View {
    pub const ALL: [Self; 29] = [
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
        Self::You,
        Self::Muted,
        Self::NoRoom,
        Self::Question,
        Self::Notice,
        Self::RoomStream,
        Self::RoomWatching,
        Self::WatchingFilled,
        Self::WatchingTurned,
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
            Self::You => "you",
            Self::Muted => "muted",
            Self::NoRoom => "no-room",
            Self::Question => "question",
            Self::Notice => "notice",
            Self::RoomStream => "room-stream",
            Self::RoomWatching => "room-watching",
            Self::WatchingFilled => "watching-filled",
            Self::WatchingTurned => "watching-turned",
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
        if let Some(state) = self.getting_in(pictures) {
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
                let mut state = fixtures::glass_stream_previews(pictures);
                state.stream_view = fixtures::glass_stream_camera(pictures).stream_view;
                return state;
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
            _ => {}
        }
        state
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

    /// What is pressed, one after another, to get there from the page the
    /// state opens.
    pub const fn presses(self) -> &'static [&'static str] {
        match self {
            Self::Room
            | Self::NoRoom
            | Self::RoomStream
            | Self::RoomWatching
            | Self::WatchingTurned => &["phone-tab-room"],
            Self::WatchingFilled => &["phone-tab-room", "phone-stream-fill"],
            Self::Channels => &["phone-tab-chat"],
            // The channel the fixture has open.
            Self::Chat | Self::ChatSheet | Self::ChatEmpty => &["phone-tab-chat", "phone-chat-2"],
            Self::ChatWriting => &["phone-tab-chat", "phone-chat-2", "phone-composer-input"],
            Self::You => &["phone-tab-you"],
            Self::Join => &["phone-join"],
            _ => &[],
        }
    }

    /// What a long press there would send.
    pub fn rests_on(self) -> Option<Command> {
        (self == Self::ChatSheet).then_some(Command::OpenMessageMenu(MESSAGE_SARA))
    }

    /// How the phone is held once it is there.
    pub const fn pose(self) -> Pose {
        match self {
            Self::WatchingTurned => Pose::Turned,
            Self::ChatWriting | Self::Join => Pose::Writing,
            _ => Pose::Upright,
        }
    }
}

/// `state` after `commands`, as the core of the fixtures answers them.
fn after(state: ShellState, commands: &[Command]) -> ShellState {
    let model = ShellModel::new(state);
    for command in commands {
        model.dispatch(command.clone());
    }
    model.snapshot()
}
