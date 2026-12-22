//! Routing: what a [`Command`] does to the view state, and which effects it
//! asks for.
//!
//! A pure function of the view state, the sources and the command. What
//! only the window knows changes here and now; everything else is an
//! [`Effect`] whose [`Outcome`](super::effect::Outcome) comes back through
//! [`settle()`].
//!
//! The window-only behaviour is that of the fixture core
//! (`crate::fixtures::FixtureCore`): what closes, what opens, which dialog
//! asks. What the fixture invented (the data, and whether a request
//! succeeds) is the engine's here.

mod admin;
mod chat;
mod devices;
mod lookup;
mod picks;
mod settle;
mod video;

use parties_core::{AudioSettings, DeviceChoice, DeviceError, DeviceId, DeviceProblem};
use parties_proto::v2::{self, ChannelKind};
use parties_store::Settings;
use parties_store::settings as stored;

pub use self::chat::{
    chat_changed, chat_upkeep, in_view, kept_mentions, wanted_chat, wanted_previews, written,
};
pub use self::devices::{
    camera_preview_changed, chosen_camera, devices_upkeep, follow_preview, video_page_in_view,
};
pub use self::lookup::{join_upkeep, parties_watched, wanted_lookup, watch_effect};
pub use self::settle::{sessions_changed, settle};
pub(super) use self::video::camera_on_show;
pub(super) use self::video::heard;
pub use self::video::{
    DiagnosticsWish, StreamWish, camera_wish, diagnostics_in_view, full_screen, shown_streams,
    stats_in_view, stream_on_show, stream_upkeep, stream_wish, wanted_stills, wanted_stream,
    watch_steps,
};
use super::effect::{Ask, Effect, JoinTarget, Page, PartyRequest, Then};
use super::lists;
use super::project::{
    channel_row, mbps, meter_in_view, reconnecting_session, sensitivity_db, stored_light,
    volume_percent,
};
use super::source::{AudioData, PartyData, SessionSource, Sources};
use super::target;
use super::view::{Owned, ViewState};
use crate::commands::Command;
use crate::model::{
    AdminChannel, AppSwitch, CenterView, ChannelId, CodecChoice, Confirm, ConfirmAction,
    CreateChannel, CreateIdentity, HotkeyClash, InputMode, JoinDialog, JoinHolds, JoinServer,
    KeyDialog, KeyHome, KeyKind, KeyStorage, KeyTask, KeyWait, ListField, NewJoinCode, Nickname,
    NicknameOf, Onboarding, PHRASE_WORDS, PartyId, PartySettingsPage, PictureCrop, Presence,
    Prompt, RenameChannel, RestoreIdentity, RestoreMethod, RoleId, RoomId, SettingsPage,
    TrustDialog, TrustKind, UpdateChannel, UpdateState, View, VoiceBlockMenu,
};
use crate::msg;

/// The first step of the first run. The key lives on this device until
/// the user chooses another home for it.
pub fn first_step() -> Onboarding {
    Onboarding::Create(CreateIdentity {
        name: String::new(),
        picture: None,
        home: KeyHome::Device,
    })
}

/// The party in front and its session.
pub(super) fn front<'a>(
    view: &ViewState,
    sources: &'a Sources,
) -> Option<(u64, &'a SessionSource)> {
    let party = view.front?;
    Some((party, sources.session_of(party)?))
}

/// The session of the user's voice and its party: the one that has the
/// microphone, which is the one in a voice room, whichever party is in
/// front; without one, the party in front. Mute, deafen, "Leave", the
/// Stream menu and the controls of a share act on it.
pub(in crate::live) fn voice<'a>(
    view: &ViewState,
    sources: &'a Sources,
) -> Option<(u64, &'a SessionSource)> {
    sources
        .microphone_session()
        .or_else(|| front(view, sources))
}

/// Ends a capture of a shortcut when the turn changed the view or the page
/// of Settings: the keys pressed after that are not an answer to the
/// Hotkeys page. `before` is the view and the page before the turn.
pub fn capture_upkeep(view: &mut ViewState, before: (View, SettingsPage)) {
    if (view.view, view.settings_page) != before {
        view.hotkeys.capturing = None;
    }
}
/// A request on the session of the party in front.
pub(super) fn ask(
    party: u64,
    session: &SessionSource,
    request: PartyRequest,
    failed: impl Into<String>,
    then: Then,
) -> Effect {
    Effect::Request(Box::new(Ask {
        session: session.key,
        party,
        request,
        failed: failed.into(),
        then,
    }))
}

/// The engine's audio settings with a change, as the effect that sets
/// them. The engine keeps them between runs: the window does not write
/// them to the database as well.
fn set_audio(sources: &Sources, change: impl FnOnce(&mut AudioSettings)) -> Vec<Effect> {
    let mut audio = sources.audio.settings;
    change(&mut audio);
    if audio == sources.audio.settings {
        Vec::new()
    } else {
        vec![Effect::SetAudio(audio)]
    }
}

/// The settings with a change, as the effect that writes them.
pub(super) fn save(sources: &Sources, change: impl FnOnce(&mut Settings)) -> Vec<Effect> {
    let mut settings = sources.client.settings.clone();
    change(&mut settings);
    if settings == sources.client.settings {
        Vec::new()
    } else {
        vec![Effect::SaveSettings(Box::new(settings))]
    }
}

/// The rows of the client database follow the effects that write them at
/// once: the window shows a setting as changed before the database has
/// answered. A write that fails comes back as a notice.
pub fn write_through(sources: &mut Sources, effects: &[Effect]) {
    for effect in effects {
        match effect {
            Effect::SaveSettings(settings) => sources.client.settings = (**settings).clone(),
            // What is set of the engine's audio is the window's at once:
            // the engine takes it without waiting and says so a moment
            // later.
            Effect::SetAudio(settings) => sources.audio.settings = *settings,
            Effect::SetMicrophoneTest(on) => sources.audio.microphone_test = *on,
            Effect::SetDevice { input, device } => {
                let state = if *input {
                    &mut sources.audio.input
                } else {
                    &mut sources.audio.output
                };
                state.wanted_name = None;
                state.choice = match device {
                    Some(id) => DeviceChoice::Specific(DeviceId::new(id.clone())),
                    None => DeviceChoice::Default,
                };
            }
            Effect::SetUserVolume {
                session,
                user,
                volume,
            } => {
                sources
                    .audio
                    .users
                    .entry((*session, *user))
                    .or_default()
                    .volume = *volume;
            }
            Effect::SetUserMuted {
                session,
                user,
                muted,
            } => {
                sources
                    .audio
                    .users
                    .entry((*session, *user))
                    .or_default()
                    .muted = *muted;
            }
            Effect::SetStreamVolume {
                session,
                user,
                volume,
            } => {
                sources
                    .audio
                    .streams
                    .entry((*session, *user))
                    .or_default()
                    .volume = *volume;
            }
            Effect::SetStreamMuted {
                session,
                user,
                muted,
            } => {
                sources
                    .audio
                    .streams
                    .entry((*session, *user))
                    .or_default()
                    .muted = *muted;
            }
            Effect::SetMusicVolume {
                session,
                user,
                volume,
            } => {
                sources
                    .audio
                    .music
                    .entry((*session, *user))
                    .or_default()
                    .volume = *volume;
            }
            Effect::SetMusicMuted {
                session,
                user,
                muted,
            } => {
                sources
                    .audio
                    .music
                    .entry((*session, *user))
                    .or_default()
                    .muted = *muted;
            }
            Effect::SaveNickname { party, nickname } => {
                if let Some(record) = sources
                    .client
                    .parties
                    .iter_mut()
                    .find(|record| record.id == *party)
                {
                    record.nickname.clone_from(nickname);
                }
            }
            Effect::SaveLastChannel { party, channel } => {
                if let Some(record) = sources
                    .client
                    .parties
                    .iter_mut()
                    .find(|record| record.id == *party)
                {
                    record.last_channel = Some(*channel);
                }
            }
            // The mute and deafen flags are the user's: the session keeps
            // them whatever the server answers, so they are the user's here
            // at once too.
            Effect::SetMuted { session, muted, .. } => {
                if let Some(source) = sources.sessions.iter_mut().find(|s| s.key == *session) {
                    source.data.voice.muted = *muted;
                }
            }
            Effect::SetDeafened {
                session, deafened, ..
            } => {
                if let Some(source) = sources.sessions.iter_mut().find(|s| s.key == *session) {
                    source.data.voice.deafened = *deafened;
                }
            }
            _ => {}
        }
    }
}

