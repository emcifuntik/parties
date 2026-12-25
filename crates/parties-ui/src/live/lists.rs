//! The lists behind the fields that show one of several choices: what each
//! one offers, which choice is in use, and where a choice goes.
//!
//! A list has a source, or it does not open. The settings the client
//! database keeps as one of a few values offer those values; the lists of a
//! party's settings offer what the session mirrors and send a request. The
//! lists of the share dialog offer the formats a share can have, and keep
//! the choice for the share the dialog starts. The two lists of the camera
//! menu are the ones of the Video and sharing page, and write the same
//! settings. A frame rate above what the user's roles allow where the user
//! shares is marked in its list ([`frame_rate_choice`]).
//!
//! The list of cameras of the Video and sharing page offers the cameras
//! the engine listed for the page, and the two lists under it offer the
//! sizes and the frame rates the chosen camera reaches
//! ([`super::cameras`]); a preview that runs follows a choice in any of
//! the three. The list of whose sound a share carries has no source yet:
//! [`listed`] gives `None` for it.

use core::time::Duration;

use parties_core::{DeviceChoice, DeviceState};
use parties_perm::RoleLimits;
use parties_proto::v2::{self, ChannelKind};
use parties_store::settings as stored;

use super::cameras;
use super::effect::{Effect, PartyRequest, Then};
use super::project::{admin_channel, channel_row, codec_choice, picker_resolution, role_list};
use super::route::{ask, chosen_camera, follow_preview, front, save, voice};
use super::source::{PartyData, Sources};
use super::view::ViewState;
use crate::model::{
    AdminChannel, CodecChoice, JoinPolicy, ListField, NewJoinCode, OpenList, Prompt, Role,
    RoleKind, StorageSettings,
};
use crate::{l10n, msg};

/// How many people a voice room can be limited to, as the lists offer it.
/// The first entry is no limit.
const USER_LIMITS: [u32; 6] = [0, 2, 5, 10, 25, 50];

/// How long a new join code can live, in seconds, as the lists offer it, up
/// to the longest the party allows ([`code_lifetimes`]).
const CODE_LIFETIMES: [u32; 4] = [3600, 86_400, 7 * 86_400, 30 * 86_400];

/// How many unused join codes one member may hold, as the list offers it.
/// 0 on the wire is no limit.
const CODES_PER_MEMBER: [u32; 5] = [1, 3, 5, 10, 0];

const JOIN_POLICIES: [(JoinPolicy, v2::JoinPolicy); 4] = [
    (JoinPolicy::Open, v2::JoinPolicy::Open),
    (JoinPolicy::Password, v2::JoinPolicy::Password),
    (JoinPolicy::JoinCode, v2::JoinPolicy::JoinCode),
    (JoinPolicy::Approval, v2::JoinPolicy::Approval),
];

/// The sounds of the cues, as the database names them: the one set the
/// client has, and none.
const SOUNDS: [&str; 2] = [
    stored::defaults::NOTIFICATION_SOUND,
    stored::defaults::NO_SOUND,
];

/// The label of a sound the database names; a name this version does not
/// know is the sound there is.
pub fn sound_label(name: &str) -> &'static str {
    match name {
        stored::defaults::NO_SOUND => msg::app_sound_off(),
        _ => msg::app_sound_chime(),
    }
}

/// "1280 \u{d7} 720 (720p)".
pub fn camera_resolution_label(resolution: stored::CameraResolution) -> String {
    let height = resolution.height();
    let width = match resolution {
        stored::CameraResolution::P480 => 640,
        stored::CameraResolution::P720 => 1280,
        stored::CameraResolution::P1080 => 1920,
    };
    msg::video_camera_size(width, height)
}

/// "30 fps".
pub fn frame_rate_label(rate: stored::FrameRate) -> String {
    msg::common_fps(rate.fps())
}

/// A frame rate as its list offers it: marked when the limits of the
/// user's roles (`limits`) hold the video below it, since more is not sent.
pub fn frame_rate_choice(rate: stored::FrameRate, limits: Option<&RoleLimits>) -> String {
    match limits.map(|limits| limits.max_video_fps) {
        Some(allowed) if rate.fps() > allowed => msg::video_fps_limited(rate.fps(), allowed),
        _ => frame_rate_label(rate),
    }
}

