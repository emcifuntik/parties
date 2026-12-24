//! The view state: what only the window knows and no server does.
//!
//! Which party is in front, which page and which menus and dialogs are open,
//! drafts, search texts, filters, notices. Plain data, no signals: the
//! projection reads it next to the engine's state, routing changes it.
//!
//! One part is not the window's own: [`PartyPages`], the rows the bulk
//! requests of the party settings brought. They are a server's rows, kept
//! here because nothing but the window's own requests produces them and the
//! engine keeps no copy. The same holds for what the lists of a chat's
//! header show (the pinned messages and what a search found) and for what
//! the share dialog and the camera menu list ([`SharePick::targets`],
//! [`CameraPick::targets`]): the engine lists what can be shared when it is
//! asked, and keeps no list.

mod join;
mod middle;
mod owned;

use std::collections::{BTreeMap, BTreeSet};

use parties_core::{
    Camera, ChatMessage, MusicSource, PictureHash, ShareKind as VideoKind, ShareSource,
};
use parties_proto::v2;
use parties_store::settings as stored;

pub use self::join::{JoinAttempts, JoinLine};
pub use self::owned::Owned;
use super::effect::ChatKey;
use super::limits::{MAX_KEPT_DRAFTS, MAX_PAGE_ROWS, TOAST_LIFETIME};
use super::updates::UpdatesView;
use crate::model::{
    AdminChannel, AuditFilter, CenterView, CodeFilter, Corner, Hotkeys, JoinDialog, KeyDialog,
    ListField, MAX_TOASTS, MemberFilter, MentionQuery, MentionTarget, NewJoinCode, Onboarding,
    PartySettingsPage, PictureCrop, Prompt, ReplyDraft, Role, RoleId, Secret, SettingsPage,
    ShareKind, Toast, ToastKind, TrustDialog, View, VoiceBlockMenu,
};

/// The lists that hang from the header of a chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drawer {
    /// The pinned messages.
    Pinned,
    /// The search.
    Search,
}

/// What the window remembers of the chat it shows, for as long as it
/// shows that chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChatSeen {
    /// The chat.
    pub chat: ChatKey,
    /// The chat has come into view since it was last out of it, with its
    /// first page there: where the "new messages" rule goes was decided
    /// then.
    pub arrived: bool,
    /// The newest message the user had read when the chat came into view:
    /// the rule lies under it. `None` when there was nothing new, and once
    /// the user has written.
    pub read_line: Option<u64>,
    /// The newest message the engine was told the user read.
    pub marked: u64,
}

/// The stream the window shows full size, in place of the tiles of the
/// room.
///
/// It stays the stream on show while the user looks elsewhere (a text
/// channel, the settings of the party, Home, a window in the tray), and
/// it stays watched: its sound goes on. Its pictures are received only
/// while its room is in view
/// ([`wanted_stream`](super::route::wanted_stream)), and are there again
/// when the user comes back. How loud its sound is, and whether the user
/// muted it, is the engine's
/// ([`AudioData::streams`](super::source::AudioData::streams)).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamOnShow {
    /// Who shares it.
    pub owner: u64,
    /// What it is: their screen or their camera. A member may share both,
    /// and each is a stream of its own
    /// ([`PartyData::stream`](super::source::PartyData::stream)).
    pub kind: VideoKind,
    /// The diagnostics card is open.
    pub diagnostics: bool,
    /// The stream fills the whole screen: the window is asked to, and
    /// draws nothing but the stream
    /// ([`full_screen`](super::route::full_screen)).
    pub fullscreen: bool,
    /// The user put the small picture of the owner's camera away. While it
    /// is away the camera is not watched
    /// ([`camera_wish`](super::route::camera_wish)).
    pub camera_hidden: bool,
    /// The stream is in a window of its own: the main window draws no
    /// picture of it, and the pictures are taken whatever the main window
    /// shows ([`wanted_stream`](super::route::wanted_stream)).
    pub popped_out: bool,
}

impl StreamOnShow {
    /// The stream `kind` of `owner` as it comes on show: in the window,
    /// with its diagnostics card closed.
    pub const fn new(owner: u64, kind: VideoKind) -> Self {
        Self {
            owner,
            kind,
            diagnostics: false,
            fullscreen: false,
            camera_hidden: false,
            popped_out: false,
        }
    }
}

