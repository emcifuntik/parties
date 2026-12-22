//! The projection: from the engine's state, the rows of the client database
//! and the view state to everything the window shows.
//!
//! A pure function. No I/O and no clock: the time is an argument. Every
//! list has one order that depends on the rows and not on the order they
//! arrived in: channels by position and id, roles by rank, people by name
//! and id, parties as the database lists them.

mod admin;
mod chat;
mod diagnostics;
#[cfg(test)]
mod diagnostics_tests;
mod party;
mod share_limit;
mod video;

use parties_core::{CacheUsage, ConnectionState, DeviceError, DeviceProblem, DeviceState, Reach};
use parties_proto::v2::ChannelKind;
use parties_store::settings as stored;

pub(in crate::live) use self::admin::{
    OWNER_ROW, admin_channel, channel_row, overrides, role_color, role_draft, role_list, wire_color,
};
pub(in crate::live) use self::chat::{
    EVERYONE_TEXT, ImagePolicy, chat_permissions, composed, download_of, mention_rows,
    preview_candidate, preview_files, reply_draft, selected_channel, shown_reactions, shown_text,
    why_not_sent,
};
use self::party::PartyView;
pub(in crate::live) use self::video::{
    NoteBasis, codec_choice, note_basis, picker_resolution, stream_source,
};
use super::cameras;
use super::limits::ROOM_PREVIEW_AVATARS;
use super::lists;
use super::route;
use super::source::{PartyData, SessionSource, Sources};
use super::text;
use super::view::ViewState;
use crate::model::{
    Access, AppSettings, AppSwitch, Avatar, CenterView, ChannelId, Chat, Home, IdentityCard,
    InputMode, KeyStorage, Keys, MemberList, Onboarding, PartyCard, PartyHeader, PartyIcon,
    PartyId, PartyLink, PartyName, PartyTab, PictureCrop, Presence, Profile, Reconnecting,
    RoomPreview, RoomRef, SelfState, ShellState, StorageSettings, Streams, Switcher, UpdateChannel,
    Updates, UserId, VideoSettings, View, VoiceSettings,
};
use crate::theme::LightId;
use crate::{l10n, msg};

