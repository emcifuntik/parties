//! The lists behind the fields: what each one offers on the machine and in
//! the party of the design, and where a choice goes.

use super::moves;
use crate::model::{
    JoinPolicy, ListField, OpenList, Prompt, RoleId, RoleKind, ShellState, StorageSettings,
};
use crate::{l10n, msg};

const JOIN_POLICIES: [JoinPolicy; 4] = [
    JoinPolicy::Open,
    JoinPolicy::Password,
    JoinPolicy::JoinCode,
    JoinPolicy::Approval,
];

/// Closes the menus and opens the list of `field`, if what the field belongs to is there: the
/// list of a dialog needs its dialog.
pub(super) fn open(state: &mut ShellState, field: ListField) {
    super::close_menus(state);
    let Some(current) = current(state, field) else {
        return;
    };
    state.open_list = Some(OpenList::new(field, choices(state, field), &current));
}

/// Takes the choice at `index` of the open list and closes it. A place
/// the list does not have chooses nothing.
pub(super) fn choose(state: &mut ShellState, index: usize) {
    let Some(list) = state.open_list.take() else {
        return;
    };
    let Some(option) = list.options.into_iter().nth(index) else {
        return;
    };
    match (option.room, &state.profile_card) {
        (Some(room), Some(card)) => moves::move_member(state, card.user, room),
        _ => set(state, list.field, index, option.label),
    }
}

fn code_lifetimes() -> Vec<String> {
    vec![
        msg::span_hours(1),
        msg::span_hours(24),
        msg::span_days(7),
        msg::span_days(30),
    ]
}

fn owned(labels: &[&str]) -> Vec<String> {
    labels.iter().map(|label| (*label).to_owned()).collect()
}

/// The roles a join code can give, highest first: every role but the
/// owner's.
fn code_roles(state: &ShellState) -> Vec<(RoleId, String)> {
    state
        .party_admin
        .roles
        .list
        .iter()
        .filter(|role| role.kind != RoleKind::Owner)
        .map(|role| (role.id, role.name.clone()))
        .collect()
}

fn role_name(state: &ShellState, id: RoleId) -> String {
    state
        .party_admin
        .roles
        .get(id)
        .map(|role| role.name.clone())
        .unwrap_or_default()
}

fn choices(state: &ShellState, field: ListField) -> Vec<String> {
    match field {
        ListField::InputDevice => owned(&[
            "Default device",
            "Microphone (fifine SC3)",
            "Microphone (Arctis Nova 7)",
            "Line In (Realtek Audio)",
        ]),
        ListField::OutputDevice => owned(&[
            "Default device",
            "Speakers (fifine SC3)",
            "Headphones (Arctis Nova 7)",
            "LG UltraGear (NVIDIA High Definition Audio)",
        ]),
        ListField::Camera => owned(&super::super::CAMERAS),
        ListField::CameraResolution | ListField::MenuCameraResolution => owned(&[
            "640 \u{d7} 360 (360p)",
            "1280 \u{d7} 720 (720p)",
            "1920 \u{d7} 1080 (1080p)",
        ]),
        ListField::ShareResolution => owned(&[
            "Same as source (2560 \u{d7} 1440)",
            "1920 \u{d7} 1080 (1080p)",
            "1280 \u{d7} 720 (720p)",
        ]),
        ListField::CameraFrameRate
        | ListField::ShareFrameRate
        | ListField::PickerFrameRate
        | ListField::MenuCameraFrameRate => [15, 30, 60].map(msg::common_fps).into(),
        ListField::NotificationSound => owned(&[msg::app_sound_chime(), msg::app_sound_off()]),
        ListField::Language => l10n::languages().into_iter().map(l10n::name).collect(),
        ListField::PictureCacheLimit => StorageSettings::LIMITS_MIB
            .into_iter()
            .map(StorageSettings::limit_label)
            .collect(),
        ListField::JoinPolicy => JOIN_POLICIES
            .iter()
            .map(|policy| policy.label().to_owned())
            .collect(),
        ListField::DefaultChannel => state
            .text_channels
            .iter()
            .map(|channel| channel.name.clone())
            .collect(),
        ListField::ChannelUserLimit | ListField::NewRoomUserLimit => {
            owned(&[msg::room_no_limit(), "2", "5", "10", "25", "50"])
        }
        ListField::CodesPerMember => [1, 3, 5, 10]
            .map(msg::codes_count)
            .into_iter()
            .chain([msg::codes_no_limit().to_owned()])
            .collect(),
        ListField::NewCodeRole | ListField::PromptCodeRole => code_roles(state)
            .into_iter()
            .map(|(_, name)| name)
            .collect(),
        ListField::NewCodeExpires | ListField::PromptCodeExpires => code_lifetimes(),
        ListField::PickerResolution => owned(&["Same as source", "1440p", "1080p", "720p"]),
        ListField::PickerCodec => owned(&["Automatic (AV1)", "AV1", "H.265", "H.264"]),
        ListField::PickerAudioScope => {
            owned(&[msg::share_sound_window(), msg::share_sound_everything()])
        }
        // The rooms of a card are none of the texts chosen here.
        ListField::MoveTo => Vec::new(),
    }
}

