//! What the toolkit holds itself, and how the view state takes it.

use super::ViewState;
use crate::model::{ChatDrawer, KeyDialog, Onboarding, Prompt, Secret, ShellState, VoiceBlockMenu};

/// What the toolkit holds itself and writes without a command: the texts of
/// the inputs, the values of the sliders, and whether a popup is still open.
/// [`ShellModel::snapshot`](crate::ShellModel::snapshot) folds them into the
/// state; this takes them back out.
#[derive(Clone, Debug, PartialEq)]
pub struct Owned {
    /// Code, name and refusal of the join dialog.
    pub join: Option<(Secret<String>, String, Option<String>)>,
    pub onboarding: Option<Onboarding>,
    pub display_name: String,
    pub draft: String,
    pub member_search: String,
    pub open_menu: Option<VoiceBlockMenu>,
    pub party_menu_open: bool,
    pub channel_menu_open: bool,
    pub home_menu_open: bool,
    pub member_menu_open: bool,
    pub list_open: bool,
    pub message_menu_open: bool,
    pub picture_menu_open: bool,
    /// The text of the search field of the chat, while the search is open.
    pub chat_search: Option<String>,
    /// The zoom and the middle of the picture being adjusted.
    pub crop: Option<(i32, (f32, f32))>,
    pub renaming: Option<String>,
    pub prompt_name: Option<String>,
    pub key_dialog_text: Option<Secret<String>>,
    pub card_volume: Option<i32>,
    /// The volume of the stream on show.
    pub stream_volume: Option<i32>,
    pub sensitivity_db: i32,
    pub output_volume: i32,
    pub share_bitrate_mbps: i32,
    pub sound_volume: i32,
    pub admin_name: String,
    pub admin_description: String,
    pub admin_member_search: String,
    pub admin_channel_name: String,
    pub admin_channel_topic: String,
    pub role_name: String,
    pub code_note: String,
}

impl Owned {
    /// What the toolkit holds, out of a snapshot of the view model.
    pub fn of(state: &ShellState) -> Self {
        Self {
            join: state.join.as_ref().map(|dialog| {
                (
                    dialog.code.clone(),
                    dialog.name.clone(),
                    dialog.error.clone(),
                )
            }),
            onboarding: state.onboarding.clone(),
            display_name: state.profile.display_name.clone(),
            draft: state.draft.clone(),
            member_search: state.member_search.clone(),
            open_menu: state.open_menu,
            party_menu_open: state.party_menu_open,
            channel_menu_open: state.channel_menu.is_some(),
            home_menu_open: state.home_menu.is_some(),
            member_menu_open: state.party_admin.members.menu.is_some(),
            list_open: state.open_list.is_some(),
            message_menu_open: state.chat.menu.is_some(),
            picture_menu_open: state.chat.picture_menu.is_some(),
            chat_search: match &state.chat.drawer {
                Some(ChatDrawer::Search(search)) => Some(search.query.clone()),
                _ => None,
            },
            crop: state.crop.as_ref().map(|crop| (crop.zoom, crop.center)),
            renaming: state.renaming.clone(),
            prompt_name: state
                .prompt
                .as_ref()
                .and_then(Prompt::name)
                .map(str::to_owned),
            key_dialog_text: state
                .key_dialog
                .as_ref()
                .and_then(KeyDialog::text)
                .map(|text| text.to_owned().into()),
            card_volume: state.profile_card.as_ref().map(|card| card.volume),
            stream_volume: state.stream_view.as_ref().map(|view| view.volume),
            sensitivity_db: state.voice.sensitivity_db,
            output_volume: state.voice.output_volume,
            share_bitrate_mbps: state.video.share_bitrate_mbps,
            sound_volume: state.app.sound_volume,
            admin_name: state.party_admin.name.clone(),
            admin_description: state.party_admin.description.clone(),
            admin_member_search: state.party_admin.members.search.clone(),
            admin_channel_name: state.party_admin.channels.name.clone(),
            admin_channel_topic: state.party_admin.channels.topic.clone(),
            role_name: state.party_admin.roles.draft.name.clone(),
            code_note: state
                .party_admin
                .join_codes
                .created
                .as_ref()
                .map(|created| created.note.clone())
                .unwrap_or_default(),
        }
    }
}