/// The settings a slider of the window holds: the sliders write their
/// values themselves, without a command. Returns the effect that keeps
/// them, when one moved.
pub fn slider_settings(sources: &Sources, view: &ViewState, owned: &Owned) -> Vec<Effect> {
    // The sensitivity and the output volume are the engine's: a slider
    // that shows something else than the engine has was moved.
    let mut audio = sources.audio.settings;
    if owned.sensitivity_db != sensitivity_db(audio.sensitivity) {
        let floor = *stored::SENSITIVITY_RANGE.start();
        let db = owned
            .sensitivity_db
            .clamp(floor, *stored::SENSITIVITY_RANGE.end());
        audio.sensitivity = (db - floor) as f32 / -(floor as f32);
    }
    if owned.output_volume != volume_percent(audio.output_volume) {
        audio.output_volume = owned.output_volume.clamp(
            i32::from(*stored::VOLUME_RANGE.start()),
            i32::from(*stored::VOLUME_RANGE.end()),
        ) as f32
            / 100.0;
    }
    let mut effects = Vec::new();
    if audio != sources.audio.settings {
        effects.push(Effect::SetAudio(audio));
    }
    // The slider of the open card of a member: how loud they are for the
    // user.
    if let (Some(user), Some(volume), Some((_, session))) =
        (view.profile_card, owned.card_volume, front(view, sources))
        && volume != volume_percent(sources.audio.user(session.key, user).volume)
    {
        effects.push(Effect::SetUserVolume {
            session: session.key,
            user,
            volume: volume.clamp(0, crate::model::ProfileCard::VOLUME_MAX) as f32 / 100.0,
        });
    }
    // The slider of the stream on show: how loud its sound is.
    effects.extend(video::stream_volume(sources, view, owned.stream_volume));
    effects.extend(save(sources, |settings| {
        // The slider holds whole Mbps; the bitrate on record changes only
        // when the slider says something else than it shows.
        if owned.share_bitrate_mbps != mbps(settings.video.share_bitrate_kbps) {
            settings.video.share_bitrate_kbps = u32::try_from(owned.share_bitrate_mbps.max(0))
                .unwrap_or(0)
                .saturating_mul(1000)
                .clamp(
                    *stored::SHARE_BITRATE_RANGE.start(),
                    *stored::SHARE_BITRATE_RANGE.end(),
                );
        }
        if owned.sound_volume != i32::from(settings.app.notification_volume) {
            settings.app.notification_volume = u16::try_from(owned.sound_volume.max(0))
                .unwrap_or(u16::MAX)
                .clamp(*stored::VOLUME_RANGE.start(), *stored::VOLUME_RANGE.end());
        }
    }));
    effects
}

/// Whether what the engine keeps on disk is in view: the Storage page is.
/// A change of it starts a turn only then.
pub fn kept_in_view(view: &ViewState) -> bool {
    view.onboarding.is_none()
        && view.view == View::Settings
        && view.settings_page == SettingsPage::Storage
}

/// The input meter runs while the Voice and audio page is in view. `was`
/// is whether it ran before the turn; the effect turns it on or off when
/// the page came into view or left it.
pub fn meter_effect(was: bool, view: &ViewState) -> Option<Effect> {
    let now = meter_in_view(view);
    (now != was).then_some(Effect::SetMonitoring(now))
}

/// What a change of the engine's audio makes the window say: a device the
/// user chose that is not there any more, a direction that does not open.
pub fn audio_changed(view: &mut ViewState, before: &AudioData, after: &AudioData, now_ms: i64) {
    for (microphone, before, after) in [
        (true, &before.input, &after.input),
        (false, &before.output, &after.output),
    ] {
        if after.problem == before.problem {
            continue;
        }
        match &after.problem {
            Some(DeviceProblem::FellBack { wanted, .. }) => view.failed(
                if microphone {
                    msg::microphone_fell_back(wanted)
                } else {
                    msg::speakers_fell_back(wanted)
                },
                now_ms,
            ),
            // The system asks by itself, in a window of its own.
            Some(DeviceProblem::Unavailable(DeviceError::NotAnswered)) => {}
            Some(DeviceProblem::Unavailable(DeviceError::NotAllowed)) if microphone => {
                view.failed(
                    if crate::ON_A_MAC {
                        msg::microphone_not_allowed_mac()
                    } else {
                        msg::microphone_not_allowed()
                    },
                    now_ms,
                );
            }
            Some(DeviceProblem::Unavailable(_) | DeviceProblem::UnsupportedRate(_)) => {
                view.failed(
                    if microphone {
                        msg::microphone_unusable()
                    } else {
                        msg::speakers_unusable()
                    },
                    now_ms,
                );
            }
            Some(DeviceProblem::ListFailed(_)) => {
                view.failed(
                    if microphone {
                        msg::microphone_not_listed()
                    } else {
                        msg::speakers_not_listed()
                    },
                    now_ms,
                );
            }
            None => {}
        }
    }
}

fn toggle_menu(view: &mut ViewState, menu: VoiceBlockMenu) {
    view.party_menu_open = false;
    view.channel_menu = None;
    view.profile_card = None;
    view.open_menu = if view.open_menu == Some(menu) {
        None
    } else {
        Some(menu)
    };
}

/// Brings a party to the front and shows it.
pub(super) fn show_party(view: &mut ViewState, party: u64) {
    if view.front != Some(party) {
        view.leave_party_view();
        view.front = Some(party);
    }
    view.view = View::Party(PartyId(party));
}

/// Starts a connect to a party of the list, unless one is under way.
fn connect(view: &mut ViewState, sources: &Sources, party: u64) -> Vec<Effect> {
    if sources.party(party).is_none() || !view.connecting.insert(party) {
        return Vec::new();
    }
    view.unreachable.remove(&party);
    vec![Effect::Connect { party }]
}

/// Opens the join dialog with its field empty: Home has no field of its
/// own, the code is pasted into the dialog's.
fn open_join(view: &mut ViewState, sources: &Sources) {
    view.join_line = None;
    // A new dialog asks anew, also about a code the last one held.
    view.join_asks = view.join_asks.wrapping_add(1);
    view.join = Some(JoinDialog {
        holds: JoinHolds::Nothing,
        server: JoinServer::Unknown,
        code: String::new(),
        name: sources.client.settings.account.display_name.clone(),
        error: None,
    });
}

/// "Join" of the join dialog: connect to the party its code names, with
/// the hash of the code as what the server's key must have and the secret
/// of the code as what admits.
/// Joins with the code in the join dialog; with `new_key`, the user
/// chose the key the code names over the one this device trusts for the
/// party at its address.
fn continue_join(view: &mut ViewState, sources: &Sources, new_key: bool) -> Vec<Effect> {
    if view.joining {
        // One attempt at a time. The line of the dialog does not say so:
        // it also reads "looking" while the party is only asked about,
        // which holds nobody up.
        return Vec::new();
    }
    let Some(dialog) = &mut view.join else {
        return Vec::new();
    };
    dialog.holds = target::holds(&dialog.code);
    if !dialog.holds.is_party() {
        // What is wrong with the text stands under the field already: a
        // typing mistake is told here, and nothing is sent anywhere.
        dialog.error = None;
        return Vec::new();
    }
    dialog.error = None;
    dialog.server = JoinServer::Looking;
    view.joining = true;
    let name = dialog.name.trim();
    vec![Effect::Join(JoinTarget {
        code: dialog.code.trim().to_owned(),
        // The name of the profile is what the client signs in with anyway.
        name: Some(name.to_owned()).filter(|name| {
            !name.is_empty() && *name != sources.client.settings.account.display_name
        }),
        new_key,
    })]
}

/// A name as a channel takes it: trimmed, and for a text channel in lower
/// case with dashes for spaces.
fn clean_name(typed: &str, voice: bool) -> String {
    let name = typed.trim();
    if voice {
        name.to_owned()
    } else {
        name.to_lowercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join("-")
    }
}

fn confirm(action: ConfirmAction, title: String, body: &str, accept: &str) -> Prompt {
    Prompt::Confirm(Confirm {
        action,
        title,
        body: body.to_owned(),
        accept: accept.to_owned(),
    })
}

/// The presence as the wire names it.
fn wire_presence(presence: Presence) -> v2::Presence {
    match presence {
        Presence::Online => v2::Presence::Online,
        Presence::Idle => v2::Presence::Idle,
        Presence::DoNotDisturb => v2::Presence::DoNotDisturb,
        Presence::Offline => v2::Presence::Offline,
    }
}