/// One thing the share dialog lists: a screen, a window, or a test pattern
/// of a client without capture devices. Its texts are what
/// the system calls the thing, or the title another program gave its
/// window: shown, never interpreted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareTarget {
    /// The number the window knows it by. A source that is listed again
    /// while the dialog is open keeps its number, so that the choice
    /// stays on it.
    pub id: u32,
    /// The tab it is listed under.
    pub kind: ShareKind,
    /// The application or the display.
    pub title: String,
    /// What it shows, or its size.
    pub detail: String,
    /// What the engine is asked to share.
    pub source: ShareSource,
}

/// The share dialog while it is open: what the engine listed, what is
/// chosen, and how the share goes out. The formats start from the Video
/// and sharing page; those of a share that starts become the page's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharePick {
    /// The kind of source the grid lists.
    pub tab: ShareKind,
    /// The user chose the tab. Until then it follows what there is to
    /// share: a client without windows opens on its screens.
    pub tab_chosen: bool,
    /// What can be shared, as the engine last listed it: at most
    /// [`MAX_SHARE_TARGETS`](super::limits::MAX_SHARE_TARGETS).
    pub targets: Vec<ShareTarget>,
    /// The user does not let the program record the screen.
    pub withheld: bool,
    /// The number of the last target that was given one.
    pub last_id: u32,
    /// The source that will be shared.
    pub selected: Option<u32>,
    /// The size of a shared screen or window, next to what is shared.
    pub scale: stored::ShareScale,
    /// The frame rate of a shared screen or window.
    pub share_rate: stored::FrameRate,
    /// The codec to try first.
    pub codec: stored::CodecChoice,
    /// The sound of what is shared goes with it.
    pub audio: bool,
}

impl SharePick {
    /// The dialog as it opens on `tab`, with the formats of the Video and
    /// sharing page and nothing listed yet.
    pub fn new(tab: ShareKind, video: &stored::VideoSettings) -> Self {
        Self {
            tab,
            tab_chosen: false,
            targets: Vec::new(),
            withheld: false,
            last_id: 0,
            selected: None,
            scale: video.share_scale,
            share_rate: video.share_frame_rate,
            codec: video.codec,
            audio: video.share_audio,
        }
    }

    /// The targets the grid lists: those of the tab.
    pub fn listed(&self) -> impl Iterator<Item = &ShareTarget> {
        self.targets.iter().filter(|target| target.kind == self.tab)
    }

    /// The source that will be shared, when it is one the grid lists.
    pub fn chosen(&self) -> Option<&ShareTarget> {
        let id = self.selected?;
        self.listed().find(|target| target.id == id)
    }

    /// The first source the grid lists.
    pub fn first_listed(&self) -> Option<u32> {
        self.listed().next().map(|target| target.id)
    }

    /// Shows the sources of `tab`. The choice follows the tab: the first of
    /// its kind.
    pub fn show(&mut self, tab: ShareKind) {
        self.tab = tab;
        self.selected = self.first_listed();
    }
}

/// One camera the camera menu lists: a camera of the machine, or the test
/// pattern a client without capture devices has in its place. Its name is
/// what the system calls the device: shown, never interpreted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameraTarget {
    /// The number the window knows it by. A camera that is listed again
    /// while the menu is open keeps its number, so that the choice stays
    /// on it.
    pub id: u32,
    pub name: String,
    /// What the engine is asked to share.
    pub source: ShareSource,
}

/// The camera menu while it is open: the cameras the engine listed, and
/// the one that will be turned on. The format of the camera is not here:
/// the menu shows, and changes, the two settings of the Video and sharing
/// page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CameraPick {
    /// The engine has answered. Until then the menu says that it is
    /// looking; after that an empty list means that there is no camera.
    pub listed: bool,
    /// The cameras, as the engine last listed them: at most
    /// [`MAX_SHARE_TARGETS`](super::limits::MAX_SHARE_TARGETS).
    pub targets: Vec<CameraTarget>,
    /// The number of the last camera that was given one.
    pub last_id: u32,
    /// The camera that will be turned on.
    pub selected: Option<u32>,
}

impl CameraPick {
    /// The camera that will be turned on, when it is one the menu lists.
    pub fn chosen(&self) -> Option<&CameraTarget> {
        let id = self.selected?;
        self.targets.iter().find(|target| target.id == id)
    }
}