/// Everything the main window shows, at `now_ms` (milliseconds since the
/// Unix epoch).
pub fn project(sources: &Sources, view: &ViewState, now_ms: i64) -> ShellState {
    let front = view.front.and_then(|party| sources.session_of(party));
    let party = front.map(|session| PartyView::new(session, sources, view, now_ms));
    let voice = super::route::voice(view, sources)
        .map(|(_, session)| PartyView::new(session, sources, view, now_ms));
    let settings = &sources.client.settings;
    let shown = shown_view(sources, view);

    ShellState {
        light: light_id(settings.appearance.light),
        backdrop_blur: settings.appearance.backdrop_blur,
        show_chat_images: settings.appearance.show_chat_images,
        reduce_motion: settings.appearance.reduce_motion,
        language: parties_l10n::language(),
        switcher: Switcher {
            view: shown,
            parties: sources
                .client
                .parties
                .iter()
                .map(|record| PartyTab {
                    id: PartyId(record.id),
                    name: sources.party_name(record.id),
                    icon: record.icon,
                    picture: sources.party_picture(record.id),
                    reachable: reachable(sources, view, record.id),
                })
                .collect(),
            connected: front.and_then(|session| session.party).map(PartyId),
        },
        onboarding: onboarding(sources, view),
        home: home(sources, view, now_ms),
        join: view.join.clone(),
        trust: view.trust.clone(),
        settings_page: view.settings_page,
        profile: profile(sources, view),
        keys: Keys {
            keys: sources
                .client
                .identity
                .iter()
                .flat_map(|identity| &identity.keys)
                .map(|key| key.entry(now_ms))
                .collect(),
        },
        voice: voice_settings(sources, view),
        video: video_settings(sources, view),
        hotkeys: view.hotkeys.clone(),
        app: app_settings(&settings.app, view),
        storage: storage_settings(&settings.storage, sources.kept),
        party: party.as_ref().map_or_else(no_party, PartyView::header),
        // A page whose permission went while it was open gives way to the
        // first the user may open, or to the channels when there is none.
        party_settings: view.party_settings.and_then(|page| {
            let pages = party.as_ref()?.data.settings_pages();
            pages
                .contains(&page)
                .then_some(page)
                .or(pages.first().copied())
        }),
        party_admin: admin::party_admin(party.as_ref(), view, now_ms),
        voice_rooms: party.as_ref().map_or_else(Vec::new, PartyView::voice_rooms),
        text_channels: party
            .as_ref()
            .map_or_else(Vec::new, PartyView::text_channels),
        selected_channel: ChannelId(
            party
                .as_ref()
                .and_then(PartyView::selected_channel)
                .unwrap_or(0),
        ),
        center: match (&party, view.center) {
            (Some(party), CenterView::Room) if party.own_room().is_some() => CenterView::Room,
            _ => CenterView::Chat,
        },
        // The stream on show is one of the room the user is in.
        stream_view: voice.as_ref().and_then(PartyView::stream_view),
        chat: party.as_ref().map_or_else(no_chat, PartyView::chat),
        draft: view.draft.clone(),
        mention: party.as_ref().and_then(PartyView::mention),
        members: party.as_ref().map_or_else(
            || MemberList {
                groups: Vec::new(),
                hidden: 0,
            },
            PartyView::member_list,
        ),
        member_search: view.member_search.clone(),
        members_panel_open: view.members_panel_open,
        me: me(sources, party.as_ref(), voice.as_ref()),
        open_menu: view.open_menu,
        party_menu_open: view.party_menu_open && party.is_some(),
        prompt: view.prompt.clone(),
        key_dialog: view.key_dialog.clone(),
        // What the Stream menu opens is for the room of the user's voice.
        share: voice.as_ref().and_then(PartyView::share_picker),
        camera_menu: voice.as_ref().and_then(PartyView::camera_menu),
        music_menu: voice.as_ref().and_then(PartyView::music_menu),
        music_heard: voice
            .as_ref()
            .map(PartyView::music_heard)
            .unwrap_or_default(),
        channel_menu: view
            .channel_menu
            .filter(|channel| party.as_ref().is_some_and(|party| party.has(*channel))),
        // The menu of a card, while Home shows the card.
        home_menu: view
            .home_menu
            .filter(|party| view.view == View::Home && sources.party(*party).is_some())
            .map(PartyId),
        renaming: view.renaming.clone().filter(|_| party.is_some()),
        profile_card: view
            .profile_card
            .and_then(|user| party.as_ref()?.profile_card(user)),
        reconnecting: reconnecting(sources, view),
        toasts: view
            .toasts
            .iter()
            .map(|entry| entry.toast.clone())
            .collect(),
        crop: view.crop.clone(),
        open_list: lists::open_list(sources, view),
        diagnostics: diagnostics::diagnostics(sources, view),
        recent_emoji: settings.app.recent_emoji.clone(),
        emoji_picker: None,
    }
}

/// The view the window is on: a party view needs its party in the list.
fn shown_view(sources: &Sources, view: &ViewState) -> View {
    match view.view {
        View::Party(PartyId(id)) if sources.party(id).is_none() => View::Home,
        other => other,
    }
}

/// Whether a party's tile is lit: it is dimmed while the client knows that
/// it cannot reach the party.
fn reachable(sources: &Sources, view: &ViewState, party: u64) -> bool {
    match sources.session_of(party) {
        Some(session) => session.data.connection.is_connected(),
        None => !view.unreachable.contains(&party),
    }
}

/// How many members of the mirrored directory are not offline.
fn online_count(data: &PartyData) -> u32 {
    let listed = data
        .members
        .values()
        .filter(|member| party::presence(member.presence) != Presence::Offline)
        .count();
    // The user is connected, whether or not the directory lists them.
    let own = usize::from(!data.members.contains(data.user_id));
    u32::try_from(listed + own).unwrap_or(u32::MAX)
}

/// How many people the party admits; without a limit, how many it has.
fn capacity(data: &PartyData) -> u32 {
    if data.settings.max_members > 0 {
        data.settings.max_members
    } else {
        data.member_count
    }
}