/// The limits of the user's roles on video where the user shares: those of
/// the session that has the microphone, else of the party in front, while
/// it is connected. `None` says nothing is known to hold the video.
pub fn video_limits<'a>(view: &ViewState, sources: &'a Sources) -> Option<&'a RoleLimits> {
    voice(view, sources)
        .map(|(_, session)| &session.data)
        .filter(|data| data.connection.is_connected())
        .map(|data| &data.video_limits)
}

/// How large a screen share starts, next to what is shared.
pub fn share_scale_label(scale: stored::ShareScale) -> &'static str {
    match scale {
        stored::ShareScale::Source => msg::share_scale_source(),
        stored::ShareScale::ThreeQuarters => msg::share_scale_three_quarters(),
        stored::ShareScale::Half => msg::share_scale_half(),
        stored::ShareScale::Quarter => msg::share_scale_quarter(),
    }
}

/// How many people fit a voice room: "No limit", or the number.
pub fn user_limit_label(limit: u32) -> String {
    match limit {
        0 => msg::room_no_limit().to_owned(),
        limit => limit.to_string(),
    }
}

/// How many unused join codes one member may hold.
pub fn codes_per_member_label(codes: u32) -> String {
    match codes {
        0 => msg::codes_no_limit().to_owned(),
        codes => msg::codes_count(codes),
    }
}

/// The whole hours of a lifetime that is `left` from now: a code the party
/// made a moment ago for seven days has seven days, not six.
pub fn lifetime_label(left: Duration) -> String {
    let hours = (left.as_secs() + 1800) / 3600;
    super::text::span(Duration::from_secs(hours.max(1) * 3600))
}

/// What stands for following the system's default device.
pub fn system_default() -> &'static str {
    msg::voice_system_default()
}

/// What the field of the language shows for a chosen `tag`, `None` for the
/// one that follows the system.
pub fn language_label(tag: Option<&str>) -> String {
    tag.and_then(|tag| {
        l10n::languages()
            .into_iter()
            .find(|language| l10n::tag(*language) == tag)
    })
    .map_or_else(|| msg::app_language_system().to_owned(), l10n::name)
}

/// What the field of a device shows: the device the user chose, by its
/// name, or that the system's default is followed.
pub fn device_label(state: &DeviceState) -> String {
    match &state.choice {
        DeviceChoice::Default => match &state.wanted_name {
            // The device the database names has not been found yet.
            Some(name) => name.clone(),
            None => system_default().to_owned(),
        },
        DeviceChoice::Specific(id) => state
            .devices
            .iter()
            .find(|device| device.id == *id)
            .map(|device| device.name.clone())
            .or_else(|| state.wanted_name.clone())
            .unwrap_or_else(|| id.0.clone()),
    }
}

/// The list of a device field: the system's default, then the devices in
/// the order of the system. Without a device there is nothing to choose.
fn devices(state: &DeviceState) -> Option<Listed> {
    if state.devices.is_empty() {
        return None;
    }
    Some(of(
        core::iter::once(system_default().to_owned())
            .chain(state.devices.iter().map(|device| device.name.clone())),
        device_label(state),
    ))
}

/// The device at `index` of its list: `None` in `Some` is the system's
/// default.
fn device_at(state: &DeviceState, index: usize) -> Option<Option<String>> {
    match index.checked_sub(1) {
        None => Some(None),
        Some(at) => state
            .devices
            .get(at)
            .map(|device| Some(device.id.0.clone())),
    }
}

/// What a list offers and which of it is in use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub options: Vec<String>,
    pub current: String,
}

fn of(options: impl IntoIterator<Item = impl Into<String>>, current: impl Into<String>) -> Listed {
    Listed {
        options: options.into_iter().map(Into::into).collect(),
        current: current.into(),
    }
}

/// The roles a join code can give, highest first: every role but the
/// owner's row.
fn code_roles(data: &PartyData) -> Vec<Role> {
    role_list(data)
        .into_iter()
        .filter(|role| role.kind != RoleKind::Owner)
        .collect()
}

/// The lifetimes a new join code can be given in data, shortest first:
/// those of the list the party allows, and the longest it allows when that
/// is none of them. A party that does not say allows the list.
pub fn code_lifetimes(data: &PartyData) -> Vec<(String, u32)> {
    let lifetime = |seconds: u32| super::text::span(Duration::from_secs(seconds.into()));
    let longest = data.settings.max_join_code_lifetime_seconds;
    let mut offered: Vec<(String, u32)> = CODE_LIFETIMES
        .iter()
        .filter(|seconds| longest == 0 || **seconds <= longest)
        .map(|seconds| (lifetime(*seconds), *seconds))
        .collect();
    if longest != 0 && offered.last().is_none_or(|(_, seconds)| *seconds < longest) {
        offered.push((lifetime(longest), longest));
    }
    offered
}

