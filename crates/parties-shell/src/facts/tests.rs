use parties_ui::model::{AppSettings, AppSwitch};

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
        keeping_up: KeepingUp::default(),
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
            session: 1,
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
        session: 1,
        party: "Night Shift".to_owned(),
        room: "Lobby".to_owned(),
        names: vec!["Mila".to_owned()],
    };
    let live = Happening::StreamsStarted {
        session: 1,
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
            session: 1,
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
        session: 1,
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
            session: 1,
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
            session: 1,
            party: String::new(),
            room: "Lobby".to_owned(),
            names: owned(names),
        })
    };
    let live = |names: &[&str]| {
        said(&Happening::StreamsStarted {
            session: 1,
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

/// Each switch asks for its own kind, and the rest stays quiet.
#[test]
fn the_settings_ask_for_what_their_switches_say() {
    let mut app = AppSettings {
        switches: vec![AppSwitch::CloseToTray],
        language: None,
        notification_sound: String::new(),
        sounds: true,
        sound_volume: 100,
        do_not_disturb: false,
        version: String::new(),
        build: String::new(),
        updates: None,
        reports_crashes: false,
    };
    assert_eq!(NotifyFor::of(&app), NotifyFor::default());
    for (switch, wanted) in [
        (
            AppSwitch::NotifyMentions,
            NotifyFor {
                mentions: true,
                ..NotifyFor::default()
            },
        ),
        (
            AppSwitch::NotifyRoomJoins,
            NotifyFor {
                room_joins: true,
                ..NotifyFor::default()
            },
        ),
        (
            AppSwitch::NotifyStreams,
            NotifyFor {
                streams: true,
                ..NotifyFor::default()
            },
        ),
    ] {
        app.set(switch, true);
        assert_eq!(NotifyFor::of(&app), wanted, "{switch:?}");
        app.set(switch, false);
    }
    app.do_not_disturb = true;
    assert!(NotifyFor::of(&app).do_not_disturb);
}

/// Two parties can have one name: the session tells them apart.
#[test]
fn a_happening_names_the_session_it_was_in() {
    let before = Facts::from([(4, session(None)), (9, session(None))]);
    let after = Facts::from([(4, session(None)), (9, mentioned(&[(3, "general", 1)]))]);
    assert_eq!(
        changes(&before, &after),
        [Happening::Mentioned {
            session: 9,
            party: "Night Shift".to_owned(),
            channels: vec!["general".to_owned()],
        }]
    );
}
