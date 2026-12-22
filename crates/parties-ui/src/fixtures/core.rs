//! A stand-in for the client core: it answers every [`Command`] by editing
//! the state in memory, so the fixture window reacts to clicks.
//!
//! This is deliberately naive (no network, no clock, no validation). It
//! exists to exercise the reactive path from a control to the views.

use std::collections::HashMap;

use self::admin::AdminCore;
use super::{
    FIXTURE_FINGERPRINT, FIXTURE_PHRASE, Pictures, camera_menu, crop_of, hardware_key_wait,
    music_menu, other_chat, passkey_links, sample_picture, share_picker,
};
use crate::{
    commands::{AdminCommand, Command},
    model::{
        AdminChannel, Avatar, BackupPhrase, CameraInset, CenterView, ChannelId, Chat,
        CheckedPhrase, Confirm, Corner, CreateIdentity, HardwareKeyName, HotkeyClash, JoinDialog,
        JoinHolds, JoinServer, KeyDialog, KeyEntry, KeyHome, KeyKind, KeyProblem, MAX_TOASTS,
        MessageId, MusicHeard, Nickname, NicknameOf, Onboarding, PHRASE_WORDS, PartyId, PartyLink,
        PartySettingsPage, PictureCrop, Presence, Prompt, RestoreIdentity, RestoreMethod,
        RoomActivity, RoomId, RoomMember, RoomRef, ShareKind, ShellState, StorageSettings,
        StreamSource, StreamView, Streams, Toast, ToastKind, TrustDialog, TrustKind, UpdateState,
        UserId, View, VoiceBlockMenu,
    },
    msg,
};

/// Remembers the chats of the channels that are not in view.
#[derive(Debug)]
pub struct FixtureCore {
    parked_chats: HashMap<ChannelId, Chat>,
    next_message: u64,
    /// The id the last attached file got.
    next_upload: u64,
    /// The pictures of the images that "Show images in chat" took away.
    hidden_pictures: chat::HiddenPictures,
    /// The corner the small picture of a camera rests in, for every stream
    /// that has one: where the user last let it go.
    camera_corner: Corner,
    admin: AdminCore,
}

impl Default for FixtureCore {
    fn default() -> Self {
        Self::new()
    }
}

impl FixtureCore {
    pub fn new() -> Self {
        Self {
            parked_chats: HashMap::new(),
            next_message: 1000,
            next_upload: 100,
            hidden_pictures: chat::HiddenPictures::new(),
            camera_corner: Corner::default(),
            admin: AdminCore::default(),
        }
    }