/// The lifetime a new join code starts with: the protocol's seven days
/// where the party allows them, else the longest it allows.
pub fn default_lifetime(data: &PartyData) -> String {
    let offered = code_lifetimes(data);
    offered
        .iter()
        .find(|(_, seconds)| *seconds == 7 * 86_400)
        .or(offered.last())
        .map(|(label, _)| label.clone())
        .unwrap_or_default()
}

/// The join code being asked about, as the field `field` shows it: the one
/// of the Join codes page, or the one of the party menu's dialog. A code
/// that was made is no longer chosen for: its lists do not open.
fn new_code(view: &ViewState, field: ListField) -> Option<&NewJoinCode> {
    let code = match field {
        ListField::NewCodeRole | ListField::NewCodeExpires => view.admin.created.as_ref(),
        ListField::PromptCodeRole | ListField::PromptCodeExpires => match &view.prompt {
            Some(Prompt::JoinCode(code)) => Some(code),
            _ => None,
        },
        _ => None,
    }?;
    (!code.is_made()).then_some(code)
}

/// The same, to change.
fn new_code_mut(view: &mut ViewState, field: ListField) -> Option<&mut NewJoinCode> {
    let code = match field {
        ListField::NewCodeRole | ListField::NewCodeExpires => view.admin.created.as_mut(),
        ListField::PromptCodeRole | ListField::PromptCodeExpires => match &mut view.prompt {
            Some(Prompt::JoinCode(code)) => Some(code),
            _ => None,
        },
        _ => None,
    }?;
    (!code.is_made()).then_some(code)
}

/// The voice room in the editor of the Channels page.
fn edited_room<'a>(data: &'a PartyData, view: &ViewState) -> Option<&'a v2::Channel> {
    match admin_channel(data, view)? {
        room @ AdminChannel::Voice(_) => channel_row(data, room),
        AdminChannel::Text(_) => None,
    }
}