/// Whether a new identity needs more than the address to get in.
fn locked(data: &PartyData) -> bool {
    use parties_proto::v2::JoinPolicy;
    !matches!(
        JoinPolicy::try_from(data.settings.join_policy),
        Ok(JoinPolicy::Open | JoinPolicy::Unspecified)
    )
}

/// How the client stands with a party. A session says so itself; of a
/// party without one, what it answered to the server query (`reach`) says
/// whether it is there. Only an answer the party's pinned key signed is
/// kept as an answer: a party that is silent and one that was not asked
/// are shown as a party that does not answer. One at whose address
/// somebody answers with another key has a state of its own
/// ([`PartyLink::OtherServer`]): it is not online, and nothing of what
/// was answered there is shown.
fn link(
    session: Option<&SessionSource>,
    view: &ViewState,
    party: u64,
    reach: Option<&Reach>,
    last: String,
) -> PartyLink {
    match session.map(|session| &session.data) {
        Some(data) => match &data.connection {
            ConnectionState::Connected => PartyLink::Connected {
                online: online_count(data),
                capacity: capacity(data),
                // 0 until the transport has an estimate.
                latency_ms: data.latency_ms().unwrap_or(0),
            },
            ConnectionState::Reconnecting { attempt, .. } => {
                PartyLink::Reconnecting { attempt: *attempt }
            }
            ConnectionState::Disconnected(_) => PartyLink::Offline { last_seen: last },
        },
        None if view.connecting.contains(&party) => PartyLink::Reconnecting { attempt: 1 },
        None => match reach {
            Some(Reach::Online(answer)) => PartyLink::Reachable {
                online: answer.details.map(|told| told.users),
                capacity: answer.details.map_or(0, |told| told.capacity),
                latency_ms: u32::try_from(answer.round_trip.as_millis()).unwrap_or(u32::MAX),
            },
            // The engine keeps nothing of an answer another key signed:
            // there is no count and no name to show, only that somebody
            // else is there.
            Some(Reach::WrongKey) => PartyLink::OtherServer,
            Some(Reach::Silent) | None => PartyLink::Offline { last_seen: last },
        },
    }
}

fn home(sources: &Sources, view: &ViewState, now_ms: i64) -> Home {
    let parties = sources
        .client
        .parties
        .iter()
        .map(|record| {
            let session = sources.session_of(record.id);
            let last = record
                .last_connected_ms
                .map_or_else(|| "never".to_owned(), |then| text::ago(now_ms, then));
            let connected = session.filter(|session| session.data.connection.is_connected());
            let reach = sources.reach.get(&record.id);
            PartyCard {
                id: PartyId(record.id),
                name: sources.party_name(record.id),
                icon: record.icon,
                picture: sources.party_picture(record.id),
                address: record.address.clone(),
                locked: match session {
                    Some(session) => locked(&session.data),
                    // What the party answered, when it tells.
                    None => reach
                        .and_then(Reach::answer)
                        .and_then(|answer| answer.details)
                        .is_some_and(|told| told.needs_join_credential),
                },
                link: link(session, view, record.id, reach, last),
                rooms: connected.map_or_else(Vec::new, |session| room_previews(&session.data)),
            }
        })
        .collect();
    Home {
        parties,
        identity: IdentityCard {
            fingerprint: sources
                .client
                .identity
                .as_ref()
                .and_then(|identity| identity.fingerprint.as_ref())
                .map(text::short_fingerprint)
                .unwrap_or_default(),
            key: sources
                .client
                .identity
                .as_ref()
                .map_or(KeyStorage::Device, |identity| identity.storage),
        },
    }
}

/// The voice rooms with people in them, as a party row previews them.
fn room_previews(data: &PartyData) -> Vec<RoomPreview> {
    data.channels_of(ChannelKind::Voice)
        .into_iter()
        .filter_map(|room| {
            let people = party::people_in(data, room.id);
            if people.is_empty() {
                return None;
            }
            Some(RoomPreview {
                name: room.name.clone(),
                avatars: people
                    .iter()
                    .take(ROOM_PREVIEW_AVATARS)
                    .map(|user| data.avatar(*user, data.member_name(*user)))
                    .collect(),
                people: u32::try_from(people.len()).unwrap_or(u32::MAX),
            })
        })
        .collect()
}