/// One thing the music menu lists: everything the computer plays, or an
/// application. An application's name is what the system calls its
/// program: shown, never interpreted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MusicTarget {
    /// The number the window knows it by. A source that is listed again
    /// while the menu is open keeps its number, so that the choice stays
    /// on it.
    pub id: u32,
    /// The name of the application; empty for the system, which the
    /// window names itself.
    pub name: String,
    /// What the engine is asked to share.
    pub source: MusicSource,
}

/// The music menu while it is open: what the engine listed, and what
/// will be shared.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MusicPick {
    /// The engine has answered. Until then the menu says that it is
    /// looking.
    pub listed: bool,
    /// What can be shared, as the engine last listed it: at most
    /// [`MAX_SHARE_TARGETS`](super::limits::MAX_SHARE_TARGETS).
    pub targets: Vec<MusicTarget>,
    /// The number of the last source that was given one.
    pub last_id: u32,
    /// What will be shared.
    pub selected: Option<u32>,
}

impl MusicPick {
    /// What will be shared, when it is something the menu lists.
    pub fn chosen(&self) -> Option<&MusicTarget> {
        let id = self.selected?;
        self.targets.iter().find(|target| target.id == id)
    }
}

/// The cameras the Video and sharing page chooses from, while the page is
/// in view: the engine lists them when the page comes into view and when
/// its list of cameras opens, and keeps no list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CameraList {
    /// The engine has answered. Until then the page says that it is
    /// looking; after that an empty list means that there is no camera.
    pub listed: bool,
    /// The cameras, as the engine last listed them, each with the modes
    /// it offers.
    pub cameras: Vec<Camera>,
}

impl CameraList {
    /// The camera the page is about: the one that was chosen last
    /// (`remembered`, the name the client database keeps), while it is
    /// there, else the first. `None` without a camera.
    pub fn chosen(&self, remembered: Option<&str>) -> Option<&Camera> {
        self.cameras
            .iter()
            .find(|camera| Some(camera.name.as_str()) == remembered)
            .or_else(|| self.cameras.first())
    }
}

