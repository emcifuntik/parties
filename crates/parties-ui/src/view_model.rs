//! The view model of the main window: the [`ShellState`] split into reactive
//! signals, plus the one way out for user intent, [`ShellModel::dispatch`].
//!
//! A view reads a slice with one of the getters during `render`; lurq then
//! re-renders that component, and only it, when the slice changes. Whoever
//! owns the state pushes a new one with [`ShellModel::apply`], from any
//! thread; slices that did not change notify nobody.

use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

use lurq::{
    app::events::{KeyboardEvent, MouseEvent},
    components::TextInputController,
    core::{ElementRef, Signal},
    images::ImageData,
};
use parties_l10n::Language;

use crate::{
    commands::{AdminCommand, Command},
    fixtures::FixtureCore,
    model::{
        AdminChannel, AppSettings, CameraMenu, CenterView, ChannelId, Chat, ChatDrawer,
        CreateIdentity, Diagnostics, Dialog, EmojiGroup, EmojiPicker, EmojiTarget, Home, Hotkeys,
        IdentityCard, JoinDialog, JoinHolds, JoinServer, KeyDialog, Keys, Layer, ListField,
        MemberList, MentionPicker, MessageId, MusicHeard, MusicMenu, Onboarding, OpenList,
        PartyAdmin, PartyCard, PartyHeader, PartyId, PartySettingsPage, PictureCrop, PopOutPlace,
        Popup, Profile, ProfileCard, Prompt, Reconnecting, ReplyDraft, RestoreIdentity, SelfState,
        SettingsPage, SharePicker, ShellState, StorageSettings, StreamSource, StreamView, Switcher,
        TextChannel, Toast, TrustDialog, Upload, UserId, VideoSettings, View, VoiceBlockMenu,
        VoiceRoom, VoiceSettings, WayOut, emoji,
    },
    theme::LightId,
};

/// Receives the commands of a [`ShellModel`]. It answers, now or later, by
/// calling [`ShellModel::apply`].
pub type CommandHandler = Arc<dyn Fn(&ShellModel, Command) + Send + Sync>;

struct Signals {
    light: Signal<LightId>,
    backdrop_blur: Signal<bool>,
    show_chat_images: Signal<bool>,
    reduce_motion: Signal<bool>,
    language: Signal<Language>,
    switcher: Signal<Switcher>,
    /// The first run; the name and the phrase are stale here, their inputs
    /// own them.
    onboarding: Signal<Option<Onboarding>>,
    onboarding_name: Signal<String>,
    onboarding_phrase: Signal<String>,
    home_parties: Signal<Vec<PartyCard>>,
    identity: Signal<IdentityCard>,
    /// The join dialog; its three texts are stale here, their inputs own
    /// them.
    join: Signal<Option<JoinDialog>>,
    dialog_code: Signal<String>,
    dialog_name: Signal<String>,
    trust: Signal<Option<TrustDialog>>,
    settings_page: Signal<SettingsPage>,
    /// The voice settings; its two slider values are stale here, the sliders
    /// own them (`sensitivity`, `output_volume`).
    voice: Signal<VoiceSettings>,
    sensitivity: Signal<i32>,
    output_volume: Signal<i32>,
    /// The video settings; the bitrate is stale here, its slider owns it.
    video: Signal<VideoSettings>,
    share_bitrate: Signal<i32>,
    /// The App settings; the volume of the sounds is stale here, its slider
    /// owns it.
    app: Signal<AppSettings>,
    sound_volume: Signal<i32>,
    /// The profile; its display name is stale here, the text input owns it.
    profile: Signal<Profile>,
    display_name: Signal<String>,
    keys: Signal<Keys>,
    hotkeys: Signal<Hotkeys>,
    storage: Signal<StorageSettings>,
    party: Signal<PartyHeader>,
    party_settings: Signal<Option<PartySettingsPage>>,
    /// The party's settings; the name and the description are stale here,
    /// their inputs own them.
    party_admin: Signal<PartyAdmin>,
    admin_texts: AdminTexts<Signal<String>>,
    /// Whether the menu of a member is open on the Members page. The
    /// stored settings say whose; a popup closes by writing `false` here.
    member_menu_open: Signal<bool>,
    voice_rooms: Signal<Vec<VoiceRoom>>,
    text_channels: Signal<Vec<TextChannel>>,
    selected_channel: Signal<ChannelId>,
    center: Signal<CenterView>,
    /// The watched stream; its volume is stale here, the slider owns it.
    stream_view: Signal<Option<StreamView>>,
    stream_volume: Signal<i32>,
    /// The chat; whether the menu of one of its messages is still open
    /// is in `message_menu_open`: a popup closes by writing `false`.
    chat: Signal<Chat>,
    message_menu_open: Signal<bool>,
    /// What the composer answers or edits: a slice of the chat of its own,
    /// so that a new message does not redraw the composer.
    composer_mode: Signal<ComposerMode>,
    uploads: Signal<Vec<Upload>>,
    /// The text of the search field of the chat, which its input owns.
    chat_search: Signal<String>,
    draft: Signal<String>,
    /// The mention the composer is writing and who it finds: a slice of
    /// its own, so that a key in a mention redraws the list of names and
    /// not the messages.
    mention: Signal<Option<MentionPicker>>,
    members: Signal<MemberList>,
    member_search: Signal<String>,
    members_panel_open: Signal<bool>,
    me: Signal<SelfState>,
    stream_menu_open: Signal<bool>,
    presence_menu_open: Signal<bool>,
    party_menu_open: Signal<bool>,
    /// The channel whose menu is open, and whether it still is: a popup
    /// closes by writing `false`.
    channel_menu: Signal<Option<AdminChannel>>,
    channel_menu_open: Signal<bool>,
    /// The party card of Home whose menu is open, and whether it still is.
    home_menu: Signal<Option<PartyId>>,
    home_menu_open: Signal<bool>,
    /// The card of a member; its volume is stale here, the slider owns it.
    profile_card: Signal<Option<ProfileCard>>,
    card_volume: Signal<i32>,
    /// Whether the user's own name is being edited, and the text of the
    /// field, which its input owns.
    renaming: Signal<bool>,
    rename_text: Signal<String>,
    reconnecting: Signal<Option<Reconnecting>>,
    toasts: Signal<Vec<Toast>>,
    /// The small dialog; the text of its name field is stale here, the
    /// input owns it.
    prompt: Signal<Option<Prompt>>,
    prompt_name: Signal<String>,
    share: Signal<Option<SharePicker>>,
    camera_menu: Signal<Option<CameraMenu>>,
    music_menu: Signal<Option<MusicMenu>>,
    music_heard: Signal<Vec<MusicHeard>>,
    /// The dialog about a key; the text of its field is stale here, the
    /// input owns it.
    key_dialog: Signal<Option<KeyDialog>>,
    key_dialog_text: Signal<String>,
    /// The picture being adjusted; its zoom and its middle are stale
    /// here, the slider and the drag own them.
    crop: Signal<Option<PictureCrop>>,
    crop_zoom: Signal<i32>,
    crop_center: Signal<(f32, f32)>,
    /// The list that is open under its field, and whether it still is: a
    /// popup closes by writing `false`.
    open_list: Signal<Option<OpenList>>,
    list_open: Signal<bool>,
    /// The diagnostics that are on show: a slice of its own, so that a
    /// sample a second draws the diagnostics again and nothing else.
    diagnostics: Signal<Diagnostics>,
    /// The live pictures of the streams on show. Not part of the state: a
    /// frame is not state ([`ShellModel::set_stream_surfaces`]).
    stream_surfaces: Signal<Vec<StreamSurface>>,
    /// The small pictures of what the share dialog lists, while it is
    /// open. Not part of the state, like the live pictures of the
    /// streams ([`ShellModel::set_share_thumbnails`]).
    share_thumbnails: Signal<Vec<ShareThumbnail>>,
    /// The picture of the camera preview of the Video and sharing page,
    /// while the camera delivers one. Outside [`ShellState`] like the
    /// pictures of the streams
    /// ([`ShellModel::set_camera_preview_surface`]).
    camera_preview_surface: Signal<Option<ImageData>>,
    /// Where the small picture of a camera is while it is dragged over
    /// its stream: its top left corner in the stream's area. `None` while
    /// it rests in its corner. Not part of the state: the drag is the
    /// toolkit's until it ends.
    camera_drag: Signal<Option<(f32, f32)>>,
    /// Width and height of the area the watched stream is drawn in, as it
    /// was last laid out: (0, 0) before that. Not part of the state.
    stream_area_size: Signal<(f32, f32)>,
    /// The emoji the user picked last.
    recent_emoji: Signal<Vec<String>>,
    /// The emoji picker, and whether it is still open: a popup closes by
    /// writing `false`. Its search text is its input's. Not part of the
    /// state: nothing but the window knows of the picker, and what is
    /// picked leaves it as a text in the draft or as a command.
    emoji: Signal<Option<EmojiPicker>>,
    emoji_open: Signal<bool>,
    emoji_search: Signal<String>,
    /// Counts the times the keyboard was sent to the composer: the
    /// composer takes it when the count is not the one it last saw. Not
    /// part of the state.
    composer_focus: Signal<u64>,
}

/// A button of the window in the title bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowButton {
    Minimise,
    Maximise,
    Close,
}

/// What a key that the rule of the layers looked at did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyOutcome {
    /// It closed a layer, or went through with a dialog: the key is used
    /// up.
    Done,
    /// The topmost layer stays where it is, on purpose: the key is used
    /// up and nothing under the layer hears of it.
    Stays,
    /// Nothing is open that the key is for: it goes where it would go.
    Nothing,
}

/// Where the live picture of one stream is drawn: a picture of the toolkit
/// whose pixels its owner replaces in place, frame by frame, without the
/// view model hearing of it. The views know a stream by who shares it and
/// what it is.
#[derive(Clone)]
pub struct StreamSurface {
    /// Who shares the stream.
    pub owner: UserId,
    /// A screen or a camera.
    pub source: StreamSource,
    /// The picture. Two surfaces with the same picture are the same.
    pub image: ImageData,
}

impl PartialEq for StreamSurface {
    fn eq(&self, other: &Self) -> bool {
        self.owner == other.owner
            && self.source == other.source
            && self.image.id() == other.image.id()
    }
}

impl std::fmt::Debug for StreamSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamSurface")
            .field("owner", &self.owner)
            .field("source", &self.source)
            .field("size", &(self.image.width(), self.image.height()))
            .finish_non_exhaustive()
    }
}

/// The small picture of one source of the share dialog, and the icon of
/// its application: pictures of the toolkit, made off the window's
/// thread about once a second while the dialog is open. The dialog knows
/// a source by its number ([`ShareSource::id`](crate::model::ShareSource)).
#[derive(Clone)]
pub struct ShareThumbnail {
    /// The source.
    pub id: u32,
    /// What it shows now. `None` while there is no picture of it: it was
    /// not taken yet, the window is minimised and was never seen, or its
    /// content is kept out of captures.
    pub picture: Option<ImageData>,
    /// The icon of its application, for a window that has one.
    pub icon: Option<ImageData>,
}

impl PartialEq for ShareThumbnail {
    fn eq(&self, other: &Self) -> bool {
        let same = |a: &Option<ImageData>, b: &Option<ImageData>| {
            a.as_ref().map(ImageData::id) == b.as_ref().map(ImageData::id)
        };
        self.id == other.id && same(&self.picture, &other.picture) && same(&self.icon, &other.icon)
    }
}

impl std::fmt::Debug for ShareThumbnail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let size =
            |image: &Option<ImageData>| image.as_ref().map(|image| (image.width(), image.height()));
        f.debug_struct("ShareThumbnail")
            .field("id", &self.id)
            .field("picture", &size(&self.picture))
            .field("icon", &size(&self.icon))
            .finish()
    }
}

/// The texts of the party's settings that a text input owns, one value per
/// field: the strings themselves, or the signals that hold them.
#[derive(Clone, Debug, PartialEq)]
pub struct AdminTexts<T> {
    /// The party name and description of Overview.
    pub name: T,
    pub description: T,
    /// The name of the role in the role editor.
    pub role_name: T,
    /// The search of the Members page.
    pub member_search: T,
    /// The note of the join code that was just created.
    pub code_note: T,
    /// The name and topic of the channel in the channel editor.
    pub channel_name: T,
    pub channel_topic: T,
}

