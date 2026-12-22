//! What the shell follows of the engine, and what it makes of a change: a
//! cue, a notification.
//!
//! The engine publishes state, not events. The shell keeps the few facts
//! of each session it cares about ([`SessionFacts`]) and compares them
//! with the facts before ([`changes`]): what differs is a [`Happening`].
//! All of it is plain data and pure functions; the task that reads the
//! engine is in [`crate::shell`].
//!
//! # When a cue plays
//!
//! As the C++ client plays them (`AppCore`, `bridge_.play_sound`):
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

use crate::l10n::msg;
use crate::services::Notification;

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
        /// The party.
        party: String,
        /// The room.
        room: String,
        /// Who shares, by name.
        names: Vec<String>,
    },
    /// Messages mentioned the user.
    Mentioned {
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
        Happening::OthersJoined { party, room, names } if wanted.room_joins => (
            party,
            about(
                names,
                msg::notify_someone,
                |name| msg::notify_joined_one(name, room),
                |first, second| msg::notify_joined_two(first, second, room),
                |name, others| msg::notify_joined_more(name, others, room),
            ),
        ),
        Happening::StreamsStarted { party, room, names } if wanted.streams => (
            party,
            about(
                names,
                msg::notify_someone,
                |name| msg::notify_live_one(name, room),
                |first, second| msg::notify_live_two(first, second, room),
                |name, others| msg::notify_live_more(name, others, room),
            ),
        ),
        Happening::Mentioned { party, channels } if wanted.mentions => (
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
mod tests {
    use super::*;

    fn room(id: u64, others: &[(u64, &str)], streams: &[(u32, &str)]) -> Room {
        Room {
            id,
            name: format!("Room {id}"),
            others: others
                .iter()
                .map(|(session, name)| (*session, (*name).to_owned()))
                .collect(),
            streams: streams
                .iter()
                .map(|(track, name)| (*track, (*name).to_owned()))
                .collect(),
        }
    }

    fn session(room: Option<Room>) -> SessionFacts {
        SessionFacts {
            connected: true,
            party: "Night Shift".to_owned(),
            room,
            muted: false,
            deafened: false,
            sharing: false,
            mentions: BTreeMap::new(),
        }
    }

    /// A session with unread mentions in these channels.
    fn mentioned(channels: &[(u64, &str, u32)]) -> SessionFacts {
        SessionFacts {
            mentions: channels
                .iter()
                .map(|(id, name, count)| (*id, ((*name).to_owned(), *count)))
                .collect(),
            ..session(None)
        }
    }

    fn one(facts: SessionFacts) -> Facts {
        Facts::from([(1, facts)])
    }

    /// Every switch on, "Do not disturb" off.
    const ALL: NotifyFor = NotifyFor {
        mentions: true,
        room_joins: true,
        streams: true,
        do_not_disturb: false,
    };

    fn cues(before: &Facts, after: &Facts) -> Vec<Cue> {
        cues_for(before, after, ALL)
    }

    fn cues_for(before: &Facts, after: &Facts, wanted: NotifyFor) -> Vec<Cue> {
        changes(before, after)
            .iter()
            .filter_map(|happening| cue(happening, wanted))
            .collect()
    }

    #[test]
    fn nothing_changed_is_nothing() {
        let facts = one(session(Some(room(5, &[(2, "Juno")], &[]))));
        assert_eq!(changes(&facts, &facts), []);
        assert_eq!(changes(&Facts::new(), &Facts::new()), []);
    }

    #[test]
    fn connecting_and_losing_the_connection_each_have_their_sound() {
        let connected = one(session(None));
        assert_eq!(cues(&Facts::new(), &connected), [Cue::ServerConnected]);
        // Lost while in a room: the disconnect says it all.
        let in_room = one(session(Some(room(5, &[], &[]))));
        let lost = one(SessionFacts {
            connected: false,
            room: None,
            ..session(None)
        });
        assert_eq!(cues(&in_room, &lost), [Cue::ServerDisconnected]);
        // Back again, and back in the room.
        assert_eq!(
            cues(&lost, &in_room),
            [Cue::ServerConnected, Cue::JoinChannel]
        );
        // The session was removed altogether.
        assert_eq!(cues(&in_room, &Facts::new()), [Cue::ServerDisconnected]);
        // A session that never signed in makes no sound when it goes.
        assert_eq!(cues(&lost, &Facts::new()), []);
    }

    #[test]
    fn rooms_have_a_sound_for_coming_going_and_moving() {
        let none = one(session(None));
        let five = one(session(Some(room(5, &[(2, "Juno")], &[]))));
        let six = one(session(Some(room(6, &[], &[]))));
        assert_eq!(cues(&none, &five), [Cue::JoinChannel]);
        assert_eq!(cues(&five, &none), [Cue::LeaveChannel]);
        // Moving: who was in the old room is not "left".
        assert_eq!(cues(&five, &six), [Cue::JoinChannel]);
    }

    #[test]
    fn others_coming_and_going_are_one_sound_each_however_many() {
        let alone = one(session(Some(room(5, &[], &[]))));
        let two = one(session(Some(room(5, &[(2, "Juno"), (3, "Ravi")], &[]))));
        let other_two = one(session(Some(room(5, &[(3, "Ravi"), (4, "Sol")], &[]))));
        assert_eq!(
            changes(&alone, &two),
            [Happening::OthersJoined {
                party: "Night Shift".to_owned(),
                room: "Room 5".to_owned(),
                names: vec!["Juno".to_owned(), "Ravi".to_owned()],
            }]
        );
        assert_eq!(cues(&two, &alone), [Cue::UserLeft]);
        assert_eq!(cues(&two, &other_two), [Cue::UserJoined, Cue::UserLeft]);
    }

    #[test]
    fn mute_and_deafen_say_one_thing_at_a_time() {
        let plain = one(session(None));
        let muted = one(SessionFacts {
            muted: true,
            ..session(None)
        });
        let deafened = one(SessionFacts {
            muted: true,
            deafened: true,
            ..session(None)
        });
        assert_eq!(cues(&plain, &muted), [Cue::Mute]);
        assert_eq!(cues(&muted, &plain), [Cue::Unmute]);
        assert_eq!(cues(&plain, &deafened), [Cue::Deafen]);
        assert_eq!(cues(&deafened, &plain), [Cue::Undeafen]);
        assert_eq!(cues(&muted, &deafened), [Cue::Deafen]);
        // Signing in muted is not muting.
        assert_eq!(cues(&Facts::new(), &muted), [Cue::ServerConnected]);
    }

    #[test]
    fn a_stream_that_starts_in_the_room_has_its_sound() {
        let quiet = one(session(Some(room(5, &[(2, "Juno")], &[]))));
        let live = one(session(Some(room(5, &[(2, "Juno")], &[(9, "Juno")]))));
        assert_eq!(cues(&quiet, &live), [Cue::StreamStarted]);
        assert_eq!(cues(&live, &quiet), [], "a stream that ends is silent");
    }

    #[test]
    fn the_users_own_share_has_its_sound_whatever_the_switches_say() {
        let quiet = one(session(Some(room(5, &[], &[]))));
        let sharing = one(SessionFacts {
            sharing: true,
            ..session(Some(room(5, &[], &[])))
        });
        let nothing_of_others = NotifyFor {
            streams: false,
            do_not_disturb: true,
            ..ALL
        };
        assert_eq!(
            cues_for(&quiet, &sharing, nothing_of_others),
            [Cue::StreamStarted]
        );
        assert_eq!(cues(&sharing, &quiet), [], "a share that ends is silent");
    }

    #[test]
    fn sessions_are_compared_one_by_one() {
        let before = Facts::from([(1, session(None)), (2, session(None))]);
        let after = Facts::from([
            (1, session(Some(room(5, &[], &[])))),
            (
                2,
                SessionFacts {
                    connected: false,
                    ..session(None)
                },
            ),
        ]);
        assert_eq!(
            cues(&before, &after),
            [Cue::JoinChannel, Cue::ServerDisconnected]
        );
    }

    #[test]
    fn the_volume_of_the_settings_is_the_volume_of_the_cues() {
        assert_eq!(cue_volume(true, 0), None);
        assert_eq!(cue_volume(true, 100), Some(1.0));
        assert_eq!(cue_volume(true, 50), Some(0.5));
        assert_eq!(cue_volume(true, 200), Some(2.0));
        assert_eq!(cue_volume(true, 9000), Some(2.0), "never above the range");
        assert_eq!(cue_volume(true, -5), None);
        // The sound "Off": nothing plays, at any volume.
        assert_eq!(cue_volume(false, 100), None);
    }

    #[test]
    fn a_switch_gates_the_sound_it_names_and_do_not_disturb_those_of_others() {
        let alone = one(session(Some(room(5, &[], &[]))));
        let joined = one(session(Some(room(5, &[(2, "Juno")], &[]))));
        let live = one(session(Some(room(5, &[(2, "Juno")], &[(9, "Juno")]))));
        let no_joins = NotifyFor {
            room_joins: false,
            ..ALL
        };
        assert_eq!(cues_for(&alone, &joined, no_joins), []);
        assert_eq!(cues_for(&joined, &alone, no_joins), [], "nor who leaves");
        assert_eq!(cues_for(&joined, &live, no_joins), [Cue::StreamStarted]);
        let no_streams = NotifyFor {
            streams: false,
            ..ALL
        };
        assert_eq!(cues_for(&joined, &live, no_streams), []);
        assert_eq!(cues_for(&alone, &joined, no_streams), [Cue::UserJoined]);

        // "Do not disturb": nothing of others, while what the user does
        // keeps its sound.
        let quiet = NotifyFor {
            do_not_disturb: true,
            ..ALL
        };
        assert_eq!(cues_for(&alone, &live, quiet), []);
        assert_eq!(cues_for(&live, &alone, quiet), []);
        let muted = one(SessionFacts {
            muted: true,
            ..session(Some(room(5, &[], &[])))
        });
        assert_eq!(cues_for(&alone, &muted, quiet), [Cue::Mute]);
        assert_eq!(
            cues_for(&Facts::new(), &alone, quiet),
            [Cue::ServerConnected, Cue::JoinChannel]
        );
    }

    #[test]
    fn a_notification_needs_its_switch_and_a_window_that_is_not_in_front() {
        let joined = Happening::OthersJoined {
            party: "Night Shift".to_owned(),
            room: "Lobby".to_owned(),
            names: vec!["Mila".to_owned()],
        };
        let live = Happening::StreamsStarted {
            party: String::new(),
            room: "Lobby".to_owned(),
            names: vec!["Mila".to_owned(), "Juno".to_owned(), String::new()],
        };
        let all = ALL;
        assert_eq!(
            notification(&joined, all, false),
            Some(Notification {
                title: "Night Shift".to_owned(),
                body: "Mila joined Lobby".to_owned(),
            })
        );
        assert_eq!(
            notification(&live, all, false),
            Some(Notification {
                title: "Parties".to_owned(),
                body: "Mila and 2 others went live in Lobby".to_owned(),
            })
        );
        // The window is in front: the user sees it happen.
        assert_eq!(notification(&joined, all, true), None);
        // Each has its own switch.
        let only_streams = NotifyFor {
            streams: true,
            ..NotifyFor::default()
        };
        assert_eq!(notification(&joined, only_streams, false), None);
        assert!(notification(&live, only_streams, false).is_some());
        assert_eq!(notification(&live, NotifyFor::default(), false), None);
        // "Do not disturb" shows nothing, whatever the switches.
        let quiet = NotifyFor {
            do_not_disturb: true,
            ..ALL
        };
        assert_eq!(notification(&joined, quiet, false), None);
        assert_eq!(notification(&live, quiet, false), None);
        // What has no notification never gets one.
        for quiet in [
            Happening::Connected,
            Happening::Disconnected,
            Happening::JoinedRoom,
            Happening::LeftRoom,
            Happening::OthersLeft,
            Happening::Muted(true),
            Happening::Deafened(false),
        ] {
            assert_eq!(notification(&quiet, all, false), None, "{quiet:?}");
        }
    }

    #[test]
    fn a_count_of_mentions_that_rose_is_a_mention() {
        let none = one(session(None));
        let once = one(mentioned(&[(7, "general", 1)]));
        let twice = one(mentioned(&[(7, "general", 2), (8, "clips", 1)]));
        let said = |channels: &[&str]| {
            vec![Happening::Mentioned {
                party: "Night Shift".to_owned(),
                channels: channels.iter().map(|name| (*name).to_owned()).collect(),
            }]
        };
        assert_eq!(changes(&none, &once), said(&["general"]));
        // One more in a channel that had one, and the first in another.
        assert_eq!(changes(&once, &twice), said(&["general", "clips"]));
        // Reading them, and nothing new, is nothing.
        assert_eq!(changes(&twice, &once), []);
        assert_eq!(changes(&twice, &none), []);
        assert_eq!(changes(&once, &once), []);
        // What a sign-in finds waiting is not news, and neither is what a
        // session that is gone had.
        let found = changes(&Facts::new(), &once);
        assert_eq!(found, [Happening::Connected]);
        assert_eq!(changes(&once, &Facts::new()), [Happening::Disconnected]);
        // A mention makes no sound.
        assert_eq!(cues(&none, &once), []);
    }

    #[test]
    fn a_mention_is_notified_when_its_switch_is_on() {
        let one_channel = Happening::Mentioned {
            party: "Night Shift".to_owned(),
            channels: vec!["general".to_owned()],
        };
        let wanted = NotifyFor {
            mentions: true,
            ..NotifyFor::default()
        };
        assert_eq!(
            notification(&one_channel, wanted, false),
            Some(Notification {
                title: "Night Shift".to_owned(),
                body: "You were mentioned in general".to_owned(),
            })
        );
        // Not for a window that is in front, and not without the switch.
        assert_eq!(notification(&one_channel, wanted, true), None);
        let others = NotifyFor {
            room_joins: true,
            streams: true,
            ..NotifyFor::default()
        };
        assert_eq!(notification(&one_channel, others, false), None);
        // Several channels are named, then counted; one without a name is
        // "a channel".
        let mentioned = |channels: &[&str]| {
            said(&Happening::Mentioned {
                party: String::new(),
                channels: owned(channels),
            })
        };
        assert_eq!(
            mentioned(&["general", "clips"]),
            "You were mentioned in general and clips"
        );
        assert_eq!(
            mentioned(&["general", "clips", "links"]),
            "You were mentioned in general and 2 other channels"
        );
        assert_eq!(mentioned(&[""]), "You were mentioned in a channel");
    }

    #[test]
    fn people_are_named_or_counted() {
        let joined = |names: &[&str]| {
            said(&Happening::OthersJoined {
                party: String::new(),
                room: "Lobby".to_owned(),
                names: owned(names),
            })
        };
        let live = |names: &[&str]| {
            said(&Happening::StreamsStarted {
                party: String::new(),
                room: "Lobby".to_owned(),
                names: owned(names),
            })
        };
        for (names, who) in [
            (&["Mila"][..], "Mila"),
            (&["Mila", "Juno"], "Mila and Juno"),
            (&["Mila", "Juno", "Sol"], "Mila and 2 others"),
            (&[""], "Someone"),
            (&[], "Someone"),
        ] {
            assert_eq!(joined(names), format!("{who} joined Lobby"));
            assert_eq!(live(names), format!("{who} went live in Lobby"));
        }
    }

    /// The text of the notification about `happening`, with every kind
    /// wanted.
    fn said(happening: &Happening) -> String {
        let wanted = NotifyFor {
            mentions: true,
            room_joins: true,
            streams: true,
            ..NotifyFor::default()
        };
        notification(happening, wanted, false)
            .expect("a notification")
            .body
    }

    fn owned(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn a_name_is_shortened() {
        let long = "x".repeat(500);
        assert_eq!(shown(&long).chars().count(), MAX_NAME_CHARS);
        assert_eq!(shown("Mila"), "Mila");
    }
}
