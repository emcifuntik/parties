//! What happens in a party while the user is not at the window: a mention,
//! somebody who joins the room, a stream that begins.
//!
//! What is worth a notification, and when, is decided for every client in
//! [`parties_shell::facts`]. Here is what a phone adds: one notification for
//! each party and each kind, which the next takes the place of; two channels,
//! which the user of an Android phone turns on and off in its settings; what a
//! locked screen says; and that all of them go when the user is back.

use std::ops::ControlFlow;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use parties_core::StateReader;
use parties_shell::facts::{self, Happening, NotifyFor};
use parties_ui::ShellModel;
use tokio::sync::watch;

use crate::l10n::msg;
use crate::orders::Attention;

/// What a notification is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Somebody mentioned the user.
    Mention,
    /// Somebody came into the user's voice room.
    Joined,
    /// Somebody in it shares a screen or a camera.
    Stream,
}

/// The channel a notification belongs to: how loud it is, and what the
/// settings of the system call it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    /// Makes a sound, as the system does it.
    Mentions,
    /// Makes none.
    Room,
}

impl Kind {
    const fn channel(self) -> Channel {
        match self {
            Self::Mention => Channel::Mentions,
            Self::Joined | Self::Stream => Channel::Room,
        }
    }

    /// What a locked screen shows in place of the names.
    #[must_use]
    pub fn hidden(self) -> &'static str {
        match self {
            Self::Mention => msg::notice_hidden_mention(),
            Self::Joined => msg::notice_hidden_joined(),
            Self::Stream => msg::notice_hidden_stream(),
        }
    }
}

impl Channel {
    fn name(self) -> &'static str {
        match self {
            Self::Mentions => msg::notice_channel_mentions(),
            Self::Room => msg::notice_channel_room(),
        }
    }
}

/// A notification as the phone shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    /// The session with the party, by the engine's id.
    pub session: u32,
    pub kind: Kind,
    pub channel: Channel,
    pub channel_name: &'static str,
    /// The party, and what happened. Names of a server, already shortened.
    pub title: String,
    pub text: String,
    /// What stands there on a locked screen that hides what is private.
    pub hidden: &'static str,
}

impl Notice {
    /// The one for `happening`, if the settings want one and nobody is at the
    /// window.
    #[must_use]
    pub fn of(happening: &Happening, wanted: NotifyFor, attended: bool) -> Option<Self> {
        let (session, kind) = match happening {
            Happening::Mentioned { session, .. } => (*session, Kind::Mention),
            Happening::OthersJoined { session, .. } => (*session, Kind::Joined),
            Happening::StreamsStarted { session, .. } => (*session, Kind::Stream),
            _ => return None,
        };
        let said = facts::notification(happening, wanted, attended)?;
        let channel = kind.channel();
        Some(Self {
            session,
            kind,
            channel,
            channel_name: channel.name(),
            title: said.title,
            text: said.body,
            hidden: kind.hidden(),
        })
    }
}

/// The notifications of the phone.
pub trait NoticeDisplay: Send + Sync {
    /// Shows `notice`, in place of the last one of its party and kind.
    fn show(&self, notice: &Notice);

    /// Takes all of them away.
    fn clear(&self);
}

/// The display, and whether the user is at the window. Both under one lock:
/// what is shown for a user who comes back at that moment is taken away again.
struct Board {
    display: Arc<dyn NoticeDisplay>,
    attended: Mutex<bool>,
}

impl Board {
    fn attended(&self) -> MutexGuard<'_, bool> {
        self.attended.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn happened(&self, happening: &Happening, wanted: NotifyFor) {
        let attended = self.attended();
        if let Some(notice) = Notice::of(happening, wanted, *attended) {
            self.display.show(&notice);
        }
    }

    fn attend(&self, now: bool) {
        let mut attended = self.attended();
        if now && !*attended {
            self.display.clear();
        }
        *attended = now;
    }
}