impl AdminTexts<String> {
    fn of(admin: &PartyAdmin) -> Self {
        Self {
            name: admin.name.clone(),
            description: admin.description.clone(),
            role_name: admin.roles.draft.name.clone(),
            member_search: admin.members.search.clone(),
            code_note: admin
                .join_codes
                .created
                .as_ref()
                .map(|created| created.note.clone())
                .unwrap_or_default(),
            channel_name: admin.channels.name.clone(),
            channel_topic: admin.channels.topic.clone(),
        }
    }

    /// `admin` with these texts in their fields.
    fn write_to(self, mut admin: PartyAdmin) -> PartyAdmin {
        admin.name = self.name;
        admin.description = self.description;
        admin.roles.draft.name = self.role_name;
        admin.members.search = self.member_search;
        if let Some(created) = &mut admin.join_codes.created {
            created.note = self.code_note;
        }
        admin.channels.name = self.channel_name;
        admin.channels.topic = self.channel_topic;
        admin
    }
}

impl<T> AdminTexts<T> {
    fn as_ref(&self) -> AdminTexts<&T> {
        AdminTexts {
            name: &self.name,
            description: &self.description,
            role_name: &self.role_name,
            member_search: &self.member_search,
            code_note: &self.code_note,
            channel_name: &self.channel_name,
            channel_topic: &self.channel_topic,
        }
    }

    fn map<U>(self, mut f: impl FnMut(T) -> U) -> AdminTexts<U> {
        AdminTexts {
            name: f(self.name),
            description: f(self.description),
            role_name: f(self.role_name),
            member_search: f(self.member_search),
            code_note: f(self.code_note),
            channel_name: f(self.channel_name),
            channel_topic: f(self.channel_topic),
        }
    }

    fn zip<U>(self, other: AdminTexts<U>) -> AdminTexts<(T, U)> {
        AdminTexts {
            name: (self.name, other.name),
            description: (self.description, other.description),
            role_name: (self.role_name, other.role_name),
            member_search: (self.member_search, other.member_search),
            code_note: (self.code_note, other.code_note),
            channel_name: (self.channel_name, other.channel_name),
            channel_topic: (self.channel_topic, other.channel_topic),
        }
    }
}

/// The stored step with the texts its inputs hold. A refusal belongs to the
/// phrase it was given for: once the phrase is edited it is gone.
fn onboarding_now(stored: Option<Onboarding>, name: String, phrase: String) -> Option<Onboarding> {
    stored.map(|step| match step {
        Onboarding::Create(create) => Onboarding::Create(CreateIdentity { name, ..create }),
        Onboarding::Restore(restore) => {
            let error = restore.error.filter(|_| restore.phrase == phrase);
            Onboarding::Restore(RestoreIdentity {
                phrase,
                error,
                ..restore
            })
        }
        backup @ Onboarding::Backup(_) => backup,
    })
}

/// What the composer does besides writing a new message.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ComposerMode {
    #[default]
    Writing,
    /// The next message answers this one.
    Replying(ReplyDraft),
    /// The draft is the text of a message being changed.
    Editing,
}

impl ComposerMode {
    fn of(chat: &Chat) -> Self {
        if chat.editing.is_some() {
            Self::Editing
        } else if let Some(reply) = &chat.replying {
            Self::Replying(reply.clone())
        } else {
            Self::Writing
        }
    }
}

/// The stored chat, without the menu of a message once its popup closed,
/// and with the text its search field holds.
fn chat_now(mut stored: Chat, menu_open: bool, search: String) -> Chat {
    if !menu_open {
        stored.menu = None;
    }
    if let Some(ChatDrawer::Search(open)) = &mut stored.drawer {
        open.query = search;
    }
    stored
}

/// The text of the search of `chat`, while it is open.
fn search_text(chat: &Chat) -> Option<String> {
    match &chat.drawer {
        Some(ChatDrawer::Search(search)) => Some(search.query.clone()),
        _ => None,
    }
}

/// The stored card with the volume its slider holds.
fn card_now(stored: Option<ProfileCard>, volume: i32) -> Option<ProfileCard> {
    stored.map(|card| ProfileCard { volume, ..card })
}

/// The stored picture being adjusted, at the zoom its slider holds and
/// around the middle it was dragged to.
fn crop_now(stored: Option<PictureCrop>, zoom: i32, center: (f32, f32)) -> Option<PictureCrop> {
    stored.map(|crop| crop.at(zoom, center))
}

/// The stored dialog about a key with the text its field holds.
fn key_dialog_now(stored: Option<KeyDialog>, text: String) -> Option<KeyDialog> {
    stored.map(|mut dialog| {
        dialog.set_text(text);
        dialog
    })
}

/// The stored dialog with the text its name field holds.
fn prompt_now(stored: Option<Prompt>, name: String) -> Option<Prompt> {
    stored.map(|mut prompt| {
        prompt.set_name(name);
        prompt
    })
}

/// The stored settings with what the toolkit holds itself: the texts of
/// the fields, and whether the menu of a member is still open.
fn admin_now(stored: PartyAdmin, texts: AdminTexts<String>, menu_open: bool) -> PartyAdmin {
    let mut admin = texts.write_to(stored);
    if !menu_open {
        admin.members.menu = None;
    }
    admin
}

struct Inner {
    signals: Signals,
    handler: CommandHandler,
    /// What the list of each field hangs from, by [`ListField::index`].
    list_anchors: [ElementRef; ListField::ALL.len()],
    /// The area the watched stream is drawn in: the drag of the camera's
    /// small picture reads its size.
    stream_area: ElementRef,
    /// Where the window of a popped-out stream was last, for as long as
    /// the client runs. Not part of the state: the window on the screen
    /// is the shell's, and nothing is drawn from this.
    pop_out_place: Mutex<Option<PopOutPlace>>,
    /// The text field of the composer: the emoji picker puts what is
    /// picked where its caret is.
    composer: TextInputController,
    /// The emoji button of the composer, which the picker hangs from.
    emoji_anchor: ElementRef,
    /// How often the emoji picker was opened: each opening is a picker
    /// of its own ([`ShellModel::emoji_opening`]).
    emoji_openings: AtomicU64,
    /// The buttons of the window in the title bar, in the order of
    /// [`WindowButton`].
    window_buttons: [ElementRef; 3],
    /// Never true: what the closed list of a field follows, so that the
    /// toolkit knows the field for something that opens a list
    /// ([`ShellModel::closed_list_signal`]).
    list_closed: Signal<bool>,
    /// Whether the last thing a person did was a key, and not a press of
    /// the mouse ([`ShellModel::pressed`]).
    by_key: AtomicBool,
    /// Whether the dialog on show, or the menu of a message, was opened by
    /// a key: it gives the keyboard back to what opened it.
    layer_by_key: AtomicBool,
    /// Counts the clicks that took the keyboard from what had it
    /// ([`ShellModel::let_go`]).
    let_go: Signal<u64>,
    /// How much of it was carried out ([`ShellModel::lets_go`]).
    let_go_seen: AtomicU64,
}

/// A cheap handle to the window's state; clones share it.
#[derive(Clone)]
pub struct ShellModel {
    inner: Arc<Inner>,
}

impl PartialEq for ShellModel {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }
}

impl std::fmt::Debug for ShellModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellModel").finish_non_exhaustive()
    }
}

/// A drag of the camera's small picture ends with the picture: when the
/// stream on show has none to draw (the camera ended, the user put it
/// away, another stream came), where the drag had it is forgotten.
fn end_camera_drag(signals: &Signals, view: Option<&StreamView>) {
    let drawn =
        view.is_some_and(|view| !view.popped_out && view.camera.is_some_and(|inset| !inset.hidden));
    if !drawn {
        set_if_changed(&signals.camera_drag, None);
    }
}

/// Writes `value` to `signal` only when it differs, so an unchanged slice
/// re-renders nothing.
fn set_if_changed<T: Clone + PartialEq + Send + Sync + 'static>(signal: &Signal<T>, value: T) {
    if signal.with_untracked(|current| *current != value) {
        signal.set(value);
    }
}

impl ShellModel {
    /// A model that answers commands itself, with the in-memory
    /// [`FixtureCore`]. For tests, screenshots and the example.
    pub fn new(state: ShellState) -> Self {
        let core = Mutex::new(FixtureCore::new());
        Self::with_handler(
            state,
            Arc::new(move |model: &ShellModel, command| {
                let mut state = model.snapshot();
                // A panic in an earlier command cannot leave the fixture core
                // in a state worse than "one command lost", so a poisoned
                // lock is still usable.
                core.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .handle(&mut state, command);
                model.apply(state);
            }),
        )
    }

    /// A model whose commands go to `handler`: the seam for the client core.
    pub fn with_handler(state: ShellState, handler: CommandHandler) -> Self {
        let signals = Signals {
            light: Signal::new(state.light),
            backdrop_blur: Signal::new(state.backdrop_blur),
            show_chat_images: Signal::new(state.show_chat_images),
            reduce_motion: Signal::new(state.reduce_motion),
            language: Signal::new(state.language),
            switcher: Signal::new(state.switcher),
            onboarding_name: Signal::new(match &state.onboarding {
                Some(Onboarding::Create(create)) => create.name.clone(),
                _ => String::new(),
            }),
            onboarding_phrase: Signal::new(match &state.onboarding {
                Some(Onboarding::Restore(restore)) => restore.phrase.clone(),
                _ => String::new(),
            }),
            onboarding: Signal::new(state.onboarding),
            home_parties: Signal::new(state.home.parties),
            identity: Signal::new(state.home.identity),
            dialog_code: Signal::new(
                state
                    .join
                    .as_ref()
                    .map(|dialog| dialog.code.clone())
                    .unwrap_or_default(),
            ),
            dialog_name: Signal::new(
                state
                    .join
                    .as_ref()
                    .map(|dialog| dialog.name.clone())
                    .unwrap_or_default(),
            ),
            join: Signal::new(state.join),
            trust: Signal::new(state.trust),
            settings_page: Signal::new(state.settings_page),
            sensitivity: Signal::new(state.voice.sensitivity_db),
            output_volume: Signal::new(state.voice.output_volume),
            voice: Signal::new(state.voice),
            share_bitrate: Signal::new(state.video.share_bitrate_mbps),
            video: Signal::new(state.video),
            display_name: Signal::new(state.profile.display_name.clone()),
            profile: Signal::new(state.profile),
            keys: Signal::new(state.keys),
            hotkeys: Signal::new(state.hotkeys),
            sound_volume: Signal::new(state.app.sound_volume),
            app: Signal::new(state.app),
            storage: Signal::new(state.storage),
            party: Signal::new(state.party),
            party_settings: Signal::new(state.party_settings),
            admin_texts: AdminTexts::of(&state.party_admin).map(Signal::new),
            member_menu_open: Signal::new(state.party_admin.members.menu.is_some()),
            party_admin: Signal::new(state.party_admin),
            voice_rooms: Signal::new(state.voice_rooms),
            text_channels: Signal::new(state.text_channels),
            selected_channel: Signal::new(state.selected_channel),
            center: Signal::new(state.center),
            stream_volume: Signal::new(state.stream_view.as_ref().map_or(100, |view| view.volume)),
            stream_view: Signal::new(state.stream_view),
            message_menu_open: Signal::new(state.chat.menu.is_some()),
            composer_mode: Signal::new(ComposerMode::of(&state.chat)),
            uploads: Signal::new(state.chat.uploads.clone()),
            chat_search: Signal::new(search_text(&state.chat).unwrap_or_default()),
            chat: Signal::new(state.chat),
            draft: Signal::new(state.draft),
            mention: Signal::new(state.mention),
            members: Signal::new(state.members),
            member_search: Signal::new(state.member_search),
            members_panel_open: Signal::new(state.members_panel_open),
            me: Signal::new(state.me),
            stream_menu_open: Signal::new(state.open_menu == Some(VoiceBlockMenu::Stream)),
            presence_menu_open: Signal::new(state.open_menu == Some(VoiceBlockMenu::Presence)),
            party_menu_open: Signal::new(state.party_menu_open),
            channel_menu_open: Signal::new(state.channel_menu.is_some()),
            channel_menu: Signal::new(state.channel_menu),
            home_menu_open: Signal::new(state.home_menu.is_some()),
            home_menu: Signal::new(state.home_menu),
            card_volume: Signal::new(state.profile_card.as_ref().map_or(100, |card| card.volume)),
            profile_card: Signal::new(state.profile_card),
            renaming: Signal::new(state.renaming.is_some()),
            rename_text: Signal::new(state.renaming.unwrap_or_default()),
            reconnecting: Signal::new(state.reconnecting),
            toasts: Signal::new(state.toasts),
            prompt_name: Signal::new(
                state
                    .prompt
                    .as_ref()
                    .and_then(Prompt::name)
                    .unwrap_or_default()
                    .to_owned(),
            ),
            prompt: Signal::new(state.prompt),
            share: Signal::new(state.share),
            camera_menu: Signal::new(state.camera_menu),
            music_menu: Signal::new(state.music_menu),
            music_heard: Signal::new(state.music_heard),
            key_dialog_text: Signal::new(
                state
                    .key_dialog
                    .as_ref()
                    .and_then(KeyDialog::text)
                    .unwrap_or_default()
                    .to_owned(),
            ),
            key_dialog: Signal::new(state.key_dialog),
            crop_zoom: Signal::new(
                state
                    .crop
                    .as_ref()
                    .map_or(PictureCrop::ZOOM_MIN, |crop| crop.zoom),
            ),
            crop_center: Signal::new(state.crop.as_ref().map_or((0.5, 0.5), |crop| crop.center)),
            crop: Signal::new(state.crop),
            list_open: Signal::new(state.open_list.is_some()),
            open_list: Signal::new(state.open_list),
            diagnostics: Signal::new(state.diagnostics),
            stream_surfaces: Signal::new(Vec::new()),
            share_thumbnails: Signal::new(Vec::new()),
            camera_preview_surface: Signal::new(None),
            camera_drag: Signal::new(None),
            stream_area_size: Signal::new((0.0, 0.0)),
            recent_emoji: Signal::new(state.recent_emoji),
            emoji: Signal::new(None),
            emoji_open: Signal::new(false),
            emoji_search: Signal::new(String::new()),
            composer_focus: Signal::new(0),
        };
        // The toolkit says when the area of the stream was laid out anew;
        // what is drawn by its size is drawn again then.
        let stream_area = ElementRef::new();
        stream_area.observe_rect({
            let size = signals.stream_area_size.clone();
            move |rect| set_if_changed(&size, (rect.width, rect.height))
        });
        Self {
            inner: Arc::new(Inner {
                signals,
                handler,
                list_anchors: std::array::from_fn(|_| ElementRef::new()),
                stream_area,
                pop_out_place: Mutex::new(None),
                composer: TextInputController::new(),
                emoji_anchor: ElementRef::new(),
                emoji_openings: AtomicU64::new(0),
                window_buttons: core::array::from_fn(|_| ElementRef::new()),
                list_closed: Signal::new(false),
                by_key: AtomicBool::new(false),
                layer_by_key: AtomicBool::new(false),
                let_go: Signal::new(0),
                let_go_seen: AtomicU64::new(0),
            }),
        }
    }

