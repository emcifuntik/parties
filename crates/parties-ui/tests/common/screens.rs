//! Every screen the fixtures draw, for the tests that look at all of them.

use lurq::app::{App, Tree};
use parties_ui::{
    Command, Shell, ShellModel,
    commands::AdminCommand,
    fixtures::{self, ATTACHMENT_SCOREBOARD, MESSAGE_SARA, Pictures, ROOM_LATE_NIGHT},
    model::{
        AdminChannel, AppSwitch, FullPicture, ListField, PartySettingsPage, Pasted, SettingsPage,
        ShellState, Unseen, UserId, VoiceBlockMenu,
    },
    theme::{
        self,
        metrics::{WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH},
    },
};

use super::{audit::Node, tree_for};

/// Ten files, as many as a message takes, with names of every length.
pub fn ten_files() -> Pasted {
    let names = (1..=10).map(|n| format!("Match report{}", " 20261223".repeat(n)));
    Pasted::Files(names.map(Into::into).collect())
}

/// The sizes a window is audited at, in logical pixels: the smallest, the
/// ones between, and a maximised window of a 4K monitor at 200 %, 150 %
/// and 100 %.
pub const SIZES: [(u32, u32); 9] = [
    (WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT),
    (1280, 720),
    (1366, 768),
    (1440, 900),
    (1600, 900),
    (1920, 1080),
    (2160, 1350),
    (2560, 1440),
    (3840, 2160),
];

/// The ids of what keeps the keyboard while it is open, the topmost first: a
/// press beside it, or Escape, closes it, and nothing else is in reach.
const LAYERS: [&str; 13] = [
    "list-popup",
    "message-menu",
    "picture-menu",
    "member-menu",
    "stream-menu",
    "presence-menu",
    "party-menu-list",
    "channel-menu",
    "home-party-menu",
    "emoji-picker",
    "dialog-layer",
    "picture-viewer",
    "profile-card",
];

/// The layer of [`LAYERS`] that is on top.
pub fn on_top(nodes: &[Node]) -> Option<&'static str> {
    LAYERS
        .into_iter()
        .find(|layer| nodes.iter().any(|node| node.id.as_deref() == Some(layer)))
}

/// A screen: its name, the state it starts from and what is done to it.
pub struct Screen {
    pub name: String,
    pub state: ShellState,
    open: Vec<Command>,
    /// Its names are the longest a party admits
    /// ([`fixtures::with_long_names`]).
    pub long: bool,
}

fn screen(name: &str, state: ShellState) -> Screen {
    Screen {
        name: name.to_owned(),
        state,
        open: Vec::new(),
        long: false,
    }
}

fn opened(name: &str, state: ShellState, open: impl IntoIterator<Item = Command>) -> Screen {
    Screen {
        name: name.to_owned(),
        state,
        open: open.into_iter().collect(),
        long: false,
    }
}

/// `screen` with the longest names ([`fixtures::with_long_names`]).
fn long(mut screen: Screen) -> Screen {
    screen.name = format!("long names / {}", screen.name);
    screen.state = fixtures::with_long_names(screen.state);
    screen.long = true;
    screen
}

/// `state` with a menu of the voice block open.
fn with_menu(mut state: ShellState, menu: VoiceBlockMenu) -> ShellState {
    state.open_menu = Some(menu);
    state
}

/// `state` with the viewer on its picture, which came to `full`.
fn viewing(state: ShellState, full: FullPicture) -> ShellState {
    let model = ShellModel::new(state);
    model.dispatch(Command::OpenPicture(ATTACHMENT_SCOREBOARD));
    let mut state = model.snapshot();
    if let Some(viewer) = &mut state.chat.viewer {
        viewer.full = full;
        // One of several, so that the arrows are there.
        (viewer.place, viewer.count) = (2, 3);
    }
    state
}

