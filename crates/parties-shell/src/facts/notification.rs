//! Which happening is shown as a notification of the system, and in which
//! words.

use parties_ui::l10n::APP;
use parties_ui::model::{AppSettings, AppSwitch};

use super::Happening;
use crate::l10n::msg;

/// Which notifications the App settings ask for: the card "Notifications".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NotifyFor {
    /// "Mentions".
    pub mentions: bool,
    /// "Someone joins your room".
    pub room: bool,
    /// "A stream started".
    pub streams: bool,
    /// "Your own stream lags".
    pub own_stream: bool,
    /// "Do not disturb": no notification.
    pub do_not_disturb: bool,
}

impl From<&AppSettings> for NotifyFor {
    fn from(app: &AppSettings) -> Self {
        Self {
            mentions: app.is_on(AppSwitch::NoticeMentions),
            room: app.is_on(AppSwitch::NoticeRoom),
            streams: app.is_on(AppSwitch::NoticeStreams),
            own_stream: app.is_on(AppSwitch::NoticeOwnStream),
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
        } if wanted.room => (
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
        Happening::ShareBehind { party } if wanted.own_stream => {
            (party, msg::notify_share_behind().to_owned())
        }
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

    const ALL: NotifyFor = NotifyFor {
        mentions: true,
        room: true,
        streams: true,
        own_stream: true,
        do_not_disturb: false,
    };

    #[test]
    fn a_share_that_falls_behind_is_told_outside_of_the_window() {
        let behind = Happening::ShareBehind {
            party: "Night shift".to_owned(),
        };
        let shown = notification(&behind, ALL, false).expect("a notification");
        assert_eq!(shown.title, "Night shift");
        assert_eq!(shown.body, msg::notify_share_behind());
        // The window has its own notice.
        assert_eq!(notification(&behind, ALL, true), None);
    }

    #[test]
    fn what_others_do_is_told_while_another_window_is_in_front() {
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
        assert_eq!(
            notification(&joined, ALL, false),
            Some(Notification {
                title: "Night Shift".to_owned(),
                body: "Mila joined Lobby".to_owned(),
            })
        );
        assert_eq!(
            notification(&live, ALL, false),
            Some(Notification {
                title: "Parties".to_owned(),
                body: "Mila and 2 others went live in Lobby".to_owned(),
            })
        );
        // The window is in front: the user sees it happen.
        assert_eq!(notification(&joined, ALL, true), None);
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
            assert_eq!(notification(&quiet, ALL, false), None, "{quiet:?}");
        }
    }

    #[test]
    fn a_mention_names_the_channels_it_was_written_in() {
        let one_channel = Happening::Mentioned {
            session: 1,
            party: "Night Shift".to_owned(),
            channels: vec!["general".to_owned()],
        };
        assert_eq!(
            notification(&one_channel, ALL, false),
            Some(Notification {
                title: "Night Shift".to_owned(),
                body: "You were mentioned in general".to_owned(),
            })
        );
        // Not for a window that is in front.
        assert_eq!(notification(&one_channel, ALL, true), None);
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
        notification(happening, ALL, false)
            .expect("a notification")
            .body
    }

    fn owned(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }
}