    /// Sends what the user asked for to the owner of the state.
    pub fn dispatch(&self, command: Command) {
        // After these the user goes on typing: a press on a button took
        // the keyboard from the text, and it goes back.
        let typing_goes_on = matches!(
            command,
            Command::SendDraft | Command::PickMention(_) | Command::RetryMessage(_)
        );
        (self.inner.handler)(self, command);
        if typing_goes_on {
            self.focus_composer();
        }
    }

    /// A click handler for a control:
    /// `on_click(model.command(Command::ToggleMute))`. The click stops at the
    /// control, so a clickable row around it does not act as well.
    ///
    /// A click of the mouse also takes the keyboard from the text field it
    /// was in; one that Enter or Space made leaves it on the control.
    pub fn command(&self, command: Command) -> impl Fn(MouseEvent) + Send + Sync + 'static {
        let model = self.clone();
        move |event: MouseEvent| {
            event.stop_propagation();
            model.pressed(&event);
            model.let_go(&event);
            model.dispatch(command.clone());
        }
    }

    /// Notes what pressed a control: what opens after it takes the
    /// keyboard only if a key opened it. Every click handler that is not a
    /// [`Self::command`] and opens or closes something says so.
    pub(crate) fn pressed(&self, event: &MouseEvent) {
        self.inner
            .by_key
            .store(event.from_keyboard, Ordering::Relaxed);
    }

    /// Notes that a key went down.
    pub(crate) fn key_pressed(&self) {
        self.inner.by_key.store(true, Ordering::Relaxed);
    }

    /// Whether `event`, a key pressed while no text field has the keyboard,
    /// is one of the global shortcuts, which the platform reads by itself,
    /// or an answer to the Hotkeys page that asks for one. Nothing in the
    /// window reacts to such a key.
    pub(crate) fn is_shortcut(&self, event: &KeyboardEvent) -> bool {
        let signals = &self.inner.signals;
        let talking = signals
            .me
            .with_untracked(|me| me.room.is_some())
            .then(|| signals.voice.with_untracked(|voice| voice.input_mode));
        let asks = signals
            .switcher
            .with_untracked(|switcher| switcher.view == View::Settings);
        signals.hotkeys.with_untracked(|hotkeys| {
            (asks && hotkeys.capturing.is_some()) || hotkeys.claim(event, talking)
        })
    }

    /// Whether the last thing a person did was a key ([`Self::pressed`]).
    pub(crate) fn pressed_by_key(&self) -> bool {
        self.inner.by_key.load(Ordering::Relaxed)
    }

    /// Takes the keyboard from whatever has it, after a click of the mouse:
    /// a control is no text field, and what is typed after a click on one
    /// is not for the field the caret was in. Nothing after a key.
    pub(crate) fn let_go(&self, event: &MouseEvent) {
        if !event.from_keyboard {
            self.inner.let_go.update(|count| *count += 1);
        }
    }

    /// Whether a key opened the dialog on show, or the menu of a message.
    pub(crate) fn layer_by_key(&self) -> bool {
        self.inner.layer_by_key.load(Ordering::Relaxed)
    }

    /// Whether the keyboard was let go of ([`Self::let_go`]) since this was
    /// asked last. The shell follows it and carries it out.
    pub(crate) fn lets_go(&self) -> bool {
        let now = self.inner.let_go.get();
        self.inner.let_go_seen.swap(now, Ordering::Relaxed) != now
    }

    /// Takes back [`Self::let_go`] for a press on what lies over the control
    /// that let go: it hears the press as well.
    pub(crate) fn hold_on(&self) {
        let seen = self.inner.let_go_seen.load(Ordering::Relaxed);
        self.inner.let_go.set(seen);
    }

    /// A click handler for a control of the party's settings.
    pub fn admin(&self, command: AdminCommand) -> impl Fn(MouseEvent) + Send + Sync + 'static {
        self.command(Command::Admin(command))
    }

    /// The whole state as it is now. Does not subscribe the caller.
    pub fn snapshot(&self) -> ShellState {
        let signals = &self.inner.signals;
        ShellState {
            light: signals.light.get_untracked(),
            backdrop_blur: signals.backdrop_blur.get_untracked(),
            show_chat_images: signals.show_chat_images.get_untracked(),
            reduce_motion: signals.reduce_motion.get_untracked(),
            language: signals.language.get_untracked(),
            switcher: signals.switcher.get_untracked(),
            onboarding: onboarding_now(
                signals.onboarding.get_untracked(),
                signals.onboarding_name.get_untracked(),
                signals.onboarding_phrase.get_untracked(),
            ),
            home: Home {
                parties: signals.home_parties.get_untracked(),
                identity: signals.identity.get_untracked(),
            },
            join: signals.join.get_untracked().map(|stored| {
                Self::dialog_with(
                    stored,
                    signals.dialog_code.get_untracked(),
                    signals.dialog_name.get_untracked(),
                )
            }),
            trust: signals.trust.get_untracked(),
            settings_page: signals.settings_page.get_untracked(),
            voice: VoiceSettings {
                sensitivity_db: signals.sensitivity.get_untracked(),
                output_volume: signals.output_volume.get_untracked(),
                ..signals.voice.get_untracked()
            },
            video: VideoSettings {
                share_bitrate_mbps: signals.share_bitrate.get_untracked(),
                ..signals.video.get_untracked()
            },
            profile: Profile {
                display_name: signals.display_name.get_untracked(),
                ..signals.profile.get_untracked()
            },
            keys: signals.keys.get_untracked(),
            hotkeys: signals.hotkeys.get_untracked(),
            app: AppSettings {
                sound_volume: signals.sound_volume.get_untracked(),
                ..signals.app.get_untracked()
            },
            storage: signals.storage.get_untracked(),
            party: signals.party.get_untracked(),
            party_settings: signals.party_settings.get_untracked(),
            party_admin: admin_now(
                signals.party_admin.get_untracked(),
                signals.admin_texts.as_ref().map(Signal::get_untracked),
                signals.member_menu_open.get_untracked(),
            ),
            voice_rooms: signals.voice_rooms.get_untracked(),
            text_channels: signals.text_channels.get_untracked(),
            selected_channel: signals.selected_channel.get_untracked(),
            center: signals.center.get_untracked(),
            stream_view: signals.stream_view.get_untracked().map(|view| StreamView {
                volume: signals.stream_volume.get_untracked(),
                ..view
            }),
            chat: chat_now(
                signals.chat.get_untracked(),
                signals.message_menu_open.get_untracked(),
                signals.chat_search.get_untracked(),
            ),
            draft: signals.draft.get_untracked(),
            mention: signals.mention.get_untracked(),
            members: signals.members.get_untracked(),
            member_search: signals.member_search.get_untracked(),
            members_panel_open: signals.members_panel_open.get_untracked(),
            me: signals.me.get_untracked(),
            open_menu: if signals.stream_menu_open.get_untracked() {
                Some(VoiceBlockMenu::Stream)
            } else if signals.presence_menu_open.get_untracked() {
                Some(VoiceBlockMenu::Presence)
            } else {
                None
            },
            party_menu_open: signals.party_menu_open.get_untracked(),
            channel_menu: signals
                .channel_menu
                .get_untracked()
                .filter(|_| signals.channel_menu_open.get_untracked()),
            home_menu: signals
                .home_menu
                .get_untracked()
                .filter(|_| signals.home_menu_open.get_untracked()),
            profile_card: card_now(
                signals.profile_card.get_untracked(),
                signals.card_volume.get_untracked(),
            ),
            renaming: signals
                .renaming
                .get_untracked()
                .then(|| signals.rename_text.get_untracked()),
            reconnecting: signals.reconnecting.get_untracked(),
            toasts: signals.toasts.get_untracked(),
            prompt: prompt_now(
                signals.prompt.get_untracked(),
                signals.prompt_name.get_untracked(),
            ),
            share: signals.share.get_untracked(),
            camera_menu: signals.camera_menu.get_untracked(),
            music_menu: signals.music_menu.get_untracked(),
            music_heard: signals.music_heard.get_untracked(),
            key_dialog: key_dialog_now(
                signals.key_dialog.get_untracked(),
                signals.key_dialog_text.get_untracked(),
            ),
            crop: crop_now(
                signals.crop.get_untracked(),
                signals.crop_zoom.get_untracked(),
                signals.crop_center.get_untracked(),
            ),
            open_list: signals
                .open_list
                .get_untracked()
                .filter(|_| signals.list_open.get_untracked()),
            diagnostics: signals.diagnostics.get_untracked(),
            recent_emoji: signals.recent_emoji.get_untracked(),
            emoji_picker: signals
                .emoji_open
                .get_untracked()
                .then(|| signals.emoji.get_untracked())
                .flatten()
                .map(|mut picker| {
                    picker.search = signals.emoji_search.get_untracked();
                    picker
                }),
        }
    }

    /// Sends the keyboard back to the composer where what changed from
    /// `signals` to `state` is something after which the user goes on
    /// typing: an answer or an edit begun or given up, another channel, a
    /// file attached or taken off, a dialog or the menu of a message
    /// closed. A dialog or a menu that a key opened gives the keyboard back
    /// to what opened it instead.
    fn follow_typing(&self, state: &ShellState) {
        let signals = &self.inner.signals;
        let dialog_open = self.dialog_open_untracked();
        let menu_open = signals.message_menu_open.get_untracked();
        let gives_back = self.inner.layer_by_key.load(Ordering::Relaxed);
        let dialog_closed = dialog_open && state.dialog().is_none() && !gives_back;
        let menu_closed = menu_open && state.chat.menu.is_none() && !gives_back;
        if (!dialog_open && state.dialog().is_some()) || (!menu_open && state.chat.menu.is_some()) {
            self.inner
                .layer_by_key
                .store(self.pressed_by_key(), Ordering::Relaxed);
        }
        let mode_changed = signals
            .composer_mode
            .with_untracked(|mode| *mode != ComposerMode::of(&state.chat));
        let channel_changed = signals.selected_channel.get_untracked() != state.selected_channel;
        let files_changed = signals
            .uploads
            .with_untracked(|uploads: &Vec<Upload>| uploads.len() != state.chat.uploads.len());
        if dialog_closed || menu_closed || mode_changed || channel_changed || files_changed {
            self.focus_composer();
        }
    }

    /// Replaces the state. Only the slices that changed notify their views.
    pub fn apply(&self, state: ShellState) {
        self.follow_typing(&state);
        let signals = &self.inner.signals;
        set_if_changed(&signals.recent_emoji, state.recent_emoji.clone());
        set_if_changed(&signals.light, state.light);
        set_if_changed(&signals.backdrop_blur, state.backdrop_blur);
        set_if_changed(&signals.show_chat_images, state.show_chat_images);
        set_if_changed(&signals.reduce_motion, state.reduce_motion);
        set_if_changed(&signals.language, state.language);
        set_if_changed(&signals.switcher, state.switcher);
        match &state.onboarding {
            Some(Onboarding::Create(create)) => {
                set_if_changed(&signals.onboarding_name, create.name.clone());
            }
            Some(Onboarding::Restore(restore)) => {
                set_if_changed(&signals.onboarding_phrase, restore.phrase.clone());
            }
            Some(Onboarding::Backup(_)) | None => {}
        }
        set_if_changed(&signals.onboarding, state.onboarding);
        set_if_changed(&signals.home_parties, state.home.parties);
        set_if_changed(&signals.identity, state.home.identity);
        if let Some(dialog) = &state.join {
            set_if_changed(&signals.dialog_code, dialog.code.clone());
            set_if_changed(&signals.dialog_name, dialog.name.clone());
        } else if signals
            .join
            .with_untracked(|dialog: &Option<JoinDialog>| dialog.is_some())
        {
            // The dialog closes: its field held a join code, which is a
            // secret, and nothing keeps it once nobody looks at it.
            set_if_changed(&signals.dialog_code, String::new());
        }
        set_if_changed(&signals.join, state.join);
        set_if_changed(&signals.trust, state.trust);
        set_if_changed(&signals.settings_page, state.settings_page);
        set_if_changed(&signals.sensitivity, state.voice.sensitivity_db);
        set_if_changed(&signals.output_volume, state.voice.output_volume);
        set_if_changed(&signals.voice, state.voice);
        set_if_changed(&signals.share_bitrate, state.video.share_bitrate_mbps);
        set_if_changed(&signals.video, state.video);
        set_if_changed(&signals.display_name, state.profile.display_name.clone());
        set_if_changed(&signals.profile, state.profile);
        set_if_changed(&signals.keys, state.keys);
        set_if_changed(&signals.hotkeys, state.hotkeys);
        set_if_changed(&signals.sound_volume, state.app.sound_volume);
        set_if_changed(&signals.app, state.app);
        set_if_changed(&signals.storage, state.storage);
        set_if_changed(&signals.party, state.party);
        set_if_changed(&signals.party_settings, state.party_settings);
        signals
            .admin_texts
            .as_ref()
            .zip(AdminTexts::of(&state.party_admin))
            .map(|(signal, text)| set_if_changed(signal, text));
        // Close before the settings say whose menu it is, open after.
        let menu_open = state.party_admin.members.menu.is_some();
        if !menu_open {
            set_if_changed(&signals.member_menu_open, false);
        }
        set_if_changed(&signals.party_admin, state.party_admin);
        set_if_changed(&signals.member_menu_open, menu_open);
        set_if_changed(&signals.voice_rooms, state.voice_rooms);
        set_if_changed(&signals.text_channels, state.text_channels);
        set_if_changed(&signals.selected_channel, state.selected_channel);
        set_if_changed(&signals.center, state.center);
        if let Some(view) = &state.stream_view {
            set_if_changed(&signals.stream_volume, view.volume);
        }
        end_camera_drag(signals, state.stream_view.as_ref());
        set_if_changed(&signals.stream_view, state.stream_view);
        set_if_changed(&signals.composer_mode, ComposerMode::of(&state.chat));
        set_if_changed(&signals.uploads, state.chat.uploads.clone());
        if let Some(query) = search_text(&state.chat) {
            set_if_changed(&signals.chat_search, query);
        }
        // Close before the state says whose menu it is, open after.
        let message_menu_open = state.chat.menu.is_some();
        if !message_menu_open {
            set_if_changed(&signals.message_menu_open, false);
        }
        set_if_changed(&signals.chat, state.chat);
        set_if_changed(&signals.message_menu_open, message_menu_open);
        set_if_changed(&signals.draft, state.draft);
        set_if_changed(&signals.mention, state.mention);
        set_if_changed(&signals.members, state.members);
        set_if_changed(&signals.member_search, state.member_search);
        set_if_changed(&signals.members_panel_open, state.members_panel_open);
        set_if_changed(&signals.me, state.me);
        // Close before opening, so the two menus are never open together,
        // not even between two signal writes.
        let stream = state.open_menu == Some(VoiceBlockMenu::Stream);
        let presence = state.open_menu == Some(VoiceBlockMenu::Presence);
        if !stream {
            set_if_changed(&signals.stream_menu_open, false);
        }
        if !presence {
            set_if_changed(&signals.presence_menu_open, false);
        }
        set_if_changed(&signals.stream_menu_open, stream);
        set_if_changed(&signals.presence_menu_open, presence);
        set_if_changed(&signals.party_menu_open, state.party_menu_open);
        // Close before the state says whose menu it is, open after.
        let channel_menu_open = state.channel_menu.is_some();
        if !channel_menu_open {
            set_if_changed(&signals.channel_menu_open, false);
        }
        set_if_changed(&signals.channel_menu, state.channel_menu);
        set_if_changed(&signals.channel_menu_open, channel_menu_open);
        let home_menu_open = state.home_menu.is_some();
        if !home_menu_open {
            set_if_changed(&signals.home_menu_open, false);
        }
        set_if_changed(&signals.home_menu, state.home_menu);
        set_if_changed(&signals.home_menu_open, home_menu_open);
        if let Some(card) = &state.profile_card {
            set_if_changed(&signals.card_volume, card.volume);
        }
        set_if_changed(&signals.profile_card, state.profile_card);
        if let Some(text) = &state.renaming {
            set_if_changed(&signals.rename_text, text.clone());
        }
        set_if_changed(&signals.renaming, state.renaming.is_some());
        set_if_changed(&signals.reconnecting, state.reconnecting);
        set_if_changed(&signals.toasts, state.toasts);
        if let Some(name) = state.prompt.as_ref().and_then(Prompt::name) {
            set_if_changed(&signals.prompt_name, name.to_owned());
        }
        set_if_changed(&signals.prompt, state.prompt);
        set_if_changed(&signals.share, state.share);
        set_if_changed(&signals.camera_menu, state.camera_menu);
        set_if_changed(&signals.music_menu, state.music_menu);
        set_if_changed(&signals.music_heard, state.music_heard);
        if let Some(text) = state.key_dialog.as_ref().and_then(KeyDialog::text) {
            set_if_changed(&signals.key_dialog_text, text.to_owned());
        }
        set_if_changed(&signals.key_dialog, state.key_dialog);
        if let Some(crop) = &state.crop {
            set_if_changed(&signals.crop_zoom, crop.zoom);
            set_if_changed(&signals.crop_center, crop.center);
        }
        set_if_changed(&signals.crop, state.crop);
        // Close before the state says whose list it is, open after.
        let list_open = state.open_list.is_some();
        if !list_open {
            set_if_changed(&signals.list_open, false);
        }
        set_if_changed(&signals.open_list, state.open_list);
        set_if_changed(&signals.list_open, list_open);
        set_if_changed(&signals.diagnostics, state.diagnostics);
    }

    // --- Slices. Reading one during `render` subscribes the component. ---

    pub fn light(&self) -> LightId {
        self.inner.signals.light.get()
    }

    pub fn backdrop_blur(&self) -> bool {
        self.inner.signals.backdrop_blur.get()
    }

    /// Whether the images of a chat are shown by themselves.
    pub fn show_chat_images(&self) -> bool {
        self.inner.signals.show_chat_images.get()
    }

    /// Whether the user asked for less motion ("Reduce motion").
    pub fn reduce_motion(&self) -> bool {
        self.inner.signals.reduce_motion.get()
    }

    /// The language of the texts. A view needs not ask for it: the tokens
    /// carry it, so that every view is drawn again when it changes.
    pub fn language(&self) -> Language {
        self.inner.signals.language.get()
    }

    pub fn switcher(&self) -> Switcher {
        self.inner.signals.switcher.get()
    }

    /// The step of the first run, with the texts its inputs hold.
    pub fn onboarding(&self) -> Option<Onboarding> {
        let signals = &self.inner.signals;
        onboarding_now(
            signals.onboarding.get(),
            signals.onboarding_name.get(),
            signals.onboarding_phrase.get(),
        )
    }

    /// Whether the first run is on. Cheaper to follow than its step, which
    /// changes with every keystroke.
    pub fn onboarding_shown(&self) -> bool {
        self.inner
            .signals
            .onboarding
            .with(|step: &Option<Onboarding>| step.is_some())
    }

    /// The display name of the first run. The text input edits it in place.
    pub fn onboarding_name_signal(&self) -> Signal<String> {
        self.inner.signals.onboarding_name.clone()
    }

    /// What is typed into the boxes of the recovery phrase. The text input
    /// over them edits it in place.
    pub fn onboarding_phrase_signal(&self) -> Signal<String> {
        self.inner.signals.onboarding_phrase.clone()
    }

    /// The rows of "Your parties" on Home.
    pub fn home_parties(&self) -> Vec<PartyCard> {
        self.inner.signals.home_parties.get()
    }

    pub fn identity(&self) -> IdentityCard {
        self.inner.signals.identity.get()
    }

    /// The page Settings is on.
    pub fn settings_page(&self) -> SettingsPage {
        self.inner.signals.settings_page.get()
    }

    /// The voice settings, with the values the sliders hold right now.
    pub fn voice(&self) -> VoiceSettings {
        let signals = &self.inner.signals;
        VoiceSettings {
            sensitivity_db: signals.sensitivity.get(),
            output_volume: signals.output_volume.get(),
            ..signals.voice.get()
        }
    }

    pub fn party(&self) -> PartyHeader {
        self.inner.signals.party.get()
    }

    /// The page of the party's settings that is open, if any.
    pub fn party_settings(&self) -> Option<PartySettingsPage> {
        self.inner.signals.party_settings.get()
    }

    /// The party's settings, with the texts their fields hold right now.
    pub fn party_admin(&self) -> PartyAdmin {
        let signals = &self.inner.signals;
        admin_now(
            signals.party_admin.get(),
            signals.admin_texts.as_ref().map(Signal::get),
            signals.member_menu_open.get(),
        )
    }

    /// Whether the menu of a member is open. lurq closes a popup by writing
    /// `false` here when the user presses outside it or presses Escape.
    pub fn member_menu_signal(&self) -> Signal<bool> {
        self.inner.signals.member_menu_open.clone()
    }

    /// The text fields of the party's settings. Their inputs edit them in
    /// place.
    pub fn admin_texts(&self) -> &AdminTexts<Signal<String>> {
        &self.inner.signals.admin_texts
    }

    pub fn voice_rooms(&self) -> Vec<VoiceRoom> {
        self.inner.signals.voice_rooms.get()
    }

    pub fn text_channels(&self) -> Vec<TextChannel> {
        self.inner.signals.text_channels.get()
    }

    pub fn selected_channel(&self) -> ChannelId {
        self.inner.signals.selected_channel.get()
    }

    /// What the middle panel of a party shows.
    pub fn center(&self) -> CenterView {
        self.inner.signals.center.get()
    }

    /// The watched stream, with the volume its slider holds right now.
    pub fn stream_view(&self) -> Option<StreamView> {
        let signals = &self.inner.signals;
        signals.stream_view.get().map(|view| StreamView {
            volume: signals.stream_volume.get(),
            ..view
        })
    }

    /// Whether the window draws the watched stream alone, over all of
    /// itself: the stream is to fill the screen, and its room is what the
    /// middle of the window shows. A view that reads it is drawn again
    /// when any of that changes.
    pub fn stream_fullscreen(&self) -> bool {
        let signals = &self.inner.signals;
        signals
            .stream_view
            .with(|view: &Option<StreamView>| view.as_ref().is_some_and(|view| view.fullscreen))
            && !self.onboarding_shown()
            && matches!(signals.switcher.get().view, View::Party(_))
            && signals.party_settings.get().is_none()
            && signals.center.get() == CenterView::Room
    }

    /// Whether the watched stream is in a window of its own. A view that
    /// reads it is drawn again when the stream on show changes.
    pub fn stream_popped_out(&self) -> bool {
        self.inner
            .signals
            .stream_view
            .with(|view: &Option<StreamView>| view.as_ref().is_some_and(|view| view.popped_out))
    }

    /// The area the watched stream is drawn in, for the stream view to
    /// mark: the toolkit then says how large it is.
    pub fn stream_area(&self) -> ElementRef {
        self.inner.stream_area.clone()
    }

    /// Width and height of that area as it was last laid out, in logical
    /// pixels; (0, 0) until it was. A view that reads it is drawn again
    /// when the area changes its size.
    pub fn stream_area_size(&self) -> (f32, f32) {
        self.inner.signals.stream_area_size.get()
    }

    /// Where the camera's small picture is while it is dragged; the drag
    /// edits it in place, and writes `None` when it ends.
    pub fn camera_drag_signal(&self) -> Signal<Option<(f32, f32)>> {
        self.inner.signals.camera_drag.clone()
    }

    /// Where the window of a popped-out stream was when it last moved or
    /// changed its size: a new one opens there. `None` until one was
    /// open. Kept for as long as the client runs.
    pub fn pop_out_place(&self) -> Option<PopOutPlace> {
        *self
            .inner
            .pop_out_place
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Remembers where the window of a popped-out stream is.
    pub fn set_pop_out_place(&self, place: PopOutPlace) {
        *self
            .inner
            .pop_out_place
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(place);
    }

    /// The diagnostics that are on show: the card of the watched stream,
    /// the card of a share of the user, the overlay.
    pub fn diagnostics(&self) -> Diagnostics {
        self.inner.signals.diagnostics.get()
    }

    /// Whether the diagnostics overlay is shown.
    pub fn diagnostics_overlay_shown(&self) -> bool {
        self.inner
            .signals
            .diagnostics
            .with(|diagnostics| diagnostics.overlay.is_some())
    }

    /// The volume of the watched stream in percent. The slider edits it in
    /// place.
    pub fn stream_volume_signal(&self) -> Signal<i32> {
        self.inner.signals.stream_volume.clone()
    }

    pub fn chat(&self) -> Chat {
        let signals = &self.inner.signals;
        // The text of the search field is not followed: typing in it
        // redraws the field, not the chat.
        chat_now(
            signals.chat.get(),
            signals.message_menu_open.get(),
            signals.chat_search.get_untracked(),
        )
    }

    /// The search field of the chat. The text input edits it in place.
    pub fn chat_search_signal(&self) -> Signal<String> {
        self.inner.signals.chat_search.clone()
    }

    /// Whether the menu of a message is open; see
    /// [`Self::stream_menu_signal`].
    pub fn message_menu_signal(&self) -> Signal<bool> {
        self.inner.signals.message_menu_open.clone()
    }

    /// What the composer answers or edits.
    pub fn composer_mode(&self) -> ComposerMode {
        self.inner.signals.composer_mode.get()
    }

    /// The files attached to the message being written.
    pub fn uploads(&self) -> Vec<Upload> {
        self.inner.signals.uploads.get()
    }

    /// The mention the composer is writing, and who it finds.
    pub fn mention(&self) -> Option<MentionPicker> {
        self.inner.signals.mention.get()
    }

    /// [`Self::mention`] for a handler of a key or of an edit: it reads
    /// what is there now and follows nothing.
    pub fn mention_now(&self) -> Option<MentionPicker> {
        self.inner.signals.mention.get_untracked()
    }

    pub fn members(&self) -> MemberList {
        self.inner.signals.members.get()
    }

    pub fn member_search(&self) -> String {
        self.inner.signals.member_search.get()
    }

    pub fn members_panel_open(&self) -> bool {
        self.inner.signals.members_panel_open.get()
    }

    pub fn me(&self) -> SelfState {
        self.inner.signals.me.get()
    }

    pub fn open_menu(&self) -> Option<VoiceBlockMenu> {
        let signals = &self.inner.signals;
        if signals.stream_menu_open.get() {
            Some(VoiceBlockMenu::Stream)
        } else if signals.presence_menu_open.get() {
            Some(VoiceBlockMenu::Presence)
        } else {
            None
        }
    }

    // --- Signals the toolkit writes itself. ---

    /// The composer's text. The text input edits it in place.
    pub fn draft_signal(&self) -> Signal<String> {
        self.inner.signals.draft.clone()
    }

    /// The input sensitivity in dB. The slider edits it in place.
    pub fn sensitivity_signal(&self) -> Signal<i32> {
        self.inner.signals.sensitivity.clone()
    }

    /// The output volume in percent. The slider edits it in place.
    pub fn output_volume_signal(&self) -> Signal<i32> {
        self.inner.signals.output_volume.clone()
    }

    /// The video settings, with the bitrate its slider holds right now.
    pub fn video(&self) -> VideoSettings {
        let signals = &self.inner.signals;
        VideoSettings {
            share_bitrate_mbps: signals.share_bitrate.get(),
            ..signals.video.get()
        }
    }

    /// The bitrate of a screen share in Mbps. The slider edits it in place.
    pub fn share_bitrate_signal(&self) -> Signal<i32> {
        self.inner.signals.share_bitrate.clone()
    }

    /// The profile, with the display name its field holds right now.
    pub fn profile(&self) -> Profile {
        let signals = &self.inner.signals;
        Profile {
            display_name: signals.display_name.get(),
            ..signals.profile.get()
        }
    }

    /// The display name field. The text input edits it in place.
    pub fn display_name_signal(&self) -> Signal<String> {
        self.inner.signals.display_name.clone()
    }

    /// What the Keys page shows.
    pub fn keys(&self) -> Keys {
        self.inner.signals.keys.get()
    }

    /// What the Hotkeys page shows.
    pub fn hotkeys(&self) -> Hotkeys {
        self.inner.signals.hotkeys.get()
    }

    /// What the App and notifications page shows, with the volume its
    /// slider holds right now.
    pub fn app(&self) -> AppSettings {
        let signals = &self.inner.signals;
        AppSettings {
            sound_volume: signals.sound_volume.get(),
            ..signals.app.get()
        }
    }

    /// The version a restart installs, when an update is ready.
    pub fn update_ready(&self) -> Option<String> {
        let updates = self.inner.signals.app.get().updates?;
        updates.state.ready().map(str::to_owned)
    }

    /// The volume of the sounds in percent. The slider edits it in place.
    pub fn sound_volume_signal(&self) -> Signal<i32> {
        self.inner.signals.sound_volume.clone()
    }

    /// What the Storage page shows.
    pub fn storage(&self) -> StorageSettings {
        self.inner.signals.storage.get()
    }

    /// The stored dialog with the texts its inputs hold. A refusal belongs
    /// to the code it was given for: once the code is edited it is gone.
    /// So does what the code holds and what its party answered: both are
    /// the core's to say about the new text, and until it has, the dialog
    /// says nothing about either rather than something about another
    /// code.
    fn dialog_with(stored: JoinDialog, code: String, name: String) -> JoinDialog {
        if stored.code == code {
            return JoinDialog { name, ..stored };
        }
        JoinDialog {
            holds: if code.trim().is_empty() {
                JoinHolds::Nothing
            } else {
                JoinHolds::Unfinished
            },
            server: JoinServer::Unknown,
            code,
            name,
            error: None,
        }
    }

    /// [`Self::dialog_open`] without following it.
    fn dialog_open_untracked(&self) -> bool {
        let signals = &self.inner.signals;
        signals.join.with_untracked(Option::is_some)
            || signals.trust.with_untracked(Option::is_some)
            || signals.prompt.with_untracked(Option::is_some)
            || signals.share.with_untracked(Option::is_some)
            || signals.camera_menu.with_untracked(Option::is_some)
            || signals.music_menu.with_untracked(Option::is_some)
            || signals.key_dialog.with_untracked(Option::is_some)
            || signals.crop.with_untracked(Option::is_some)
    }

    // --- The keys of the layers: one rule, `model::layer`. ---

    /// The signal a popup of the toolkit follows.
    fn popup_signal(&self, popup: Popup) -> &Signal<bool> {
        let signals = &self.inner.signals;
        match popup {
            Popup::List => &signals.list_open,
            Popup::MessageMenu => &signals.message_menu_open,
            Popup::MemberMenu => &signals.member_menu_open,
            Popup::StreamMenu => &signals.stream_menu_open,
            Popup::PresenceMenu => &signals.presence_menu_open,
            Popup::PartyMenu => &signals.party_menu_open,
            Popup::ChannelMenu => &signals.channel_menu_open,
            Popup::HomeMenu => &signals.home_menu_open,
        }
    }

    /// Leaves `layer` the way the rule says.
    fn leave(&self, state: &ShellState, layer: Layer) -> KeyOutcome {
        match state.way_out(layer) {
            WayOut::Command(command) => {
                self.dispatch(command);
                KeyOutcome::Done
            }
            WayOut::Popup(popup) => {
                self.popup_signal(popup).set(false);
                // The menu of a message was in the way of the text.
                if popup == Popup::MessageMenu && !self.layer_by_key() {
                    self.focus_composer();
                }
                KeyOutcome::Done
            }
            WayOut::Stays { .. } => KeyOutcome::Stays,
        }
    }

    /// Escape: closes the topmost layer, and only that one. A layer that
    /// must not be lost to a key stays, and nothing under it closes
    /// either.
    pub fn escape(&self) -> KeyOutcome {
        if self.close_emoji_picker() {
            return KeyOutcome::Done;
        }
        let state = self.snapshot();
        match state.topmost() {
            Some(layer) => self.leave(&state, layer),
            None => KeyOutcome::Nothing,
        }
    }

    /// Enter: goes through with the dialog that is the topmost layer,
    /// where it has a button that does no harm. A dialog without one
    /// keeps the key all the same: Enter is never for what lies under a
    /// dialog.
    pub fn enter(&self) -> KeyOutcome {
        if self.inner.signals.emoji_open.get_untracked() {
            return KeyOutcome::Nothing;
        }
        let state = self.snapshot();
        let Some(Layer::Dialog(dialog)) = state.topmost() else {
            return KeyOutcome::Nothing;
        };
        match state.default_action(dialog) {
            Some(command) => {
                self.dispatch(command);
                KeyOutcome::Done
            }
            None => KeyOutcome::Stays,
        }
    }

    /// A press on the scrim beside the dialog on show: the dialog closes
    /// as Escape closes it, or stays as it stays for Escape.
    pub fn press_beside_dialog(&self) -> KeyOutcome {
        let state = self.snapshot();
        match state.dialog() {
            Some(dialog) => self.leave(&state, Layer::Dialog(dialog)),
            None => KeyOutcome::Nothing,
        }
    }

    /// The dialog on show, for the scrim to know whether a press beside
    /// it closes it: follows the dialogs.
    pub fn dialog_shown(&self) -> Option<Dialog> {
        if !self.dialog_open() {
            return None;
        }
        self.snapshot().dialog()
    }

    /// A button of the window in the title bar. A press on one is never
    /// only the press that closes an open menu or list: the window
    /// closes, or goes to the taskbar, with the one press
    /// ([`Self::closed_list_signal`]).
    pub fn window_button(&self, button: WindowButton) -> ElementRef {
        self.inner.window_buttons[button as usize].clone()
    }

    /// What says "closed" for the list of a field that is not open.
    ///
    /// A press beside an open menu or list only closes it, and is not
    /// given to what it landed on, unless that is something that opens a
    /// menu or a list itself: then the same press opens the other one.
    /// The toolkit knows such a thing by the popup that is declared for
    /// it, open or closed. The one open list is declared where it is
    /// drawn ([`Self::list_open_signal`]); every other field declares its
    /// own, closed, with this.
    pub fn closed_list_signal(&self) -> Signal<bool> {
        self.inner.list_closed.clone()
    }

    // --- The composer and the emoji picker. ---

    /// The text field of the composer: where its caret is, and the way to
    /// put a text there.
    pub fn composer_input(&self) -> TextInputController {
        self.inner.composer.clone()
    }

    /// How often the keyboard was sent to the composer. The composer
    /// follows this and takes the keyboard when it changed.
    pub fn composer_focus(&self) -> u64 {
        self.inner.signals.composer_focus.get()
    }

    /// Sends the keyboard to the composer: the user goes on typing.
    pub fn focus_composer(&self) {
        self.inner
            .signals
            .composer_focus
            .update(|count| *count += 1);
    }

    /// The emoji the user picked last.
    pub fn recent_emoji(&self) -> Vec<String> {
        self.inner.signals.recent_emoji.get()
    }

    /// The emoji picker while it is open, with the text of its search
    /// field as it is right now.
    pub fn emoji(&self) -> Option<EmojiPicker> {
        let signals = &self.inner.signals;
        if !signals.emoji_open.get() {
            return None;
        }
        let mut picker = signals.emoji.get()?;
        picker.search = signals.emoji_search.get();
        Some(picker)
    }

    /// What the emoji picker is open for, without its search: cheaper to
    /// follow than [`Self::emoji`], which changes with every key.
    pub fn emoji_target(&self) -> Option<EmojiTarget> {
        let signals = &self.inner.signals;
        if !signals.emoji_open.get() {
            return None;
        }
        signals
            .emoji
            .with(|picker: &Option<EmojiPicker>| picker.as_ref().map(|picker| picker.target))
    }

    /// Whether the picker is open; see [`Self::stream_menu_signal`].
    pub fn emoji_open_signal(&self) -> Signal<bool> {
        self.inner.signals.emoji_open.clone()
    }

    /// The text of the picker's search field, which its input owns.
    pub fn emoji_search_signal(&self) -> Signal<String> {
        self.inner.signals.emoji_search.clone()
    }

    /// What the picker hangs from when it is for the message being
    /// written: the emoji button of the composer.
    /// Which opening of the picker this is. A picker that opens is a new
    /// one, with its own search field and its own place in its list,
    /// whatever is left of the one before.
    pub fn emoji_opening(&self) -> u64 {
        self.inner.emoji_openings.load(Ordering::Relaxed)
    }

    pub fn emoji_anchor(&self) -> ElementRef {
        self.inner.emoji_anchor.clone()
    }

    fn open_emoji_picker(&self, target: EmojiTarget) {
        let signals = &self.inner.signals;
        // One popup at a time: a menu that is open goes.
        for popup in [Popup::List, Popup::MessageMenu] {
            set_if_changed(self.popup_signal(popup), false);
        }
        set_if_changed(&signals.emoji_open, false);
        self.inner.emoji_openings.fetch_add(1, Ordering::Relaxed);
        signals.emoji_search.set(String::new());
        signals.emoji.set(Some(EmojiPicker::open(
            target,
            signals.recent_emoji.get_untracked(),
        )));
        signals.emoji_open.set(true);
    }

    /// The emoji button of the composer: opens the picker for the message
    /// being written, or closes it when it is open for that.
    pub fn toggle_emoji_picker(&self) {
        let signals = &self.inner.signals;
        let open_for_draft = signals.emoji_open.get_untracked()
            && signals
                .emoji
                .with_untracked(|picker: &Option<EmojiPicker>| {
                    picker
                        .as_ref()
                        .is_some_and(|picker| picker.target == EmojiTarget::Draft)
                });
        if open_for_draft {
            self.close_emoji_picker();
        } else {
            self.open_emoji_picker(EmojiTarget::Draft);
        }
    }

    /// "Add reaction" of the menu of a message: opens the picker for a
    /// reaction to it.
    pub fn open_reaction_picker(&self, message: MessageId) {
        self.open_emoji_picker(EmojiTarget::Reaction(message));
    }

    /// Shows a page of the picker, and ends a search.
    pub fn set_emoji_group(&self, group: EmojiGroup) {
        let signals = &self.inner.signals;
        set_if_changed(&signals.emoji_search, String::new());
        signals.emoji.update(|picker| {
            if let Some(picker) = picker {
                picker.group = group;
            }
        });
    }

    /// Closes the picker and picks nothing. Says whether it was open. The
    /// keyboard goes back to the composer.
    pub fn close_emoji_picker(&self) -> bool {
        let signals = &self.inner.signals;
        if !signals.emoji_open.get_untracked() {
            return false;
        }
        signals.emoji_open.set(false);
        self.focus_composer();
        true
    }

    /// Takes an emoji of the picker: into the message being written,
    /// where the caret of the composer is (at the end of the text when
    /// the field has no caret to give), or as the user's reaction. The
    /// picker closes and the emoji is the first of the recent ones.
    pub fn pick_emoji(&self, picked: &str) {
        let signals = &self.inner.signals;
        if !emoji::is_emoji(picked) {
            return;
        }
        let Some(target) = signals
            .emoji
            .with_untracked(|picker: &Option<EmojiPicker>| picker.as_ref().map(|it| it.target))
            .filter(|_| signals.emoji_open.get_untracked())
        else {
            return;
        };
        signals.emoji_open.set(false);
        match target {
            EmojiTarget::Draft => {
                // A field that is not on show, or in the middle of an
                // input method's composition, takes no text: the emoji
                // goes to the end of what is written.
                if !matches!(self.inner.composer.replace_selection(picked), Ok(true)) {
                    signals.draft.update(|draft| draft.push_str(picked));
                }
            }
            EmojiTarget::Reaction(message) => self.dispatch(Command::React {
                message,
                emoji: picked.to_owned(),
            }),
        }
        self.dispatch(Command::EmojiUsed(picked.to_owned()));
        self.focus_composer();
    }

    /// Whether a dialog is open over the window. Cheaper to follow than
    /// [`Self::join_dialog`], which changes with every keystroke.
    pub fn dialog_open(&self) -> bool {
        let signals = &self.inner.signals;
        signals
            .join
            .with(|dialog: &Option<JoinDialog>| dialog.is_some())
            || signals
                .trust
                .with(|dialog: &Option<TrustDialog>| dialog.is_some())
            || signals
                .prompt
                .with(|prompt: &Option<Prompt>| prompt.is_some())
            || signals
                .share
                .with(|share: &Option<SharePicker>| share.is_some())
            || signals
                .camera_menu
                .with(|menu: &Option<CameraMenu>| menu.is_some())
            || signals
                .music_menu
                .with(|menu: &Option<MusicMenu>| menu.is_some())
            || signals
                .key_dialog
                .with(|dialog: &Option<KeyDialog>| dialog.is_some())
            || signals
                .crop
                .with(|crop: &Option<PictureCrop>| crop.is_some())
    }

    /// The list that is open under its field, if any.
    pub fn open_list(&self) -> Option<OpenList> {
        let signals = &self.inner.signals;
        signals.open_list.get().filter(|_| signals.list_open.get())
    }

    /// Whether a list was opened and its layer has something to follow.
    /// Cheaper to follow than the list.
    pub fn list_shown(&self) -> bool {
        self.inner
            .signals
            .open_list
            .with(|list: &Option<OpenList>| list.is_some())
    }

    /// Whether the list of `field` is open right now, without following
    /// it: for the press on a field that closes its own list.
    pub fn list_open_of(&self, field: ListField) -> bool {
        let signals = &self.inner.signals;
        signals.list_open.get_untracked()
            && signals.open_list.with_untracked(|list: &Option<OpenList>| {
                list.as_ref().is_some_and(|list| list.field == field)
            })
    }

    /// Whether the list is open; see [`Self::stream_menu_signal`].
    pub fn list_open_signal(&self) -> Signal<bool> {
        self.inner.signals.list_open.clone()
    }

    /// What the list of `field` hangs from: the field gives itself this
    /// reference, the list finds the field by it.
    pub fn list_anchor(&self, field: ListField) -> ElementRef {
        self.inner.list_anchors[field.index()].clone()
    }

    /// The picture being adjusted, as its slider and the drag have it
    /// right now.
    pub fn crop(&self) -> Option<PictureCrop> {
        let signals = &self.inner.signals;
        crop_now(
            signals.crop.get(),
            signals.crop_zoom.get(),
            signals.crop_center.get(),
        )
    }

    /// How far the picture being adjusted is zoomed in, in percent. The
    /// slider edits it in place.
    pub fn crop_zoom_signal(&self) -> Signal<i32> {
        self.inner.signals.crop_zoom.clone()
    }

    /// The middle of the frame in the picture being adjusted. Dragging
    /// the picture edits it in place.
    pub fn crop_center_signal(&self) -> Signal<(f32, f32)> {
        self.inner.signals.crop_center.clone()
    }

    /// The dialog about a key, with the text its field holds right now.
    pub fn key_dialog(&self) -> Option<KeyDialog> {
        let signals = &self.inner.signals;
        key_dialog_now(signals.key_dialog.get(), signals.key_dialog_text.get())
    }

    /// The field of the dialog about a key: a name, or a PIN. The text
    /// input edits it in place.
    pub fn key_dialog_text_signal(&self) -> Signal<String> {
        self.inner.signals.key_dialog_text.clone()
    }

    /// The share dialog, while it is open.
    pub fn share(&self) -> Option<SharePicker> {
        self.inner.signals.share.get()
    }

    /// The camera menu, while it is open.
    pub fn camera_menu(&self) -> Option<CameraMenu> {
        self.inner.signals.camera_menu.get()
    }

    /// The music menu, while it is open.
    pub fn music_menu(&self) -> Option<MusicMenu> {
        self.inner.signals.music_menu.get()
    }

    /// How the user hears the music `owner` shares into the room: what
    /// was set, or music nobody has touched.
    pub fn music_heard(&self, owner: UserId) -> MusicHeard {
        self.inner
            .signals
            .music_heard
            .with(|heard: &Vec<MusicHeard>| {
                heard
                    .iter()
                    .find(|row| row.owner == owner)
                    .copied()
                    .unwrap_or(MusicHeard::untouched(owner))
            })
    }

    /// The small dialog with the text its name field holds right now.
    pub fn prompt(&self) -> Option<Prompt> {
        let signals = &self.inner.signals;
        prompt_now(signals.prompt.get(), signals.prompt_name.get())
    }

    /// The name field of the small dialog. The text input edits it in
    /// place.
    pub fn prompt_name_signal(&self) -> Signal<String> {
        self.inner.signals.prompt_name.clone()
    }

    /// The party card of Home whose menu is open, if any.
    pub fn home_menu(&self) -> Option<PartyId> {
        let signals = &self.inner.signals;
        signals
            .home_menu
            .get()
            .filter(|_| signals.home_menu_open.get())
    }

    /// Whether the menu of a party card of Home is open; a popup closes
    /// it by writing `false`.
    pub fn home_menu_signal(&self) -> Signal<bool> {
        self.inner.signals.home_menu_open.clone()
    }

    /// The channel whose menu is open in the channel list, if any.
    pub fn channel_menu(&self) -> Option<AdminChannel> {
        let signals = &self.inner.signals;
        signals
            .channel_menu
            .get()
            .filter(|_| signals.channel_menu_open.get())
    }

    /// Whether the menu of a channel is open; see
    /// [`Self::stream_menu_signal`].
    pub fn channel_menu_signal(&self) -> Signal<bool> {
        self.inner.signals.channel_menu_open.clone()
    }

    /// The open card of a member, with the volume its slider holds.
    pub fn profile_card(&self) -> Option<ProfileCard> {
        let signals = &self.inner.signals;
        card_now(signals.profile_card.get(), signals.card_volume.get())
    }

    /// The member whose card is open. Cheaper to follow than the card,
    /// which changes while its slider moves.
    pub fn profile_card_user(&self) -> Option<UserId> {
        self.inner
            .signals
            .profile_card
            .with(|card: &Option<ProfileCard>| card.as_ref().map(|card| card.user))
    }

    /// The volume of the member of the open card, in percent. The slider
    /// edits it in place.
    pub fn card_volume_signal(&self) -> Signal<i32> {
        self.inner.signals.card_volume.clone()
    }

    /// Whether the user's own name is being edited in the channel list.
    pub fn renaming(&self) -> bool {
        self.inner.signals.renaming.get()
    }

    /// The field that renames the user. The text input edits it in place.
    pub fn rename_signal(&self) -> Signal<String> {
        self.inner.signals.rename_text.clone()
    }

    /// The reconnect the window announces, if one is running.
    pub fn reconnecting(&self) -> Option<Reconnecting> {
        self.inner.signals.reconnecting.get()
    }

    /// The short notices on show, oldest first.
    pub fn toasts(&self) -> Vec<Toast> {
        self.inner.signals.toasts.get()
    }

    /// Whether anything lies over the window without stopping it. Cheaper
    /// to follow than the notices themselves.
    pub fn notices_shown(&self) -> bool {
        let signals = &self.inner.signals;
        signals
            .reconnecting
            .with(|banner: &Option<Reconnecting>| banner.is_some())
            || signals
                .toasts
                .with(|toasts: &Vec<Toast>| !toasts.is_empty())
    }

    /// Whether the menu of the party is open; see
    /// [`Self::stream_menu_signal`].
    pub fn party_menu_signal(&self) -> Signal<bool> {
        self.inner.signals.party_menu_open.clone()
    }

    /// The check of a party's key, while its dialog is open.
    pub fn trust(&self) -> Option<TrustDialog> {
        self.inner.signals.trust.get()
    }

    /// The join dialog with what its inputs hold right now.
    pub fn join_dialog(&self) -> Option<JoinDialog> {
        let signals = &self.inner.signals;
        signals.join.get().map(|stored| {
            Self::dialog_with(stored, signals.dialog_code.get(), signals.dialog_name.get())
        })
    }

    /// The text of the one field of the join dialog: a join code, or its
    /// link. The text input edits it in place, and a link that reaches the
    /// window from outside is put here.
    pub fn join_code_dialog_signal(&self) -> Signal<String> {
        self.inner.signals.dialog_code.clone()
    }

    /// The name in the join dialog. The text input edits it in place.
    pub fn join_name_signal(&self) -> Signal<String> {
        self.inner.signals.dialog_name.clone()
    }

    /// The member search text. The text input edits it in place.
    pub fn member_search_signal(&self) -> Signal<String> {
        self.inner.signals.member_search.clone()
    }

    /// Whether the Stream menu is open. lurq closes a popup by writing
    /// `false` here when the user presses outside it or presses Escape.
    pub fn stream_menu_signal(&self) -> Signal<bool> {
        self.inner.signals.stream_menu_open.clone()
    }

    /// Whether the presence menu is open; see [`Self::stream_menu_signal`].
    pub fn presence_menu_signal(&self) -> Signal<bool> {
        self.inner.signals.presence_menu_open.clone()
    }
}

