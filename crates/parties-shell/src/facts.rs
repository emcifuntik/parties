//! What the shell follows of the engine, and what it makes of a change: a
//! cue, a notification.
//!
//! The engine publishes state, not events. The shell keeps the few facts
//! of each session it cares about ([`SessionFacts`]) and compares them
//! with the facts before ([`changes`]): what differs is a [`Happening`].
//! All of it is plain data and pure functions; the task that reads the
//! engine is in [`crate::follow`].
//!
//! # When a cue plays
//!
//! | Happening | Cue |
//! |---|---|
//! | A session is signed in (the first time, or again after a loss) | `ServerConnected` |
//! | A session lost its connection, or was disconnected | `ServerDisconnected` |
//! | The user is in a voice room, or in another one | `JoinChannel` |
//! | The user left their voice room and the session is still connected | `LeaveChannel` |
//! | Someone came into the user's room | `UserJoined` |
//! | Someone left it | `UserLeft` |
//! | The user muted or unmuted | `Mute`, `Unmute` |
//! | The user deafened or undeafened (it says nothing about mute then) | `Deafen`, `Undeafen` |
//! | Someone in the user's room started a screen share or a camera | `StreamStarted` |
//! | The user's own screen share is live | `StreamStarted` |
//! | A message mentioned the user | none: there is no cue for it |
//!
//! `ViewerJoined` is never played: the engine has no video yet, so nobody
//! can watch the user. Cues play at the volume of the sounds of the
//! settings; with the sound "Off" or at volume 0 none plays
//! ([`cue_volume`]).
//!
//! The switches of the App page gate the sound as well as the notification
//! ([`cue`]): "Someone joins your room" the sounds of others coming and
//! going, "A stream started" the sound of a stream of others. A share of
//! the user has its sound whatever they say: started by a shortcut from
//! within a game, it is the only sign that it runs. "Do not disturb"
//! silences both, and every notification: what the user does still has
//! its sound.
//!
//! # When a notification is shown
//!
//! Only while the window is not the one in front, never while "Do not
//! disturb" is on, and only for what the App settings ask for
//! ([`notification`]): someone joined the user's room
//! ("Notify when someone joins my room"), a stream started ("Notify when a
//! stream goes live"), a message mentioned the user ("Mentions").
//!
//! A mention is read from the unread markers the engine keeps for every
//! channel, open or not: a channel whose count of unread mentions rose
//! since the facts before was mentioned in. Only while the session stays
//! signed in: the mentions a sign-in finds waiting are on the channel
//! list, and are not news. The notification names the channel and nobody
//! else: the marker says how many, not who.
//!
//! Names in a notification are text of a server: they are shown as names,
//! shortened to [`MAX_NAME_CHARS`], and never logged.

use std::collections::{BTreeMap, BTreeSet};

use parties_audio::sounds::Cue;
use parties_core::{SessionState, ShareKind, SharePhase};
use parties_proto::v2::TrackKind;
use parties_ui::l10n::APP;
use parties_ui::model::{AppSettings, AppSwitch};

use crate::l10n::msg;

/// The most characters of a name a notification shows.
pub const MAX_NAME_CHARS: usize = 48;

/// The voice room the user is in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Room {
    /// The id of the channel.
    pub id: u64,
    /// Its name. Text of the server.
    pub name: String,
    /// The others in the room: the session id of each voice state, and the
    /// name of its member.
    pub others: BTreeMap<u64, String>,
    /// The screens and cameras the others share: the id of each track, and
    /// the name of who shares it.
    pub streams: BTreeMap<u32, String>,
}

/// What the shell follows of one session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionFacts {
    /// Signed in right now.
    pub connected: bool,
    /// The name of the party. Text of the server.
    pub party: String,
    /// The voice room the user is in, while connected.
    pub room: Option<Room>,
    /// The user muted themselves.
    pub muted: bool,
    /// The user deafened themselves.
    pub deafened: bool,
    /// The user's own screen share is live.
    pub sharing: bool,
    /// The channels that hold unread mentions of the user: the id of each,
    /// its name and how many. No more rows than the session mirrors
    /// channels.
    pub mentions: BTreeMap<u64, (String, u32)>,
}

