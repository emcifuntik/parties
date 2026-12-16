//! The lists behind the fields: what each one offers on the machine and in
//! the party of the design, and where a choice goes.

use crate::model::{
    JoinPolicy, ListField, NewJoinCode, OpenList, Prompt, RoleId, RoleKind, ShellState,
    StorageSettings,
};

const FRAME_RATES: &[&str] = &["15 fps", "30 fps", "60 fps"];
const CODE_LIFETIMES: &[&str] = &["1 hour", "24 hours", "7 days", "30 days"];
const USER_LIMITS: &[&str] = &["No limit", "2", "5", "10", "25", "50"];
const JOIN_POLICIES: [JoinPolicy; 4] = [
    JoinPolicy::Open,
    JoinPolicy::Password,
    JoinPolicy::JoinCode,
    JoinPolicy::Approval,
];

/// Opens the list of `field`, if what the field belongs to is there: the
/// list of a dialog needs its dialog.
pub(super) fn open(state: &mut ShellState, field: ListField) {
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
    if let Some(option) = list.options.into_iter().nth(index) {
        set(state, list.field, index, option.label);
    }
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
        | ListField::MenuCameraFrameRate => owned(FRAME_RATES),
        ListField::NotificationSound => owned(&["Soft chime", "Off"]),
        // The one language there is until the interface is translated.
        ListField::Language => owned(&["English"]),
        ListField::PictureCacheLimit => StorageSettings::LIMITS_MIB
            .into_iter()
            .map(StorageSettings::limit_label)
            .collect(),
        ListField::JoinPolicy => JOIN_POLICIES
            .iter()
            .map(|policy| policy.label().to_owned())
            .collect(),
        ListField::DefaultChannel => state
            .voice_rooms
            .iter()
            .map(|room| room.name.clone())
            .collect(),
        ListField::ChannelBitrate => {
            owned(&["32 kbps", "64 kbps", "96 kbps", "128 kbps", "256 kbps"])
        }
        ListField::ChannelUserLimit | ListField::NewRoomUserLimit => owned(USER_LIMITS),
        ListField::CodeDefaultExpiry => {
            let mut lifetimes = owned(CODE_LIFETIMES);
            lifetimes.push("Never".to_owned());
            lifetimes
        }
        ListField::CodesPerMember => {
            owned(&["1 code", "3 codes", "5 codes", "10 codes", "No limit"])
        }
        ListField::NewCodeRole | ListField::PromptCodeRole => code_roles(state)
            .into_iter()
            .map(|(_, name)| name)
            .collect(),
        ListField::NewCodeExpires | ListField::PromptCodeExpires => owned(CODE_LIFETIMES),
        ListField::PickerResolution => owned(&["Same as source", "1440p", "1080p", "720p"]),
        ListField::PickerCodec => owned(&["Automatic (AV1)", "AV1", "H.265", "H.264"]),
        ListField::PickerAudioScope => owned(&["This window only", "Everything on this PC"]),
    }
}

/// What the field shows now; `None` when what it belongs to is not open.
fn current(state: &ShellState, field: ListField) -> Option<String> {
    let admin = &state.party_admin;
    let prompt_code = match &state.prompt {
        Some(Prompt::JoinCode(code)) => Some(code),
        _ => None,
    };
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
        ListField::Language => state.app.language.clone(),
        ListField::PictureCacheLimit => state.storage.picture_limit.clone(),
        ListField::JoinPolicy => admin.join_policy.label().to_owned(),
        ListField::DefaultChannel => admin.default_channel.clone(),
        ListField::ChannelBitrate => admin.channels.bitrate.clone(),
        ListField::ChannelUserLimit => admin.channels.user_limit.clone(),
        ListField::CodeDefaultExpiry => admin.join_codes.default_expiry.clone(),
        ListField::CodesPerMember => admin.join_codes.unused_per_member.clone(),
        ListField::NewCodeRole => role_name(state, admin.join_codes.created.as_ref()?.role),
        ListField::NewCodeExpires => admin.join_codes.created.as_ref()?.expires.clone(),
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
            state.app.sounds = label != "Off";
            state.app.notification_sound = label;
        }
        ListField::Language => state.app.language = label,
        ListField::PictureCacheLimit => state.storage.picture_limit = label,
        ListField::JoinPolicy => {
            if let Some(policy) = JOIN_POLICIES.get(index) {
                admin.join_policy = *policy;
            }
        }
        ListField::DefaultChannel => admin.default_channel = label,
        ListField::ChannelBitrate => admin.channels.bitrate = label,
        ListField::ChannelUserLimit => admin.channels.user_limit = label,
        ListField::CodeDefaultExpiry => admin.join_codes.default_expiry = label,
        ListField::CodesPerMember => admin.join_codes.unused_per_member = label,
        ListField::NewCodeRole => {
            if let (Some(created), Some(role)) = (&mut admin.join_codes.created, role) {
                created.role = role;
            }
        }
        ListField::NewCodeExpires => {
            if let Some(created) = &mut admin.join_codes.created {
                created.validity = NewJoinCode::validity_text(1, &format!("within {label}"));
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
                code.validity = NewJoinCode::validity_text(1, &format!("within {label}"));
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
    }
}