impl ShellModel {
    /// The level of the microphone on the Voice and audio page, by itself.
    ///
    /// The level changes up to twenty times a second while the page is in
    /// view. An owner of the state gives it here and nowhere else at that
    /// rate: one slice is written, and the rest of the state is neither
    /// made nor compared. May be called from any thread.
    pub fn set_input_level(&self, level: f32) {
        let voice = &self.inner.signals.voice;
        if voice.with_untracked(|voice: &VoiceSettings| voice.input_level != level) {
            // In place: a state applied at the same moment keeps its other
            // fields, whichever of the two is written first.
            voice.update(|voice| voice.input_level = level);
        }
    }
}

impl ShellModel {
    /// The live pictures of the streams on show, by themselves.
    ///
    /// A surface is not part of the state: its pixels change with every
    /// frame of its stream, in place, and nothing here hears of it. This
    /// is written when a stream comes on show or leaves, and when the size
    /// of its picture changes, which makes a new picture; the views that
    /// draw a stream are drawn again then, and only then. May be called
    /// from any thread.
    pub fn set_stream_surfaces(&self, surfaces: Vec<StreamSurface>) {
        set_if_changed(&self.inner.signals.stream_surfaces, surfaces);
    }

    /// The live picture of a stream, when it has one. A view that reads it
    /// is drawn again when the surfaces change.
    pub fn stream_surface(&self, owner: UserId, source: StreamSource) -> Option<ImageData> {
        self.inner.signals.stream_surfaces.with(|surfaces| {
            surfaces
                .iter()
                .find(|surface| surface.owner == owner && surface.source == source)
                .map(|surface| surface.image.clone())
        })
    }