/// The name the user goes by in a party, and the name they have without a
/// nickname there: of its session while there is one, else of the record.
fn own_names(sources: &Sources, party: u64) -> (Option<String>, String) {
    match sources.session_of(party) {
        Some(session) => {
            let own = session.data.own();
            (
                Some(own.nickname.clone()).filter(|nickname| !nickname.is_empty()),
                own.display_name.clone(),
            )
        }
        None => (
            sources
                .party(party)
                .and_then(|record| record.nickname.clone()),
            sources.client.settings.account.display_name.clone(),
        ),
    }
}

/// Opens the dialog that changes the user's name in `party`.
fn ask_own_name(view: &mut ViewState, sources: &Sources, party: u64) {
    if sources.party(party).is_none() {
        return;
    }
    let (nickname, display_name) = own_names(sources, party);
    view.prompt = Some(Prompt::Nickname(Nickname {
        of: NicknameOf::Own {
            party: PartyId(party),
            party_name: sources.party_name(party),
        },
        name: nickname.unwrap_or(display_name),
    }));
}

/// Goes through with the dialog of a name in a party.
fn set_nickname(view: &ViewState, sources: &Sources, nickname: Nickname) -> Vec<Effect> {
    let typed = nickname.name.trim().to_owned();
    match nickname.of {
        // An empty field, or the display name itself, leaves no name of
        // its own there.
        NicknameOf::Own {
            party: PartyId(party),
            party_name,
        } => {
            let (current, display_name) = own_names(sources, party);
            let wanted = Some(typed).filter(|name| !name.is_empty() && *name != display_name);
            if wanted == current {
                return Vec::new();
            }
            // A session that has ended is nobody to tell either: it stays
            // in the sources until the engine drops it.
            let live = sources.session_of(party).filter(|session| {
                !matches!(
                    session.data.connection,
                    parties_core::ConnectionState::Disconnected(_)
                )
            });
            match live {
                Some(session) => vec![ask(
                    party,
                    session,
                    PartyRequest::SetNickname(v2::SetNickname {
                        user_id: session.data.user_id,
                        nickname: wanted.clone().unwrap_or_default(),
                    }),
                    msg::failed_change_own_name(&party_name),
                    Then::KeepNickname(wanted),
                )],
                // Nobody to tell: the record keeps it for the next sign-in
                // to show on the Profile page.
                None => vec![Effect::SaveNickname {
                    party,
                    nickname: wanted,
                }],
            }
        }
        // An empty field keeps the name they have.
        NicknameOf::Member { user, current } => {
            let Some((party, session)) = front(view, sources) else {
                return Vec::new();
            };
            if typed.is_empty() || typed == current {
                return Vec::new();
            }
            let own = user.0 == session.data.user_id;
            vec![ask(
                party,
                session,
                PartyRequest::SetNickname(v2::SetNickname {
                    user_id: user.0,
                    nickname: typed.clone(),
                }),
                msg::failed_change_nickname(&current),
                if own {
                    Then::KeepNickname(Some(typed))
                } else {
                    Then::Nothing
                },
            )]
        }
    }
}

/// Swaps a channel with the one above or under it in the list of its
/// kind. At the end of the list nothing moves, and neither does a channel
/// across categories: one request orders the channels of one parent.
fn move_channel(
    view: &ViewState,
    sources: &Sources,
    channel: AdminChannel,
    up: bool,
) -> Vec<Effect> {
    let Some((party, session)) = front(view, sources) else {
        return Vec::new();
    };
    let data = &session.data;
    let kind = match channel {
        AdminChannel::Voice(_) => ChannelKind::Voice,
        AdminChannel::Text(_) => ChannelKind::Text,
    };
    let Some(row) = channel_row(data, channel) else {
        return Vec::new();
    };
    let listed = data.channels_of(kind);
    let other = listed
        .iter()
        .position(|entry| entry.id == row.id)
        .and_then(|at| if up { at.checked_sub(1) } else { Some(at + 1) })
        .and_then(|to| listed.get(to));
    let Some(other) = other.filter(|other| other.parent_id == row.parent_id) else {
        return Vec::new();
    };
    // Every channel of the parent, in the order they have, with the two
    // in each other's place.
    let mut siblings: Vec<&v2::Channel> = data
        .channels
        .values()
        .filter(|entry| entry.parent_id == row.parent_id)
        .map(|entry| &**entry)
        .collect();
    siblings.sort_by_key(|entry| (entry.position, entry.id));
    let channel_ids = siblings
        .into_iter()
        .map(|entry| {
            if entry.id == row.id {
                other.id
            } else if entry.id == other.id {
                row.id
            } else {
                entry.id
            }
        })
        .collect();
    vec![ask(
        party,
        session,
        PartyRequest::ReorderChannels(v2::ReorderChannels {
            parent_id: row.parent_id,
            channel_ids,
        }),
        if kind == ChannelKind::Voice {
            msg::failed_move_room()
        } else {
            msg::failed_move_channel()
        },
        Then::Nothing,
    )]
}

/// Goes through with the small dialog.
fn accept_prompt(view: &mut ViewState, sources: &Sources) -> Vec<Effect> {
    let Some(prompt) = view.prompt.take() else {
        return Vec::new();
    };
    // The dialogs that are not about the party in front.
    let prompt = match prompt {
        Prompt::Nickname(nickname) => return set_nickname(view, sources, nickname),
        // The code was shown; closing the dialog is all that is left.
        Prompt::JoinCode(code) if code.is_made() => return Vec::new(),
        Prompt::JoinQr(_) => return Vec::new(),
        // A party of the list, connected or not.
        Prompt::Confirm(Confirm {
            action: ConfirmAction::ForgetParty(PartyId(party)),
            ..
        }) => return forget(view, sources, party),
        Prompt::Confirm(Confirm {
            action: ConfirmAction::RemoveIdentity,
            ..
        }) => return vec![Effect::RemoveIdentity],
        Prompt::Confirm(Confirm {
            action: ConfirmAction::RestartToUpdate,
            ..
        }) => return vec![Effect::RestartToUpdate],
        Prompt::Confirm(Confirm {
            action: ConfirmAction::RemoveKey(key),
            ..
        }) => return vec![Effect::RemoveKey { key }],
        other => other,
    };
    let Some((party, session)) = front(view, sources) else {
        return Vec::new();
    };
    let data = &session.data;
    match prompt {
        Prompt::CreateChannel(create) => {
            let name = clean_name(&create.name, create.voice);
            if name.is_empty() {
                // Nothing to create yet: the dialog stays.
                view.prompt = Some(Prompt::CreateChannel(create));
                return Vec::new();
            }
            let (kind, failed) = if create.voice {
                (ChannelKind::Voice, msg::failed_create_room())
            } else {
                (ChannelKind::Text, msg::failed_create_channel())
            };
            // A private channel is hidden from `everyone` in the request that
            // makes it: no member sees it for a moment. The party lets the
            // creator's own highest role see it.
            let overwrites = if create.private && !create.voice {
                vec![v2::Overwrite {
                    target: Some(v2::overwrite::Target::RoleId(data.everyone_role_id)),
                    allow: 0,
                    deny: parties_perm::Permissions::VIEW_CHANNEL.bits(),
                }]
            } else {
                Vec::new()
            };
            vec![ask(
                party,
                session,
                PartyRequest::CreateChannel(v2::CreateChannel {
                    kind: kind as i32,
                    name,
                    // The list of the dialog; a text channel has none.
                    user_limit: if create.voice {
                        lists::user_limit_of(&create.user_limit)
                    } else {
                        0
                    },
                    overwrites,
                    ..v2::CreateChannel::default()
                }),
                failed,
                Then::NewChannel,
            )]
        }
        Prompt::RenameChannel(rename) => {
            let voice = matches!(rename.channel, AdminChannel::Voice(_));
            let name = clean_name(&rename.name, voice);
            if name.is_empty() {
                view.prompt = Some(Prompt::RenameChannel(rename));
                return Vec::new();
            }
            match channel_row(data, rename.channel) {
                Some(row) if row.name != name => vec![ask(
                    party,
                    session,
                    PartyRequest::UpdateChannel(v2::UpdateChannel {
                        channel_id: row.id,
                        base_revision: row.revision,
                        name: Some(name),
                        ..v2::UpdateChannel::default()
                    }),
                    if voice {
                        msg::failed_rename_room()
                    } else {
                        msg::failed_rename_channel()
                    },
                    Then::Nothing,
                )],
                _ => Vec::new(),
            }
        }
        // One request makes the code the dialog asked about. The dialog
        // opens again with the code once the party made it.
        Prompt::JoinCode(code) => vec![make_code(party, session, &code, Then::ShowCodeInPrompt)],
        Prompt::JoinQr(_) | Prompt::Nickname(_) => Vec::new(),
        Prompt::Pick(picker) => picks::accept(view, party, session, picker),
        Prompt::Confirm(confirm) => match confirm.action {
            ConfirmAction::LeaveParty => {
                view.leave_party_view();
                view.front = None;
                view.view = View::Home;
                vec![Effect::LeaveParty {
                    party,
                    session: session.key,
                }]
            }
            // Handled before the party in front was looked for.
            ConfirmAction::ForgetParty(_)
            | ConfirmAction::RemoveIdentity
            | ConfirmAction::RestartToUpdate
            | ConfirmAction::RemoveKey(_) => Vec::new(),
            ConfirmAction::Kick(user) => vec![ask(
                party,
                session,
                PartyRequest::KickMember(v2::KickMember { user_id: user.0 }),
                msg::failed_kick(&admin::name_of(view, data, party, user.0)),
                Then::Nothing,
            )],
            ConfirmAction::Ban(user) => vec![ask(
                party,
                session,
                PartyRequest::BanMember(v2::BanMember {
                    user_id: user.0,
                    ..v2::BanMember::default()
                }),
                msg::failed_ban(&admin::name_of(view, data, party, user.0)),
                Then::Refetch(super::effect::PageKind::Bans),
            )],
            ConfirmAction::DeleteRole => admin::delete_role(view, data, party, session),
            ConfirmAction::DeleteChannel(channel) => match channel_row(data, channel) {
                Some(row) => vec![ask(
                    party,
                    session,
                    PartyRequest::DeleteChannel(v2::DeleteChannel { channel_id: row.id }),
                    if matches!(channel, AdminChannel::Voice(_)) {
                        msg::failed_delete_room()
                    } else {
                        msg::failed_delete_channel()
                    },
                    Then::Nothing,
                )],
                None => Vec::new(),
            },
            ConfirmAction::DeleteMessage(message) => chat::delete(view, sources, message.0),
        },
    }
}