    /// Applies `command` to `state`.
    pub fn handle(&mut self, state: &mut ShellState, command: Command) {
        // What the open card holds for its member is theirs from now on.
        self.admin.remember_card(state);
        match command {
            Command::ShowView(view) => state.switcher.view = view,
            Command::SelectChannel(channel) => self.select_channel(state, channel),
            Command::JoinRoom(room) => {
                let before = state.me.room.as_ref().map(|own| own.id);
                join_room(state, room);
                let after = state.me.room.as_ref().map(|own| own.id);
                // A stream stays in the room it was shared into.
                if before != after {
                    state.stream_view = None;
                }
                // A room that was joined, or clicked again, comes into view.
                if after.is_some() {
                    state.center = CenterView::Room;
                }
            }
            Command::LeaveRoom => {
                leave_room(state);
                state.center = CenterView::Chat;
                state.stream_view = None;
            }
            Command::ShowRoom => {
                if state.me.room.is_none() {
                    // Nothing to show.
                } else if state.center == CenterView::Room {
                    // Already on the room: back from the stream to its tiles.
                    state.stream_view = None;
                } else {
                    state.center = CenterView::Room;
                }
            }
            Command::ShowChat => state.center = CenterView::Chat,
            Command::WatchStream(owner, source) => {
                watch_stream(state, owner, source, self.camera_corner);
            }
            Command::SetStreamDiagnostics(open) => {
                if let Some(view) = &mut state.stream_view {
                    view.diagnostics_open = open;
                }
            }
            Command::SetShareDiagnostics(source) => super::diagnostics::set_share(state, source),
            Command::SetStreamMuted(muted) => {
                if let Some(view) = &mut state.stream_view {
                    view.muted = muted && view.has_sound;
                }
            }
            // The window draws the stream alone; making the window as
            // large as its screen is the shell's.
            Command::SetStreamFullscreen(on) => {
                let in_view = state.center == CenterView::Room
                    && matches!(state.switcher.view, crate::model::View::Party(_))
                    && state.party_settings.is_none();
                if let Some(view) = &mut state.stream_view {
                    view.fullscreen = on && in_view;
                }
            }
            // The window on the screen is the shell's; the state says that
            // the stream is in one of its own.
            Command::PopOutStream => {
                if let Some(view) = &mut state.stream_view {
                    view.popped_out = true;
                    view.fullscreen = false;
                    view.diagnostics_open = false;
                }
            }
            Command::ReturnStream => {
                if let Some(view) = &mut state.stream_view {
                    view.popped_out = false;
                }
            }
            Command::CloseStream => state.stream_view = None,
            Command::SetStreamCameraShown(shown) => {
                if let Some(inset) = state
                    .stream_view
                    .as_mut()
                    .and_then(|view| view.camera.as_mut())
                {
                    inset.hidden = !shown;
                }
            }
            Command::MoveStreamCamera(corner) => {
                // The corner is remembered for every stream that comes.
                self.camera_corner = corner;
                if let Some(inset) = state
                    .stream_view
                    .as_mut()
                    .and_then(|view| view.camera.as_mut())
                {
                    inset.corner = corner;
                }
            }
            Command::ToggleMute => {
                state.me.muted = !state.me.muted;
                if !state.me.muted {
                    // Speaking while deafened makes no sense: unmuting turns the sound back on.
                    state.me.deafened = false;
                }
                sync_own_activity(state);
            }
            Command::ToggleDeafen => {
                state.me.deafened = !state.me.deafened;
                sync_own_activity(state);
            }
            Command::ToggleStreamMenu => toggle_menu(state, VoiceBlockMenu::Stream),
            Command::TogglePresenceMenu => toggle_menu(state, VoiceBlockMenu::Presence),
            Command::CloseMenus => close_menus(state),
            Command::TogglePartyMenu => {
                let open = !state.party_menu_open;
                close_menus(state);
                state.party_menu_open = open;
            }
            Command::OpenChannelMenu(channel) => {
                close_menus(state);
                state.channel_menu = Some(channel);
            }
            Command::ToggleHomeMenu(party) => {
                let open = state.home_menu != Some(party);
                close_menus(state);
                state.home_menu = open.then_some(party);
            }
            Command::ShowChannelSettings(channel) => {
                close_menus(state);
                if matches!(state.switcher.view, View::Party(_)) {
                    state.party_settings = Some(PartySettingsPage::Channels);
                    self.admin
                        .handle(state, AdminCommand::SelectAdminChannel(channel));
                }
            }
            Command::ToggleProfileCard(user) => {
                let open = state
                    .profile_card
                    .as_ref()
                    .is_some_and(|card| card.user == user);
                close_menus(state);
                if !open {
                    state.profile_card = self.admin.profile_card(state, user);
                }
            }
            Command::SetMutedForMe(muted) => {
                if let Some(card) = &mut state.profile_card {
                    card.muted_for_me = muted;
                }
            }
            Command::CopyMemberFingerprint => {
                if state.profile_card.is_some() {
                    toast(state, ToastKind::Done, msg::copied_fingerprint());
                }
            }
            Command::SetKeyHome(home) => {
                if let Some(Onboarding::Create(create)) = &mut state.onboarding {
                    create.home = home;
                }
            }
            Command::CreateIdentity => create_identity(state),
            Command::ShowRestore => {
                if state.onboarding.is_some() {
                    state.onboarding = Some(Onboarding::Restore(RestoreIdentity::new()));
                }
            }
            Command::BackToCreate => {
                if state.onboarding.is_some() {
                    state.onboarding = Some(first_step());
                }
            }
            Command::UseAnotherIdentity => {
                state.prompt = Some(Prompt::Confirm(Confirm::use_another_identity()));
            }
            Command::SetRestoreMethod(method) => {
                if let Some(Onboarding::Restore(restore)) = &mut state.onboarding {
                    restore.method = method;
                    restore.error = None;
                }
            }
            Command::RestoreIdentity => restore_identity(state),
            Command::SetPhraseWritten(written) => {
                if let Some(Onboarding::Backup(backup)) = &mut state.onboarding {
                    backup.written = written;
                }
            }
            Command::FinishBackup => {
                if matches!(&state.onboarding, Some(Onboarding::Backup(backup)) if backup.written) {
                    enter(state);
                }
            }
            Command::CopyRecoveryPhrase => {
                if matches!(state.onboarding, Some(Onboarding::Backup(_)))
                    || matches!(state.key_dialog, Some(KeyDialog::RecoveryPhrase(_)))
                {
                    toast(state, ToastKind::Done, msg::copied_phrase());
                }
            }
            // The file dialogs belong to the shell.
            Command::ChooseKeyFile | Command::SaveRecoveryPhrase => {}
            Command::ChooseShare(source) => choose_share(state, source),
            // A fixture has no other window.
            Command::ShareActiveWindow => {}
            Command::SetShareKind(kind) => {
                if let Some(share) = &mut state.share {
                    share.tab = kind;
                    // The choice follows the tab: the first of its kind.
                    share.selected = share.listed().first().map(|source| source.id);
                }
            }
            Command::SelectShareSource(id) => {
                if let Some(share) = &mut state.share
                    && share.listed().iter().any(|source| source.id == id)
                {
                    share.selected = Some(id);
                }
            }
            Command::SetShareWithAudio(on) => {
                if let Some(share) = &mut state.share {
                    share.share_audio = on;
                }
            }
            // A fixture has nothing new to find.
            Command::RefreshShareSources => {}
            Command::StartSharing => start_sharing(state),
            Command::CancelShare => state.share = None,
            Command::SelectCamera(id) => {
                if let Some(menu) = &mut state.camera_menu
                    && menu.cameras.iter().any(|camera| camera.id == id)
                {
                    menu.selected = Some(id);
                }
            }
            // A fixture has nothing new to find.
            Command::RefreshCameras => {}
            Command::StartCamera => start_camera(state),
            Command::CloseCameraMenu => state.camera_menu = None,
            Command::SelectMusicSource(id) => {
                if let Some(menu) = &mut state.music_menu
                    && menu.sources.iter().any(|source| source.id == id)
                {
                    menu.selected = Some(id);
                }
            }
            // A fixture has nothing new to find.
            Command::RefreshMusicSources => {}
            Command::StartMusic => {
                // Nothing is chosen: the menu stays.
                if state
                    .music_menu
                    .as_ref()
                    .is_some_and(|menu| menu.chosen().is_some())
                {
                    state.music_menu = None;
                    if state.me.room.is_some() {
                        state.me.streams.set(StreamSource::Music, true);
                    }
                }
            }
            Command::CloseMusicMenu => state.music_menu = None,
            Command::SetMusicMuted(owner, muted) => {
                music_heard(state, owner, |heard| heard.muted = muted);
            }
            Command::SetMusicVolume(owner, volume) => {
                music_heard(state, owner, |heard| {
                    heard.volume = volume.clamp(0, MusicHeard::VOLUME_MAX);
                });
            }
            Command::StartRename => {
                close_menus(state);
                state.renaming = Some(state.me.name.clone());
            }
            Command::CommitRename => commit_rename(state),
            Command::CancelRename => state.renaming = None,
            // A fixture reconnects to nothing: giving up takes the banner
            // away.
            Command::CancelReconnect => state.reconnecting = None,
            Command::DismissToast(id) => state.toasts.retain(|toast| toast.id != id),
            Command::CancelPrompt => state.prompt = None,
            Command::MoveChannel { channel, up } => move_channel(state, channel, up),
            Command::Pick(id) => admin::picks::pick(state, id),
            Command::SetPromptPrivate(private) => {
                if let Some(Prompt::CreateChannel(create)) = &mut state.prompt {
                    create.private = private;
                }
            }
            Command::CreatePartyJoinCode
            | Command::AskCreateChannel { .. }
            | Command::AskRenameChannel(_)
            | Command::AskDeleteChannel(_)
            | Command::AskLeaveParty
            | Command::AskForgetParty(_) => {
                close_menus(state);
                self.admin.ask(state, command);
            }
            Command::AcceptPrompt => {
                // A text channel that was open in the chat and is gone gives
                // its place to another.
                if let Some(channel) = self.admin.accept(state) {
                    self.select_channel(state, channel);
                }
            }
            Command::ToggleStream(source) => {
                // Streams go to a voice room; outside one there is nothing to start.
                if state.me.room.is_some() {
                    let live = state.me.streams.is_live(source);
                    state.me.streams.set(source, !live);
                }
            }
            Command::SetPresence(presence) => {
                set_presence(state, presence);
                state.open_menu = None;
            }
            // A fixture has no files to choose from: the picture the user
            // has is the one to adjust, or the sample when they have none.
            Command::ChangePicture => {
                state.open_menu = None;
                let source = state
                    .me
                    .avatar
                    .picture
                    .clone()
                    .unwrap_or_else(sample_picture);
                state.crop = Some(crop_of(source));
            }
            Command::ChooseAnotherPicture => choose_another_picture(state),
            Command::OpenList(field) => {
                close_menus(state);
                lists::open(state, field);
            }
            Command::ChooseListOption(index) => lists::choose(state, index),
            Command::NudgeCropZoom(by) => {
                if let Some(crop) = state.crop.take() {
                    let (zoom, center) = (crop.zoom.saturating_add(by), crop.center);
                    state.crop = Some(crop.at(zoom, center));
                }
            }
            Command::ResetCrop => {
                if let Some(crop) = state.crop.take() {
                    state.crop = Some(
                        PictureCrop::new(crop.source, (crop.width, crop.height))
                            .for_party(crop.for_party),
                    );
                }
            }
            Command::CancelCrop => state.crop = None,
            Command::SaveCrop => save_crop(state),
            Command::SetLight(light) => state.light = light,
            Command::SetBackdropBlur(blur) => state.backdrop_blur = blur,
            Command::SetReduceMotion(on) => state.reduce_motion = on,
            Command::SetShowChatImages(on) => {
                state.show_chat_images = on;
                // The images of every chat follow at once.
                let hidden = &mut self.hidden_pictures;
                chat::show_images(hidden, &mut state.chat, on);
                for parked in self.parked_chats.values_mut() {
                    chat::show_images(hidden, parked, on);
                }
            }
            Command::ShowSettingsPage(page) => state.settings_page = page,
            Command::ClearPictureCache => {
                StorageSettings::nothing_kept().clone_into(&mut state.storage.pictures_kept);
                state.storage.can_clear = false;
            }
            Command::RemovePicture => {
                state.profile.picture = None;
                set_own_avatar(state, Avatar::monogram(&state.me.name));
            }
            Command::CommitDisplayName => commit_display_name(state),
            Command::RemoveKey(key) => {
                state.keys.remove(key);
            }
            // A fixture has no key to unlock first: the words are shown at
            // once.
            Command::ShowRecoveryPhrase => {
                state.key_dialog = Some(KeyDialog::RecoveryPhrase(
                    FIXTURE_PHRASE.map(str::to_owned).to_vec(),
                ));
            }
            Command::EditPartyName(party) => ask_own_name(state, party),
            Command::AddPasskey => state.key_dialog = Some(KeyDialog::PasskeyIntro),
            // A fixture has no key to insert and touch: the dialog opens on
            // its last step, with the name the key reports.
            Command::AddHardwareKey => {
                state.key_dialog = Some(KeyDialog::NameHardwareKey(HardwareKeyName {
                    name: "YubiKey 5C NFC".to_owned(),
                }));
            }
            Command::KeyDialogAccept => key_dialog_accept(state),
            // Another key, this device, the recovery phrase: each is a flow
            // of its own that starts where this dialog ends.
            Command::KeyDialogAlternative | Command::KeyDialogCancel => state.key_dialog = None,
            Command::SetPinShown(shown) => {
                if let Some(KeyDialog::Pin(pin)) = &mut state.key_dialog {
                    pin.shown = shown;
                }
            }
            Command::SetInputMode(mode) => state.voice.input_mode = mode,
            Command::SetNoiseSuppression(on) => state.voice.noise_suppression = on,
            Command::SetEchoCancellation(on) => state.voice.echo_cancellation = on,
            Command::SetAutomaticGain(on) => state.voice.automatic_gain = on,
            // There are no audio devices behind a fixture: the test of
            // the microphone is on or off, and nothing is heard.
            Command::TestMicrophone => state.voice.microphone_test = !state.voice.microphone_test,
            Command::TestOutput => {}
            Command::SetCameraPreview(on) => state.video.camera_preview = on,
            Command::SetPreferredCodec(codec) => state.video.codec = codec,
            Command::SetShareAudio(on) => state.video.share_audio = on,
            Command::CaptureHotkey(action) => {
                state.hotkeys.capturing = Some(action);
                state.hotkeys.clash = None;
            }
            Command::HotkeyClash {
                action,
                holder,
                keys,
            } => {
                state.hotkeys.capturing = None;
                state.hotkeys.clash = Some(HotkeyClash {
                    action,
                    holder,
                    keys,
                });
            }
            // The fixture keeps the keys as the shell would: the action that
            // keeps them has them, and the other has none.
            Command::KeepHotkeyFor(keep) => {
                if let Some(clash) = state.hotkeys.clash.take()
                    && keep == clash.action
                {
                    state.hotkeys.set(clash.holder, None);
                    state.hotkeys.set(clash.action, Some(clash.keys));
                }
            }
            Command::CancelHotkeyCapture => state.hotkeys.capturing = None,
            Command::SetHotkey(action, keys) => state.hotkeys.set(action, keys),
            Command::ResetHotkeys => state.hotkeys.reset(),
            Command::SetHotkeysHeldBack(held_back) => state.hotkeys.held_back = held_back,
            // The user of a fixture allows whatever they are asked.
            Command::AllowHotkeysEverywhere => state.hotkeys.held_back = false,
            Command::SetAppSwitch(switch, on) => state.app.set(switch, on),
            Command::SetUpdateChannel(channel) => {
                if let Some(updates) = &mut state.app.updates {
                    updates.channel = channel;
                }
            }
            Command::CheckForUpdates => {
                if let Some(updates) = &mut state.app.updates {
                    updates.state = UpdateState::Checking;
                }
            }
            // The restart is not the window's; in a call it asks first.
            Command::RestartToUpdate => {
                let ready = state
                    .app
                    .updates
                    .as_ref()
                    .and_then(|updates| updates.state.ready());
                if let Some(version) = ready
                    && state.me.room.is_some()
                {
                    state.prompt = Some(Prompt::Confirm(Confirm::restart_in_a_call(version)));
                }
            }
            // The log folder opens outside the window.
            Command::OpenLogsFolder => {}
            Command::CycleLight => state.light = state.light.next(),
            Command::ToggleReaction { message, index } => toggle_reaction(state, message, index),
            Command::ToggleMembersPanel => state.members_panel_open = !state.members_panel_open,
            Command::SendDraft => self.send_draft(state),
            Command::OpenMessageMenu(message) => {
                close_menus(state);
                chat::open_menu(state, message);
            }
            Command::ReplyTo(message) => chat::reply_to(state, message),
            Command::CancelReply => state.chat.replying = None,
            Command::EditMessage(message) => chat::edit(state, message),
            Command::CancelEdit => chat::cancel_edit(state),
            Command::React { message, emoji } => {
                state.chat.menu = None;
                chat::react(state, message, &emoji);
            }
            Command::EmojiUsed(emoji) => {
                state.recent_emoji =
                    crate::model::emoji::picked(core::mem::take(&mut state.recent_emoji), &emoji);
            }
            Command::TogglePin(message) => chat::toggle_pin(state, message),
            Command::CopyMessage(message) => chat::copy(state, message),
            Command::AskDeleteMessage(message) => {
                close_menus(state);
                chat::ask_delete(state, message);
            }
            Command::RetryMessage(message) => chat::retry(state, message),
            Command::LoadOlderMessages => chat::load_older(state),
            Command::TogglePinned => chat::toggle_pinned(state),
            Command::ToggleSearch => chat::toggle_search(state),
            Command::RunSearch => chat::run_search(state),
            Command::CloseChatDrawer => state.chat.drawer = None,
            Command::JumpToMessage(message) => chat::jump_to(state, message),
            Command::AttachFile => {
                if chat::attach(state, self.next_upload + 1) {
                    self.next_upload += 1;
                }
            }
            Command::RemoveUpload(id) => state.chat.uploads.retain(|upload| upload.id != id),
            Command::DownloadAttachment(id) => chat::download(state, id),
            Command::CancelDownload(id) => chat::cancel_download(state, id),
            Command::ShowImage(id) => {
                chat::show_image(&mut self.hidden_pictures, &mut state.chat, id);
            }
            Command::SetMentionQuery(query) => chat::set_mention(state, query),
            Command::MoveMention(by) => chat::move_mention(state, by),
            Command::PickMention(place) => chat::pick_mention(state, place),
            Command::CloseMentions => chat::close_mentions(state),
            Command::RetryParty(party) => retry_party(state, party),
            Command::JoinWithCode => open_join(state),
            Command::CancelJoin => state.join = None,
            Command::ContinueJoin => continue_join(state),
            Command::TrustParty => {
                // The party is trusted: the client enters it.
                if state.trust.take().is_some()
                    && let Some(party) = state.switcher.connected
                {
                    state.switcher.view = View::Party(party);
                }
            }
            Command::CancelTrust => state.trust = None,
            Command::SetRememberKey(remember) => {
                if let Some(TrustDialog {
                    kind: TrustKind::FirstContact { remember: kept, .. },
                    ..
                }) = &mut state.trust
                {
                    *kept = remember;
                }
            }
            // The clipboard belongs to the shell; the notice is what a
            // person sees of it.
            Command::CopyFingerprint => toast(state, ToastKind::Done, msg::copied_fingerprint()),
            Command::CopyPartyKey => toast(state, ToastKind::Done, msg::copied_party_key()),
            Command::ShowPartySettings(page) => {
                // The settings belong to the party in view.
                if matches!(state.switcher.view, View::Party(_)) {
                    state.party_settings = Some(page);
                    state.open_menu = None;
                    state.party_admin.members.menu = None;
                }
            }
            Command::ClosePartySettings => state.party_settings = None,
            Command::Admin(command) => {
                self.admin.handle(state, command);
                self.admin.refresh_card(state);
            }
        }
        // The diagnostics follow what is open now: the card of the stream
        // with its button, the overlay with its switch.
        super::diagnostics::sync(state);
    }