    /// The live pictures there are, as an owner of the state or a test
    /// reads them: nothing follows this read.
    pub fn stream_surfaces(&self) -> Vec<StreamSurface> {
        self.inner.signals.stream_surfaces.get_untracked()
    }

    /// The small pictures of what the share dialog lists, by themselves.
    ///
    /// Not part of the state: they are taken while the dialog is open,
    /// about once a second, and written here when one of them changed;
    /// the dialog is drawn again then, and nothing else. An empty list
    /// when the dialog closes lets go of every picture. May be called
    /// from any thread.
    pub fn set_share_thumbnails(&self, thumbnails: Vec<ShareThumbnail>) {
        set_if_changed(&self.inner.signals.share_thumbnails, thumbnails);
    }

    /// The small picture and the icon of a source of the share dialog,
    /// when it has either. A view that reads it is drawn again when the
    /// pictures change.
    pub fn share_thumbnail(&self, id: u32) -> Option<ShareThumbnail> {
        self.inner.signals.share_thumbnails.with(|thumbnails| {
            thumbnails
                .iter()
                .find(|thumbnail| thumbnail.id == id)
                .cloned()
        })
    }

    /// The small pictures there are, as an owner of the state or a test
    /// reads them: nothing follows this read.
    pub fn share_thumbnails(&self) -> Vec<ShareThumbnail> {
        self.inner.signals.share_thumbnails.get_untracked()
    }

