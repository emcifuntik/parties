//! The notifications of a party as iOS is asked for them: which one takes the
//! place of which, how loud each is, and what stands on a locked screen that
//! hides what is private.
//!
//! What is worth one, and what it says, is the same on every phone
//! ([`parties_phone::notices`]).

use parties_phone::notices::{Channel, Kind, Notice};

/// How much iOS makes of a notification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// It is in the list, and the screen stays dark.
    Passive,
    /// It lights the screen up.
    Active,
}

/// One notification, as iOS is asked to show it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// The next one with the same identifier takes its place.
    pub identifier: String,
    /// Those of one thread lie together.
    pub thread: String,
    /// The identifier of its [`Category`].
    pub category: &'static str,
    pub title: String,
    pub body: String,
    pub level: Level,
    /// The sound of the system.
    pub has_sound: bool,
}

impl Request {
    /// The one for `notice`: one for each party and kind, and a thread for each
    /// party.
    #[must_use]
    pub fn of(notice: &Notice) -> Self {
        let thread = format!("party-{}", notice.session);
        let category = category_of(notice.kind);
        let (level, has_sound) = match notice.channel {
            Channel::Mentions => (Level::Active, true),
            Channel::Room => (Level::Passive, false),
        };
        Self {
            identifier: format!("{thread}-{category}"),
            thread,
            category,
            title: notice.title.clone(),
            // By its reference iOS reads "%%" in a body as "%", and takes out
            // whatever else looks like a place for an argument. Names of
            // members and rooms may have any. It says nothing like that of a
            // title.
            body: notice.text.replace('%', "%%"),
            level,
            has_sound,
        }
    }
}

/// What the notifications of one kind have in common.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Category {
    pub identifier: &'static str,
    /// What stands in place of the text while iOS hides it. iOS puts a number
    /// in place of "%u" in it.
    pub placeholder: &'static str,
}

/// All of them, in the language that is in use now. iOS wants to be told of all
/// at once.
#[must_use]
pub fn categories() -> [Category; 3] {
    [Kind::Mention, Kind::Joined, Kind::Stream].map(|kind| Category {
        identifier: category_of(kind),
        placeholder: kind.hidden(),
    })
}

const fn category_of(kind: Kind) -> &'static str {
    match kind {
        Kind::Mention => "mention",
        Kind::Joined => "joined",
        Kind::Stream => "stream",
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    const KINDS: [(Kind, Channel); 3] = [
        (Kind::Mention, Channel::Mentions),
        (Kind::Joined, Channel::Room),
        (Kind::Stream, Channel::Room),
    ];

    fn notice(session: u32, (kind, channel): (Kind, Channel)) -> Notice {
        Notice {
            session,
            kind,
            channel,
            channel_name: "",
            title: "Night Shift".to_owned(),
            text: "Juno joined Lobby".to_owned(),
            hidden: kind.hidden(),
        }
    }

    #[test]
    fn each_party_has_one_of_each_kind_and_a_thread() {
        let mut identifiers = HashSet::new();
        for session in [1, 11] {
            for kind in KINDS {
                let request = Request::of(&notice(session, kind));
                assert_eq!(request.thread, format!("party-{session}"));
                let mut next = notice(session, kind);
                next.text = "Mila joined Lobby".to_owned();
                assert_eq!(Request::of(&next).identifier, request.identifier);
                assert!(
                    identifiers.insert(request.identifier),
                    "{session} {kind:?} takes the place of another"
                );
            }
        }
    }

    #[test]
    fn a_mention_makes_a_sound_and_the_room_leaves_the_screen_dark() {
        let of = |kind| {
            let request = Request::of(&notice(1, kind));
            (request.level, request.has_sound)
        };
        let [mention, joined, stream] = KINDS.map(of);
        assert_eq!(mention, (Level::Active, true));
        assert_eq!([joined, stream], [(Level::Passive, false); 2]);
    }

    /// A notification whose category iOS does not know would say "Notification"
    /// there.
    #[test]
    fn a_locked_screen_says_what_the_kind_says_and_no_name() {
        let categories = categories();
        for kind in KINDS {
            let notice = notice(1, kind);
            let category = Request::of(&notice).category;
            let mut its = categories.iter().filter(|it| it.identifier == category);
            let placeholder = its.next().expect("iOS is told of it").placeholder;
            assert_eq!(placeholder, notice.hidden);
            assert!(!placeholder.is_empty() && !placeholder.contains('%'));
            assert_eq!(its.next(), None, "one name for two kinds");
        }
    }

    #[test]
    fn a_name_is_shown_as_it_is_whatever_ios_reads_in_a_text() {
        let mut notice = notice(1, KINDS[1]);
        notice.title = "100% Night Shift".to_owned();
        notice.text = "50%@ joined %u%%".to_owned();
        let request = Request::of(&notice);
        assert_eq!(request.title, notice.title);
        assert_eq!(request.body, "50%%@ joined %%u%%%%");
    }
}
