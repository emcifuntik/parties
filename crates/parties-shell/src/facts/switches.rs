//! Each switch of the App page works alone: over every event, with one of
//! them on and the others off, and the other way round.

use parties_audio::sounds::Cue;
use parties_ui::model::{AppSettings, AppSwitch};

use super::{Happening, NotifyFor, SoundFor, cue, notification};

const SWITCHES: [AppSwitch; 7] = [
    AppSwitch::SoundMentions,
    AppSwitch::SoundRoom,
    AppSwitch::SoundStreams,
    AppSwitch::NoticeMentions,
    AppSwitch::NoticeRoom,
    AppSwitch::NoticeStreams,
    AppSwitch::NoticeOwnStream,
];

/// An event: its sound and the switch of it, and the switch of its
/// notification.
type Event = (Happening, Option<(AppSwitch, Cue)>, Option<AppSwitch>);

/// What others do, and what the computer of the user does.
fn events() -> [Event; 5] {
    let party = || "Night Shift".to_owned();
    let room = || "Lobby".to_owned();
    let names = || vec!["Mila".to_owned()];
    [
        (
            Happening::Mentioned {
                session: 1,
                party: party(),
                channels: vec!["general".to_owned()],
            },
            Some((AppSwitch::SoundMentions, Cue::Mentioned)),
            Some(AppSwitch::NoticeMentions),
        ),
        (
            Happening::OthersJoined {
                session: 1,
                party: party(),
                room: room(),
                names: names(),
            },
            Some((AppSwitch::SoundRoom, Cue::UserJoined)),
            Some(AppSwitch::NoticeRoom),
        ),
        (
            Happening::OthersLeft,
            Some((AppSwitch::SoundRoom, Cue::UserLeft)),
            None,
        ),
        (
            Happening::StreamsStarted {
                session: 1,
                party: party(),
                room: room(),
                names: names(),
            },
            Some((AppSwitch::SoundStreams, Cue::StreamStarted)),
            Some(AppSwitch::NoticeStreams),
        ),
        (
            Happening::ShareBehind { party: party() },
            None,
            Some(AppSwitch::NoticeOwnStream),
        ),
    ]
}

/// The App page with the switches that `on` takes.
fn page(on: impl Fn(AppSwitch) -> bool, do_not_disturb: bool) -> AppSettings {
    AppSettings {
        switches: SWITCHES.into_iter().filter(|switch| on(*switch)).collect(),
        language: None,
        notification_sound: String::new(),
        sounds: true,
        sound_volume: 100,
        do_not_disturb,
        version: String::new(),
        build: String::new(),
        updates: None,
        reports_crashes: false,
    }
}

/// Every event does on `page` what the switches that `on` takes ask for,
/// in a client whose window is not in front.
fn told_as(page: &AppSettings, on: impl Fn(AppSwitch) -> bool, which: &str) {
    for (happening, sound, notice) in events() {
        let heard = sound.filter(|(switch, _)| on(*switch)).map(|(_, cue)| cue);
        let said = format!("{which}: {happening:?}");
        assert_eq!(cue(&happening, SoundFor::from(page)), heard, "{said}");
        let shown = notification(&happening, NotifyFor::from(page), false).is_some();
        assert_eq!(shown, notice.is_some_and(&on), "{said}");
    }
}

#[test]
fn a_switch_is_about_its_event_and_about_nothing_else() {
    for switch in SWITCHES {
        let alone = |other| other == switch;
        told_as(&page(alone, false), alone, &format!("only {switch:?}"));
        let others = |other| other != switch;
        told_as(&page(others, false), others, &format!("all but {switch:?}"));
    }
}

#[test]
fn do_not_disturb_silences_both_groups_whatever_the_switches_say() {
    told_as(&page(|_| true, false), |_| true, "every switch on");
    told_as(&page(|_| true, true), |_| false, "do not disturb");
}
