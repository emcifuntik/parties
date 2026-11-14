//! The view model of the main window: the [`ShellState`] split into reactive
//! signals, plus the one way out for user intent, [`ShellModel::dispatch`].
//!
//! A view reads a slice with one of the getters during `render`; lurq then
//! re-renders that component, and only it, when the slice changes. Whoever
//! owns the state pushes a new one with [`ShellModel::apply`], from any
//! thread; slices that did not change notify nobody.

use std::sync::{Arc, Mutex, PoisonError};

use lurq::{
    app::events::MouseEvent,
    core::{ElementRef, Signal},
};

use crate::{
    commands::{AdminCommand, Command},
    fixtures::FixtureCore,
    model::{
        AdminChannel, AppSettings, CenterView, ChannelId, Chat, ChatDrawer, CreateIdentity, Home,
        Hotkeys, IdentityCard, JoinDialog, KeyDialog, Keys, ListField, MemberList, Onboarding,
        OpenList, PartyAdmin, PartyCard, PartyHeader, PartySettingsPage, PictureCrop, Profile,
        ProfileCard, Prompt, Reconnecting, ReplyDraft, RestoreIdentity, SelfState, SettingsPage,
        SharePicker, ShellState, StreamView, Switcher, TextChannel, Toast, TrustDialog,
        UpdateNotice, Upload, UserId, VideoSettings, VoiceBlockMenu, VoiceRoom, VoiceSettings,
    },
    theme::LightId,
};

/// Receives the commands of a [`ShellModel`]. It answers, now or later, by
/// calling [`ShellModel::apply`].
pub type CommandHandler = Arc<dyn Fn(&ShellModel, Command) + Send + Sync>;

struct Signals {
    light: Signal<LightId>,
    backdrop_blur: Signal<bool>,
    switcher: Signal<Switcher>,
    update: Signal<Option<UpdateNotice>>,
    /// The first run; the name and the phrase are stale here, their inputs
    /// own them.
    onboarding: Signal<Option<Onboarding>>,
    onboarding_name: Signal<String>,
    onboarding_phrase: Signal<String>,
    home_parties: Signal<Vec<PartyCard>>,
    identity: Signal<IdentityCard>,
    join_code: Signal<String>,
    /// The join dialog; its three texts are stale here, their inputs own
    /// them.
    join: Signal<Option<JoinDialog>>,
    dialog_address: Signal<String>,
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
    /// The profile; its display name is stale here, the text input owns it.
    profile: Signal<Profile>,
    display_name: Signal<String>,
    keys: Signal<Keys>,
    hotkeys: Signal<Hotkeys>,
    app: Signal<AppSettings>,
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
            switcher: Signal::new(state.switcher),
            update: Signal::new(state.update),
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
            join_code: Signal::new(state.home.join_code),
            dialog_address: Signal::new(
                state
                    .join
                    .as_ref()
                    .map(|dialog| dialog.address.clone())
                    .unwrap_or_default(),
            ),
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
            app: Signal::new(state.app),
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
            members: Signal::new(state.members),
            member_search: Signal::new(state.member_search),
            members_panel_open: Signal::new(state.members_panel_open),
            me: Signal::new(state.me),
            stream_menu_open: Signal::new(state.open_menu == Some(VoiceBlockMenu::Stream)),
            presence_menu_open: Signal::new(state.open_menu == Some(VoiceBlockMenu::Presence)),
            party_menu_open: Signal::new(state.party_menu_open),
            channel_menu_open: Signal::new(state.channel_menu.is_some()),
            channel_menu: Signal::new(state.channel_menu),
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
        };
        Self {
            inner: Arc::new(Inner {
                signals,
                handler,
                list_anchors: std::array::from_fn(|_| ElementRef::new()),
            }),
        }
    }

    /// Sends what the user asked for to the owner of the state.
    pub fn dispatch(&self, command: Command) {
        (self.inner.handler)(self, command);
    }

    /// A click handler for a control:
    /// `on_click(model.command(Command::ToggleMute))`. The click stops at the
    /// control, so a clickable row around it does not act as well.
    pub fn command(&self, command: Command) -> impl Fn(MouseEvent) + Send + Sync + 'static {
        let model = self.clone();
        move |event: MouseEvent| {
            event.stop_propagation();
            model.dispatch(command.clone());
        }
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
            switcher: signals.switcher.get_untracked(),
            update: signals.update.get_untracked(),
            onboarding: onboarding_now(
                signals.onboarding.get_untracked(),
                signals.onboarding_name.get_untracked(),
                signals.onboarding_phrase.get_untracked(),
            ),
            home: Home {
                parties: signals.home_parties.get_untracked(),
                identity: signals.identity.get_untracked(),
                join_code: signals.join_code.get_untracked(),
            },
            join: signals.join.get_untracked().map(|stored| {
                Self::dialog_with(
                    stored,
                    signals.dialog_address.get_untracked(),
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
            app: signals.app.get_untracked(),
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
        }
    }

    /// Replaces the state. Only the slices that changed notify their views.
    pub fn apply(&self, state: ShellState) {
        let signals = &self.inner.signals;
        set_if_changed(&signals.light, state.light);
        set_if_changed(&signals.backdrop_blur, state.backdrop_blur);
        set_if_changed(&signals.switcher, state.switcher);
        set_if_changed(&signals.update, state.update);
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
        set_if_changed(&signals.join_code, state.home.join_code);
        if let Some(dialog) = &state.join {
            set_if_changed(&signals.dialog_address, dialog.address.clone());
            set_if_changed(&signals.dialog_code, dialog.code.clone());
            set_if_changed(&signals.dialog_name, dialog.name.clone());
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
        set_if_changed(&signals.app, state.app);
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
    }

    // --- Slices. Reading one during `render` subscribes the component. ---

    pub fn light(&self) -> LightId {
        self.inner.signals.light.get()
    }

    pub fn backdrop_blur(&self) -> bool {
        self.inner.signals.backdrop_blur.get()
    }

    pub fn switcher(&self) -> Switcher {
        self.inner.signals.switcher.get()
    }

    /// The downloaded update the title bar offers, if any.
    pub fn update(&self) -> Option<UpdateNotice> {
        self.inner.signals.update.get()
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

    /// What the App and notifications page shows.
    pub fn app(&self) -> AppSettings {
        self.inner.signals.app.get()
    }

    /// The stored dialog with the texts its inputs hold. A refusal belongs
    /// to the code it was given for: once the code is edited it is gone.
    fn dialog_with(stored: JoinDialog, address: String, code: String, name: String) -> JoinDialog {
        let error = stored.error.filter(|_| stored.code == code);
        JoinDialog {
            address,
            code,
            name,
            error,
            ..stored
        }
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
            Self::dialog_with(
                stored,
                signals.dialog_address.get(),
                signals.dialog_code.get(),
                signals.dialog_name.get(),
            )
        })
    }

    /// The address in the join dialog. The text input edits it in place.
    pub fn join_address_signal(&self) -> Signal<String> {
        self.inner.signals.dialog_address.clone()
    }

    /// The join code in the join dialog. The text input edits it in place.
    pub fn join_code_dialog_signal(&self) -> Signal<String> {
        self.inner.signals.dialog_code.clone()
    }

    /// The name in the join dialog. The text input edits it in place.
    pub fn join_name_signal(&self) -> Signal<String> {
        self.inner.signals.dialog_name.clone()
    }

    /// The join code on Home. The text input edits it in place.
    pub fn join_code_signal(&self) -> Signal<String> {
        self.inner.signals.join_code.clone()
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