/// The facts of every session, by the engine's id of the session.
pub type Facts = BTreeMap<u32, SessionFacts>;

/// A name of a server, shortened for a notification.
fn shown(name: &str) -> String {
    name.chars().take(MAX_NAME_CHARS).collect()
}

/// The facts of a session's state.
#[must_use]
pub fn of_session(state: &SessionState) -> SessionFacts {
    let connected = state.connection.is_connected();
    let name_of = |user_id: u64| {
        state
            .members
            .get(user_id)
            .map_or_else(String::new, |member| {
                if member.nickname.is_empty() {
                    shown(&member.display_name)
                } else {
                    shown(&member.nickname)
                }
            })
    };
    // While the connection is down the mirror holds the room as it was:
    // the user is in none until the session is back.
    let own = connected
        .then(|| state.voice_states.get(state.server_session_id))
        .flatten();
    let room = own.map(|own| {
        let id = own.channel_id;
        Room {
            id,
            name: state
                .channels
                .get(id)
                .map_or_else(String::new, |channel| shown(&channel.name)),
            others: state
                .voice_states
                .values()
                .filter(|voice| voice.channel_id == id && voice.session_id != own.session_id)
                .map(|voice| (voice.session_id, name_of(voice.user_id)))
                .collect(),
            streams: state
                .tracks
                .values()
                .filter(|track| {
                    track.channel_id == id
                        && track.session_id != own.session_id
                        && matches!(
                            TrackKind::try_from(track.kind),
                            Ok(TrackKind::Screen | TrackKind::Camera)
                        )
                })
                .map(|track| (track.id, name_of(track.user_id)))
                .collect(),
        }
    });
    let mentions = state
        .read_states
        .values()
        .filter(|marker| marker.mention_count > 0)
        .map(|marker| {
            let name = state
                .channels
                .get(marker.channel_id)
                .map_or_else(String::new, |channel| shown(&channel.name));
            (marker.channel_id, (name, marker.mention_count))
        })
        .collect();
    SessionFacts {
        connected,
        party: shown(&state.settings.name),
        room,
        muted: state.voice.muted,
        deafened: state.voice.deafened,
        sharing: connected
            && state
                .shares
                .get(ShareKind::Screen)
                .is_some_and(|share| share.phase == SharePhase::Live),
        mentions,
    }
}

/// Something that happened, as the difference of two sets of facts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Happening {
    /// A session is signed in.
    Connected,
    /// A session is no longer connected.
    Disconnected,
    /// The user is in a voice room now.
    JoinedRoom,
    /// The user left their voice room.
    LeftRoom,
    /// Others came into the user's room.
    OthersJoined {
        /// The session with the party, by the engine's id.
        session: u32,
        /// The party.
        party: String,
        /// The room.
        room: String,
        /// Who came, by name.
        names: Vec<String>,
    },
    /// Others left the user's room.
    OthersLeft,
    /// The user muted (`true`) or unmuted.
    Muted(bool),
    /// The user deafened (`true`) or undeafened.
    Deafened(bool),
    /// The user's own screen share is live.
    ShareLive,
    /// Others in the user's room started to share a screen or a camera.
    StreamsStarted {
        /// The session with the party, by the engine's id.
        session: u32,
        /// The party.
        party: String,
        /// The room.
        room: String,
        /// Who shares, by name.
        names: Vec<String>,
    },
    /// Messages mentioned the user.
    Mentioned {
        /// The session with the party, by the engine's id.
        session: u32,
        /// The party.
        party: String,
        /// The channels they were written in, by name.
        channels: Vec<String>,
    },
}