    /// The picture of the camera preview of the Video and sharing page,
    /// by itself, or `None` to take it away.
    ///
    /// Like a surface of a stream it is not part of the state: its
    /// pixels change with every frame of the camera, in place. This is
    /// written when the camera delivers its first picture, when the size
    /// of its picture changes, and when the preview ends. May be called
    /// from any thread.
    pub fn set_camera_preview_surface(&self, picture: Option<ImageData>) {
        let signal = &self.inner.signals.camera_preview_surface;
        // Two pictures of the toolkit with the same id are the same one.
        let id = |picture: &Option<ImageData>| picture.as_ref().map(ImageData::id);
        if signal.with_untracked(|current| id(current) != id(&picture)) {
            signal.set(picture);
        }
    }

    /// The picture of the camera preview, when there is one. A view that
    /// reads it is drawn again when the picture comes or leaves.
    pub fn camera_preview_surface(&self) -> Option<ImageData> {
        self.inner.signals.camera_preview_surface.get()
    }

    /// The same, as an owner of the state or a test reads it: nothing
    /// follows this read.
    pub fn camera_preview_picture(&self) -> Option<ImageData> {
        self.inner.signals.camera_preview_surface.get_untracked()
    }
}

/// Writes `value` to a signal the toolkit writes itself, unless `kept`.
fn set_unless_kept<T: Clone + PartialEq + Send + Sync + 'static>(
    signal: &Signal<T>,
    value: T,
    kept: bool,
) {
    if !kept {
        set_if_changed(signal, value);
    }
}

