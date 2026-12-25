//! Which happening is shown as a notification of the system, and in which
//! words.

use parties_ui::l10n::APP;
use parties_ui::model::{AppSettings, AppSwitch};

use super::Happening;
use crate::l10n::msg;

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

    /// Whether the user wants any notification at all.
    const fn any(self) -> bool {
        self.mentions || self.room_joins || self.streams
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
        // No switch is about the user's own stream. Whoever turned every
        // notification off wants none of this either.
        Happening::ShareBehind { party } if wanted.any() => {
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
        room_joins: true,
        streams: true,
        do_not_disturb: false,
    };

    fn behind() -> Happening {
        Happening::ShareBehind {
            party: "Night shift".to_owned(),
        }
    }

    #[test]
    fn a_share_that_falls_behind_is_told_outside_of_the_window() {
        let shown = notification(&behind(), ALL, false).expect("a notification");
        assert_eq!(shown.title, "Night shift");
        assert_eq!(shown.body, msg::notify_share_behind());
        // The window has its own notice.
        assert_eq!(notification(&behind(), ALL, true), None);
    }

    #[test]
    fn a_user_who_wants_no_notifications_gets_none_of_their_share() {
        let quiet = NotifyFor {
            do_not_disturb: true,
            ..ALL
        };
        assert_eq!(notification(&behind(), quiet, false), None);
        assert_eq!(notification(&behind(), NotifyFor::default(), false), None);
        // Any switch that is on is a user who wants to be told.
        for wanted in [
            NotifyFor {
                mentions: true,
                ..NotifyFor::default()
            },
            NotifyFor {
                room_joins: true,
                ..NotifyFor::default()
            },
            NotifyFor {
                streams: true,
                ..NotifyFor::default()
            },
        ] {
            assert!(
                notification(&behind(), wanted, false).is_some(),
                "{wanted:?}"
            );
        }
    }
}