/// What happened between two sets of facts, session by session.
#[must_use]
pub fn changes(before: &Facts, after: &Facts) -> Vec<Happening> {
    let mut happened = Vec::new();
    let ids: BTreeSet<u32> = before.keys().chain(after.keys()).copied().collect();
    let gone = SessionFacts::default();
    for id in ids {
        let old = before.get(&id).unwrap_or(&gone);
        let new = after.get(&id).unwrap_or(&gone);
        match (old.connected, new.connected) {
            (false, true) => happened.push(Happening::Connected),
            (true, false) => {
                // The room went with the connection: one sound, not two.
                happened.push(Happening::Disconnected);
                continue;
            }
            _ => {}
        }
        match (&old.room, &new.room) {
            (None, Some(_)) => happened.push(Happening::JoinedRoom),
            (Some(_), None) => happened.push(Happening::LeftRoom),
            (Some(was), Some(now)) if was.id != now.id => happened.push(Happening::JoinedRoom),
            (Some(was), Some(now)) => {
                let came: Vec<String> = now
                    .others
                    .iter()
                    .filter(|(session, _)| !was.others.contains_key(session))
                    .map(|(_, name)| name.clone())
                    .collect();
                if !came.is_empty() {
                    happened.push(Happening::OthersJoined {
                        session: id,
                        party: new.party.clone(),
                        room: now.name.clone(),
                        names: came,
                    });
                }
                if was
                    .others
                    .keys()
                    .any(|session| !now.others.contains_key(session))
                {
                    happened.push(Happening::OthersLeft);
                }
                let live: Vec<String> = now
                    .streams
                    .iter()
                    .filter(|(track, _)| !was.streams.contains_key(track))
                    .map(|(_, name)| name.clone())
                    .collect();
                if !live.is_empty() {
                    happened.push(Happening::StreamsStarted {
                        session: id,
                        party: new.party.clone(),
                        room: now.name.clone(),
                        names: live,
                    });
                }
            }
            (None, None) => {}
        }
        if old.connected && new.connected {
            // Deafening mutes as well: one sound says it.
            if old.deafened != new.deafened {
                happened.push(Happening::Deafened(new.deafened));
            } else if old.muted != new.muted {
                happened.push(Happening::Muted(new.muted));
            }
            if new.sharing && !old.sharing {
                happened.push(Happening::ShareLive);
            }
            // A count that rose is a new mention. What a sign-in finds
            // waiting is not: the channel list shows it.
            let mentioned: Vec<String> = new
                .mentions
                .iter()
                .filter(|(channel, (_, count))| {
                    old.mentions
                        .get(channel)
                        .is_none_or(|(_, before)| count > before)
                })
                .map(|(_, (name, _))| name.clone())
                .collect();
            if !mentioned.is_empty() {
                happened.push(Happening::Mentioned {
                    session: id,
                    party: new.party.clone(),
                    channels: mentioned,
                });
            }
        }
    }
    happened
}

/// The cue of a happening; `None` for one that makes no sound, or whose
/// sound the settings turned off.
#[must_use]
pub const fn cue(happening: &Happening, wanted: NotifyFor) -> Option<Cue> {
    let others = !wanted.do_not_disturb;
    Some(match happening {
        Happening::Connected => Cue::ServerConnected,
        Happening::Disconnected => Cue::ServerDisconnected,
        Happening::JoinedRoom => Cue::JoinChannel,
        Happening::LeftRoom => Cue::LeaveChannel,
        Happening::OthersJoined { .. } if others && wanted.room_joins => Cue::UserJoined,
        Happening::OthersLeft if others && wanted.room_joins => Cue::UserLeft,
        Happening::Muted(true) => Cue::Mute,
        Happening::Muted(false) => Cue::Unmute,
        Happening::Deafened(true) => Cue::Deafen,
        Happening::Deafened(false) => Cue::Undeafen,
        Happening::ShareLive => Cue::StreamStarted,
        Happening::StreamsStarted { .. } if others && wanted.streams => Cue::StreamStarted,
        // The interface sounds have none for a mention.
        Happening::OthersJoined { .. }
        | Happening::OthersLeft
        | Happening::StreamsStarted { .. }
        | Happening::Mentioned { .. } => return None,
    })
}