/// The dialog a command of the party menu or of a channel menu asks for.
fn ask_prompt(view: &mut ViewState, sources: &Sources, command: &Command) -> Vec<Effect> {
    view.close_menus();
    let Some((party, session)) = front(view, sources) else {
        return Vec::new();
    };
    let data = &session.data;
    // A channel is added, renamed or deleted only by whom may manage
    // channels.
    let manage = data.may(parties_perm::Permissions::MANAGE_CHANNELS);
    let name_of = |channel: AdminChannel| {
        channel_row(data, channel)
            .filter(|_| manage)
            .map(|row| row.name.clone())
    };
    view.prompt = match command {
        // The dialog asks what the code is to be; nothing is made yet.
        Command::CreatePartyJoinCode => data
            .may(parties_perm::Permissions::CREATE_JOIN_CODES)
            .then(|| Prompt::JoinCode(new_code(data))),
        Command::AskCreateChannel { voice } => {
            manage.then(|| Prompt::CreateChannel(CreateChannel::new(*voice)))
        }
        Command::AskRenameChannel(channel) => name_of(*channel).map(|name| {
            Prompt::RenameChannel(RenameChannel {
                channel: *channel,
                name,
            })
        }),
        Command::AskDeleteChannel(channel) => name_of(*channel).map(|name| {
            let (title, body) = match channel {
                AdminChannel::Voice(_) => (msg::delete_room_title(&name), msg::delete_room_body()),
                AdminChannel::Text(_) => {
                    (msg::delete_channel_title(&name), msg::delete_channel_body())
                }
            };
            confirm(
                ConfirmAction::DeleteChannel(*channel),
                title,
                body,
                msg::common_delete(),
            )
        }),
        // An owner cannot leave a party. A party that cannot be reached
        // cannot end the membership: then the dialog says that only this
        // device forgets it.
        Command::AskLeaveParty => {
            let owned = data.owner_id != 0 && data.owner_id == data.user_id;
            let name = sources.party_name(party);
            (!owned).then(|| {
                Prompt::Confirm(if data.connection.is_connected() {
                    Confirm::leave(&name)
                } else {
                    Confirm::leave_unreachable(PartyId(party), &name)
                })
            })
        }
        _ => return Vec::new(),
    };
    Vec::new()
}

/// A join code the dialog asks about: for `everyone`, for the lifetime the
/// party gives a code by default, without a note.
pub(super) fn new_code(data: &PartyData) -> NewJoinCode {
    NewJoinCode::draft(RoleId(data.everyone_role_id), lists::default_lifetime(data))
}

/// Asks the party to make the join code the dialog asked about: one
/// request, with the role, the lifetime and the note that were chosen.
pub(super) fn make_code(
    party: u64,
    session: &SessionSource,
    code: &NewJoinCode,
    then: Then,
) -> Effect {
    let data = &session.data;
    ask(
        party,
        session,
        PartyRequest::CreateJoinCode(v2::CreateJoinCode {
            label: code.note.trim().to_owned(),
            lifetime_seconds: lists::lifetime_of(data, &code.expires),
            role_ids: Some(code.role.0)
                .filter(|role| *role != data.everyone_role_id)
                .into_iter()
                .collect(),
            ..v2::CreateJoinCode::default()
        }),
        msg::failed_create_code(),
        then,
    )
}

/// Takes a party off this device's list, and out of view. Nothing is sent
/// to the party: the membership stays.
fn forget(view: &mut ViewState, sources: &Sources, party: u64) -> Vec<Effect> {
    if sources.party(party).is_none() {
        return Vec::new();
    }
    if view.front == Some(party) {
        view.leave_party_view();
        view.front = None;
    }
    if view.view == View::Party(PartyId(party)) {
        view.view = View::Home;
    }
    vec![Effect::ForgetParty {
        party,
        session: sources.session_of(party).map(|session| session.key),
    }]
}

/// What opening a page of the party settings loads.
fn page_fetches(
    view: &ViewState,
    party: u64,
    session: &SessionSource,
    page: PartySettingsPage,
) -> Vec<Effect> {
    let data = &session.data;
    let fetch = |page| Effect::Fetch {
        session: session.key,
        party,
        page,
    };
    let loaded = view.admin.pages.get(&party);
    match page {
        PartySettingsPage::Overview if data.may(parties_perm::Permissions::MANAGE_SERVER) => {
            vec![ask(
                party,
                session,
                PartyRequest::FetchServerStats(v2::FetchServerStats {}),
                msg::failed_load_statistics(),
                Then::KeepStats,
            )]
        }
        // A small party's directory is whole in the session's mirror.
        PartySettingsPage::Members
            if data.members_partial && !loaded.is_some_and(|pages| pages.members_loaded) =>
        {
            vec![fetch(Page::Members { after: 0 })]
        }
        PartySettingsPage::JoinCodes => vec![fetch(Page::JoinCodes)],
        PartySettingsPage::Bans => vec![fetch(Page::Bans)],
        PartySettingsPage::AuditLog => vec![fetch(Page::Audit { before: 0 }), fetch(Page::Bans)],
        _ => Vec::new(),
    }
}

/// Puts what the party has into the fields of its settings: they show the
/// party's values when the settings open, and the user's edits after.
fn fill_admin_fields(view: &mut ViewState, data: &PartyData) {
    view.admin.name.clone_from(&data.settings.name);
    view.admin
        .description
        .clone_from(&data.settings.description);
    view.admin.member_search.clear();
    admin::fill_channel_fields(view, data);
}

fn show_party_settings(
    view: &mut ViewState,
    sources: &Sources,
    page: PartySettingsPage,
) -> Vec<Effect> {
    // The settings belong to the party in view.
    if !matches!(view.view, View::Party(_)) {
        return Vec::new();
    }
    let Some((party, session)) = front(view, sources) else {
        return Vec::new();
    };
    // Only a page the permissions open: another opens the first that is,
    // and a member who may open none has no settings.
    let pages = session.data.settings_pages();
    let Some(page) = pages
        .contains(&page)
        .then_some(page)
        .or(pages.first().copied())
    else {
        return Vec::new();
    };
    if view.party_settings.is_none() {
        fill_admin_fields(view, &session.data);
    }
    view.party_settings = Some(page);
    view.open_menu = None;
    view.admin.member_menu = None;
    page_fetches(view, party, session, page)
}

/// A request for every session that is connected: what the user is, not
/// what they are in one party.
fn everywhere(sources: &Sources, failed: &str, request: impl Fn() -> PartyRequest) -> Vec<Effect> {
    sources
        .sessions
        .iter()
        .filter(|session| session.data.connection.is_connected())
        .filter_map(|session| {
            Some(ask(
                session.party?,
                session,
                request(),
                failed,
                Then::Nothing,
            ))
        })
        .collect()
}