/// The task: it runs until it is aborted.
pub async fn follow(
    state: StateReader,
    model: ShellModel,
    mut said: watch::Receiver<Attention>,
    display: Arc<dyn NoticeDisplay>,
) {
    // Those of a process the system ended are still there.
    display.clear();
    let board = Board {
        display,
        attended: Mutex::new(said.borrow_and_update().attended),
    };
    // Which chat the user looks at matters only while they are at the window:
    // nothing is shown then, and a phone plays none of the interface sounds.
    let looked_at = || None;
    let shows = parties_shell::follow(state, looked_at, |happenings| {
        if !happenings.is_empty() {
            let wanted = NotifyFor::from(&model.app());
            for happening in happenings {
                board.happened(happening, wanted);
            }
        }
        ControlFlow::Continue(())
    });
    let leaves = async {
        while said.changed().await.is_ok() {
            let attended = said.borrow_and_update().attended;
            board.attend(attended);
        }
    };
    tokio::join!(shows, leaves);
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

    fn mentioned(session: u32) -> Happening {
        Happening::Mentioned {
            session,
            party: "Night Shift".to_owned(),
            channels: vec!["general".to_owned()],
        }
    }

    fn joined() -> Happening {
        Happening::OthersJoined {
            session: 1,
            party: "Night Shift".to_owned(),
            room: "Lobby".to_owned(),
            names: vec!["Juno".to_owned()],
        }
    }

    fn stream() -> Happening {
        Happening::StreamsStarted {
            session: 1,
            party: "Night Shift".to_owned(),
            room: "Lobby".to_owned(),
            names: vec!["Juno".to_owned()],
        }
    }

    #[derive(Default)]
    struct Phone(Mutex<Vec<Option<(u32, Kind)>>>);

    impl NoticeDisplay for Phone {
        fn show(&self, notice: &Notice) {
            let shown = Some((notice.session, notice.kind));
            self.0.lock().expect("one thread").push(shown);
        }

        fn clear(&self) {
            self.0.lock().expect("one thread").push(None);
        }
    }

    #[test]
    fn a_mention_is_loud_and_the_room_is_quiet() {
        let of = |happening| Notice::of(&happening, ALL, false).expect("it is shown");
        let mention = of(mentioned(1));
        assert_eq!(mention.channel, Channel::Mentions);
        assert_eq!(mention.title, "Night Shift");
        assert_eq!(
            [of(joined()), of(stream())].map(|it| it.channel),
            [Channel::Room; 2]
        );
    }

    #[test]
    fn a_locked_screen_names_nobody() {
        for happening in [mentioned(1), joined(), stream()] {
            let notice = Notice::of(&happening, ALL, false).expect("it is shown");
            assert!(!notice.hidden.is_empty());
            for name in ["Night Shift", "general", "Lobby", "Juno"] {
                assert!(!notice.hidden.contains(name), "{}", notice.hidden);
                assert!(!notice.channel_name.contains(name));
            }
        }
    }

    #[test]
    fn the_settings_and_a_user_at_the_window_keep_them_away() {
        let quiet = NotifyFor {
            do_not_disturb: true,
            ..ALL
        };
        for happening in [mentioned(1), joined(), stream()] {
            assert_eq!(Notice::of(&happening, ALL, true), None);
            assert_eq!(Notice::of(&happening, quiet, false), None);
            assert_eq!(Notice::of(&happening, NotifyFor::default(), false), None);
        }
        assert_eq!(Notice::of(&Happening::JoinedRoom, ALL, false), None);
    }

    #[test]
    fn they_go_when_the_user_is_back_and_come_only_while_they_are_away() {
        let phone = Arc::new(Phone::default());
        let board = Board {
            display: Arc::clone(&phone) as Arc<dyn NoticeDisplay>,
            attended: Mutex::new(true),
        };
        board.happened(&mentioned(1), ALL);
        board.attend(false);
        board.happened(&mentioned(1), ALL);
        board.happened(&mentioned(2), ALL);
        board.happened(&joined(), ALL);
        // Said again, as with every change of what is on the screen.
        board.attend(false);
        board.attend(true);
        board.attend(true);
        board.happened(&joined(), ALL);
        assert_eq!(
            *phone.0.lock().expect("one thread"),
            [
                Some((1, Kind::Mention)),
                Some((2, Kind::Mention)),
                Some((1, Kind::Joined)),
                None
            ]
        );
    }
}