/// What only the window knows.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewState {
    /// The view the window is on.
    pub view: View,
    /// The party in front: the one the party view, its menus and its
    /// settings are about. The engine holds several sessions; the window
    /// shows one.
    pub front: Option<u64>,
    /// The parties a connect is under way for.
    pub connecting: BTreeSet<u64>,
    /// The parties whose last connect failed.
    pub unreachable: BTreeSet<u64>,
    /// The party to bring to the front once it is connected.
    pub open_when_connected: Option<u64>,
    pub settings_page: SettingsPage,
    pub party_settings: Option<PartySettingsPage>,
    pub center: CenterView,
    /// What takes the place of a room, and of what a party showed, when it
    /// goes: the chat, or the lists of a window that has no chat beside them.
    pub fallback_center: CenterView,
    pub members_panel_open: bool,
    /// The text channel open in each party.
    pub selected_channel: BTreeMap<u64, u64>,
    pub open_menu: Option<VoiceBlockMenu>,
    pub party_menu_open: bool,
    pub channel_menu: Option<AdminChannel>,
    /// The party of Home whose card has its menu open.
    pub home_menu: Option<u64>,
    /// The member whose card is open.
    pub profile_card: Option<u64>,
    pub join: Option<JoinDialog>,
    /// The connect of the join dialog, while the user waits for one.
    pub joining: JoinAttempts,
    /// What the line of the party in the join dialog is about: `None`
    /// while it says nothing.
    pub join_line: Option<JoinLine>,
    /// How often that line was taken away: by another text in the field,
    /// by a connect that failed, by a dialog that opened anew. The party
    /// the dialog asks about carries this number, so that the same code
    /// is asked about anew after the line about it was taken away.
    pub join_asks: u32,
    /// The text the shell put into the field of the join dialog for a link that was
    /// opened outside the window (in a browser, in another program). The
    /// party it names is not asked how it is: a link somebody else wrote
    /// must not make the client contact a host of that somebody's
    /// choosing before the user did anything. It ends when the field
    /// holds another text, and "Continue" connects as always.
    pub join_unasked: Option<Secret<String>>,
    pub trust: Option<TrustDialog>,
    pub prompt: Option<Prompt>,
    pub key_dialog: Option<KeyDialog>,
    /// The user closed the dialog that waits for the system's dialog:
    /// the request that ends for it is not a failure to tell them about.
    pub key_cancelled: bool,
    /// The hardware key that was just added and is being given a name.
    pub key_named: Option<u32>,
    /// The text of the field that renames the user in the party in front.
    pub renaming: Option<String>,
    /// The text in the composer.
    pub draft: String,
    pub member_search: String,
    /// The text in the display name field of the Profile page.
    pub display_name: String,
    pub onboarding: Option<Onboarding>,
    pub toasts: Vec<TimedToast>,
    /// The id of the last notice made.
    pub last_toast: u32,
    /// The Hotkeys page. Not kept between runs yet.
    pub hotkeys: Hotkeys,
    /// The camera preview of the Video and sharing page is asked for.
    /// It is on only while that page is in view.
    pub camera_preview: bool,
    /// The cameras of the Video and sharing page, while it is in view.
    pub cameras: Option<CameraList>,
    /// The picture being adjusted, while its dialog is open.
    pub crop: Option<PictureCrop>,
    /// The file the shell was asked for is to be the picture of the party
    /// in front, not the user's own.
    pub picture_for_party: bool,
    /// The field whose list is open. What the list offers is the
    /// projection's to say.
    pub open_list: Option<ListField>,
    /// The list that hangs from the header of the chat, if one is open.
    pub chat_drawer: Option<Drawer>,
    /// The text in the search field of the chat.
    pub chat_search: String,
    /// The message whose menu is open, by the number of its key.
    pub message_menu: Option<u64>,
    /// The message the composer answers.
    pub replying: Option<ReplyDraft>,
    /// The message the composer edits, by its id. Its text is the draft.
    pub editing: Option<u64>,
    /// The message a list of the header led to.
    pub highlighted: Option<u64>,
    /// The mention the composer is writing, while it writes one.
    pub mention: Option<MentionAsk>,
    /// The mentions that were taken from the list for the text in the
    /// composer, in the order they were taken: at most
    /// [`MAX_PICKED_MENTIONS`](super::limits::MAX_PICKED_MENTIONS). The
    /// text shows a name; what goes out names a member.
    pub picked: Vec<Picked>,
    /// The pinned messages of the chat, newest first, as the party listed
    /// them when the list was opened; `None` until it answered.
    pub chat_pins: Option<Vec<ChatMessage>>,
    /// What the last search found, newest first; `None` before the first.
    pub chat_found: Option<Vec<ChatMessage>>,
    /// The chat on show, and what the window remembers of it.
    pub chat_seen: Option<ChatSeen>,
    /// What was being written in the chats that were left, by chat, the
    /// one left last at the end: at most [`MAX_KEPT_DRAFTS`]. Back in a
    /// chat its composer holds it again. Kept while the client runs, and
    /// nowhere else.
    pub kept_drafts: Vec<(ChatKey, KeptDraft)>,
    /// The images the user asked to see while "Show images in chat" is
    /// off, by the party they were asked for in and the hash of their
    /// file, in the order they were asked for: at most
    /// [`MAX_REVEALED_IMAGES`](super::limits::MAX_REVEALED_IMAGES). They
    /// are fetched and drawn like the images of a window that shows all
    /// of them. Kept while the client runs, and nowhere else.
    pub revealed: Vec<(u64, PictureHash)>,
    /// Somebody looks at the window: it is shown and has the focus. What
    /// arrives while nobody looks is not read. The shell says so; without
    /// a shell that does, somebody always looks.
    pub attended: bool,
    /// The window is on the screen: not hidden in the tray and not
    /// minimised, whether or not it has the focus. The saved parties are
    /// asked how they are only while it is, and a stream is watched and
    /// its pictures are copied only while it is. The shell says so;
    /// without a shell that does, the window is always on the screen.
    pub shown: bool,
    /// What the window has of the shell's updater, in a client that has one.
    pub updates: Option<UpdatesView>,
    /// The stream of the room that is on show full size: the one stream
    /// the window watches, while its room is in view.
    pub stream: Option<StreamOnShow>,
    /// The share of the user whose diagnostics card is open over the
    /// tiles of the room. It closes when a stream takes the place of the
    /// tiles, and with the share.
    pub share_diagnostics: Option<VideoKind>,
    /// The share dialog, while it is open.
    pub share: Option<SharePick>,
    /// The camera menu, while it is open.
    pub camera: Option<CameraPick>,
    /// The music menu, while it is open.
    pub music: Option<MusicPick>,
    /// The corner the small picture of a camera rests in, on whichever
    /// stream has one: where the user last let it go. Kept while the
    /// client runs.
    pub camera_corner: Corner,
    pub admin: AdminView,
}