/// Every screen, dialog, menu and page the fixtures draw.
pub fn screens() -> Vec<Screen> {
    let none = Pictures::none();
    let party = || fixtures::glass_shell(&none);
    let room = || fixtures::glass_room(&none);
    let admin = |page| fixtures::glass_party_settings(&none, page);
    let settings = |page| fixtures::glass_settings(&none, page);
    let updates = |what: &str| {
        let page = settings(SettingsPage::AppAndNotifications);
        let state = fixtures::app::with_updates(page, what).expect("a state of the updates");
        screen(&format!("updates, {what}"), state)
    };
    let mut all = vec![
        screen("links in messages", fixtures::glass_links(&none)),
        screen(
            "the sound off",
            fixtures::app::with_sound_off(settings(SettingsPage::AppAndNotifications)),
        ),
        screen(
            "do not disturb",
            fixtures::app::with_do_not_disturb(settings(SettingsPage::AppAndNotifications)),
        ),
        updates("none"),
        updates("feature"),
        updates("removed"),
        updates("data"),
        updates("long"),
        updates("looking"),
        updates("failed"),
        updates("list-0"),
        updates("list"),
        updates("list-100"),
        screen("welcome", fixtures::glass_welcome(&none)),
        screen("restore", fixtures::glass_restore(&none)),
        screen("backup", fixtures::glass_backup(&none)),
        screen("home", fixtures::glass_home(&none)),
        screen("home without parties", fixtures::glass_home_with(&none, 0)),
        screen("home with 12 parties", fixtures::glass_home_with(&none, 12)),
        screen("home with 40 parties", fixtures::glass_home_with(&none, 40)),
        screen("join", fixtures::glass_join(&none)),
        opened(
            "join, empty",
            fixtures::glass_home(&none),
            [Command::JoinWithCode],
        ),
        screen("trust", fixtures::glass_trust(&none)),
        screen("key changed", fixtures::glass_key_changed(&none)),
        screen("notices", fixtures::glass_notices(&none)),
        screen("party", party()),
        screen("room", room()),
        screen("streams", fixtures::glass_streams(&none)),
        screen("stream previews", fixtures::glass_stream_previews(&none)),
        screen("stream", fixtures::glass_stream(&none)),
        screen("stream with a camera", fixtures::glass_stream_camera(&none)),
        screen("streams in the strip", fixtures::glass_strip(&none, 3, 2)),
        screen("many in the strip", fixtures::glass_strip(&none, 8, 20)),
        screen("popped out", fixtures::glass_pop_out(&none)),
        screen("share", fixtures::glass_share(&none)),
        screen("camera menu", fixtures::glass_camera_menu(&none)),
        screen("music menu", fixtures::glass_music_menu(&none)),
        screen("music in the rooms", fixtures::glass_music(&none)),
        screen("a room of one", fixtures::glass_people(&none, 1, false)),
        screen("a room of twelve", fixtures::glass_people(&none, 12, true)),
        screen("a room of forty", fixtures::glass_people(&none, 40, false)),
        opened(
            "profile card with music",
            fixtures::glass_music(&none),
            [Command::ToggleProfileCard(UserId(2))],
        ),
        screen("crop", fixtures::glass_crop(&none)),
        screen(
            "share diagnostics",
            fixtures::glass_share_diagnostics(&none),
        ),
        screen("overlay", fixtures::glass_overlay(&none)),
        opened("party menu", party(), [Command::TogglePartyMenu]),
        opened(
            "channel menu",
            party(),
            [Command::OpenChannelMenu(AdminChannel::Voice(
                ROOM_LATE_NIGHT,
            ))],
        ),
        opened(
            "profile card",
            party(),
            [Command::ToggleProfileCard(UserId(2))],
        ),
        opened(
            "create a room",
            party(),
            [Command::AskCreateChannel { voice: true }],
        ),
        opened(
            "create a channel",
            party(),
            [Command::AskCreateChannel { voice: false }],
        ),
        opened(
            "rename",
            party(),
            [Command::AskRenameChannel(AdminChannel::Voice(
                ROOM_LATE_NIGHT,
            ))],
        ),
        opened("join code, asked", party(), [Command::CreatePartyJoinCode]),
        opened(
            "join code",
            party(),
            [Command::CreatePartyJoinCode, Command::AcceptPrompt],
        ),
        opened(
            "kick",
            party(),
            [Command::Admin(AdminCommand::KickMember(UserId(5)))],
        ),
        opened(
            "message menu",
            party(),
            [Command::OpenMessageMenu(MESSAGE_SARA)],
        ),
        opened(
            "picture menu",
            party(),
            [Command::OpenPictureMenu(ATTACHMENT_SCOREBOARD)],
        ),
        screen("picture viewer", viewing(party(), FullPicture::Ready)),
        screen(
            "picture viewer, not loaded",
            viewing(party(), FullPicture::Failed),
        ),
        screen(
            "picture viewer, no picture",
            viewing(party(), FullPicture::NotShown),
        ),
        opened(
            "picture viewer, its menu",
            viewing(party(), FullPicture::Ready),
            [Command::OpenPictureMenu(ATTACHMENT_SCOREBOARD)],
        ),
        screen(
            "new messages further down",
            fixtures::glass_chat_behind(&none, Unseen::Count(120)),
        ),
        screen(
            "newer messages than the list has",
            fixtures::glass_chat_behind(&none, Unseen::Unknown),
        ),
        opened("pinned", party(), [Command::TogglePinned]),
        opened("search", party(), [Command::ToggleSearch]),
        opened(
            "reply",
            party(),
            [
                Command::ReplyTo(MESSAGE_SARA),
                Command::AttachFile,
                Command::AttachFile,
            ],
        ),
        opened("ten files", party(), [Command::AttachPasted(ten_files())]),
        screen("stream menu", with_menu(room(), VoiceBlockMenu::Stream)),
        screen("presence menu", with_menu(room(), VoiceBlockMenu::Presence)),
        opened(
            "the overlay over the room",
            room(),
            [Command::SetAppSwitch(AppSwitch::DiagnosticsOverlay, true)],
        ),
        opened(
            "a list of a field",
            settings(SettingsPage::VoiceAndAudio),
            [Command::OpenList(ListField::InputDevice)],
        ),
        opened(
            "the recovery phrase",
            settings(SettingsPage::Keys),
            [Command::ShowRecoveryPhrase],
        ),
        opened(
            "the picture of the profile",
            settings(SettingsPage::Profile),
            [Command::ChangePicture],
        ),
        opened(
            "the QR code of a join link",
            admin(PartySettingsPage::JoinCodes),
            [Command::Admin(AdminCommand::ShowJoinQr)],
        ),
        opened(
            "a holder for a role",
            admin(PartySettingsPage::Roles),
            [Command::Admin(AdminCommand::AddRoleHolder)],
        ),
        opened(
            "the roles of a member",
            admin(PartySettingsPage::Members),
            [Command::Admin(AdminCommand::ChangeMemberRoles(UserId(4)))],
        ),
        opened(
            "the nickname of a member",
            admin(PartySettingsPage::Members),
            [Command::Admin(AdminCommand::ChangeMemberNickname(UserId(
                4,
            )))],
        ),
    ];
    for page in SettingsPage::ALL {
        all.push(screen(
            &format!("settings / {}", page.slug()),
            settings(page),
        ));
    }
    for page in PartySettingsPage::ALL {
        all.push(screen(
            &format!("party settings / {}", page.slug()),
            admin(page),
        ));
    }
    for name in fixtures::KEY_DIALOGS {
        if let Some(state) = fixtures::glass_key_dialog(&none, name) {
            all.push(screen(&format!("key dialog / {name}"), state));
        }
    }
    // The same screens with the longest names a party admits.
    all.extend(
        [
            screen("home", fixtures::glass_home_with(&none, 12)),
            screen("party", party()),
            screen("room", room()),
            screen("streams", fixtures::glass_streams(&none)),
            screen("stream", fixtures::glass_stream(&none)),
            screen("stream with a camera", fixtures::glass_stream_camera(&none)),
            screen("streams in the strip", fixtures::glass_strip(&none, 3, 2)),
            screen("share", fixtures::glass_share(&none)),
            opened("party menu", party(), [Command::TogglePartyMenu]),
            opened(
                "profile card",
                party(),
                [Command::ToggleProfileCard(UserId(2))],
            ),
            opened("pinned", party(), [Command::TogglePinned]),
            screen("picture viewer", viewing(party(), FullPicture::Ready)),
            screen("settings / profile", settings(SettingsPage::Profile)),
            screen(
                "party settings / overview",
                admin(PartySettingsPage::Overview),
            ),
            screen(
                "party settings / members",
                admin(PartySettingsPage::Members),
            ),
            screen("party settings / roles", admin(PartySettingsPage::Roles)),
            screen(
                "party settings / channels",
                admin(PartySettingsPage::Channels),
            ),
        ]
        .map(long),
    );
    all
}

/// The state of the window on `screen`.
pub fn state_of(screen: &Screen) -> ShellState {
    let model = ShellModel::new(screen.state.clone());
    for command in &screen.open {
        model.dispatch(command.clone());
    }
    model.snapshot()
}

/// `screen` in a window of `size`, laid out.
pub fn drawn(screen: &Screen, size: (u32, u32)) -> (App, Tree) {
    let mut app = App::new();
    theme::install(&mut app);
    let mut tree = tree_for(&app, false);
    tree.resize(size.0, size.1);
    let model = ShellModel::new(screen.state.clone());
    tree.mount_root::<Shell>(&mut app, model.clone());
    tree.pass_headless(&mut app);
    for command in &screen.open {
        model.dispatch(command.clone());
        tree.pass_headless(&mut app);
    }
    // Once more: what a pass asked to be drawn again has been.
    tree.pass_headless(&mut app);
    (app, tree)
}