    fn select_channel(&mut self, state: &mut ShellState, channel: ChannelId) {
        let Some(target) = state
            .text_channels
            .iter_mut()
            .find(|entry| entry.id == channel)
        else {
            return;
        };
        target.unread = false;
        let target = target.clone();
        state.selected_channel = channel;
        state.center = CenterView::Chat;
        if state.chat.channel == channel {
            return;
        }
        let next = self
            .parked_chats
            .remove(&channel)
            .unwrap_or_else(|| other_chat(&target));
        let previous = std::mem::replace(&mut state.chat, next);
        self.parked_chats.insert(previous.channel, previous);
        // A draft belongs to the channel it was typed in; the fixture drops it.
        state.draft.clear();
        state.mention = None;
    }

    fn send_draft(&mut self, state: &mut ShellState) {
        // A new message takes the next id; an edit needs none.
        if chat::send(state, MessageId(self.next_message + 1)) {
            self.next_message += 1;
        }
    }
}

/// The PIN the fixture's hardware key refuses.
pub const WRONG_PIN: &str = "000000";

fn add_key(state: &mut ShellState, kind: KeyKind, name: &str) {
    let id = state.keys.keys.iter().map(|key| key.id).max().unwrap_or(0) + 1;
    state.keys.keys.push(KeyEntry {
        id,
        kind,
        name: name.to_owned(),
        detail: "Added just now".to_owned(),
    });
}