/// What the field shows now; `None` when what it belongs to is not open.
fn current(state: &ShellState, field: ListField) -> Option<String> {
    let admin = &state.party_admin;
    // A code that was made is no longer chosen for: its lists do not open.
    let prompt_code = match &state.prompt {
        Some(Prompt::JoinCode(code)) if !code.is_made() => Some(code),
        _ => None,
    };
    let page_code = admin
        .join_codes
        .created
        .as_ref()
        .filter(|code| !code.is_made());
    Some(match field {
        ListField::InputDevice => state.voice.input_device.clone(),
        ListField::OutputDevice => state.voice.output_device.clone(),
        ListField::Camera => state.video.camera.clone(),
        ListField::CameraResolution => state.video.camera_resolution.clone(),
        ListField::CameraFrameRate => state.video.camera_frame_rate.clone(),
        // The camera menu shows the two settings of the page, while it is
        // open.
        ListField::MenuCameraResolution => {
            state.camera_menu.as_ref()?;
            state.video.camera_resolution.clone()
        }
        ListField::MenuCameraFrameRate => {
            state.camera_menu.as_ref()?;
            state.video.camera_frame_rate.clone()
        }
        ListField::ShareResolution => state.video.share_resolution.clone(),
        ListField::ShareFrameRate => state.video.share_frame_rate.clone(),
        ListField::NotificationSound => state.app.notification_sound.clone(),
        ListField::Language => state.app.language.clone().unwrap_or_default(),
        ListField::PictureCacheLimit => state.storage.picture_limit.clone(),
        ListField::JoinPolicy => admin.join_policy.label().to_owned(),
        ListField::DefaultChannel => admin.default_channel.clone(),
        ListField::ChannelUserLimit => admin.channels.user_limit.clone(),
        ListField::CodesPerMember => admin.join_codes.unused_per_member.clone(),
        ListField::NewCodeRole => role_name(state, page_code?.role),
        ListField::NewCodeExpires => page_code?.expires.clone(),
        ListField::NewRoomUserLimit => match &state.prompt {
            Some(Prompt::CreateChannel(create)) if create.voice => create.user_limit.clone(),
            _ => return None,
        },
        ListField::PromptCodeRole => role_name(state, prompt_code?.role),
        ListField::PromptCodeExpires => prompt_code?.expires.clone(),
        ListField::PickerResolution => state.share.as_ref()?.resolution.clone(),
        ListField::PickerFrameRate => state.share.as_ref()?.frame_rate.clone(),
        ListField::PickerCodec => state.share.as_ref()?.codec.clone(),
        ListField::PickerAudioScope => state.share.as_ref()?.audio_scope.clone(),
        ListField::MoveTo => return None,
    })
}

/// The choice `label`, at `index` of its list, becomes the value of
/// `field`.
fn set(state: &mut ShellState, field: ListField, index: usize, label: String) {
    let role = code_roles(state).get(index).map(|(id, _)| *id);
    let admin = &mut state.party_admin;
    match field {
        ListField::InputDevice => state.voice.input_device = label,
        ListField::OutputDevice => state.voice.output_device = label,
        ListField::Camera => state.video.camera = label,
        ListField::CameraResolution => state.video.camera_resolution = label,
        ListField::CameraFrameRate => state.video.camera_frame_rate = label,
        // What the camera menu chooses is the setting of the page.
        ListField::MenuCameraResolution => {
            state.video.camera_resolution.clone_from(&label);
            if let Some(menu) = &mut state.camera_menu {
                menu.resolution = label;
            }
        }
        ListField::MenuCameraFrameRate => {
            state.video.camera_frame_rate.clone_from(&label);
            if let Some(menu) = &mut state.camera_menu {
                menu.frame_rate = label;
            }
        }
        ListField::ShareResolution => state.video.share_resolution = label,
        ListField::ShareFrameRate => state.video.share_frame_rate = label,
        ListField::NotificationSound => {
            state.app.sounds = label != msg::app_sound_off();
            state.app.notification_sound = label;
        }
        ListField::Language => {
            if let Some(language) = l10n::languages().get(index) {
                parties_l10n::set_language(*language);
                state.language = *language;
                state.app.language = Some(label);
            }
        }
        ListField::PictureCacheLimit => state.storage.picture_limit = label,
        ListField::JoinPolicy => {
            if let Some(policy) = JOIN_POLICIES.get(index) {
                admin.join_policy = *policy;
            }
        }
        ListField::DefaultChannel => admin.default_channel = label,
        ListField::ChannelUserLimit => admin.channels.user_limit = label,
        ListField::CodesPerMember => admin.join_codes.unused_per_member = label,
        ListField::NewCodeRole => {
            if let (Some(created), Some(role)) = (&mut admin.join_codes.created, role) {
                created.role = role;
            }
        }
        ListField::NewCodeExpires => {
            if let Some(created) = &mut admin.join_codes.created {
                created.expires = label;
            }
        }
        ListField::NewRoomUserLimit => {
            if let Some(Prompt::CreateChannel(create)) = &mut state.prompt {
                create.user_limit = label;
            }
        }
        ListField::PromptCodeRole => {
            if let (Some(Prompt::JoinCode(code)), Some(role)) = (&mut state.prompt, role) {
                code.role = role;
            }
        }
        ListField::PromptCodeExpires => {
            if let Some(Prompt::JoinCode(code)) = &mut state.prompt {
                code.expires = label;
            }
        }
        ListField::PickerResolution => {
            if let Some(share) = &mut state.share {
                share.resolution = label;
            }
        }
        ListField::PickerFrameRate => {
            if let Some(share) = &mut state.share {
                share.frame_rate = label;
            }
        }
        ListField::PickerCodec => {
            if let Some(share) = &mut state.share {
                share.codec = label;
            }
        }
        ListField::PickerAudioScope => {
            if let Some(share) = &mut state.share {
                share.audio_scope = label;
            }
        }
        ListField::MoveTo => {}
    }
}
