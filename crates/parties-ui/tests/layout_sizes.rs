//! The layout of every screen at every size a window takes: nothing leaves
//! the window, no text leaves its box, is left without room or loses much
//! of itself to an ellipsis, and no two children of a row or a column lie
//! over each other.
//!
//! The rules are the ones the end-to-end runner audits a running client
//! by (`apps/parties-e2e/src/audit.rs`), here over the fixtures and
//! without a window, so that a change to a page is checked in seconds at
//! the smallest size, at the sizes between and at a maximised window of a
//! 4K monitor at 100 %, 150 % and 200 %.

mod common;

use common::tree_for;
use lurq::{
    app::{App, Tree},
    layout::layout_result::LayoutResult,
    node::ElementRef,
};
use parties_ui::{
    Command, Shell, ShellModel,
    commands::AdminCommand,
    fixtures::{self, MESSAGE_SARA, Pictures, ROOM_LATE_NIGHT},
    model::{
        AdminChannel, AppSwitch, ListField, PartySettingsPage, SettingsPage, ShellState, UserId,
        VoiceBlockMenu,
    },
    theme::{
        self,
        metrics::{WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH},
        typography::EXCERPT_CLASS,
    },
};

/// The sizes a window is audited at, in logical pixels: the smallest, the
/// ones between, and a maximised window of a 4K monitor at 200 %, 150 %
/// and 100 %.
const SIZES: [(u32, u32); 9] = [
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

/// How far an element may reach out of where it should be, in logical
/// pixels: rounding, and the hairline of a border.
const TOLERANCE: f32 = 1.0;
/// How far a text may reach above or below its box: a line box is higher
/// than the letters in it.
const TEXT_VERTICAL_TOLERANCE: f32 = 2.7;

/// What dims or tints the window and is larger than it by design.
const BACKDROPS: [&str; 3] = ["backdrop", "dialog-scrim", "profile-card-outside"];

#[derive(Clone, Copy, Debug)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Rect {
    fn outside(&self, of: &Self) -> [f32; 4] {
        [
            (of.x - self.x).max(0.0),
            (of.y - self.y).max(0.0),
            (self.x + self.w - of.x - of.w).max(0.0),
            (self.y + self.h - of.y - of.h).max(0.0),
        ]
    }

    fn shared(&self, other: &Self) -> (f32, f32) {
        let left = self.x.max(other.x);
        let top = self.y.max(other.y);
        let right = (self.x + self.w).min(other.x + other.w);
        let bottom = (self.y + self.h).min(other.y + other.h);
        ((right - left).max(0.0), (bottom - top).max(0.0))
    }
}

struct Node {
    parent: Option<usize>,
    tag: String,
    id: Option<String>,
    text: Option<String>,
    rect: Rect,
    dropped: bool,
    /// Inside something that scrolls.
    scrolls: bool,
    /// The start of a text that is shown whole somewhere else: it ends in
    /// an ellipsis by design (`typography::excerpt`).
    excerpt: bool,
}

impl Node {
    fn is_text(&self) -> bool {
        self.tag == "Text"
            && self
                .text
                .as_deref()
                .is_some_and(|text| !text.trim().is_empty())
    }

    fn is_content(&self) -> bool {
        self.is_text() || matches!(self.tag.as_str(), "Svg" | "TextInput" | "Image" | "Picture")
    }

    fn is_filler(&self) -> bool {
        matches!(self.tag.as_str(), "Rect" | "Spacer" | "Node")
    }

    fn is_scroll(&self) -> bool {
        self.tag.starts_with("Scroll")
    }

    fn label(&self) -> String {
        let mut label = self.tag.clone();
        if let Some(id) = &self.id {
            label.push_str(&format!(" #{id}"));
        }
        if let Some(text) = &self.text {
            let cut: String = text.chars().take(40).collect();
            label.push_str(&format!(" {cut:?}"));
        }
        label
    }
}