impl ShellModel {
    /// [`Self::apply`] for an owner of the state that is on another thread
    /// than the window's.
    ///
    /// The toolkit writes some signals itself, on the window's thread and
    /// without a command: the text of an input, the value of a slider,
    /// whether a popup is still open. `base` is the [`Self::snapshot`] that
    /// `state` was made from. Such a signal is written only where `state`
    /// differs from `base`, that is where the owner changed it on purpose;
    /// where it does not, the signal is left alone, so that what the user
    /// typed after the snapshot was taken is not written over.
    ///
    /// Every other slice is written as [`Self::apply`] writes it.
    pub fn apply_over(&self, base: &ShellState, state: ShellState) {
        self.follow_typing(&state);
        let signals = &self.inner.signals;
        set_if_changed(&signals.recent_emoji, state.recent_emoji.clone());
        // The toolkit's own signals first, each against what `base` held.
        let name_of = |step: &Option<Onboarding>| match step {
            Some(Onboarding::Create(create)) => Some(create.name.clone()),
            _ => None,
        };
        let phrase_of = |step: &Option<Onboarding>| match step {
            Some(Onboarding::Restore(restore)) => Some(restore.phrase.clone()),
            _ => None,
        };
        if let Some(name) = name_of(&state.onboarding) {
            let kept = name_of(&base.onboarding).as_ref() == Some(&name);
            set_unless_kept(&signals.onboarding_name, name, kept);
        }
        if let Some(phrase) = phrase_of(&state.onboarding) {
            let kept = phrase_of(&base.onboarding).as_ref() == Some(&phrase);
            set_unless_kept(&signals.onboarding_phrase, phrase, kept);
        }
        if let Some(dialog) = &state.join {
            let before = base.join.as_ref();
            set_unless_kept(
                &signals.dialog_code,
                dialog.code.clone(),
                before.is_some_and(|before| before.code == dialog.code),
            );
            set_unless_kept(
                &signals.dialog_name,
                dialog.name.clone(),
                before.is_some_and(|before| before.name == dialog.name),
            );
        } else if base.join.is_some() {
            // The owner of the state closed the dialog: the join code in
            // its field, a secret, goes with it.
            set_if_changed(&signals.dialog_code, String::new());
        }
        set_unless_kept(
            &signals.sensitivity,
            state.voice.sensitivity_db,
            state.voice.sensitivity_db == base.voice.sensitivity_db,
        );
        set_unless_kept(
            &signals.output_volume,
            state.voice.output_volume,
            state.voice.output_volume == base.voice.output_volume,
        );
        set_unless_kept(
            &signals.share_bitrate,
            state.video.share_bitrate_mbps,
            state.video.share_bitrate_mbps == base.video.share_bitrate_mbps,
        );
        set_unless_kept(
            &signals.sound_volume,
            state.app.sound_volume,
            state.app.sound_volume == base.app.sound_volume,
        );
        set_unless_kept(
            &signals.display_name,
            state.profile.display_name.clone(),
            state.profile.display_name == base.profile.display_name,
        );
        signals
            .admin_texts
            .as_ref()
            .zip(AdminTexts::of(&state.party_admin))
            .zip(AdminTexts::of(&base.party_admin))
            .map(|((signal, text), before)| {
                let kept = text == before;
                set_unless_kept(signal, text, kept);
            });
        if let Some(view) = &state.stream_view {
            let kept = base
                .stream_view
                .as_ref()
                .is_some_and(|before| before.volume == view.volume);
            set_unless_kept(&signals.stream_volume, view.volume, kept);
        }
        set_unless_kept(
            &signals.draft,
            state.draft.clone(),
            state.draft == base.draft,
        );
        set_unless_kept(
            &signals.member_search,
            state.member_search.clone(),
            state.member_search == base.member_search,
        );
        if let Some(card) = &state.profile_card {
            let kept = base
                .profile_card
                .as_ref()
                .is_some_and(|before| before.volume == card.volume);
            set_unless_kept(&signals.card_volume, card.volume, kept);
        }
        if let Some(text) = &state.renaming {
            let kept = base.renaming.as_ref() == Some(text);
            set_unless_kept(&signals.rename_text, text.clone(), kept);
        }
        if let Some(name) = state.prompt.as_ref().and_then(Prompt::name) {
            let kept = base.prompt.as_ref().and_then(Prompt::name) == Some(name);
            set_unless_kept(&signals.prompt_name, name.to_owned(), kept);
        }
        if let Some(text) = state.key_dialog.as_ref().and_then(KeyDialog::text) {
            let kept = base.key_dialog.as_ref().and_then(KeyDialog::text) == Some(text);
            set_unless_kept(&signals.key_dialog_text, text.to_owned(), kept);
        }
        if let Some(query) = search_text(&state.chat) {
            let kept = search_text(&base.chat).as_ref() == Some(&query);
            set_unless_kept(&signals.chat_search, query, kept);
        }
        if let Some(crop) = &state.crop {
            let before = base.crop.as_ref();
            set_unless_kept(
                &signals.crop_zoom,
                crop.zoom,
                before.is_some_and(|before| before.zoom == crop.zoom),
            );
            set_unless_kept(
                &signals.crop_center,
                crop.center,
                before.is_some_and(|before| before.center == crop.center),
            );
        }

        // The popups: the toolkit closes one by writing `false`. Closing
        // comes before the state says whose popup it is, opening after, as
        // in `apply`.
        let menu_open = state.party_admin.members.menu.is_some();
        let menu_kept = menu_open == base.party_admin.members.menu.is_some();
        let stream = state.open_menu == Some(VoiceBlockMenu::Stream);
        let stream_kept = stream == (base.open_menu == Some(VoiceBlockMenu::Stream));
        let presence = state.open_menu == Some(VoiceBlockMenu::Presence);
        let presence_kept = presence == (base.open_menu == Some(VoiceBlockMenu::Presence));
        let channel_menu_open = state.channel_menu.is_some();
        let channel_menu_kept = channel_menu_open == base.channel_menu.is_some();
        let home_menu_open = state.home_menu.is_some();
        let home_menu_kept = home_menu_open == base.home_menu.is_some();
        let message_menu_open = state.chat.menu.is_some();
        let message_menu_kept = message_menu_open == base.chat.menu.is_some();
        let list_open = state.open_list.is_some();
        let list_kept = list_open == base.open_list.is_some();
        if !menu_open {
            set_unless_kept(&signals.member_menu_open, false, menu_kept);
        }
        if !stream {
            set_unless_kept(&signals.stream_menu_open, false, stream_kept);
        }
        if !presence {
            set_unless_kept(&signals.presence_menu_open, false, presence_kept);
        }
        if !channel_menu_open {
            set_unless_kept(&signals.channel_menu_open, false, channel_menu_kept);
        }
        if !message_menu_open {
            set_unless_kept(&signals.message_menu_open, false, message_menu_kept);
        }
        if !list_open {
            set_unless_kept(&signals.list_open, false, list_kept);
        }

        // Everything the toolkit does not write.
        set_if_changed(&signals.light, state.light);
        set_if_changed(&signals.backdrop_blur, state.backdrop_blur);
        set_if_changed(&signals.show_chat_images, state.show_chat_images);
        set_if_changed(&signals.reduce_motion, state.reduce_motion);
        set_if_changed(&signals.language, state.language);
        set_if_changed(&signals.switcher, state.switcher);
        set_if_changed(&signals.onboarding, state.onboarding);
        set_if_changed(&signals.home_parties, state.home.parties);
        set_if_changed(&signals.identity, state.home.identity);
        set_if_changed(&signals.join, state.join);
        set_if_changed(&signals.trust, state.trust);
        set_if_changed(&signals.settings_page, state.settings_page);
        set_if_changed(&signals.voice, state.voice);
        set_if_changed(&signals.video, state.video);
        set_if_changed(&signals.profile, state.profile);
        set_if_changed(&signals.keys, state.keys);
        set_if_changed(&signals.hotkeys, state.hotkeys);
        set_if_changed(&signals.app, state.app);
        set_if_changed(&signals.storage, state.storage);
        set_if_changed(&signals.party, state.party);
        set_if_changed(&signals.party_settings, state.party_settings);
        set_if_changed(&signals.party_admin, state.party_admin);
        set_if_changed(&signals.voice_rooms, state.voice_rooms);
        set_if_changed(&signals.text_channels, state.text_channels);
        set_if_changed(&signals.selected_channel, state.selected_channel);
        set_if_changed(&signals.center, state.center);
        end_camera_drag(signals, state.stream_view.as_ref());
        set_if_changed(&signals.stream_view, state.stream_view);
        set_if_changed(&signals.composer_mode, ComposerMode::of(&state.chat));
        set_if_changed(&signals.uploads, state.chat.uploads.clone());
        set_if_changed(&signals.chat, state.chat);
        set_if_changed(&signals.mention, state.mention);
        set_if_changed(&signals.members, state.members);
        set_if_changed(&signals.members_panel_open, state.members_panel_open);
        set_if_changed(&signals.me, state.me);
        set_if_changed(&signals.channel_menu, state.channel_menu);
        set_if_changed(&signals.home_menu, state.home_menu);
        set_if_changed(&signals.profile_card, state.profile_card);
        set_if_changed(&signals.renaming, state.renaming.is_some());
        set_if_changed(&signals.reconnecting, state.reconnecting);
        set_if_changed(&signals.toasts, state.toasts);
        set_if_changed(&signals.prompt, state.prompt);
        set_if_changed(&signals.share, state.share);
        set_if_changed(&signals.camera_menu, state.camera_menu);
        set_if_changed(&signals.music_menu, state.music_menu);
        set_if_changed(&signals.music_heard, state.music_heard);
        set_if_changed(&signals.key_dialog, state.key_dialog);
        set_if_changed(&signals.crop, state.crop);
        set_if_changed(&signals.open_list, state.open_list);
        set_if_changed(&signals.diagnostics, state.diagnostics);

        set_unless_kept(&signals.member_menu_open, menu_open, menu_kept);
        set_unless_kept(
            &signals.message_menu_open,
            message_menu_open,
            message_menu_kept,
        );
        set_unless_kept(&signals.list_open, list_open, list_kept);
        set_unless_kept(&signals.stream_menu_open, stream, stream_kept);
        set_unless_kept(&signals.presence_menu_open, presence, presence_kept);
        set_unless_kept(
            &signals.party_menu_open,
            state.party_menu_open,
            state.party_menu_open == base.party_menu_open,
        );
        set_unless_kept(
            &signals.channel_menu_open,
            channel_menu_open,
            channel_menu_kept,
        );
        set_unless_kept(&signals.home_menu_open, home_menu_open, home_menu_kept);
    }
}

