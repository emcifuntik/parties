//! What a mention is.
//!
//! A mention is read from the unread markers the engine keeps for every
//! channel, open or not: a channel whose count of unread mentions rose
//! since the facts before, with a message newer than those before, was
//! mentioned in. Only while the session stays signed in: the mentions a
//! sign-in finds waiting are on the channel list, and are not news.
//!
//! A count that rose without a newer message is an old mention that is
//! unread again: the server refused to take the channel as read, and the
//! engine put the marker back.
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

use super::SessionFacts;

/// The channels the user was mentioned in between two sets of facts of a
/// session that stayed signed in, by name.
pub(super) fn channels(old: &SessionFacts, new: &SessionFacts) -> Vec<String> {
    let rose = |channel: &u64, count: u32| {
        let before = old.mentions.get(channel);
        before.is_none_or(|(_, before)| count > *before)
    };
    let has_newer = |channel: &u64| new.newest.get(channel) > old.newest.get(channel);
    new.mentions
        .iter()
        .filter(|(channel, _)| new.looked_at != Some(**channel))
        .filter(|(channel, (_, count))| rose(channel, *count) && has_newer(channel))
        .map(|(_, (name, _))| name.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::{Facts, Happening, changes};
    use super::*;

    const GENERAL: u64 = 7;
    const CLIPS: u64 = 8;

    /// A session with these channels: the id of each, how many unread
    /// mentions it has and its newest message.
    fn session(channels: &[(u64, u32, u64)]) -> SessionFacts {
        let name = |id| if id == GENERAL { "general" } else { "clips" };
        let unread = channels.iter().filter(|(_, count, _)| *count > 0);
        SessionFacts {
            connected: true,
            party: "Night Shift".to_owned(),
            mentions: unread
                .map(|(id, count, _)| (*id, (name(*id).to_owned(), *count)))
                .collect(),
            newest: channels.iter().map(|(id, _, last)| (*id, *last)).collect(),
            ..SessionFacts::default()
        }
    }

    /// The same, with the user looking at the chat of `channel`.
    fn looking(channel: u64, channels: &[(u64, u32, u64)]) -> SessionFacts {
        SessionFacts {
            looked_at: Some(channel),
            ..session(channels)
        }
    }

    /// What happened between the two.
    fn between(before: &SessionFacts, after: &SessionFacts) -> Vec<Happening> {
        let one = |facts: &SessionFacts| Facts::from([(1, facts.clone())]);
        changes(&one(before), &one(after))
    }

    /// One mention, however many channels: it has one sound.
    fn said(channels: &[&str]) -> Vec<Happening> {
        vec![Happening::Mentioned {
            session: 1,
            party: "Night Shift".to_owned(),
            channels: channels.iter().map(|name| (*name).to_owned()).collect(),
        }]
    }

    #[test]
    fn a_count_of_mentions_that_rose_is_a_mention() {
        let none = session(&[(GENERAL, 0, 10)]);
        let once = session(&[(GENERAL, 1, 11)]);
        let twice = session(&[(GENERAL, 2, 12), (CLIPS, 1, 13)]);
        assert_eq!(between(&none, &once), said(&["general"]));
        // One more in a channel that had one, and the first message of
        // another.
        assert_eq!(between(&once, &twice), said(&["general", "clips"]));
        // Reading them, and nothing new, is nothing.
        assert_eq!(between(&twice, &once), []);
        assert_eq!(between(&once, &session(&[(GENERAL, 0, 11)])), []);
        assert_eq!(between(&once, &once), []);
        // Nor is a message that mentions nobody.
        assert_eq!(between(&once, &session(&[(GENERAL, 1, 12)])), []);
    }

    #[test]
    fn what_a_sign_in_finds_waiting_is_no_news() {
        let once = Facts::from([(1, session(&[(GENERAL, 1, 11)]))]);
        let found = changes(&Facts::new(), &once);
        assert_eq!(found, [Happening::Connected]);
        assert_eq!(changes(&once, &Facts::new()), [Happening::Disconnected]);
    }

    #[test]
    fn a_mention_that_is_unread_again_is_no_news() {
        // Two mentions, read; the server refuses, and the marker is back.
        let read = session(&[(GENERAL, 0, 22)]);
        let refused = session(&[(GENERAL, 2, 22)]);
        assert_eq!(between(&read, &refused), []);
        // The next one is.
        let next = session(&[(GENERAL, 3, 23)]);
        assert_eq!(between(&refused, &next), said(&["general"]));
    }

    #[test]
    fn a_mention_in_the_chat_the_user_looks_at_is_no_news() {
        let quiet = looking(GENERAL, &[(GENERAL, 0, 10), (CLIPS, 0, 9)]);
        // Said in the chat on show, and read a moment later.
        let seen = looking(GENERAL, &[(GENERAL, 1, 11), (CLIPS, 0, 9)]);
        assert_eq!(between(&quiet, &seen), []);
        assert_eq!(between(&seen, &quiet), []);
        // The same while the user is on another channel of the party.
        let elsewhere = looking(CLIPS, &[(GENERAL, 1, 11), (CLIPS, 0, 9)]);
        assert_eq!(between(&quiet, &elsewhere), said(&["general"]));
        // Both at once: the one they do not see is news.
        let both = looking(GENERAL, &[(GENERAL, 1, 11), (CLIPS, 1, 12)]);
        assert_eq!(between(&quiet, &both), said(&["clips"]));
        // What was said there is no news either once the user looks away.
        let away = session(&[(GENERAL, 1, 11), (CLIPS, 0, 9)]);
        assert_eq!(between(&seen, &away), []);
    }
}