/// Goes on from the dialog about a key, as the system and the key would
/// answer: a fixture has neither.
fn key_dialog_accept(state: &mut ShellState) {
    let Some(dialog) = state.key_dialog.take() else {
        return;
    };
    state.key_dialog = match dialog {
        // The system answers a wait, not a button.
        waiting @ KeyDialog::Waiting(_) => Some(waiting),
        KeyDialog::PasskeyIntro => {
            add_key(state, KeyKind::Passkey, "Passkey \u{b7} Windows Hello");
            Some(KeyDialog::PasskeyLinked(passkey_links()))
        }
        KeyDialog::PasskeyLinked(_) | KeyDialog::RecoveryPhrase(_) => None,
        KeyDialog::NameHardwareKey(name) => {
            let trimmed = name.name.trim().to_owned();
            if trimmed.is_empty() {
                Some(KeyDialog::NameHardwareKey(name))
            } else {
                add_key(state, KeyKind::HardwareKey, &trimmed);
                None
            }
        }
        KeyDialog::Pin(mut pin) => {
            if pin.pin.is_empty() {
                Some(KeyDialog::Pin(pin))
            } else if pin.pin == WRONG_PIN {
                pin.pin.clear();
                pin.attempts_left = pin.attempts_left.saturating_sub(1);
                Some(KeyDialog::Pin(pin))
            } else {
                None
            }
        }
        // "Try again" starts over where the problem came up.
        KeyDialog::Problem(KeyProblem::PASSKEY_UNSUPPORTED) => Some(KeyDialog::PasskeyIntro),
        KeyDialog::Problem(KeyProblem::NO_HARDWARE_KEY) => {
            Some(KeyDialog::Waiting(hardware_key_wait()))
        }
        // The fixtures show those two problems only.
        KeyDialog::Problem(_) => None,
    };
}