/// The first run, with the picture the user has chosen for themselves
/// already.
fn onboarding(sources: &Sources, view: &ViewState) -> Option<Onboarding> {
    let mut onboarding = view.onboarding.clone()?;
    if let Onboarding::Create(create) = &mut onboarding {
        create.picture = sources
            .client
            .picture
            .as_ref()
            .map(|own| own.picture.clone());
    }
    Some(onboarding)
}

fn profile(sources: &Sources, view: &ViewState) -> Profile {
    Profile {
        picture: sources.client.picture.as_ref().map(|own| {
            format!(
                "{side} \u{d7} {side}, {}",
                own.detail,
                side = PictureCrop::SAVED_SIDE
            )
        }),
        display_name: view.display_name.clone(),
        party_names: sources
            .client
            .parties
            .iter()
            .map(|record| {
                let session = sources.session_of(record.id);
                let nickname = match session {
                    Some(session) => Some(session.data.own().nickname.clone()),
                    None => record.nickname.clone(),
                }
                .filter(|nickname| !nickname.is_empty());
                PartyName {
                    party: PartyId(record.id),
                    party_name: sources.party_name(record.id),
                    icon: record.icon,
                    connected: session
                        .is_some_and(|session| session.data.connection.is_connected()),
                    nickname,
                }
            })
            .collect(),
    }
}

/// The banner of a lost party: the party in front when it is the one, else
/// the first session that is trying to get back.
fn reconnecting(sources: &Sources, view: &ViewState) -> Option<Reconnecting> {
    let trying = |session: &&SessionSource| {
        matches!(
            session.data.connection,
            ConnectionState::Reconnecting { .. }
        )
    };
    let session = view
        .front
        .and_then(|party| sources.session_of(party))
        .filter(trying)
        .or_else(|| sources.sessions.iter().find(trying))?;
    let ConnectionState::Reconnecting { attempt, retry_in } = &session.data.connection else {
        return None;
    };
    let data = &session.data;
    Some(Reconnecting {
        party: session
            .party
            .map(|party| sources.party_name(party))
            .unwrap_or_else(|| data.settings.name.clone()),
        attempt: *attempt,
        next_try: text::in_span(*retry_in),
        rejoin: data
            .voice
            .channel_id
            .and_then(|room| data.channel(room, ChannelKind::Voice))
            .map(|room| room.name.clone()),
    })
}

/// The session whose reconnect the banner announces.
pub fn reconnecting_session(sources: &Sources, view: &ViewState) -> Option<super::SessionKey> {
    let trying = |session: &&SessionSource| {
        matches!(
            session.data.connection,
            ConnectionState::Reconnecting { .. }
        )
    };
    view.front
        .and_then(|party| sources.session_of(party))
        .filter(trying)
        .or_else(|| sources.sessions.iter().find(trying))
        .map(|session| session.key)
}

/// The header of a window that is on no party.
fn no_party() -> PartyHeader {
    PartyHeader {
        name: String::new(),
        icon: PartyIcon::Server,
        picture: None,
        locked: false,
        owned: false,
        access: Access::none(),
        online: 0,
        capacity: 0,
    }
}

fn no_chat() -> Chat {
    Chat::new(ChannelId(0), "", "", Vec::new())
}

/// The user while no party is in front: the name of the profile.
fn nobody(sources: &Sources) -> SelfState {
    let name = sources.client.settings.account.display_name.clone();
    SelfState {
        user: UserId(0),
        avatar: Avatar::monogram(&name).with_picture(
            sources
                .client
                .picture
                .as_ref()
                .map(|own| own.picture.clone()),
        ),
        name,
        // What the user chose is what every party is told on connect.
        presence: if sources.client.settings.app.do_not_disturb {
            Presence::DoNotDisturb
        } else {
            Presence::Online
        },
        room: None,
        latency_ms: None,
        muted: false,
        deafened: false,
        server_muted: false,
        server_deafened: false,
        streams: Streams::default(),
    }
}