/// What the list of `field` offers. `None` when the field has no source,
/// when what it belongs to is not open, or when there is nothing to choose
/// from: such a list does not open.
pub fn listed(field: ListField, sources: &Sources, view: &ViewState) -> Option<Listed> {
    let settings = &sources.client.settings;
    let party = front(view, sources).map(|(_, session)| &session.data);
    let listed = match field {
        ListField::InputDevice => devices(&sources.audio.input)?,
        ListField::OutputDevice => devices(&sources.audio.output)?,
        // The cameras the engine listed for the page: nothing to open
        // before it has, and nothing without a camera.
        ListField::Camera => {
            let list = view.cameras.as_ref()?;
            let chosen = list.chosen(settings.video.camera_device.as_deref())?;
            of(
                list.cameras.iter().map(|camera| camera.name.as_str()),
                chosen.name.as_str(),
            )
        }
        // One scope for the sound of a share; the rooms of a card open elsewhere.
        ListField::PickerAudioScope | ListField::MoveTo => return None,

        // The formats of the share dialog: those of a screen or a window.
        ListField::PickerResolution => of(
            stored::ShareScale::ALL
                .iter()
                .map(|scale| share_scale_label(*scale)),
            picker_resolution(view.share.as_ref()?),
        ),
        ListField::PickerFrameRate => {
            let limits = video_limits(view, sources);
            of(
                stored::FrameRate::ALL
                    .iter()
                    .map(|rate| frame_rate_choice(*rate, limits)),
                frame_rate_choice(view.share.as_ref()?.share_rate, limits),
            )
        }
        ListField::PickerCodec => of(
            CodecChoice::ALL.iter().map(|codec| codec.label()),
            codec_choice(view.share.as_ref()?.codec).label(),
        ),

        // The camera menu shows the two formats of the page, while it is
        // open.
        ListField::MenuCameraResolution | ListField::MenuCameraFrameRate
            if view.camera.is_none() =>
        {
            return None;
        }
        // The page offers what its camera reaches, and marks what the
        // camera gives for the wish the database keeps.
        ListField::CameraResolution => {
            let camera = chosen_camera(view, settings);
            of(
                cameras::resolutions(camera)
                    .into_iter()
                    .map(camera_resolution_label),
                camera_resolution_label(cameras::fit(camera, &settings.video).0),
            )
        }
        ListField::CameraFrameRate => {
            let camera = chosen_camera(view, settings);
            let (resolution, rate) = cameras::fit(camera, &settings.video);
            let limits = video_limits(view, sources);
            of(
                cameras::frame_rates(camera, resolution)
                    .into_iter()
                    .map(|rate| frame_rate_choice(rate, limits)),
                frame_rate_choice(rate, limits),
            )
        }
        ListField::MenuCameraResolution => of(
            stored::CameraResolution::ALL
                .iter()
                .map(|resolution| camera_resolution_label(*resolution)),
            camera_resolution_label(settings.video.camera_resolution),
        ),
        ListField::MenuCameraFrameRate => {
            let limits = video_limits(view, sources);
            of(
                stored::FrameRate::ALL
                    .iter()
                    .map(|rate| frame_rate_choice(*rate, limits)),
                frame_rate_choice(settings.video.camera_frame_rate, limits),
            )
        }
        ListField::ShareResolution => of(
            stored::ShareScale::ALL
                .iter()
                .map(|scale| share_scale_label(*scale)),
            share_scale_label(settings.video.share_scale),
        ),
        ListField::ShareFrameRate => {
            let limits = video_limits(view, sources);
            of(
                stored::FrameRate::ALL
                    .iter()
                    .map(|rate| frame_rate_choice(*rate, limits)),
                frame_rate_choice(settings.video.share_frame_rate, limits),
            )
        }
        ListField::NotificationSound => of(
            SOUNDS.iter().map(|name| sound_label(name)),
            sound_label(&settings.app.notification_sound),
        ),
        ListField::Language => of(
            core::iter::once(None)
                .chain(
                    l10n::languages()
                        .into_iter()
                        .map(|own| Some(l10n::tag(own))),
                )
                .map(language_label),
            language_label(settings.app.language.as_deref()),
        ),
        // A client that keeps no pictures on disk has no limit to choose.
        ListField::PictureCacheLimit => {
            sources.kept?;
            of(
                StorageSettings::LIMITS_MIB
                    .into_iter()
                    .map(StorageSettings::limit_label),
                StorageSettings::limit_label(settings.storage.picture_cache_mib),
            )
        }

        ListField::JoinPolicy => {
            let now = v2::JoinPolicy::try_from(party?.settings.join_policy).ok();
            let current = JOIN_POLICIES
                .iter()
                .find(|(_, wire)| Some(*wire) == now)
                .map_or(JoinPolicy::Open, |(policy, _)| *policy);
            of(
                JOIN_POLICIES.iter().map(|(policy, _)| policy.label()),
                current.label(),
            )
        }
        // The text channel where the party says who joined.
        ListField::DefaultChannel => {
            let data = party?;
            of(
                data.channels_of(ChannelKind::Text)
                    .into_iter()
                    .map(|room| room.name.clone()),
                data.channels
                    .get(data.settings.default_channel_id)
                    .map(|channel| channel.name.clone())
                    .unwrap_or_default(),
            )
        }
        ListField::ChannelUserLimit => of(
            USER_LIMITS.iter().map(|limit| user_limit_label(*limit)),
            user_limit_label(edited_room(party?, view)?.user_limit),
        ),
        ListField::CodesPerMember => of(
            CODES_PER_MEMBER
                .iter()
                .map(|codes| codes_per_member_label(*codes)),
            codes_per_member_label(party?.settings.max_unused_join_codes_per_member),
        ),
        ListField::NewCodeRole | ListField::PromptCodeRole => {
            let code = new_code(view, field)?;
            let roles = code_roles(party?);
            let current = roles
                .iter()
                .find(|role| role.id == code.role)
                .map(|role| role.name.clone())
                .unwrap_or_default();
            of(roles.into_iter().map(|role| role.name), current)
        }
        ListField::NewCodeExpires | ListField::PromptCodeExpires => {
            let current = new_code(view, field)?.expires.clone();
            of(
                code_lifetimes(party?).into_iter().map(|(label, _)| label),
                current,
            )
        }
        ListField::NewRoomUserLimit => match &view.prompt {
            Some(Prompt::CreateChannel(create)) if create.voice => of(
                USER_LIMITS.iter().map(|limit| user_limit_label(*limit)),
                create.user_limit.clone(),
            ),
            _ => return None,
        },
    };
    (!listed.options.is_empty()).then_some(listed)
}