/// The first run is over: the window shows Home.
fn enter(state: &mut ShellState) {
    state.onboarding = None;
    state.switcher.view = View::Home;
}

/// Makes the identity. A key on this device shows its recovery phrase
/// next; the flows of a passkey and of a hardware key are not built, so
/// those enter at once.
fn create_identity(state: &mut ShellState) {
    let Some(Onboarding::Create(create)) = &state.onboarding else {
        return;
    };
    let name = create.name.trim().to_owned();
    if name.is_empty() {
        return;
    }
    let home = create.home;
    state.profile.display_name = name;
    commit_display_name(state);
    // A key on a hardware key has no phrase to write down (doc 13, 6.7).
    if home != KeyHome::HardwareKey {
        state.onboarding = Some(Onboarding::Backup(BackupPhrase {
            words: FIXTURE_PHRASE.map(str::to_owned).to_vec(),
            written: false,
            in_passkey: home == KeyHome::Passkey,
        }));
    } else {
        enter(state);
    }
}

/// Brings the identity back from its phrase. The fixture knows one phrase;
/// the other ways need the system, which a fixture does not have.
fn restore_identity(state: &mut ShellState) {
    let Some(Onboarding::Restore(restore)) = &mut state.onboarding else {
        return;
    };
    if restore.method != RestoreMethod::Phrase {
        return;
    }
    let words = restore.words();
    if words.len() < PHRASE_WORDS {
        restore.error = Some(msg::phrase_word_count().to_owned());
    } else if words != FIXTURE_PHRASE {
        restore.error = Some(msg::phrase_checksum().to_owned());
    } else if restore.found().is_none() && restore.missing.is_none() {
        // The key of the words is shown first, as the live core does.
        restore.checked = Some(CheckedPhrase {
            words,
            fingerprint: FIXTURE_FINGERPRINT.to_owned(),
        });
    } else {
        enter(state);
    }
}

/// The step that makes an identity: what the first run opens with.
pub(super) fn first_step() -> Onboarding {
    Onboarding::Create(CreateIdentity {
        name: String::new(),
        picture: None,
        home: KeyHome::Passkey,
    })
}