/// The user as the window shows them: the name, the picture and the
/// presence of the party in front (or of the profile), and the voice of
/// the party the user's voice is in ([`route::voice`]): its room, with the
/// name of the party when that is not the one in front, its latency, its
/// flags and its streams.
fn me(sources: &Sources, front: Option<&PartyView>, voice: Option<&PartyView>) -> SelfState {
    let mut me = front.map_or_else(|| nobody(sources), PartyView::me);
    let Some(voice) = voice.filter(|voice| Some(voice.party) != front.map(|front| front.party))
    else {
        return me;
    };
    let theirs = voice.me();
    me.room = theirs.room.map(|room| RoomRef {
        party: Some(sources.party_name(voice.party)),
        ..room
    });
    me.latency_ms = theirs.latency_ms;
    me.muted = theirs.muted;
    me.deafened = theirs.deafened;
    me.server_muted = theirs.server_muted;
    me.server_deafened = theirs.server_deafened;
    me.streams = theirs.streams;
    me
}

/// The light the database names.
pub fn light_id(light: stored::Light) -> LightId {
    LightId::from_name(light.name()).unwrap_or_default()
}

/// The light as the database names it.
pub fn stored_light(light: LightId) -> stored::Light {
    stored::Light::from_name(&light.name().to_ascii_lowercase()).unwrap_or(stored::defaults::LIGHT)
}

/// The sensitivity of the input gate in dB, as its slider holds it: the
/// engine has it as a position on the meter, whose floor is -60 dB.
pub fn sensitivity_db(position: f32) -> i32 {
    let floor = VoiceSettings::METER_FLOOR_DB as f32;
    (position.clamp(0.0, 1.0) * -floor + floor).round() as i32
}

/// A volume in percent, as its slider holds it: the engine has 1 for the
/// sound as it is.
pub fn volume_percent(volume: f32) -> i32 {
    (volume.max(0.0) * 100.0).round() as i32
}

/// Whether the input meter is in view: the Voice and audio page is.
pub fn meter_in_view(view: &ViewState) -> bool {
    view.onboarding.is_none()
        && view.view == View::Settings
        && view.settings_page == crate::model::SettingsPage::VoiceAndAudio
}

/// Whether there is no microphone: the system lists no input device, and
/// none opened when the engine tried, which it does in a voice room and
/// while the Voice and audio page is in view. It is the state the notice
/// "The microphone cannot be used." comes from, with nothing to choose
/// instead. An empty list alone does not say it: the list is empty too
/// until the engine's audio is first used.
///
/// A microphone the system does not let the client hear is none either,
/// though it is listed.
fn no_microphone(input: &DeviceState) -> bool {
    microphone_not_allowed(input)
        || input.devices.is_empty() && matches!(input.problem, Some(DeviceProblem::Unavailable(_)))
}

fn microphone_not_allowed(input: &DeviceState) -> bool {
    input.problem == Some(DeviceProblem::Unavailable(DeviceError::NotAllowed))
}

fn voice_settings(sources: &Sources, view: &ViewState) -> VoiceSettings {
    let audio = &sources.audio;
    // Nothing to list and nothing that opens: the field says so in place
    // of a device nobody can choose.
    let no_microphone = no_microphone(&audio.input);
    VoiceSettings {
        input_device: if microphone_not_allowed(&audio.input) {
            msg::voice_microphone_not_allowed().to_owned()
        } else if no_microphone {
            VoiceSettings::no_microphone().to_owned()
        } else {
            lists::device_label(&audio.input)
        },
        no_microphone,
        output_device: lists::device_label(&audio.output),
        input_mode: match audio.settings.input_mode {
            stored::InputMode::VoiceActivity => InputMode::VoiceActivity,
            stored::InputMode::PushToTalk => InputMode::PushToTalk,
        },
        // The meter runs while its page is in view; elsewhere there is
        // nothing to show.
        input_level: if meter_in_view(view) {
            audio.level.clamp(0.0, 1.0)
        } else {
            0.0
        },
        sensitivity_db: sensitivity_db(audio.settings.sensitivity),
        noise_suppression: audio.settings.noise_suppression,
        echo_cancellation: audio.settings.echo_cancellation,
        automatic_gain: audio.settings.automatic_gain,
        output_volume: volume_percent(audio.settings.output_volume),
        microphone_test: audio.microphone_test,
        output_test: audio.output_test,
    }
}