/// The open list as the window shows it.
pub fn open_list(sources: &Sources, view: &ViewState) -> Option<OpenList> {
    let field = view.open_list?;
    let listed = listed(field, sources, view)?;
    Some(OpenList::new(field, listed.options, &listed.current))
}

/// The user limit a label of the lists stands for: its number, or 0 for the
/// one that has none, "No limit".
pub fn user_limit_of(label: &str) -> u32 {
    label.parse().unwrap_or(0)
}

/// The lifetime in seconds a label of the lists stands for in `data`; 0,
/// the party's own default, for a text that is not one of them.
pub fn lifetime_of(data: &PartyData, label: &str) -> u32 {
    code_lifetimes(data)
        .into_iter()
        .find(|(known, _)| known == label)
        .map_or(0, |(_, seconds)| seconds)
}

/// Takes the choice at `index` of the open list, and closes the list. A
/// place the list does not have chooses nothing.
pub fn choose(view: &mut ViewState, sources: &Sources, index: usize) -> Vec<Effect> {
    let Some(field) = view.open_list.take() else {
        return Vec::new();
    };
    let Some(label) =
        listed(field, sources, view).and_then(|listed| listed.options.into_iter().nth(index))
    else {
        return Vec::new();
    };
    let update = |failed: &str, change: &dyn Fn(&mut v2::UpdateServerSettings)| {
        let Some((party, session)) = front(view, sources) else {
            return Vec::new();
        };
        let mut update = v2::UpdateServerSettings {
            base_revision: session.data.settings.revision,
            ..v2::UpdateServerSettings::default()
        };
        change(&mut update);
        vec![ask(
            party,
            session,
            PartyRequest::UpdateServerSettings(Box::new(update)),
            failed,
            Then::Nothing,
        )]
    };
    let device = |input: bool, state: &DeviceState| match device_at(state, index) {
        Some(device) => vec![Effect::SetDevice { input, device }],
        None => Vec::new(),
    };
    // A choice of the camera, its size or its rate: it is remembered, and
    // a preview that runs is started again with it.
    let camera = |change: &dyn Fn(&mut stored::VideoSettings)| {
        let mut settings = sources.client.settings.clone();
        change(&mut settings.video);
        if settings == sources.client.settings {
            return Vec::new();
        }
        let preview = follow_preview(view, &settings);
        let mut effects = vec![Effect::SaveSettings(Box::new(settings))];
        effects.extend(preview);
        effects
    };
    match field {
        ListField::InputDevice => device(true, &sources.audio.input),
        ListField::OutputDevice => device(false, &sources.audio.output),
        // The camera is remembered by its name, as a device of the audio
        // is.
        ListField::Camera => camera(&|video| video.camera_device = Some(label.clone())),
        // The lists of the page offer what its camera reaches, so a place
        // in them is a place among those.
        ListField::CameraResolution => {
            let offered = cameras::resolutions(chosen_camera(view, &sources.client.settings));
            match offered.get(index) {
                Some(resolution) => camera(&|video| video.camera_resolution = *resolution),
                None => Vec::new(),
            }
        }
        ListField::CameraFrameRate => {
            let settings = &sources.client.settings;
            let chosen = chosen_camera(view, settings);
            let (resolution, _) = cameras::fit(chosen, &settings.video);
            match cameras::frame_rates(chosen, resolution).get(index) {
                Some(rate) => camera(&|video| video.camera_frame_rate = *rate),
                None => Vec::new(),
            }
        }
        // What the camera menu chooses is the setting of the page: it is
        // remembered, and a camera that runs follows it.
        ListField::MenuCameraResolution => save(sources, |settings| {
            if let Some(resolution) = stored::CameraResolution::ALL.get(index) {
                settings.video.camera_resolution = *resolution;
            }
        }),
        ListField::MenuCameraFrameRate => save(sources, |settings| {
            if let Some(rate) = stored::FrameRate::ALL.get(index) {
                settings.video.camera_frame_rate = *rate;
            }
        }),
        ListField::ShareResolution => save(sources, |settings| {
            if let Some(scale) = stored::ShareScale::ALL.get(index) {
                settings.video.share_scale = *scale;
            }
        }),
        ListField::ShareFrameRate => save(sources, |settings| {
            if let Some(rate) = stored::FrameRate::ALL.get(index) {
                settings.video.share_frame_rate = *rate;
            }
        }),
        // The engine follows the row: a lower limit removes at once what
        // is over it.
        ListField::PictureCacheLimit => save(sources, |settings| {
            if let Some(limit) = StorageSettings::LIMITS_MIB.get(index) {
                settings.storage.picture_cache_mib = *limit;
            }
        }),
        ListField::JoinPolicy => match JOIN_POLICIES.get(index) {
            Some((_, wire)) => update(msg::failed_change_join_policy(), &|update| {
                update.join_policy = Some(*wire as i32);
            }),
            None => Vec::new(),
        },
        ListField::DefaultChannel => {
            let room = front(view, sources).and_then(|(_, session)| {
                session
                    .data
                    .channels_of(ChannelKind::Text)
                    .get(index)
                    .map(|channel| channel.id)
            });
            match room {
                Some(room) => update(msg::failed_change_join_channel(), &|update| {
                    update.default_channel_id = Some(room);
                }),
                None => Vec::new(),
            }
        }
        ListField::CodesPerMember => match CODES_PER_MEMBER.get(index) {
            Some(codes) => update(msg::failed_change_codes_per_member(), &|update| {
                update.max_unused_join_codes_per_member = Some(*codes);
            }),
            None => Vec::new(),
        },
        ListField::ChannelUserLimit => {
            let Some((party, session)) = front(view, sources) else {
                return Vec::new();
            };
            let Some(room) = edited_room(&session.data, view) else {
                return Vec::new();
            };
            let limit = user_limit_of(&label);
            if limit == room.user_limit {
                return Vec::new();
            }
            vec![ask(
                party,
                session,
                PartyRequest::UpdateChannel(v2::UpdateChannel {
                    channel_id: room.id,
                    base_revision: room.revision,
                    user_limit: Some(limit),
                    ..v2::UpdateChannel::default()
                }),
                msg::failed_change_room_limit(),
                Then::Nothing,
            )]
        }
        // The dialog keeps the choice until it makes the code.
        ListField::NewCodeRole | ListField::PromptCodeRole => {
            let role = front(view, sources)
                .and_then(|(_, session)| code_roles(&session.data).get(index).map(|role| role.id));
            if let (Some(role), Some(code)) = (role, new_code_mut(view, field)) {
                code.role = role;
            }
            Vec::new()
        }
        ListField::NewCodeExpires | ListField::PromptCodeExpires => {
            if let Some(code) = new_code_mut(view, field) {
                code.expires = label;
            }
            Vec::new()
        }
        // The dialog keeps the choice until it creates the room.
        ListField::NewRoomUserLimit => {
            if let Some(Prompt::CreateChannel(create)) = &mut view.prompt {
                create.user_limit = label;
            }
            Vec::new()
        }
        // The dialog keeps the choice until it shares: it is this share's,
        // not the Video and sharing page's.
        ListField::PickerResolution => {
            if let (Some(pick), Some(scale)) = (&mut view.share, stored::ShareScale::ALL.get(index))
            {
                pick.scale = *scale;
            }
            Vec::new()
        }
        ListField::PickerFrameRate => {
            if let (Some(pick), Some(rate)) = (&mut view.share, stored::FrameRate::ALL.get(index)) {
                pick.share_rate = *rate;
            }
            Vec::new()
        }
        ListField::PickerCodec => {
            if let (Some(pick), Some(codec)) =
                (&mut view.share, stored::CodecChoice::ALL.get(index))
            {
                pick.codec = *codec;
            }
            Vec::new()
        }
        ListField::NotificationSound => save(sources, |settings| {
            if let Some(name) = SOUNDS.get(index) {
                (*name).clone_into(&mut settings.app.notification_sound);
            }
        }),
        // The first row is that of the system; the turn that writes this
        // puts the language into use.
        ListField::Language => save(sources, |settings| {
            settings.app.language = index
                .checked_sub(1)
                .and_then(|index| l10n::languages().get(index).copied())
                .map(|language| l10n::tag(language).to_owned());
        }),
        // No list of it opens, so there is no choice to take.
        ListField::PickerAudioScope | ListField::MoveTo => Vec::new(),
    }
}