/// The mention the composer is writing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MentionAsk {
    /// Where it stands in the text, and what was typed of it.
    pub query: MentionQuery,
    /// The row of the list that Enter takes.
    pub selected: usize,
    /// The user closed the list: it stays closed for this mention.
    pub closed: bool,
}

/// A mention that was taken from the list: the text it reads in the
/// What the composer held in a chat that was left: its text, the message
/// it answered, and the mentions taken for the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptDraft {
    pub text: String,
    pub replying: Option<ReplyDraft>,
    pub picked: Vec<Picked>,
}

/// composer, and who it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picked {
    /// `@` and the name, as the composer shows it.
    pub text: String,
    pub target: MentionTarget,
    /// Whether the message says so in the list of who it mentions. A
    /// place in a message that is being changed, which names somebody
    /// the message did not list, stays as it was: it is shown, and
    /// notifies nobody.
    pub notify: bool,
}

/// A notice and the moment it leaves.
#[derive(Clone, Debug, PartialEq)]
pub struct TimedToast {
    pub toast: Toast,
    /// Milliseconds since the Unix epoch.
    pub expires_ms: i64,
}

/// The window's own part of the party settings.
#[derive(Clone, Debug, PartialEq)]
pub struct AdminView {
    /// The texts of the fields, as their inputs hold them.
    pub name: String,
    pub description: String,
    pub member_search: String,
    pub channel_name: String,
    pub channel_topic: String,
    /// The role in the editor, as the user has edited it.
    pub role_draft: Option<Role>,
    /// What the user typed into the name field of the role editor since
    /// the draft was last made: the name of the draft once there is one.
    pub role_name_typed: Option<String>,
    pub member_filter: MemberFilter,
    pub role_filter: Option<RoleId>,
    /// The member whose menu is open on the Members page.
    pub member_menu: Option<u64>,
    pub code_filter: CodeFilter,
    /// The join code that was just created, shown in full this once.
    pub created: Option<NewJoinCode>,
    pub audit_filter: AuditFilter,
    /// The channel in the editor of the Channels page.
    pub channel: Option<AdminChannel>,
    /// The role whose overrides the Channels page shows.
    pub override_target: Option<RoleId>,
    /// Roles the user added to the overrides of the channel in the editor
    /// that do not override anything there yet.
    pub extra_overrides: Vec<RoleId>,
    /// The member whose permission the Channels page explains; the user
    /// themself while nobody else was picked.
    pub effective_member: Option<u64>,
    /// The rows the bulk requests brought, by party.
    pub pages: BTreeMap<u64, PartyPages>,
}

/// The rows of the party settings that only a bulk request brings.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PartyPages {
    /// Members beyond the directory the session mirrors, by id.
    pub members: BTreeMap<u64, v2::Member>,
    /// Where the next page of members starts; `None` once the last page
    /// has arrived.
    pub members_after: Option<u64>,
    pub members_loaded: bool,
    /// The party refused the list: the user may not see it.
    pub members_refused: bool,
    /// Newest first.
    pub codes: Vec<v2::JoinCode>,
    pub codes_loaded: bool,
    pub codes_refused: bool,
    /// Newest first.
    pub bans: Vec<v2::Ban>,
    pub bans_loaded: bool,
    pub bans_refused: bool,
    /// Newest first.
    pub audit: Vec<v2::AuditEntry>,
    pub audit_has_older: bool,
    pub audit_loaded: bool,
    pub audit_refused: bool,
    pub stats: Option<v2::FetchServerStatsResult>,
    /// The small numbers the window's rows are known by, for rows whose
    /// identifier does not fit the model's `u32`: join codes and bans.
    pub handles: Handles,
}

/// Small numbers for 64-bit identifiers. A handle is given once and kept as
/// long as the pages of the party are.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Handles {
    by_id: BTreeMap<u64, u32>,
    last: u32,
}

impl Handles {
    /// The handle of `id`, made on first use.
    pub fn of(&mut self, id: u64) -> u32 {
        if let Some(handle) = self.by_id.get(&id) {
            return *handle;
        }
        self.last = self.last.wrapping_add(1);
        self.by_id.insert(id, self.last);
        self.last
    }