/// The row of the Stream menu for `source`: stop it when it is live; else
/// ask what to share (a screen in the share dialog, a camera in the camera
/// menu, music in the music menu).
fn choose_share(state: &mut ShellState, source: StreamSource) {
    // Streams go to a voice room; outside one there is nothing to start.
    let Some(room) = state.me.room.as_ref().map(|room| room.name.clone()) else {
        return;
    };
    if state.me.streams.is_live(source) {
        state.me.streams.set(source, false);
        return;
    }
    match source {
        StreamSource::Screen => {
            close_menus(state);
            // The fixture's pictures are loaded when the window starts; the
            // dialog opened from a click has none.
            state.share = Some(share_picker(&Pictures::none(), &room, ShareKind::Screen));
        }
        // A camera is a stream of its own, with a menu of its own.
        StreamSource::Camera => {
            close_menus(state);
            state.camera_menu = Some(camera_menu(&room, &state.video));
        }
        // Music has a menu of its own too: what plays it is chosen there.
        StreamSource::Music => {
            close_menus(state);
            state.music_menu = Some(music_menu(&room));
        }
    }
}

/// Changes how the user hears the music `owner` shares into the room the
/// user is in. Nothing changes for music nobody shares there, and for the
/// user's own.
fn music_heard(state: &mut ShellState, owner: UserId, change: impl FnOnce(&mut MusicHeard)) {
    let shared = state.me.user != owner
        && state.voice_rooms.iter().any(|room| {
            room.streams
                .iter()
                .any(|stream| stream.owner == owner && stream.source == StreamSource::Music)
        });
    if !shared {
        return;
    }
    let at = match state.music_heard.iter().position(|row| row.owner == owner) {
        Some(at) => at,
        None => {
            state.music_heard.push(MusicHeard::untouched(owner));
            state.music_heard.len() - 1
        }
    };
    change(&mut state.music_heard[at]);
}

/// Shares what the dialog has chosen: a screen or a window goes out as
/// the screen.
fn start_sharing(state: &mut ShellState) {
    let Some(share) = &state.share else {
        return;
    };
    if share.chosen().is_none() {
        // Nothing is chosen: the dialog stays.
        return;
    }
    state.share = None;
    if state.me.room.is_some() {
        state.me.streams.set(StreamSource::Screen, true);
    }
}

/// Turns on the camera the menu has chosen, and remembers it as the Video
/// and sharing page does.
fn start_camera(state: &mut ShellState) {
    let Some(chosen) = state
        .camera_menu
        .as_ref()
        .and_then(|menu| menu.chosen().cloned())
    else {
        // No camera is chosen: the menu stays.
        return;
    };
    state.camera_menu = None;
    state.video.camera = chosen.name;
    if state.me.room.is_some() {
        state.me.streams.set(StreamSource::Camera, true);
    }
}

/// Closes whichever menu is open.
/// Swaps a channel with the one above or under it in the list of its
/// kind. At the end of the list nothing moves.
fn move_channel(state: &mut ShellState, channel: AdminChannel, up: bool) {
    fn swap<T>(list: &mut [T], at: Option<usize>, up: bool) {
        let Some(at) = at else {
            return;
        };
        let to = if up { at.checked_sub(1) } else { Some(at + 1) };
        if let Some(to) = to.filter(|to| *to < list.len()) {
            list.swap(at, to);
        }
    }
    match channel {
        AdminChannel::Voice(id) => {
            let at = state.voice_rooms.iter().position(|room| room.id == id);
            swap(&mut state.voice_rooms, at, up);
        }
        AdminChannel::Text(id) => {
            let at = state.text_channels.iter().position(|entry| entry.id == id);
            swap(&mut state.text_channels, at, up);
        }
    }
}

fn close_menus(state: &mut ShellState) {
    state.open_menu = None;
    state.chat.menu = None;
    state.open_list = None;
    state.party_menu_open = false;
    state.channel_menu = None;
    state.home_menu = None;
    state.profile_card = None;
}

/// Adds a short notice; the oldest one gives way when there are too many.
fn toast(state: &mut ShellState, kind: ToastKind, text: &str) {
    let id = state.toasts.iter().map(|toast| toast.id).max().unwrap_or(0) + 1;
    state.toasts.push(Toast {
        id,
        kind,
        text: text.to_owned(),
    });
    if state.toasts.len() > MAX_TOASTS {
        state.toasts.remove(0);
    }
}

fn toggle_menu(state: &mut ShellState, menu: VoiceBlockMenu) {
    state.party_menu_open = false;
    state.channel_menu = None;
    state.home_menu = None;
    state.profile_card = None;
    state.open_menu = if state.open_menu == Some(menu) {
        None
    } else {
        Some(menu)
    };
}

fn own_activity(state: &ShellState) -> RoomActivity {
    if state.me.deafened {
        RoomActivity::Deafened
    } else if state.me.muted {
        RoomActivity::Muted
    } else {
        RoomActivity::Listening
    }
}

/// Copies the user's mute state to their entry in the room they are in.
fn sync_own_activity(state: &mut ShellState) {
    let activity = own_activity(state);
    let user = state.me.user;
    for member in state
        .voice_rooms
        .iter_mut()
        .flat_map(|room| &mut room.members)
    {
        if member.user == user {
            member.activity = activity;
        }
    }
}

fn set_own_status(state: &mut ShellState) {
    let status = match &state.me.room {
        Some(room) => msg::voice_in_room(&room.name),
        None => state.me.presence.label().to_owned(),
    };
    let (user, presence) = (state.me.user, state.me.presence);
    for member in state
        .members
        .groups
        .iter_mut()
        .flat_map(|group| &mut group.members)
    {
        if member.user == user {
            member.presence = presence;
            member.status.clone_from(&status);
        }
    }
}

fn set_presence(state: &mut ShellState, presence: Presence) {
    state.me.presence = presence;
    set_own_status(state);
}

fn remove_from_rooms(state: &mut ShellState) {
    let user = state.me.user;
    for room in &mut state.voice_rooms {
        room.members.retain(|member| member.user != user);
    }
}

