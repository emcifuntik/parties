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
//! | The user's own screen share is live | `ShareLive`, the same sound |
//! | A message mentioned the user, in a chat they do not look at | `Mentioned` |
//! | The user's computer does not keep up with their share | none: a sound in the middle of a game says nothing |
//!
//! `ViewerJoined` is never played: the engine does not say who watches the
//! user. Cues play at the volume of the sounds of the settings; with the
//! sound "Off" or at volume 0 none plays ([`cue_volume`]).
//!
//! The card "Sounds" of the App page has a switch for each kind of what
//! others do ([`SoundFor`]): a mention, somebody who joins the room or
//! leaves it, a stream that starts. What the user does, connecting and
//! disconnecting have their sound whatever the switches say. So has a
//! share of the user: started by a shortcut from within a game, it is the
//! only sign that it runs. "Do not disturb" silences what the switches are
//! about, and nothing else.
//!
//! A sound of what others do is not started while the same one still plays:
//! ten messages at once are heard as one, and as loud. The player of the
//! cues sees to that (`parties_audio::sounds::CuePlayer::play`), whichever
//! session asked. The share of the user is a cue of its own, so that a
//! stream of somebody else that starts just before never takes its sound.
//!
//! # When a notification is shown
//!
//! Only while the window is not the one in front, never while "Do not
//! disturb" is on, and only for what the card "Notifications" asks for
//! ([`NotifyFor`]): a mention, somebody who joined the user's room, a
//! stream that started, a share of the user that falls behind. A new
//! client asks for none of them. The two cards have nothing to do with
//! each other: a switch of the one changes nothing of the other, and the
//! sound "Off" shows no notification less.
//!
//! A share that falls behind is told as rarely as the engine says
//! ([`KeepingUp::notices`]); the notice in the window has no switch.
//!
//! Names in a notification are text of a server: they are shown as names,
//! shortened to [`MAX_NAME_CHARS`], and never logged.

use std::collections::{BTreeMap, BTreeSet};

use parties_core::{KeepingUp, SessionState, ShareKind, SharePhase};
use parties_proto::v2::TrackKind;

mod cue;
mod mention;
mod notification;
#[cfg(test)]
mod switches;

pub use self::cue::{SoundFor, cue, cue_volume};
pub use self::notification::{Notification, NotifyFor, notification};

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
    /// Whether the computer keeps up with that share.
    pub keeping_up: KeepingUp,
    /// The channels that hold unread mentions of the user: the id of each,
    /// its name and how many. No more rows than the session mirrors
    /// channels.
    pub mentions: BTreeMap<u64, (String, u32)>,
    /// The newest message of every channel that has one, by the ids of both.
    pub newest: BTreeMap<u64, u64>,
    /// The channel whose chat the user looks at: it is in the middle of the
    /// window, and the window is the one in front. The engine does not
    /// know it; the shell does.
    pub looked_at: Option<u64>,
}

/// The facts of every session, by the engine's id of the session.
pub type Facts = BTreeMap<u32, SessionFacts>;

/// A name of a server, shortened for a notification.
fn shown(name: &str) -> String {
    name.chars().take(MAX_NAME_CHARS).collect()
}

/// The facts of a session's state, and of the chat of it the user looks at.
#[must_use]
pub fn of_session(state: &SessionState, looked_at: Option<u64>) -> SessionFacts {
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
        keeping_up: state
            .shares
            .get(ShareKind::Screen)
            .map_or_else(KeepingUp::default, |share| share.keeping_up),
        mentions,
        newest: state
            .read_states
            .values()
            .map(|marker| (marker.channel_id, marker.last_message_id))
            .collect(),
        looked_at,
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
    /// The user's own screen share lags, because their computer does not
    /// keep up with it.
    ShareBehind {
        /// The party.
        party: String,
    },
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
    /// Messages mentioned the user, in chats they do not look at.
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
            if new.keeping_up.is_news_since(Some(&old.keeping_up)) {
                happened.push(Happening::ShareBehind {
                    party: new.party.clone(),
                });
            }
            let mentioned = mention::channels(old, new);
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

#[cfg(test)]
mod tests;