    /// The handle of `id`, when it has one.
    pub fn get(&self, id: u64) -> Option<u32> {
        self.by_id.get(&id).copied()
    }

    /// The identifier a handle stands for.
    pub fn id(&self, handle: u32) -> Option<u64> {
        self.by_id
            .iter()
            .find(|(_, given)| **given == handle)
            .map(|(id, _)| *id)
    }
}

impl PartyPages {
    /// Gives every listed join code and ban its handle.
    pub fn name_rows(&mut self) {
        for code in &self.codes {
            self.handles.of(code.id);
        }
        for ban in &self.bans {
            self.handles.of(ban.id);
        }
    }

    /// Keeps each list within [`MAX_PAGE_ROWS`]: the newest rows stay.
    pub fn bound(&mut self) {
        self.codes.truncate(MAX_PAGE_ROWS);
        self.bans.truncate(MAX_PAGE_ROWS);
        self.audit.truncate(MAX_PAGE_ROWS);
        while self.members.len() > MAX_PAGE_ROWS {
            self.members.pop_last();
        }
    }
}

impl Default for AdminView {
    fn default() -> Self {
        Self {
            name: String::new(),
            description: String::new(),
            member_search: String::new(),
            channel_name: String::new(),
            channel_topic: String::new(),
            role_draft: None,
            role_name_typed: None,
            member_filter: MemberFilter::All,
            role_filter: None,
            member_menu: None,
            code_filter: CodeFilter::All,
            created: None,
            audit_filter: AuditFilter::All,
            channel: None,
            override_target: None,
            extra_overrides: Vec::new(),
            effective_member: None,
            pages: BTreeMap::new(),
        }
    }
}

impl ViewState {
    /// The window of a client that has just started: on Home, or on the
    /// first run when there is no identity yet.
    pub fn new(has_identity: bool, display_name: &str) -> Self {
        Self {
            view: View::Home,
            front: None,
            connecting: BTreeSet::new(),
            unreachable: BTreeSet::new(),
            open_when_connected: None,
            settings_page: SettingsPage::default(),
            party_settings: None,
            center: CenterView::Chat,
            fallback_center: CenterView::Chat,
            members_panel_open: true,
            selected_channel: BTreeMap::new(),
            open_menu: None,
            party_menu_open: false,
            channel_menu: None,
            home_menu: None,
            profile_card: None,
            join: None,
            joining: JoinAttempts::default(),
            join_line: None,
            join_asks: 0,
            join_unasked: None,
            trust: None,
            prompt: None,
            key_dialog: None,
            key_cancelled: false,
            key_named: None,
            renaming: None,
            draft: String::new(),
            member_search: String::new(),
            display_name: display_name.to_owned(),
            onboarding: (!has_identity).then(super::route::first_step),
            toasts: Vec::new(),
            last_toast: 0,
            hotkeys: Hotkeys::defaults(),
            camera_preview: false,
            cameras: None,
            crop: None,
            picture_for_party: false,
            open_list: None,
            chat_drawer: None,
            chat_search: String::new(),
            message_menu: None,
            replying: None,
            editing: None,
            highlighted: None,
            mention: None,
            picked: Vec::new(),
            chat_pins: None,
            chat_found: None,
            chat_seen: None,
            kept_drafts: Vec::new(),
            revealed: Vec::new(),
            attended: true,
            shown: true,
            updates: None,
            stream: None,
            share_diagnostics: None,
            share: None,
            camera: None,
            music: None,
            camera_corner: Corner::default(),
            admin: AdminView::default(),
        }
    }

    /// Adds a short notice; the oldest one gives way when there are too
    /// many.
    pub fn toast(&mut self, kind: ToastKind, text: impl Into<String>, now_ms: i64) {
        self.last_toast = self.last_toast.wrapping_add(1);
        let lifetime = i64::try_from(TOAST_LIFETIME.as_millis()).unwrap_or(i64::MAX);
        self.toasts.push(TimedToast {
            toast: Toast {
                id: self.last_toast,
                kind,
                text: text.into(),
            },
            expires_ms: now_ms.saturating_add(lifetime),
        });
        if self.toasts.len() > MAX_TOASTS {
            self.toasts.remove(0);
        }
    }

    /// "Join code copied".
    pub fn done(&mut self, text: impl Into<String>, now_ms: i64) {
        self.toast(ToastKind::Done, text, now_ms);
    }