#[cfg(test)]
mod apply_over_tests {
    use super::*;
    use crate::fixtures::{
        MESSAGE_SARA, Pictures, glass_crop, glass_home, glass_join, glass_party_settings,
        glass_room, glass_settings, glass_shell, glass_welcome,
    };

    /// The state a few commands lead to from `state`.
    fn after(state: ShellState, commands: &[Command]) -> ShellState {
        let model = ShellModel::new(state);
        for command in commands {
            model.dispatch(command.clone());
        }
        model.snapshot()
    }

    /// With a base that differs, `apply_over` writes what `apply` writes:
    /// a signal that `apply` learns to write and `apply_over` does not
    /// shows here.
    #[test]
    fn it_writes_what_apply_writes_where_the_base_differs() {
        let pictures = Pictures::none();
        let states = [
            glass_shell(&pictures),
            glass_home(&pictures),
            glass_room(&pictures),
            glass_join(&pictures),
            glass_welcome(&pictures),
            glass_party_settings(&pictures, PartySettingsPage::Roles),
            // The picture being adjusted, at a zoom and a middle of its
            // own.
            glass_crop(&pictures),
            // A list open under its field.
            after(
                glass_settings(&pictures, SettingsPage::VideoAndSharing),
                &[Command::OpenList(ListField::CameraFrameRate)],
            ),
            // The menu of a message, an answer under way and a file
            // attached.
            after(
                glass_shell(&pictures),
                &[
                    Command::ReplyTo(MESSAGE_SARA),
                    Command::AttachFile,
                    Command::OpenMessageMenu(MESSAGE_SARA),
                ],
            ),
            // The search of the chat with a text in its field.
            {
                let model = ShellModel::new(glass_shell(&pictures));
                model.dispatch(Command::ToggleSearch);
                model.chat_search_signal().set("camera".to_owned());
                model.dispatch(Command::RunSearch);
                model.snapshot()
            },
        ];
        // Each of the new slices is in one of the states, so that the
        // comparison below is about it.
        assert!(states.iter().any(|state| state.crop.is_some()));
        assert!(states.iter().any(|state| state.open_list.is_some()));
        assert!(states.iter().any(|state| state.chat.menu.is_some()));
        assert!(states.iter().any(|state| state.chat.replying.is_some()));
        assert!(states.iter().any(|state| !state.chat.uploads.is_empty()));
        assert!(
            states
                .iter()
                .any(|state| matches!(&state.chat.drawer, Some(ChatDrawer::Search(search)) if !search.query.is_empty()))
        );
        for (index, from) in states.iter().enumerate() {
            for to in &states {
                let model = ShellModel::new(from.clone());
                let base = model.snapshot();
                model.apply_over(&base, to.clone());
                let over = model.snapshot();
                let plain = ShellModel::new(from.clone());
                plain.apply(to.clone());
                assert_eq!(over, plain.snapshot(), "from state {index}");
            }
        }
    }

    #[test]
    fn what_the_user_typed_after_the_snapshot_is_left_alone() {
        let model = ShellModel::new(glass_shell(&Pictures::none()));
        let base = model.snapshot();
        let mut state = base.clone();
        state.text_channels[0].name = "renamed-by-the-server".to_owned();
        // The user types and closes a menu while the owner works.
        model.draft_signal().set("typed since".to_owned());
        model.member_search_signal().set("jo".to_owned());
        model.sensitivity_signal().set(-12);

        model.apply_over(&base, state);

        let after = model.snapshot();
        assert_eq!(after.text_channels[0].name, "renamed-by-the-server");
        assert_eq!(after.draft, "typed since");
        assert_eq!(after.member_search, "jo");
        assert_eq!(after.voice.sensitivity_db, -12);
    }

    #[test]
    fn what_the_owner_changed_on_purpose_is_written() {
        let model = ShellModel::new(glass_shell(&Pictures::none()));
        model.draft_signal().set("to be sent".to_owned());
        model.party_menu_signal().set(true);
        let base = model.snapshot();
        let mut state = base.clone();
        state.draft.clear();
        state.party_menu_open = false;

        model.apply_over(&base, state);

        let after = model.snapshot();
        assert_eq!(after.draft, "");
        assert!(!after.party_menu_open);
    }

    #[test]
    fn a_popup_the_user_closed_is_not_opened_again() {
        let model = ShellModel::new(glass_shell(&Pictures::none()));
        model.dispatch(Command::TogglePartyMenu);
        let base = model.snapshot();
        assert!(base.party_menu_open);
        // A press outside the menu, after the snapshot.
        model.party_menu_signal().set(false);
        model.apply_over(&base, base.clone());
        assert!(!model.snapshot().party_menu_open);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        fixtures::{CHANNEL_GENERAL, Pictures, glass_shell},
        model::Presence,
    };

    fn model() -> ShellModel {
        ShellModel::new(glass_shell(&Pictures::none()))
    }

    #[test]
    fn snapshot_round_trips_the_state() {
        let state = glass_shell(&Pictures::none());
        assert_eq!(ShellModel::new(state.clone()).snapshot(), state);
    }

    #[test]
    fn dispatch_reaches_the_slices() {
        let model = model();
        model.dispatch(Command::ToggleMute);
        assert!(model.snapshot().me.muted);
        model.dispatch(Command::SelectChannel(CHANNEL_GENERAL));
        assert_eq!(model.snapshot().selected_channel, CHANNEL_GENERAL);
        model.dispatch(Command::SetPresence(Presence::DoNotDisturb));
        assert_eq!(model.snapshot().me.presence, Presence::DoNotDisturb);
    }

    #[test]
    fn opening_one_menu_closes_the_other() {
        let model = model();
        model.dispatch(Command::ToggleStreamMenu);
        assert!(model.stream_menu_signal().get_untracked());
        model.dispatch(Command::TogglePresenceMenu);
        assert!(!model.stream_menu_signal().get_untracked());
        assert!(model.presence_menu_signal().get_untracked());
        // The toolkit closes a popup by writing the signal.
        model.presence_menu_signal().set(false);
        assert_eq!(model.snapshot().open_menu, None);
    }

    #[test]
    fn a_custom_handler_receives_commands() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let model = ShellModel::with_handler(
            glass_shell(&Pictures::none()),
            Arc::new(move |_, command| log.lock().unwrap().push(command)),
        );
        model.dispatch(Command::LeaveRoom);
        assert_eq!(*seen.lock().unwrap(), vec![Command::LeaveRoom]);
        assert!(
            model.snapshot().me.room.is_some(),
            "the handler decides what changes"
        );
    }
}
