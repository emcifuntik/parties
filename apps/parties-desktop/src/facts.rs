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
//! # What a mention is
//!
//! A mention is read from the unread markers the engine keeps for every
//! channel, open or not: a channel whose count of unread mentions rose
//! since the facts before was mentioned in. Only while the session stays
//! signed in: the mentions a sign-in finds waiting are on the channel
//! list, and are not news.
//!
//! The engine counts a mention in the chat on show like any other; the
//! window takes it back a moment later, when it marks the message as read.
//! Whether the count was seen in between is chance, so the facts say which
//! chat the user looks at ([`SessionFacts::looked_at`]), and what is said
//! there is no news, by a sound or otherwise. That holds for a window in
//! front with this chat in its middle, wherever the list is scrolled to. A
//! window in front on another page, in a voice room or on another channel
//! shows the user nothing of the message: it has its sound, and no
//! notification, since the window is in front.
//!
//! The notification names the channel and nobody else: the marker says how
//! many, not who.
//!
//! Names in a notification are text of a server: they are shown as names,
//! shortened to [`MAX_NAME_CHARS`], and never logged.

use std::collections::{BTreeMap, BTreeSet};

use parties_core::{KeepingUp, SessionState, ShareKind, SharePhase};
use parties_proto::v2::TrackKind;

mod cue;
mod notification;
#[cfg(test)]
mod switches;

pub use self::cue::{SoundFor, cue, cue_volume};
pub use self::notification::{NotifyFor, notification};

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
        /// The party.
        party: String,
        /// The room.
        room: String,
        /// Who shares, by name.
        names: Vec<String>,
    },
    /// Messages mentioned the user, in chats they do not look at.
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
            if new.keeping_up.is_news_since(Some(&old.keeping_up)) {
                happened.push(Happening::ShareBehind {
                    party: new.party.clone(),
                });
            }
            // A count that rose is a new mention. What a sign-in finds
            // waiting is not: the channel list shows it. Nor is what the
            // user sees being written.
            let mentioned: Vec<String> = new
                .mentions
                .iter()
                .filter(|(channel, _)| new.looked_at != Some(**channel))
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

#[cfg(test)]
mod tests {
    use super::*;
    use parties_audio::sounds::Cue;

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
            keeping_up: KeepingUp::default(),
            mentions: BTreeMap::new(),
            looked_at: None,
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
    const ALL: SoundFor = SoundFor {
        mentions: true,
        room: true,
        streams: true,
        do_not_disturb: false,
    };

    fn cues(before: &Facts, after: &Facts) -> Vec<Cue> {
        changes(before, after)
            .iter()
            .filter_map(|happening| cue(happening, ALL))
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
    fn a_share_that_falls_behind_is_news_once_and_has_no_sound() {
        let sharing = |behind, notices| {
            one(SessionFacts {
                sharing: true,
                keeping_up: KeepingUp { behind, notices },
                ..session(Some(room(5, &[], &[])))
            })
        };
        let well = sharing(false, 0);
        let behind = sharing(true, 1);
        let happened = changes(&well, &behind);
        assert!(
            matches!(happened[..], [Happening::ShareBehind { .. }]),
            "{happened:?}"
        );
        assert_eq!(cues(&well, &behind), []);
        // Over, and again within the time the engine leaves between two.
        assert_eq!(changes(&behind, &sharing(false, 1)), []);
        assert_eq!(changes(&sharing(false, 1), &behind), []);
        // And after it.
        assert_eq!(changes(&sharing(false, 1), &sharing(true, 2)).len(), 1);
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
        // One sound for each time the count rose, however many channels.
        assert_eq!(cues(&none, &once), [Cue::Mentioned]);
        assert_eq!(cues(&once, &twice), [Cue::Mentioned]);
        assert_eq!(cues(&Facts::new(), &once), [Cue::ServerConnected]);
    }

    #[test]
    fn a_mention_in_the_chat_the_user_looks_at_is_no_news() {
        let looking = |channel, mentions: &[(u64, &str, u32)]| {
            one(SessionFacts {
                looked_at: Some(channel),
                ..mentioned(mentions)
            })
        };
        let quiet = looking(7, &[]);
        // Said in the chat on show, and read a moment later.
        let said = looking(7, &[(7, "general", 1)]);
        assert_eq!(changes(&quiet, &said), []);
        assert_eq!(changes(&said, &quiet), []);
        // The same while the user is on another channel of the party.
        let elsewhere = looking(8, &[(7, "general", 1)]);
        assert_eq!(cues(&looking(8, &[]), &elsewhere), [Cue::Mentioned]);
        // Both at once: the one they do not see is news.
        let both = looking(7, &[(7, "general", 1), (8, "clips", 1)]);
        assert_eq!(
            changes(&quiet, &both),
            [Happening::Mentioned {
                party: "Night Shift".to_owned(),
                channels: vec!["clips".to_owned()],
            }]
        );
        // What was said there is no news either once the user looks away.
        assert_eq!(changes(&said, &one(mentioned(&[(7, "general", 1)]))), []);
    }

    #[test]
    fn a_name_is_shortened() {
        let long = "x".repeat(500);
        assert_eq!(shown(&long).chars().count(), MAX_NAME_CHARS);
        assert_eq!(shown("Mila"), "Mila");
    }
}