fn create_identity(view: &mut ViewState) -> Vec<Effect> {
    let Some(Onboarding::Create(create)) = &view.onboarding else {
        return Vec::new();
    };
    let name = create.name.trim().to_owned();
    if name.is_empty() {
        return Vec::new();
    }
    match create.home {
        KeyHome::Device => vec![Effect::CreateIdentity { name }],
        KeyHome::Passkey => ask_key(view, KeyKind::Passkey, KeyTask::Create),
        KeyHome::HardwareKey => ask_key(view, KeyKind::HardwareKey, KeyTask::Create),
    }
}

/// Asks the system for a passkey or a hardware key: opens the dialog that
/// waits for the system's own, and starts the request. Every request to a
/// key starts here, and "Try again" starts the same one again.
///
/// One request at a time: the system shows one dialog, and a second
/// request would wait behind it unseen.
fn ask_key(view: &mut ViewState, kind: KeyKind, task: KeyTask) -> Vec<Effect> {
    if matches!(view.key_dialog, Some(KeyDialog::Waiting(_))) {
        return Vec::new();
    }
    let effect = match task {
        KeyTask::Create => {
            let Some(Onboarding::Create(create)) = &view.onboarding else {
                return Vec::new();
            };
            let name = create.name.trim().to_owned();
            if name.is_empty() {
                return Vec::new();
            }
            Effect::CreateKeyIdentity { name, kind }
        }
        KeyTask::Restore | KeyTask::Unlock => {
            // Both belong to the step that brings a key back.
            let Some(Onboarding::Restore(restore)) = &view.onboarding else {
                return Vec::new();
            };
            if restore.missing.is_some() {
                Effect::UnlockKey { kind }
            } else {
                Effect::RestoreKeyIdentity { kind }
            }
        }
        KeyTask::Add => {
            // A key is added to an identity that is there and in use.
            if view.onboarding.is_some() {
                return Vec::new();
            }
            Effect::AddKey { kind }
        }
        KeyTask::Reveal => {
            if view.onboarding.is_some() {
                return Vec::new();
            }
            Effect::ReadRecoveryPhrase
        }
    };
    view.key_cancelled = false;
    view.key_named = None;
    view.key_dialog = Some(KeyDialog::Waiting(KeyWait::of(kind, task)));
    vec![effect]
}

/// "Try again", "Create passkey", "Add key", "Done": the button of the
/// dialog about a key that goes on.
fn accept_key_dialog(view: &mut ViewState, sources: &Sources) -> Vec<Effect> {
    match view.key_dialog.take() {
        Some(KeyDialog::PasskeyIntro) if sources.client.identity.is_some() => {
            ask_key(view, KeyKind::Passkey, KeyTask::Add)
        }
        // "Try again" asks for the same thing again.
        Some(KeyDialog::Problem(problem)) => ask_key(view, problem.kind, problem.task),
        // The key is stored already; this gives it its name.
        Some(KeyDialog::NameHardwareKey(name)) => {
            let typed = name.name.trim().to_owned();
            match view.key_named {
                Some(_) if typed.is_empty() => {
                    view.key_dialog = Some(KeyDialog::NameHardwareKey(name));
                    Vec::new()
                }
                Some(key) => {
                    view.key_named = None;
                    vec![Effect::NameKey { key, name: typed }]
                }
                None => Vec::new(),
            }
        }
        // The system's dialog is open: there is nothing to accept here.
        Some(waiting @ KeyDialog::Waiting(_)) => {
            view.key_dialog = Some(waiting);
            Vec::new()
        }
        // The system asks for the PIN of a key itself: this dialog is
        // never opened by the core, and going on closes it.
        Some(KeyDialog::Pin(_))
        // "Done": the words are gone with the dialog.
        | Some(KeyDialog::RecoveryPhrase(_))
        | Some(KeyDialog::PasskeyLinked(_))
        | Some(KeyDialog::PasskeyIntro)
        | None => Vec::new(),
    }
}

/// The button beside "Try again": the way around what went wrong.
fn key_dialog_alternative(view: &mut ViewState) -> Vec<Effect> {
    match view.key_dialog.take() {
        Some(KeyDialog::Problem(problem)) => match (&mut view.onboarding, problem.task) {
            // "Keep it on this device".
            (Some(Onboarding::Create(create)), KeyTask::Create) => {
                create.home = KeyHome::Device;
            }
            // "Use recovery phrase instead", where the step takes one.
            (Some(Onboarding::Restore(restore)), KeyTask::Restore | KeyTask::Unlock)
                if restore.methods().contains(&RestoreMethod::Phrase) =>
            {
                restore.method = RestoreMethod::Phrase;
                restore.error = None;
            }
            // "Close".
            _ => {}
        },
        // Leaving the wait any other way than by its end is a cancel.
        Some(KeyDialog::Waiting(_)) => return cancel_key(view),
        _ => {}
    }
    Vec::new()
}

/// Closes the dialog about a key. While the system's dialog is open that
/// ends the request, and its end is then nothing to tell the user about.
fn cancel_key(view: &mut ViewState) -> Vec<Effect> {
    let waiting = matches!(view.key_dialog, Some(KeyDialog::Waiting(_)));
    view.key_dialog = None;
    // A hardware key that was not named keeps the name it was stored with.
    view.key_named = None;
    if waiting {
        view.key_cancelled = true;
        vec![Effect::CancelKey]
    } else {
        Vec::new()
    }
}

/// "Remove" of a row of "Your keys": asks first.
fn ask_remove_key(view: &mut ViewState, sources: &Sources, key: u32) {
    let Some(stored) = sources
        .client
        .identity
        .iter()
        .flat_map(|identity| &identity.keys)
        .find(|stored| stored.id == key)
    else {
        return;
    };
    view.prompt = Some(Prompt::Confirm(Confirm::remove_key(
        key,
        &stored.label,
        stored.kind,
    )));
}

fn restore_identity(view: &mut ViewState) -> Vec<Effect> {
    let Some(Onboarding::Restore(restore)) = &mut view.onboarding else {
        return Vec::new();
    };
    match restore.method {
        RestoreMethod::Phrase => {}
        // The system asks for the passkey or the hardware key: for the one
        // on record, or for whichever the user has.
        RestoreMethod::Passkey | RestoreMethod::HardwareKey => {
            let kind = if restore.method == RestoreMethod::Passkey {
                KeyKind::Passkey
            } else {
                KeyKind::HardwareKey
            };
            let task = if restore.missing.is_some() {
                KeyTask::Unlock
            } else {
                KeyTask::Restore
            };
            restore.error = None;
            return ask_key(view, kind, task);
        }
        // A key file is chosen in a dialog of the shell: no source yet.
        RestoreMethod::KeyFile => return Vec::new(),
    }
    if restore.words().len() < PHRASE_WORDS {
        restore.error = Some(msg::phrase_word_count().to_owned());
        return Vec::new();
    }
    restore.error = None;
    let phrase = restore.phrase.clone();
    vec![if restore.missing.is_some() {
        // The key on record says which phrase is the right one: nothing
        // else is taken.
        Effect::RestoreSecret { phrase }
    } else if restore.found().is_some() {
        // The user saw the key of these words, and says it is theirs.
        Effect::RestoreIdentity { phrase }
    } else {
        Effect::CheckPhrase { phrase }
    }]
}

/// The text a "copy" command puts on the clipboard, with the notice that
/// says so.
fn copy(text: impl Into<String>, said: &str) -> Vec<Effect> {
    let text = text.into();
    if text.is_empty() {
        return Vec::new();
    }
    vec![Effect::Copy {
        text,
        said: said.to_owned(),
    }]
}