impl ViewState {
    /// Takes what the toolkit changed by itself since `seen`: the texts of
    /// the inputs, the values of the sliders, and the menus a press outside
    /// them closed. `seen` is what the toolkit held when the core last
    /// looked or last applied a state; it becomes `now`.
    ///
    /// Only what differs from `seen` is taken, so that a change routing made
    /// and the window has not been given yet is not undone by the old text
    /// of a field.
    pub fn absorb(&mut self, seen: &mut Owned, now: Owned) {
        if now.join != seen.join
            && let (Some(dialog), Some((code, name, error))) = (&mut self.join, &now.join)
        {
            dialog.code.clone_from(code);
            dialog.name.clone_from(name);
            // A refusal belongs to the code it was given for: the view
            // model drops it once the code is edited.
            if error.is_none() {
                dialog.error = None;
            }
        }
        if now.onboarding != seen.onboarding {
            match (&mut self.onboarding, &now.onboarding) {
                (Some(Onboarding::Create(mine)), Some(Onboarding::Create(shown))) => {
                    mine.name.clone_from(&shown.name);
                }
                (Some(Onboarding::Restore(mine)), Some(Onboarding::Restore(shown))) => {
                    mine.phrase.clone_from(&shown.phrase);
                    if shown.error.is_none() {
                        mine.error = None;
                    }
                }
                _ => {}
            }
        }
        if now.display_name != seen.display_name {
            self.display_name.clone_from(&now.display_name);
        }
        if now.draft != seen.draft {
            self.draft.clone_from(&now.draft);
        }
        if now.member_search != seen.member_search {
            self.member_search.clone_from(&now.member_search);
        }
        // A popup closes by itself; it never opens by itself.
        if seen.open_menu.is_some() && now.open_menu.is_none() {
            self.open_menu = None;
        }
        if seen.party_menu_open && !now.party_menu_open {
            self.party_menu_open = false;
        }
        if seen.channel_menu_open && !now.channel_menu_open {
            self.channel_menu = None;
        }
        if seen.home_menu_open && !now.home_menu_open {
            self.home_menu = None;
        }
        if seen.member_menu_open && !now.member_menu_open {
            self.admin.member_menu = None;
        }
        if seen.list_open && !now.list_open {
            self.open_list = None;
        }
        if seen.message_menu_open && !now.message_menu_open {
            self.message_menu = None;
        }
        if seen.picture_menu_open && !now.picture_menu_open {
            self.pictures.menu = None;
        }
        if now.chat_search != seen.chat_search
            && let Some(text) = &now.chat_search
        {
            self.chat_search.clone_from(text);
        }
        // The slider and the drag of the picture being adjusted.
        if now.crop != seen.crop
            && let (Some(crop), Some((zoom, center))) = (self.crop.take(), now.crop)
        {
            self.crop = Some(crop.at(zoom, center));
        }
        // The slider of the stream on show holds what the engine has: a
        // slider that moved is set of the engine
        // (`route::slider_settings`), not kept here.
        if now.renaming != seen.renaming
            && let (Some(text), Some(shown)) = (&mut self.renaming, &now.renaming)
        {
            text.clone_from(shown);
        }
        if now.prompt_name != seen.prompt_name
            && let (Some(prompt), Some(name)) = (&mut self.prompt, &now.prompt_name)
        {
            prompt.set_name(name.clone());
        }
        if now.key_dialog_text != seen.key_dialog_text
            && let (Some(dialog), Some(text)) = (&mut self.key_dialog, &now.key_dialog_text)
        {
            dialog.set_text(text.clone().into_inner());
        }
        if now.admin_name != seen.admin_name {
            self.admin.profile.name = Some(now.admin_name.clone());
        }
        if now.admin_description != seen.admin_description {
            self.admin.profile.description = Some(now.admin_description.clone());
        }
        if now.admin_member_search != seen.admin_member_search {
            self.admin
                .member_search
                .clone_from(&now.admin_member_search);
        }
        if now.admin_channel_name != seen.admin_channel_name {
            self.admin.channel_name.clone_from(&now.admin_channel_name);
        }
        if now.admin_channel_topic != seen.admin_channel_topic {
            self.admin
                .channel_topic
                .clone_from(&now.admin_channel_topic);
        }
        if now.role_name != seen.role_name {
            // The name field edits the role in the editor: the draft is
            // made by routing when it is not there yet.
            self.admin.role_name_typed = Some(now.role_name.clone());
        }
        if now.code_note != seen.code_note
            && let Some(created) = &mut self.admin.created
        {
            created.note.clone_from(&now.code_note);
        }
        *seen = now;
    }
}