    /// "Could not reach night.example.org".
    pub fn failed(&mut self, text: impl Into<String>, now_ms: i64) {
        self.toast(ToastKind::Failed, text, now_ms);
    }

    /// Takes the notices away whose time is up. Returns whether one left.
    pub fn expire_toasts(&mut self, now_ms: i64) -> bool {
        let before = self.toasts.len();
        self.toasts.retain(|entry| entry.expires_ms > now_ms);
        self.toasts.len() != before
    }

    /// When the next notice leaves.
    pub fn next_expiry(&self) -> Option<i64> {
        self.toasts.iter().map(|entry| entry.expires_ms).min()
    }

    /// Closes whichever menu or list is open, and the card of a member.
    pub fn close_menus(&mut self) {
        self.open_menu = None;
        self.open_list = None;
        self.party_menu_open = false;
        self.channel_menu = None;
        self.home_menu = None;
        self.profile_card = None;
        self.message_menu = None;
    }

    /// What is about one chat is put away: the window turns to another
    /// channel, or to none. A draft belongs to the channel it was typed
    /// in, and so does what hangs from the header of its chat: the draft,
    /// the answer and the mentions are kept for that chat (`kept_drafts`),
    /// what hangs from the header is not. A message being edited is no
    /// draft: its text is not kept.
    pub fn leave_chat(&mut self) {
        if let Some(seen) = self.chat_seen.take() {
            self.kept_drafts.retain(|(chat, _)| *chat != seen.chat);
            let kept = KeptDraft {
                text: if self.editing.is_some() {
                    String::new()
                } else {
                    core::mem::take(&mut self.draft)
                },
                replying: self.replying.take(),
                picked: core::mem::take(&mut self.picked),
            };
            if !kept.text.is_empty() || kept.replying.is_some() {
                if self.kept_drafts.len() == MAX_KEPT_DRAFTS {
                    self.kept_drafts.remove(0);
                }
                self.kept_drafts.push((seen.chat, kept));
            }
        }
        self.draft.clear();
        self.chat_drawer = None;
        self.chat_search.clear();
        self.message_menu = None;
        self.replying = None;
        self.editing = None;
        self.highlighted = None;
        self.mention = None;
        self.picked.clear();
        self.chat_pins = None;
        self.chat_found = None;
    }

    /// A chat comes on show: its composer holds what was being written in
    /// it when it was left.
    pub fn enter_chat(&mut self, chat: ChatKey) {
        let Some(place) = self.kept_drafts.iter().position(|(kept, _)| *kept == chat) else {
            return;
        };
        let (_, kept) = self.kept_drafts.remove(place);
        self.draft = kept.text;
        self.replying = kept.replying;
        self.picked = kept.picked;
    }

    /// The pages of the party in front.
    pub fn pages(&self) -> Option<&PartyPages> {
        self.admin.pages.get(&self.front?)
    }

    /// The texts are in another language from now on. A dialog that asks for
    /// something may hold the label of a choice, which is looked up when it
    /// is answered and would not be found any more: it closes.
    pub fn language_changed(&mut self) {
        self.prompt = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_oldest_notice_gives_way() {
        let mut view = ViewState::new(true, "Mila");
        for n in 0..5 {
            view.done(format!("notice {n}"), 1000);
        }
        let shown: Vec<_> = view.toasts.iter().map(|entry| entry.toast.id).collect();
        assert_eq!(shown, [3, 4, 5]);
    }

    #[test]
    fn a_notice_leaves_when_its_time_is_up() {
        let mut view = ViewState::new(true, "Mila");
        view.done("first", 1000);
        view.failed("second", 3000);
        let first = view.next_expiry().expect("a notice is on show");
        assert!(!view.expire_toasts(first - 1));
        assert!(view.expire_toasts(first));
        assert_eq!(view.toasts.len(), 1);
        assert_eq!(view.toasts[0].toast.text, "second");
    }

    #[test]
    fn a_handle_stays_with_its_identifier() {
        let mut handles = Handles::default();
        let big = u64::from(u32::MAX) + 77;
        let first = handles.of(big);
        let second = handles.of(5);
        assert_ne!(first, second);
        assert_eq!(handles.of(big), first);
        assert_eq!(handles.id(first), Some(big));
        assert_eq!(handles.id(second), Some(5));
        assert_eq!(handles.id(99), None);
    }
}