/// The volume cues play at, as a slider position from 0 to 2, from the
/// volume of the sounds in percent; `None` when the sounds are off or the
/// volume is 0, which plays nothing.
#[must_use]
pub fn cue_volume(sounds: bool, percent: i32) -> Option<f32> {
    let most = i32::from(*parties_store::settings::VOLUME_RANGE.end());
    let percent = percent.clamp(0, most);
    (sounds && percent > 0).then(|| percent as f32 / 100.0)
}

/// Which notifications the App settings ask for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NotifyFor {
    /// "Notify when someone mentions me".
    pub mentions: bool,
    /// "Notify when someone joins my room".
    pub room_joins: bool,
    /// "Notify when a stream goes live".
    pub streams: bool,
    /// "Do not disturb": no notification, and no sound of what others do.
    pub do_not_disturb: bool,
}

impl NotifyFor {
    /// What the App page of the settings says, as the window holds it.
    #[must_use]
    pub fn of(app: &AppSettings) -> Self {
        Self {
            mentions: app.is_on(AppSwitch::NotifyMentions),
            room_joins: app.is_on(AppSwitch::NotifyRoomJoins),
            streams: app.is_on(AppSwitch::NotifyStreams),
            do_not_disturb: app.do_not_disturb,
        }
    }
}

/// A notification of the system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    /// The headline: the party.
    pub title: String,
    /// What happened: "Mila joined Lobby".
    pub body: String,
}

/// The sentence about `names`: `one` of them, `two`, or the first and how
/// many `more`. `nobody` stands for a name that is not known.
fn about(
    names: &[String],
    nobody: fn() -> &'static str,
    one: impl FnOnce(&str) -> String,
    two: impl FnOnce(&str, &str) -> String,
    more: impl FnOnce(&str, usize) -> String,
) -> String {
    let name = |index: usize| match names.get(index) {
        Some(name) if !name.is_empty() => name.as_str(),
        _ => nobody(),
    };
    match names.len() {
        0 | 1 => one(name(0)),
        2 => two(name(0), name(1)),
        all => more(name(0), all - 1),
    }
}

/// The notification of a happening, if the settings ask for one and the
/// window is not the one the user is looking at.
#[must_use]
pub fn notification(
    happening: &Happening,
    wanted: NotifyFor,
    window_in_front: bool,
) -> Option<Notification> {
    if window_in_front || wanted.do_not_disturb {
        return None;
    }
    let (party, body) = match happening {
        Happening::OthersJoined {
            party, room, names, ..
        } if wanted.room_joins => (
            party,
            about(
                names,
                msg::notify_someone,
                |name| msg::notify_joined_one(name, room),
                |first, second| msg::notify_joined_two(first, second, room),
                |name, others| msg::notify_joined_more(name, others, room),
            ),
        ),
        Happening::StreamsStarted {
            party, room, names, ..
        } if wanted.streams => (
            party,
            about(
                names,
                msg::notify_someone,
                |name| msg::notify_live_one(name, room),
                |first, second| msg::notify_live_two(first, second, room),
                |name, others| msg::notify_live_more(name, others, room),
            ),
        ),
        Happening::Mentioned {
            party, channels, ..
        } if wanted.mentions => (
            party,
            about(
                channels,
                msg::notify_a_channel,
                msg::notify_mentioned_one,
                msg::notify_mentioned_two,
                msg::notify_mentioned_more,
            ),
        ),
        _ => return None,
    };
    Some(Notification {
        title: if party.is_empty() {
            APP.to_owned()
        } else {
            party.clone()
        },
        body,
    })
}

#[cfg(test)]
mod tests;
