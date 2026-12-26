use parties_audio::sounds::Cue;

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
        newest: BTreeMap::new(),
        looked_at: None,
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
fn a_name_is_shortened() {
    let long = "x".repeat(500);
    assert_eq!(shown(&long).chars().count(), MAX_NAME_CHARS);
    assert_eq!(shown("Mila"), "Mila");
}

/// Two parties can have one name: the session tells them apart.
#[test]
fn a_happening_names_the_session_it_was_in() {
    let mentioned = SessionFacts {
        mentions: BTreeMap::from([(3, ("general".to_owned(), 1))]),
        newest: BTreeMap::from([(3, 11)]),
        ..session(None)
    };
    let before = Facts::from([(4, session(None)), (9, session(None))]);
    let after = Facts::from([(4, session(None)), (9, mentioned)]);
    assert_eq!(
        changes(&before, &after),
        [Happening::Mentioned {
            session: 9,
            party: "Night Shift".to_owned(),
            channels: vec!["general".to_owned()],
        }]
    );
}