fn join_room(state: &mut ShellState, room: RoomId) {
    if state
        .me
        .room
        .as_ref()
        .is_some_and(|current| current.id == room)
    {
        return;
    }
    let activity = own_activity(state);
    remove_from_rooms(state);
    let Some(target) = state.voice_rooms.iter_mut().find(|entry| entry.id == room) else {
        state.me.room = None;
        set_own_status(state);
        return;
    };
    target.members.insert(
        0,
        RoomMember {
            user: state.me.user,
            name: state.me.name.clone(),
            avatar: state.me.avatar.clone(),
            activity,
        },
    );
    state.me.room = Some(RoomRef {
        id: room,
        name: target.name.clone(),
        party: None,
    });
    set_own_status(state);
}

fn leave_room(state: &mut ShellState) {
    remove_from_rooms(state);
    state.me.room = None;
    // Leaving a room ends whatever was being shared into it.
    state.me.streams = Streams::default();
    state.camera_menu = None;
    if state.open_menu == Some(VoiceBlockMenu::Stream) {
        state.open_menu = None;
    }
    set_own_status(state);
}

/// Shows `avatar` wherever the user appears.
/// The other picture of the two a fixture has: the sample, or back to
/// the user's own.
fn choose_another_picture(state: &mut ShellState) {
    let Some(crop) = &state.crop else {
        return;
    };
    let sample = sample_picture();
    let has = if crop.for_party {
        state.party.picture.clone()
    } else {
        state.me.avatar.picture.clone()
    };
    let other = if crop.source == sample {
        has.unwrap_or(sample)
    } else {
        sample
    };
    state.crop = Some(crop_of(other).for_party(crop.for_party));
}

/// The picture in the frame becomes the user's picture everywhere. A
/// fixture cuts no pixels: the avatar gets the whole file, which an
/// avatar draws from its middle.
fn save_crop(state: &mut ShellState) {
    let Some(crop) = state.crop.take() else {
        return;
    };
    if crop.for_party {
        admin::set_party_picture(state, Some(crop.source));
        toast(state, ToastKind::Done, msg::party_picture_saved());
        return;
    }
    let avatar = Avatar {
        initials: state.me.avatar.initials.clone(),
        picture: Some(crop.source),
    };
    set_own_avatar(state, avatar);
    state.profile.picture = Some(format!(
        "{side} \u{d7} {side}, PNG",
        side = PictureCrop::SAVED_SIDE
    ));
    toast(state, ToastKind::Done, msg::picture_saved());
}

fn set_own_avatar(state: &mut ShellState, avatar: Avatar) {
    let user = state.me.user;
    for member in state
        .voice_rooms
        .iter_mut()
        .flat_map(|room| &mut room.members)
    {
        if member.user == user {
            member.avatar = avatar.clone();
        }
    }
    for member in state
        .members
        .groups
        .iter_mut()
        .flat_map(|group| &mut group.members)
    {
        if member.user == user {
            member.avatar = avatar.clone();
        }
    }
    state.me.avatar = avatar;
}

/// The display name field becomes the user's name everywhere. An empty
/// field is not a name: it gets the current one back.
fn commit_display_name(state: &mut ShellState) {
    let name = state.profile.display_name.trim().to_owned();
    if name.is_empty() {
        state.profile.display_name.clone_from(&state.me.name);
        return;
    }
    state.profile.display_name.clone_from(&name);
    show_own_name(state, &name);
}

/// The name typed in place becomes the user's name in the party in view:
/// a name of its own there when it differs from the display name. An empty
/// field keeps the name.
fn commit_rename(state: &mut ShellState) {
    let Some(typed) = state.renaming.take() else {
        return;
    };
    let name = typed.trim().to_owned();
    if name.is_empty() || name == state.me.name {
        return;
    }
    let connected = state.switcher.connected;
    let display_name = state.profile.display_name.clone();
    for entry in &mut state.profile.party_names {
        if Some(entry.party) == connected {
            entry.nickname = (name != display_name).then(|| name.clone());
        }
    }
    show_own_name(state, &name);
}

/// Opens the dialog that changes the user's name in `party`.
fn ask_own_name(state: &mut ShellState, party: PartyId) {
    let Some(entry) = state
        .profile
        .party_names
        .iter()
        .find(|entry| entry.party == party)
    else {
        return;
    };
    state.prompt = Some(Prompt::Nickname(Nickname {
        of: NicknameOf::Own {
            party,
            party_name: entry.party_name.clone(),
        },
        name: entry
            .nickname
            .clone()
            .unwrap_or_else(|| state.profile.display_name.clone()),
    }));
}

/// The name the dialog holds becomes the user's name in `party`; an empty
/// field, or the display name itself, leaves no name of its own there.
pub(super) fn set_own_name(state: &mut ShellState, party: PartyId, typed: &str) {
    let display_name = state.profile.display_name.clone();
    let name = match typed.trim() {
        "" => display_name.clone(),
        name => name.to_owned(),
    };
    for entry in &mut state.profile.party_names {
        if entry.party == party {
            entry.nickname = (name != display_name).then(|| name.clone());
        }
    }
    // The party in view shows it at once.
    if state.switcher.connected == Some(party) {
        show_own_name(state, &name);
    }
}

/// Shows `name` wherever the member `user` appears in the party in view.
pub(super) fn show_name(state: &mut ShellState, user: UserId, name: &str) {
    let name = name.to_owned();
    for member in state
        .voice_rooms
        .iter_mut()
        .flat_map(|room| &mut room.members)
    {
        if member.user == user {
            member.name.clone_from(&name);
        }
    }
    for member in state
        .members
        .groups
        .iter_mut()
        .flat_map(|group| &mut group.members)
    {
        if member.user == user {
            member.name.clone_from(&name);
        }
    }
    for row in &mut state.party_admin.members.rows {
        if row.user == user {
            row.name.clone_from(&name);
        }
    }
}