fn video_settings(sources: &Sources, view: &ViewState) -> VideoSettings {
    let video = &sources.client.settings.video;
    let limits = lists::video_limits(view, sources);
    // The camera the page is about, once the engine has listed the
    // cameras for it; until then the one that was chosen last.
    let chosen = route::chosen_camera(view, &sources.client.settings);
    let camera = match &view.cameras {
        Some(list) if list.listed => chosen.map_or_else(
            || VideoSettings::no_camera().to_owned(),
            |camera| camera.name.clone(),
        ),
        _ => video
            .camera_device
            .clone()
            .unwrap_or_else(|| VideoSettings::looking_for_cameras().to_owned()),
    };
    // What that camera gives for the size and the rate that were wished
    // for: the page shows what a preview and a share run at.
    let (resolution, rate) = cameras::fit(chosen, video);
    VideoSettings {
        camera,
        camera_resolution: lists::camera_resolution_label(resolution),
        camera_frame_rate: lists::frame_rate_label(rate),
        camera_preview: view.camera_preview,
        codec: video::codec_choice(video.codec),
        encoder: video::encoder(sources),
        share_resolution: lists::share_scale_label(video.share_scale).to_owned(),
        share_frame_rate: lists::frame_rate_label(video.share_frame_rate),
        share_bitrate_mbps: mbps(video.share_bitrate_kbps),
        share_bitrate_limit_mbps: limits
            .map(|limits| limits.max_video_bitrate / 1000)
            .filter(|limit| *limit < *stored::SHARE_BITRATE_RANGE.end() / 1000)
            .map(|limit| i32::try_from(limit).unwrap_or(i32::MAX)),
        share_height_limit: limits
            .map(|limits| limits.max_video_height)
            .filter(|limit| *limit != u32::MAX),
        share_audio: video.share_audio,
    }
}

/// A bitrate in whole Mbps, as the slider of the page holds it.
pub fn mbps(kbps: u32) -> i32 {
    i32::try_from((kbps.saturating_add(500) / 1000).max(1)).unwrap_or(i32::MAX)
}

/// The Storage page: the limit the database keeps, and what the engine
/// says it keeps on disk right now.
fn storage_settings(
    storage: &stored::StorageSettings,
    kept: Option<CacheUsage>,
) -> StorageSettings {
    StorageSettings {
        picture_limit: StorageSettings::limit_label(storage.picture_cache_mib),
        pictures_kept: match kept {
            None => StorageSettings::not_kept().to_owned(),
            Some(kept) if kept.files == 0 => StorageSettings::nothing_kept().to_owned(),
            Some(kept) => msg::storage_pictures_kept(kept.files, &text::size(kept.bytes)),
        },
        can_clear: kept.is_some_and(|kept| kept.files > 0),
        keeps_pictures: kept.is_some(),
    }
}

fn app_settings(app: &stored::AppSettings, view: &ViewState) -> AppSettings {
    let switches = [
        (AppSwitch::NotifyMentions, app.notify_mentions),
        (AppSwitch::NotifyRoomJoins, app.notify_room_joins),
        (AppSwitch::NotifyStreams, app.notify_streams),
        (AppSwitch::StartWithSystem, app.start_with_system),
        (AppSwitch::StartMinimised, app.start_minimised),
        (AppSwitch::CloseToTray, app.close_to_tray),
        (AppSwitch::DiagnosticsOverlay, app.diagnostics_overlay),
    ];
    let version = env!("CARGO_PKG_VERSION");
    AppSettings {
        switches: switches
            .into_iter()
            .filter(|(_, on)| *on)
            .map(|(switch, _)| switch)
            .collect(),
        language: (l10n::languages().len() > 1)
            .then(|| lists::language_label(app.language.as_deref())),
        notification_sound: lists::sound_label(&app.notification_sound).to_owned(),
        sounds: app.notification_sound != stored::defaults::NO_SOUND,
        sound_volume: i32::from(app.notification_volume),
        do_not_disturb: app.do_not_disturb,
        version: version.to_owned(),
        build: format!("Parties {version}"),
        updates: view.updates.clone().map(|state| Updates {
            channel: match app.update_channel {
                stored::UpdateChannel::Stable => UpdateChannel::Stable,
                stored::UpdateChannel::Beta => UpdateChannel::Beta,
            },
            state,
        }),
    }
}

#[cfg(test)]
mod tests;