/// Applies `command` to the view state and returns what it asks of the
/// engine and of the client database.
pub fn route(
    view: &mut ViewState,
    sources: &Sources,
    command: Command,
    now_ms: i64,
) -> Vec<Effect> {
    match command {
        Command::ShowView(View::Party(PartyId(party))) => {
            if sources.session_of(party).is_some() {
                show_party(view, party);
                Vec::new()
            } else if sources.party(party).is_some() {
                // The party comes to the front once it is connected.
                view.open_when_connected = Some(party);
                connect(view, sources, party)
            } else {
                Vec::new()
            }
        }
        Command::ShowView(other) => {
            view.view = other;
            Vec::new()
        }
        Command::RetryParty(PartyId(party)) => match sources.session_of(party) {
            Some(session) if !session.data.connection.is_connected() => {
                vec![Effect::Reconnect {
                    session: session.key,
                }]
            }
            Some(_) => Vec::new(),
            None => connect(view, sources, party),
        },
        Command::SelectChannel(ChannelId(channel)) => {
            let Some((party, session)) = front(view, sources) else {
                return Vec::new();
            };
            if session.data.channel(channel, ChannelKind::Text).is_none() {
                return Vec::new();
            }
            view.center = CenterView::Chat;
            if view.selected_channel.insert(party, channel) == Some(channel) {
                return chat::reselected(view, sources);
            }
            // A draft belongs to the channel it was typed in, and so does
            // what hangs from the header of its chat.
            view.leave_chat();
            vec![Effect::SaveLastChannel { party, channel }]
        }
        Command::JoinRoom(RoomId(room)) => {
            let Some((party, session)) = front(view, sources) else {
                return Vec::new();
            };
            if session.data.channel(room, ChannelKind::Voice).is_none() {
                return Vec::new();
            }
            // A room that was joined, or clicked again, comes into view.
            view.center = CenterView::Room;
            if session.data.own_room() == Some(room) {
                return Vec::new();
            }
            // A stream stays in the room it was shared into.
            view.stream = None;
            view.share = None;
            view.camera = None;
            vec![Effect::JoinVoice {
                session: session.key,
                party,
                channel: room,
            }]
        }
        Command::LeaveRoom => {
            // The share dialog and the camera menu are the room's; the
            // middle of the window and the stream on show are the party in
            // front's, and go only when that is the room that is left.
            let voice = voice(view, sources);
            if voice.map(|(party, _)| party) == view.front {
                view.center = CenterView::Chat;
                view.stream = None;
            }
            view.share = None;
            view.camera = None;
            if view.open_menu == Some(VoiceBlockMenu::Stream) {
                view.open_menu = None;
            }
            match voice {
                Some((party, session)) if session.data.own_room().is_some() => {
                    vec![Effect::LeaveVoice {
                        session: session.key,
                        party,
                    }]
                }
                _ => Vec::new(),
            }
        }
        Command::ShowRoom => {
            if front(view, sources).is_some_and(|(_, session)| session.data.own_room().is_some()) {
                if view.center == CenterView::Room {
                    // Already on the room: back from the stream to its
                    // tiles. The stream is not watched any more, unless it
                    // is in a window of its own: that one stays.
                    if view.stream.is_some_and(|shown| !shown.popped_out) {
                        view.stream = None;
                    }
                } else {
                    view.center = CenterView::Room;
                }
            }
            Vec::new()
        }
        Command::ShowChat => {
            view.center = CenterView::Chat;
            Vec::new()
        }
        Command::ToggleMute => {
            let Some((party, session)) = voice(view, sources) else {
                return Vec::new();
            };
            // A moderator muted the user: the button is off, and so is the
            // hotkey, until they take it back.
            if session.data.own().server_muted {
                return Vec::new();
            }
            let voice = &session.data.voice;
            let mut effects = vec![Effect::SetMuted {
                session: session.key,
                party,
                muted: !voice.muted,
            }];
            // Speaking while deafened makes no sense: unmuting turns the
            // sound back on.
            if voice.muted && voice.deafened {
                effects.push(Effect::SetDeafened {
                    session: session.key,
                    party,
                    deafened: false,
                });
            }
            effects
        }
        Command::ToggleDeafen => match voice(view, sources) {
            Some((party, session)) if !session.data.own().server_deafened => vec![Effect::SetDeafened {
                session: session.key,
                party,
                deafened: !session.data.voice.deafened,
            }],
            _ => Vec::new(),
        },
        Command::ToggleStreamMenu => {
            toggle_menu(view, VoiceBlockMenu::Stream);
            Vec::new()
        }
        Command::TogglePresenceMenu => {
            toggle_menu(view, VoiceBlockMenu::Presence);
            Vec::new()
        }
        Command::CloseMenus => {
            view.close_menus();
            Vec::new()
        }
        Command::ToggleHomeMenu(PartyId(party)) => {
            let open = view.home_menu != Some(party);
            view.close_menus();
            view.home_menu = open.then_some(party);
            Vec::new()
        }
        Command::AskForgetParty(PartyId(party)) => {
            view.close_menus();
            if sources.party(party).is_some() {
                view.prompt = Some(Prompt::Confirm(Confirm::forget(
                    PartyId(party),
                    &sources.party_name(party),
                )));
            }
            Vec::new()
        }
        Command::TogglePartyMenu => {
            let open = !view.party_menu_open;
            view.close_menus();
            view.party_menu_open = open;
            Vec::new()
        }
        Command::OpenChannelMenu(channel) => {
            view.close_menus();
            view.channel_menu = Some(channel);
            Vec::new()
        }
        Command::ShowChannelSettings(channel) => {
            view.close_menus();
            let effects = show_party_settings(view, sources, PartySettingsPage::Channels);
            if view.party_settings.is_some()
                && let Some((_, session)) = front(view, sources)
            {
                admin::select_channel(view, &session.data, channel);
            }
            effects
        }
        Command::ToggleProfileCard(user) => {
            let open = view.profile_card == Some(user.0);
            view.close_menus();
            if !open
                && front(view, sources).is_some_and(|(_, session)| {
                    session.data.member(user.0).is_some()
                })
            {
                view.profile_card = Some(user.0);
            }
            Vec::new()
        }
        Command::SetMutedForMe(muted) => match (view.profile_card, front(view, sources)) {
            (Some(user), Some((_, session))) => vec![Effect::SetUserMuted {
                session: session.key,
                user,
                muted,
            }],
            _ => Vec::new(),
        },
        Command::SetKeyHome(home) => {
            if let Some(Onboarding::Create(create)) = &mut view.onboarding {
                create.home = home;
            }
            Vec::new()
        }
        Command::CreateIdentity => create_identity(view),
        Command::ShowRestore => {
            if view.onboarding.is_some() {
                view.onboarding = Some(Onboarding::Restore(RestoreIdentity::new()));
            }
            Vec::new()
        }
        Command::BackToCreate => {
            if view.onboarding.is_some() {
                view.onboarding = Some(first_step());
            }
            Vec::new()
        }
        Command::SetRestoreMethod(method) => {
            // Only a way the step offers: the key on record comes back by
            // what keeps it.
            if let Some(Onboarding::Restore(restore)) = &mut view.onboarding
                && restore.methods().contains(&method)
            {
                restore.method = method;
                restore.error = None;
            }
            Vec::new()
        }
        Command::RestoreIdentity => restore_identity(view),
        Command::UseAnotherIdentity => {
            if sources.client.identity.is_some() {
                view.prompt = Some(Prompt::Confirm(Confirm::use_another_identity()));
            }
            Vec::new()
        }
        Command::SetPhraseWritten(written) => {
            if let Some(Onboarding::Backup(backup)) = &mut view.onboarding {
                backup.written = written;
            }
            Vec::new()
        }
        Command::FinishBackup => {
            if matches!(&view.onboarding, Some(Onboarding::Backup(backup)) if backup.written) {
                view.onboarding = None;
                view.view = View::Home;
            }
            Vec::new()
        }
        Command::CopyRecoveryPhrase => match (&view.onboarding, &view.key_dialog) {
            (Some(Onboarding::Backup(backup)), _) => {
                copy(backup.words.join(" "), msg::copied_phrase())
            }
            (_, Some(KeyDialog::RecoveryPhrase(words))) => {
                copy(words.join(" "), msg::copied_phrase())
            }
            _ => Vec::new(),
        },
        Command::StartRename => {
            view.close_menus();
            if let Some((_, session)) = front(view, sources) {
                view.renaming = Some(PartyData::name_of(session.data.own()).to_owned());
            }
            Vec::new()
        }
        Command::CommitRename => {
            let Some(typed) = view.renaming.take() else {
                return Vec::new();
            };
            let Some((party, session)) = front(view, sources) else {
                return Vec::new();
            };
            let own = session.data.own();
            let name = typed.trim().to_owned();
            if name.is_empty() || name == PartyData::name_of(own) {
                return Vec::new();
            }
            // The display name is the name without a nickname.
            let nickname = Some(name).filter(|name| *name != own.display_name);
            vec![ask(
                party,
                session,
                PartyRequest::SetNickname(v2::SetNickname {
                    user_id: session.data.user_id,
                    nickname: nickname.clone().unwrap_or_default(),
                }),
                msg::failed_change_name_here(),
                Then::KeepNickname(nickname),
            )]
        }
        Command::CancelRename => {
            view.renaming = None;
            Vec::new()
        }
        Command::CancelReconnect => reconnecting_session(sources, view)
            .map(|session| vec![Effect::Disconnect { session }])
            .unwrap_or_default(),
        Command::DismissToast(id) => {
            view.toasts.retain(|entry| entry.toast.id != id);
            Vec::new()
        }
        Command::CancelPrompt => {
            view.prompt = None;
            Vec::new()
        }
        Command::SetPromptPrivate(private) => {
            if let Some(Prompt::CreateChannel(create)) = &mut view.prompt {
                create.private = private;
            }
            Vec::new()
        }
        Command::CreatePartyJoinCode
        | Command::AskCreateChannel { .. }
        | Command::AskRenameChannel(_)
        | Command::AskDeleteChannel(_)
        | Command::AskLeaveParty => ask_prompt(view, sources, &command),
        Command::AcceptPrompt => accept_prompt(view, sources),
        // "Do not disturb" is a state of the client: kept, and told to
        // every party it connects to from now on.
        Command::SetPresence(presence) => {
            view.open_menu = None;
            let mut effects = save(sources, |settings| {
                settings.app.do_not_disturb = presence == Presence::DoNotDisturb;
            });
            effects.extend(everywhere(sources, msg::failed_change_status(), || {
                PartyRequest::SetPresence(v2::SetPresence {
                    presence: wire_presence(presence) as i32,
                })
            }));
            effects
        }
        // The shell chooses the file; the dialog that adjusts it opens once
        // it was read.
        Command::ChangePicture => {
            view.open_menu = None;
            view.picture_for_party = false;
            vec![Effect::ChoosePicture]
        }
        Command::ChooseAnotherPicture => {
            if view.crop.is_some() {
                vec![Effect::ChoosePicture]
            } else {
                Vec::new()
            }
        }
        Command::RemovePicture => {
            if sources.client.picture.is_some() {
                vec![Effect::RemovePicture]
            } else {
                Vec::new()
            }
        }
        // The dialog itself is the window's own while a picture is in it.
        Command::NudgeCropZoom(by) => {
            if let Some(crop) = view.crop.take() {
                let (zoom, center) = (crop.zoom.saturating_add(by), crop.center);
                view.crop = Some(crop.at(zoom, center));
            }
            Vec::new()
        }
        Command::ResetCrop => {
            if let Some(crop) = view.crop.take() {
                view.crop = Some(
                    PictureCrop::new(crop.source, (crop.width, crop.height))
                        .for_party(crop.for_party),
                );
            }
            Vec::new()
        }
        // What is in the frame becomes the user's picture. The dialog
        // closes at once; a picture that cannot be kept is said in a
        // notice.
        Command::SaveCrop => match view.crop.take() {
            // The picture of the party in front: its session sends it.
            Some(crop) if crop.for_party => match front(view, sources) {
                Some((_, session)) => vec![Effect::SavePartyPicture {
                    session: session.key,
                    crop: Box::new(crop),
                }],
                None => Vec::new(),
            },
            Some(crop) => vec![Effect::SavePicture(Box::new(crop))],
            None => Vec::new(),
        },
        Command::CancelCrop => {
            view.crop = None;
            Vec::new()
        }
        Command::OpenList(field) => {
            view.close_menus();
            // A list with nothing to choose from does not open.
            if lists::listed(field, sources, view).is_some() {
                view.open_list = Some(field);
            }
            // The devices are read again for the next time: one that was
            // plugged in since shows up. So are the cameras, and their
            // list follows while it is open.
            match field {
                ListField::InputDevice | ListField::OutputDevice => vec![Effect::RefreshDevices],
                ListField::Camera => devices::camera_list_opened(view),
                _ => Vec::new(),
            }
        }
        Command::ChooseListOption(index) => lists::choose(view, sources, index),
        Command::Pick(id) => match front(view, sources) {
            Some((party, session)) => picks::pick(view, party, session, id),
            None => Vec::new(),
        },
        Command::MoveChannel { channel, up } => move_channel(view, sources, channel, up),
        Command::EditPartyName(PartyId(party)) => {
            ask_own_name(view, sources, party);
            Vec::new()
        }
        // The words of a key in a passkey come from the passkey, which
        // verifies its user first: the window waits for the system then.
        Command::ShowRecoveryPhrase => {
            match sources.client.identity.as_ref().map(|identity| identity.storage) {
                Some(KeyStorage::Passkey) => ask_key(view, KeyKind::Passkey, KeyTask::Reveal),
                _ => vec![Effect::ReadRecoveryPhrase],
            }
        }
        // The chat: its lists, its messages, the draft and its files.
        Command::TogglePinned
        | Command::ToggleSearch
        | Command::RunSearch
        | Command::CloseChatDrawer
        | Command::ToggleReaction { .. }
        | Command::SendDraft
        | Command::OpenMessageMenu(_)
        | Command::ReplyTo(_)
        | Command::CancelReply
        | Command::EditMessage(_)
        | Command::CancelEdit
        | Command::React { .. }
        | Command::TogglePin(_)
        | Command::CopyMessage(_)
        | Command::AskDeleteMessage(_)
        | Command::RetryMessage(_)
        | Command::LoadOlderMessages
        | Command::JumpToMessage(_)
        | Command::AttachFile
        | Command::RemoveUpload(_)
        | Command::DownloadAttachment(_)
        | Command::CancelDownload(_)
        | Command::ShowImage(_)
        | Command::SetMentionQuery(_)
        | Command::MoveMention(_)
        | Command::PickMention(_)
        | Command::CloseMentions => chat::route(view, sources, command, now_ms),
        Command::SetLight(light) => save(sources, |settings| {
            settings.appearance.light = stored_light(light);
        }),
        Command::CycleLight => save(sources, |settings| {
            let next = super::project::light_id(settings.appearance.light).next();
            settings.appearance.light = stored_light(next);
        }),
        Command::SetBackdropBlur(blur) => save(sources, |settings| {
            settings.appearance.backdrop_blur = blur;
        }),
        Command::SetReduceMotion(on) => save(sources, |settings| {
            settings.appearance.reduce_motion = on;
        }),
        // The chat on show follows in the same turn: the projection and
        // the wish for pictures both read the row.
        Command::SetShowChatImages(on) => save(sources, |settings| {
            settings.appearance.show_chat_images = on;
        }),
        Command::ShowSettingsPage(page) => {
            view.settings_page = page;
            Vec::new()
        }
        // Only where something is kept: the button is deaf otherwise.
        Command::ClearPictureCache => match sources.kept {
            Some(kept) if kept.files > 0 => vec![Effect::ClearPictures],
            _ => Vec::new(),
        },
        Command::CommitDisplayName => {
            let name = view.display_name.trim().to_owned();
            if name.is_empty() {
                // An empty field is not a name: it gets the current one
                // back.
                view.display_name
                    .clone_from(&sources.client.settings.account.display_name);
                return Vec::new();
            }
            view.display_name.clone_from(&name);
            let mut effects = save(sources, |settings| {
                settings.account.display_name.clone_from(&name);
            });
            if !effects.is_empty() {
                effects.extend(everywhere(sources, msg::failed_change_name(), || {
                    PartyRequest::UpdateProfile(v2::UpdateProfile {
                        display_name: Some(name.clone()),
                        picture_sha512: None,
                    })
                }));
            }
            effects
        }
        // The first page of the emoji picker: what was picked last.
        Command::EmojiUsed(emoji) => save(sources, |settings| {
            settings.app.recent_emoji =
                crate::model::emoji::picked(core::mem::take(&mut settings.app.recent_emoji), &emoji);
        }),
        Command::AddPasskey => {
            // What a passkey is, before the system is asked for one.
            if sources.client.identity.is_some()
                && !matches!(view.key_dialog, Some(KeyDialog::Waiting(_)))
            {
                view.key_dialog = Some(KeyDialog::PasskeyIntro);
            }
            Vec::new()
        }
        Command::AddHardwareKey => {
            if sources.client.identity.is_some() {
                ask_key(view, KeyKind::HardwareKey, KeyTask::Add)
            } else {
                Vec::new()
            }
        }
        Command::KeyDialogAccept => accept_key_dialog(view, sources),
        Command::KeyDialogAlternative => key_dialog_alternative(view),
        Command::KeyDialogCancel => cancel_key(view),
        Command::RemoveKey(key) => {
            ask_remove_key(view, sources, key);
            Vec::new()
        }
        Command::SetPinShown(shown) => {
            if let Some(KeyDialog::Pin(pin)) = &mut view.key_dialog {
                pin.shown = shown;
            }
            Vec::new()
        }
        Command::SetInputMode(mode) => set_audio(sources, |audio| {
            audio.input_mode = match mode {
                InputMode::VoiceActivity => stored::InputMode::VoiceActivity,
                InputMode::PushToTalk => stored::InputMode::PushToTalk,
            };
        }),
        Command::SetNoiseSuppression(on) => set_audio(sources, |audio| {
            audio.noise_suppression = on;
        }),
        Command::SetEchoCancellation(on) => set_audio(sources, |audio| {
            audio.echo_cancellation = on;
        }),
        Command::SetAutomaticGain(on) => set_audio(sources, |audio| {
            audio.automatic_gain = on;
        }),
        Command::SetCameraPreview(on) => devices::set_camera_preview(view, sources, on, now_ms),
        Command::TestMicrophone => devices::test_microphone(view, sources),
        // Nothing to play it on, nothing to say: the notice that the
        // speakers cannot be used is there already.
        Command::TestOutput => vec![Effect::PlayTestSound],
        Command::SetPreferredCodec(codec) => save(sources, |settings| {
            settings.video.codec = match codec {
                CodecChoice::Automatic => stored::CodecChoice::Automatic,
                CodecChoice::Av1 => stored::CodecChoice::Av1,
                CodecChoice::H265 => stored::CodecChoice::H265,
                CodecChoice::H264 => stored::CodecChoice::H264,
            };
        }),
        Command::SetShareAudio(on) => save(sources, |settings| {
            settings.video.share_audio = on;
        }),
        Command::CaptureHotkey(action) => {
            view.hotkeys.capturing = Some(action);
            view.hotkeys.clash = None;
            Vec::new()
        }
        Command::HotkeyClash {
            action,
            holder,
            keys,
        } => {
            view.hotkeys.capturing = None;
            view.hotkeys.clash = Some(HotkeyClash {
                action,
                holder,
                keys,
            });
            Vec::new()
        }
        // The shell keeps the chords and answers with `SetHotkey`.
        Command::KeepHotkeyFor(_) => {
            view.hotkeys.clash = None;
            Vec::new()
        }
        Command::CancelHotkeyCapture => {
            view.hotkeys.capturing = None;
            Vec::new()
        }
        Command::SetHotkey(action, keys) => {
            view.hotkeys.set(action, keys);
            Vec::new()
        }
        Command::ResetHotkeys => {
            view.hotkeys.reset();
            Vec::new()
        }
        Command::SetHotkeysHeldBack(held_back) => {
            view.hotkeys.held_back = held_back;
            Vec::new()
        }
        // The shell asks the system, and tells what came of it.
        Command::AllowHotkeysEverywhere => Vec::new(),
        Command::SetAppSwitch(switch, on) => save(sources, |settings| {
            let app = &mut settings.app;
            *match switch {
                AppSwitch::NotifyMentions => &mut app.notify_mentions,
                AppSwitch::NotifyRoomJoins => &mut app.notify_room_joins,
                AppSwitch::NotifyStreams => &mut app.notify_streams,
                AppSwitch::StartWithSystem => &mut app.start_with_system,
                AppSwitch::StartMinimised => &mut app.start_minimised,
                AppSwitch::CloseToTray => &mut app.close_to_tray,
                AppSwitch::DiagnosticsOverlay => &mut app.diagnostics_overlay,
            } = on;
        }),
        Command::SetUpdateChannel(channel) => save(sources, |settings| {
            settings.app.update_channel = match channel {
                UpdateChannel::Stable => stored::UpdateChannel::Stable,
                UpdateChannel::Beta => stored::UpdateChannel::Beta,
            };
        }),
        Command::RestartToUpdate => {
            let Some(version) = view.updates.as_ref().and_then(UpdateState::ready) else {
                return Vec::new();
            };
            // A restart ends a call: only a second word does that.
            if sources.microphone_session().is_some() {
                view.prompt = Some(Prompt::Confirm(Confirm::restart_in_a_call(version)));
                Vec::new()
            } else {
                vec![Effect::RestartToUpdate]
            }
        }
        Command::ToggleMembersPanel => {
            view.members_panel_open = !view.members_panel_open;
            Vec::new()
        }
        Command::JoinWithCode => {
            open_join(view, sources);
            Vec::new()
        }
        Command::CancelJoin => {
            // The connect that may be under way is not waited for any more.
            view.joining = false;
            view.join = None;
            Vec::new()
        }
        Command::ContinueJoin => continue_join(view, sources, false),
        Command::TrustParty => match view.trust.take() {
            Some(TrustDialog {
                kind: TrustKind::FirstContact { remember, .. },
                ..
            }) => {
                view.joining = true;
                vec![Effect::AnswerTrust {
                    accept: true,
                    remember,
                }]
            }
            // "Trust the new key": the code is joined with again, and the
            // pin gives way to its key once the server proved it.
            Some(TrustDialog {
                kind: TrustKind::NewKeyInCode { .. },
                ..
            }) => continue_join(view, sources, true),
            // A changed key has no "trust it anyway": a new join code from
            // the party's owner is the way back.
            other => {
                view.trust = other;
                Vec::new()
            }
        },
        Command::CancelTrust => {
            view.joining = false;
            match view.trust.take() {
                Some(TrustDialog {
                    kind: TrustKind::FirstContact { .. },
                    ..
                }) => vec![Effect::AnswerTrust {
                    accept: false,
                    remember: false,
                }],
                _ => Vec::new(),
            }
        }
        Command::SetRememberKey(remember) => {
            if let Some(TrustDialog {
                kind: TrustKind::FirstContact { remember: kept, .. },
                ..
            }) = &mut view.trust
            {
                *kept = remember;
            }
            Vec::new()
        }
        Command::CopyFingerprint => sources
            .client
            .identity
            .as_ref()
            .and_then(|identity| identity.fingerprint.as_ref())
            .map(|fingerprint| copy(fingerprint.to_string(), msg::copied_fingerprint()))
            .unwrap_or_default(),
        Command::CopyPartyKey => match &view.trust {
            Some(TrustDialog {
                kind: TrustKind::FirstContact { fingerprint, .. },
                ..
            }) => copy(fingerprint.clone(), msg::copied_party_key()),
            Some(TrustDialog {
                kind:
                    TrustKind::KeyChanged { presented, .. } | TrustKind::NewKeyInCode { named: presented, .. },
                ..
            }) => copy(presented.clone(), msg::copied_party_key()),
            None => Vec::new(),
        },
        Command::ShowPartySettings(page) => show_party_settings(view, sources, page),
        Command::ClosePartySettings => {
            view.party_settings = None;
            Vec::new()
        }
        Command::Admin(command) => admin::route(view, sources, command, now_ms),

        // Sharing, the share dialog and the stream on show.
        Command::ChooseShare(_)
        | Command::ShareActiveWindow
        | Command::ToggleStream(_)
        | Command::SetShareKind(_)
        | Command::SelectShareSource(_)
        | Command::SetShareWithAudio(_)
        | Command::RefreshShareSources
        | Command::StartSharing
        | Command::CancelShare
        | Command::SelectCamera(_)
        | Command::RefreshCameras
        | Command::StartCamera
        | Command::CloseCameraMenu
        | Command::SelectMusicSource(_)
        | Command::RefreshMusicSources
        | Command::StartMusic
        | Command::CloseMusicMenu
        | Command::SetMusicMuted(..)
        | Command::SetMusicVolume(..)
        | Command::WatchStream(..)
        | Command::SetStreamDiagnostics(_)
        | Command::SetShareDiagnostics(_)
        | Command::SetStreamMuted(_)
        | Command::SetStreamFullscreen(_)
        | Command::PopOutStream
        | Command::ReturnStream
        | Command::CloseStream
        | Command::SetStreamCameraShown(_)
        | Command::MoveStreamCamera(_) => video::route(view, sources, command, now_ms),

        // No source yet: see the table in the documentation of `live`.
        //
        // A member's record does not carry their key.
        Command::CopyMemberFingerprint
        // File dialogs and the file manager belong to the shell.
        | Command::ChooseKeyFile
        | Command::SaveRecoveryPhrase
        | Command::OpenLogsFolder
        // The updater is the shell's.
        | Command::CheckForUpdates => Vec::new(),
    }
}

#[cfg(test)]
mod chat_tests;
#[cfg(test)]
mod devices_tests;
#[cfg(test)]
mod kept_tests;
#[cfg(test)]
mod key_tests;
#[cfg(test)]
mod lookup_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod video_tests;