fn walk(
    nodes: &mut Vec<Node>,
    element: ElementRef<'_>,
    layout: Option<&LayoutResult>,
    origin: (f32, f32),
    parent: Option<usize>,
    scrolls: bool,
    dropped: bool,
) {
    let Some(layout) = layout else { return };
    let index = nodes.len();
    let dropped = dropped || layout.is_dropped();
    let node = Node {
        parent,
        tag: element.tag_name().to_owned(),
        id: element.id().map(str::to_owned),
        text: element
            .children()
            .is_empty()
            .then(|| element.text_content().map(str::to_owned))
            .flatten(),
        rect: Rect {
            x: origin.0,
            y: origin.1,
            w: layout.size.width,
            h: layout.size.height,
        },
        dropped,
        scrolls,
        excerpt: element.has_class(EXCERPT_CLASS),
    };
    let scrolls = scrolls || node.is_scroll();
    nodes.push(node);
    for (number, child) in element.children().iter().enumerate() {
        let child_layout = layout.children.get(number);
        let child_origin = child_layout.map_or(origin, |child| {
            (origin.0 + child.offset.x, origin.1 + child.offset.y)
        });
        walk(
            nodes,
            child,
            child_layout.map(|child| child.result.as_ref()),
            child_origin,
            Some(index),
            scrolls,
            dropped,
        );
    }
}

/// A text is cut when it got less than this part of the width its length
/// usually takes: it ends in an ellipsis and lost much of itself.
const CUT_BELOW: f32 = 0.6;
/// The shortest text that rule judges, in characters.
const MIN_JUDGED_CHARACTERS: usize = 6;
/// The width of a character against the height of its line, where the
/// window has too few texts to say.
const DEFAULT_CHARACTER_WIDTH: f32 = 0.37;

/// How wide the characters of a window's single lines are: the toolkit
/// does not say how wide a text would like to be, so the window's own
/// short words say how high a line is and its other single lines how wide
/// a character of a line that high usually is. The estimate is the one
/// the end-to-end runner judges the running client by, so that what
/// holds here holds there.
struct TextScale {
    line_heights: Vec<i32>,
    character_width: f32,
}

/// A text whose characters are of one width class (no emoji, no CJK).
fn judgeable(text: &str) -> bool {
    text.chars().all(|character| {
        (character as u32) < 0x2000 || ('\u{2010}'..='\u{2027}').contains(&character)
    })
}

impl TextScale {
    fn of(nodes: &[Node]) -> Self {
        let texts = || nodes.iter().filter(|node| node.is_text() && !node.dropped);
        let mut line_heights: Vec<i32> = texts()
            .filter(|node| node.rect.h > 0.5)
            .filter(|node| {
                let text = node.text.as_deref().unwrap_or_default();
                text.chars().count() <= 10 && !text.contains(char::is_whitespace)
            })
            .map(|node| node.rect.h.round() as i32)
            .collect();
        line_heights.sort_unstable();
        line_heights.dedup();
        let mut scale = Self {
            line_heights,
            character_width: DEFAULT_CHARACTER_WIDTH,
        };
        let mut widths: Vec<f32> = texts()
            .filter_map(|node| {
                let text = node.text.as_deref()?;
                let count = text.chars().count();
                (count >= 8 && judgeable(text) && scale.lines(node, count) == Some(1))
                    .then(|| node.rect.w / (node.rect.h * count as f32))
            })
            .collect();
        if widths.len() >= 5 {
            widths.sort_by(f32::total_cmp);
            scale.character_width = widths[widths.len() / 2];
        }
        scale
    }

    fn is_line_height(&self, height: f32) -> bool {
        self.line_heights
            .iter()
            .any(|line| (*line as f32 - height).abs() <= 1.0)
    }