/// Shows `name` wherever the user appears in the party in view.
fn show_own_name(state: &mut ShellState, name: &str) {
    show_name(state, state.me.user, name);
    let name = name.to_owned();
    state.me.name.clone_from(&name);
    // Without a picture the name is what the avatar shows.
    if state.me.avatar.picture.is_none() {
        set_own_avatar(state, Avatar::monogram(&name));
    }
}

/// Starts watching the stream `source` that `owner` shares into the
/// user's room.
fn watch_stream(
    state: &mut ShellState,
    owner: crate::model::UserId,
    source: crate::model::StreamSource,
    camera_corner: Corner,
) {
    let shares = |what: StreamSource| {
        state.me.room.as_ref().is_some_and(|own| {
            state
                .voice_rooms
                .iter()
                .filter(|room| room.id == own.id)
                .flat_map(|room| &room.streams)
                .any(|stream| stream.owner == owner && stream.source == what)
        })
    };
    if !shares(source) {
        return;
    }
    // The camera of who shares the screen is a small picture on it.
    let camera =
        (source == StreamSource::Screen && shares(StreamSource::Camera)).then_some(CameraInset {
            hidden: false,
            corner: camera_corner,
        });
    state.center = CenterView::Room;
    // Another stream comes on show as the one before was: in the window,
    // on the whole screen, or in the window of its own.
    let (fullscreen, popped_out) = state
        .stream_view
        .as_ref()
        .map_or((false, false), |view| (view.fullscreen, view.popped_out));
    state.stream_view = Some(StreamView {
        owner,
        source,
        volume: 100,
        has_sound: true,
        muted: false,
        diagnostics_open: false,
        fullscreen,
        problem: String::new(),
        camera,
        popped_out,
        stats: super::stream_stats(),
    });
}

/// A join code no party of the fixture accepts, to show the refusal: a
/// whole code as far as the fixture can tell, and a used one.
pub const REFUSED_JOIN_CODE: &str = "FRE0gYdOURcAw8sSU5EYeeAAAAAAAAC7CXyM1aB2eUfPD6DyT27Lu70U";

/// A join code the fixture takes: the code its Join codes page shows as
/// just created, as a person is handed it.
pub const FIXTURE_JOIN_CODE: &str = "FRE0gYdOURcAw8sSU5EYeeJnvRpO4Fa7CXyM1aB2eUfPD6DyT27LMGiA";

/// The fewest characters a join code has.
const MIN_CODE_LEN: usize = 32;

/// What a text in the join dialog holds, as far as the fixture can tell.
/// It has no reader of join codes (that is the client core's): it takes
/// every text that is as long as a code and starts as one (with `E` or
/// `F`, in capitals: case is part of a code) for a code of the fixture
/// party, and a `parties://` link for one too.
pub(super) fn holds(text: &str) -> JoinHolds {
    let text = text.trim();
    if text.is_empty() {
        return JoinHolds::Nothing;
    }
    let party = JoinHolds::Party {
        address: super::FIXTURE_PARTY_ADDRESS.to_owned(),
        admits: true,
    };
    if text
        .get(..8)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("parties:"))
    {
        return party;
    }
    // White space anywhere is not part of a code, nor is padding at its
    // end.
    let characters = text
        .trim_end_matches('=')
        .chars()
        .filter(|character| !character.is_whitespace());
    if let Some(wrong) = characters.clone().position(|character| {
        !(character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
    }) {
        return JoinHolds::Invalid {
            reason: msg::code_character(wrong + 1),
        };
    }
    if characters.clone().count() < MIN_CODE_LEN {
        JoinHolds::Unfinished
    } else if !text.starts_with(['E', 'F']) {
        JoinHolds::Invalid {
            reason: JoinHolds::typing_mistake().to_owned(),
        }
    } else {
        party
    }
}

/// Opens the join dialog with its field empty: Home has no field of its
/// own, the code is pasted into the dialog's.
fn open_join(state: &mut ShellState) {
    state.join = Some(JoinDialog {
        holds: JoinHolds::Nothing,
        server: JoinServer::Unknown,
        code: String::new(),
        name: state.me.name.clone(),
        error: None,
    });
}

/// The fixture has no party to ask: it refuses a text that is no whole
/// join code and the one code it knows as used. Every other code is taken:
/// the code names the party's key, so nothing is asked about it, and the
/// client enters the party.
fn continue_join(state: &mut ShellState) {
    let Some(dialog) = &mut state.join else {
        return;
    };
    dialog.holds = holds(&dialog.code);
    if !dialog.holds.is_party() {
        dialog.error = Some(msg::code_paste_whole().to_owned());
    } else if dialog.code.trim() == REFUSED_JOIN_CODE {
        dialog.error = Some(msg::join_code_spent().to_owned());
    } else {
        state.join = None;
        if let Some(party) = state.switcher.connected {
            state.switcher.view = View::Party(party);
        }
    }
}

/// An offline party is tried again: its row says so. So is one at whose
/// address somebody else answers; the fixture has no key to show for it.
fn retry_party(state: &mut ShellState, party: PartyId) {
    if let Some(card) = state.home.parties.iter_mut().find(|card| card.id == party)
        && matches!(
            card.link,
            PartyLink::Offline { .. } | PartyLink::OtherServer
        )
    {
        card.link = PartyLink::Reconnecting { attempt: 1 };
    }
}

fn toggle_reaction(state: &mut ShellState, message: MessageId, index: usize) {
    // The chip is the reaction with its emoji: pressing it is reacting
    // with that emoji, or taking the reaction back.
    let emoji = state
        .chat
        .message(message)
        .and_then(|entry| entry.reactions.get(index))
        .map(|reaction| reaction.emoji.clone());
    if let Some(emoji) = emoji {
        chat::react(state, message, &emoji);
    }
}

mod admin;
pub(crate) mod chat;
mod lists;
#[cfg(test)]
mod tests;