    /// How many lines the text of `node` takes, as far as its box says:
    /// one when it is as high as a line and no number of shorter lines
    /// explains its width as well.
    fn lines(&self, node: &Node, count: usize) -> Option<u32> {
        let (width, height) = (node.rect.w, node.rect.h);
        if node.text.as_deref().is_some_and(|text| text.contains('\n')) {
            return None;
        }
        for lines in 2..=8_u32 {
            let line = height / lines as f32;
            if !self.is_line_height(line) {
                continue;
            }
            let needed = self.character_width * line * count as f32;
            if needed / lines as f32 <= width * 1.5 && needed >= width * 0.9 {
                return Some(lines);
            }
        }
        self.is_line_height(height).then_some(1)
    }
}

/// The id of the nearest element above `index` that has one.
fn owner(nodes: &[Node], index: usize) -> String {
    let mut at = nodes[index].parent;
    while let Some(parent) = at {
        if let Some(id) = &nodes[parent].id {
            return format!(" in #{id}");
        }
        at = nodes[parent].parent;
    }
    String::new()
}

fn sides(out: [f32; 4]) -> String {
    let names = ["left", "above", "right", "below"];
    out.iter()
        .zip(names)
        .filter(|(side, _)| **side > 0.5)
        .map(|(side, name)| format!("{side:.0} px {name}"))
        .collect::<Vec<_>>()
        .join(" and ")
}

/// What is wrong with the layout of `tree`, one line each.
fn audit(tree: &Tree, long: bool) -> Vec<String> {
    let (Some(root), Some(layout)) = (tree.root(), tree.last_layout()) else {
        return vec!["the window is not laid out".to_owned()];
    };
    let mut nodes = Vec::new();
    walk(
        &mut nodes,
        root,
        Some(layout),
        (0.0, 0.0),
        None,
        false,
        false,
    );
    let window = Rect {
        x: 0.0,
        y: 0.0,
        w: layout.size.width,
        h: layout.size.height,
    };
    let scale = TextScale::of(&nodes);
    let mut findings = Vec::new();
    for (index, node) in nodes.iter().enumerate() {
        if node.dropped {
            continue;
        }
        let judged = node.is_content()
            || node
                .id
                .as_deref()
                .is_some_and(|id| !node.is_filler() && !BACKDROPS.contains(&id));
        if judged && !node.scrolls && node.rect.w * node.rect.h > 0.0 {
            let out = node.rect.outside(&window);
            if out.iter().any(|side| *side > TOLERANCE) {
                findings.push(format!(
                    "outside the window: {}{}: reaches {} out (it is at {:.0},{:.0}, {:.0}x{:.0})",
                    node.label(),
                    owner(&nodes, index),
                    sides(out),
                    node.rect.x,
                    node.rect.y,
                    node.rect.w,
                    node.rect.h
                ));
            }
        }
        if node.is_text() {
            if node.rect.w < 1.0 || node.rect.h < 1.0 {
                findings.push(format!(
                    "text without room: {}{}: got {:.0}x{:.0}",
                    node.label(),
                    owner(&nodes, index),
                    node.rect.w,
                    node.rect.h
                ));
                continue;
            }
            if let Some(parent) = node
                .parent
                .map(|parent| &nodes[parent])
                .filter(|parent| !parent.is_scroll() && parent.rect.w > 0.5 && parent.rect.h > 0.5)
            {
                let out = node.rect.outside(&parent.rect);
                if out[0] > TOLERANCE
                    || out[2] > TOLERANCE
                    || out[1] > TEXT_VERTICAL_TOLERANCE
                    || out[3] > TEXT_VERTICAL_TOLERANCE
                {
                    findings.push(format!(
                        "text out of its box: {}{}: reaches {} out of its box of {:.0}x{:.0}",
                        node.label(),
                        owner(&nodes, index),
                        sides(out),
                        parent.rect.w,
                        parent.rect.h
                    ));
                }
            }
        }
        if node.is_text() {
            let text = node.text.as_deref().unwrap_or_default();
            let count = text.chars().count();
            // Names of 64 characters end in an ellipsis wherever they
            // stand: with them the other rules are what is asked.
            if !long
                && count >= MIN_JUDGED_CHARACTERS
                && judgeable(text)
                && !node.excerpt
                && scale.lines(node, count) == Some(1)
            {
                let usual = scale.character_width * node.rect.h * count as f32;
                if node.rect.w / usual < CUT_BELOW {
                    findings.push(format!(
                        "text cut: {}{}: {count} characters got {:.0} px, where a line this high usually takes about {usual:.0}",
                        node.label(),
                        owner(&nodes, index),
                        node.rect.w
                    ));
                }
            }
        }
        if matches!(node.tag.as_str(), "Row" | "Column") {
            let children: Vec<&Node> = nodes
                .iter()
                .filter(|child| child.parent == Some(index))
                .filter(|child| {
                    !child.is_filler() && !child.dropped && child.rect.w * child.rect.h > 4.0
                })
                .collect();
            for (number, first) in children.iter().enumerate() {
                for second in &children[number + 1..] {
                    let (width, height) = first.rect.shared(&second.rect);
                    if width > 2.0 && height > 2.0 {
                        findings.push(format!(
                            "overlap: {} and {}{}: cover each other by {width:.0}x{height:.0} in a {}",
                            first.label(),
                            second.label(),
                            owner(&nodes, index),
                            node.tag.to_lowercase()
                        ));
                    }
                }
            }
        }
    }
    findings
}

/// A screen: its name, the state it starts from and what is done to it.
struct Screen {
    name: String,
    state: ShellState,
    open: Vec<Command>,
    /// Its names are the longest a party admits
    /// ([`fixtures::with_long_names`]).
    long: bool,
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

/// Every screen, dialog, menu and page the fixtures draw.
fn screens() -> Vec<Screen> {
    let none = Pictures::none();
    let party = || fixtures::glass_shell(&none);
    let room = || fixtures::glass_room(&none);
    let admin = |page| fixtures::glass_party_settings(&none, page);
    let settings = |page| fixtures::glass_settings(&none, page);
    let mut all = vec![
        screen("welcome", fixtures::glass_welcome(&none)),
        screen("restore", fixtures::glass_restore(&none)),
        screen("backup", fixtures::glass_backup(&none)),
        screen("home", fixtures::glass_home(&none)),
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
        screen("popped out", fixtures::glass_pop_out(&none)),
        screen("share", fixtures::glass_share(&none)),
        screen("camera menu", fixtures::glass_camera_menu(&none)),
        screen("music menu", fixtures::glass_music_menu(&none)),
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
    for name in [
        "unlock", "intro", "linked", "problem", "touch", "pin", "name", "no-key",
    ] {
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
            screen("share", fixtures::glass_share(&none)),
            opened("party menu", party(), [Command::TogglePartyMenu]),
            opened(
                "profile card",
                party(),
                [Command::ToggleProfileCard(UserId(2))],
            ),
            opened("pinned", party(), [Command::TogglePinned]),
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

/// The findings of `screen` in a window of `size`.
fn findings(screen: &Screen, size: (u32, u32)) -> Vec<String> {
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
    audit(&tree, screen.long)
}

/// `LAYOUT_ONLY` names the screens to audit (a part of a name), for a
/// quick look at one while it is being changed.
fn wanted(name: &str) -> bool {
    std::env::var("LAYOUT_ONLY").map_or(true, |only| name.contains(&only))
}

#[test]
fn every_screen_holds_at_every_size() {
    let mut report = Vec::new();
    for screen in screens().iter().filter(|screen| wanted(&screen.name)) {
        for size in SIZES {
            let found = findings(screen, size);
            if !found.is_empty() {
                report.push(format!(
                    "{} at {}x{}:\n    {}",
                    screen.name,
                    size.0,
                    size.1,
                    found.join("\n    ")
                ));
            }
        }
    }
    assert!(
        report.is_empty(),
        "{} screens at a size do not hold:\n{}",
        report.len(),
        report.join("\n")
    );
}
