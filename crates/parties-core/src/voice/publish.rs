//! The microphone's track: whether the session asks the server for one, and
//! what an answer means.
//!
//! A member of a room without a track is in it, looks unmuted and is heard
//! by nobody. So a refusal is only final where the server says that the
//! member may not speak; after any other one the track is asked for again,
//! with a growing pause, for as long as the session is in the room, and a
//! track that is missing for longer than [`UNHEARD_AFTER`] is said to the
//! user ([`MicrophoneTrack::unheard`]).
//!
//! A session that moves asks again in the new room while the answer for the
//! last one may still be on its way. Each request has a number, and the
//! answer to one that was given up counts only when the track it brings is
//! in the room the session is in now.
//!
//! Time is an argument.

use core::time::Duration;

use parties_proto::v2::{Track, TrackKind};

use crate::error::RequestError;
use crate::limits::{PUBLISH_RETRY_MAX, PUBLISH_RETRY_MIN, UNHEARD_AFTER};
use crate::state::Table;

/// Where the session is, as the mirror has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    /// The voice room; `None` outside of one and without a connection.
    pub channel: Option<u64>,
    /// The session, as the publisher of its tracks.
    pub session: u64,
    /// Whether the member may speak in the room, as far as the mirror
    /// knows.
    pub may_speak: bool,
}

/// Where the request for the track stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Asking {
    /// Not asked since the session came into the room, or to be asked for
    /// again at once.
    #[default]
    Due,
    /// Asked; the answer is on its way.
    Pending,
    /// It failed: asked for again then.
    Later(Duration),
    /// The member may not speak. Asked for again once `may_speak` turned
    /// from false to true, or in the next room.
    Denied { could: bool },
}

/// The microphone's track in the room the session is in.
#[derive(Debug, Default)]
pub(crate) struct MicrophoneTrack {
    /// The room the rest is about.
    channel: Option<u64>,
    /// The track the server gave.
    given: Option<u32>,
    /// Whether the mirror has listed it: one that is listed and then is
    /// not was unpublished by the server.
    listed: bool,
    asking: Asking,
    /// The number of the last request.
    attempt: u64,
    /// How many requests failed in a row.
    failures: u32,
    /// Since when the session is in a room without a track it should have.
    missing_since: Option<Duration>,
}

impl MicrophoneTrack {
    /// The track, once the server gave one.
    pub(crate) const fn id(&self) -> Option<u32> {
        self.given
    }

    /// Follows the mirror.
    pub(crate) fn follow(&mut self, now: Duration, place: Place, tracks: &Table<u32, Track>) {
        let here = |track: &Track| {
            Some(track.channel_id) == place.channel && track.session_id == place.session
        };
        // The track belongs to the room it was published in. After a move
        // it stays only when the server moved it along.
        let moved = self.channel != place.channel;
        let moved_along = self
            .given
            .and_then(|track| tracks.get(track))
            .is_some_and(|track| here(track));
        self.channel = place.channel;
        if place.channel.is_none() || (moved && !moved_along) {
            self.forget();
        } else if let Some(track) = self.given {
            if tracks.contains(track) {
                self.listed = true;
            } else if self.listed {
                // The server ended it: a new one is asked for.
                self.forget();
            }
        }
        match &mut self.asking {
            Asking::Denied { could } => {
                if place.may_speak && !*could {
                    self.asking = Asking::Due;
                } else {
                    *could = place.may_speak;
                }
            }
            Asking::Later(_) if self.given.is_none() => {
                // A request whose answer did not come was carried out all
                // the same: the session has its one voice track already.
                let voice = |track: &Track| track.kind == TrackKind::Voice as i32 && here(track);
                let own = tracks.iter().find(|(_, track)| voice(track));
                if let Some((id, _)) = own {
                    self.given = Some(id);
                    self.listed = true;
                    self.asking = Asking::Due;
                }
            }
            _ => {}
        }
        let missing = place.channel.is_some()
            && self.given.is_none()
            && !matches!(self.asking, Asking::Denied { .. });
        // Counted across a move: who hops from room to room is heard in
        // none of them meanwhile.
        self.missing_since = missing.then(|| self.missing_since.unwrap_or(now));
    }

    /// Nothing is known of a track in the room the session is in now.
    fn forget(&mut self) {
        self.given = None;
        self.listed = false;
        self.asking = Asking::Due;
        self.failures = 0;
    }

    /// The connection is gone, and the track with it.
    pub(crate) fn disconnected(&mut self) {
        self.forget();
        self.channel = None;
        self.missing_since = None;
    }

    /// Whether the track is to be asked for now.
    pub(crate) fn wanted(&self, now: Duration) -> bool {
        let due = match self.asking {
            Asking::Due => true,
            Asking::Later(at) => now >= at,
            Asking::Pending | Asking::Denied { .. } => false,
        };
        self.channel.is_some() && self.given.is_none() && due
    }

    /// The track is asked for: the number of the request.
    pub(crate) const fn asked(&mut self) -> u64 {
        self.asking = Asking::Pending;
        self.attempt += 1;
        self.attempt
    }

    /// Whether the answer to this request is still waited for.
    pub(crate) fn awaits(&self, attempt: u64) -> bool {
        self.asking == Asking::Pending && self.attempt == attempt
    }

    /// The server answered request number `attempt`, or it failed. Returns
    /// whether the session has a new track.
    pub(crate) fn answered(
        &mut self,
        attempt: u64,
        result: Result<&Track, &RequestError>,
        may_speak: bool,
        now: Duration,
    ) -> bool {
        let current = self.awaits(attempt);
        match result {
            Ok(track) if current || (self.given.is_none() && self.is_here(track)) => {
                self.given = Some(track.id);
                self.listed = false;
                self.asking = Asking::Due;
                self.failures = 0;
                self.missing_since = None;
                return true;
            }
            _ if !current => {}
            Err(RequestError::PermissionDenied { .. }) => {
                self.asking = Asking::Denied { could: may_speak };
                self.missing_since = None;
            }
            // Never sent, or sent too soon: the pause was made already,
            // where the rate of the requests is kept.
            Err(RequestError::RateLimited { .. }) => self.asking = Asking::Due,
            Ok(_) | Err(_) => {
                let pause = PUBLISH_RETRY_MIN
                    .saturating_mul(1 << self.failures.min(8))
                    .min(PUBLISH_RETRY_MAX);
                self.failures += 1;
                self.asking = Asking::Later(now.saturating_add(pause));
            }
        }
        false
    }

    fn is_here(&self, track: &Track) -> bool {
        self.channel
            .is_some_and(|channel| track.channel_id == channel)
    }

    /// Whether nobody hears the user and the reason is not that they may
    /// not speak: the track is missing for longer than a join takes.
    pub(crate) fn unheard(&self, now: Duration) -> bool {
        self.missing_since
            .is_some_and(|since| now.saturating_sub(since) >= UNHEARD_AFTER)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: u64 = 70;
    const LOBBY: u64 = 50;
    const STAGE: u64 = 51;

    const fn at(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    fn place(channel: u64) -> Place {
        Place {
            channel: Some(channel),
            session: ME,
            may_speak: true,
        }
    }

    fn track(id: u32, channel_id: u64) -> Track {
        Track {
            id,
            kind: TrackKind::Voice as i32,
            session_id: ME,
            channel_id,
            ..Track::default()
        }
    }

    fn mirror(tracks: &[Track]) -> Table<u32, Track> {
        tracks.iter().map(|track| (track.id, *track)).collect()
    }

    fn denied() -> RequestError {
        RequestError::PermissionDenied {
            missing: parties_perm::Permissions::SPEAK,
            rule: None,
            message: String::new(),
        }
    }

    fn conflict() -> RequestError {
        RequestError::Conflict {
            message: String::new(),
        }
    }

    /// A session that asked for its track in the lobby at time 0.
    fn asked() -> (MicrophoneTrack, u64) {
        let mut own = MicrophoneTrack::default();
        own.follow(at(0), place(LOBBY), &mirror(&[]));
        assert!(own.wanted(at(0)));
        let attempt = own.asked();
        assert!(!own.wanted(at(0)), "asked once");
        (own, attempt)
    }

    #[test]
    fn a_failure_is_asked_again_with_a_growing_pause_while_in_the_room() {
        let (mut own, mut attempt) = asked();
        let mut now = at(0);
        let mut pauses = Vec::new();
        for _ in 0..6 {
            assert!(!own.answered(attempt, Err(&RequestError::TimedOut), true, now));
            let failed = now;
            while !own.wanted(now) {
                now += at(100);
                own.follow(now, place(LOBBY), &mirror(&[]));
            }
            pauses.push(now - failed);
            attempt = own.asked();
        }
        assert_eq!(pauses[0], PUBLISH_RETRY_MIN);
        assert!(pauses.is_sorted() && pauses[5] == PUBLISH_RETRY_MAX);
        assert!(own.answered(attempt, Ok(&track(9, LOBBY)), true, now));
        assert_eq!(own.id(), Some(9));
        assert!(!own.wanted(now) && !own.unheard(now + at(60_000)));
    }

    #[test]
    fn a_member_who_may_not_speak_is_asked_for_again_once_they_may() {
        let (mut own, attempt) = asked();
        own.answered(attempt, Err(&denied()), false, at(10));
        let listener = Place {
            may_speak: false,
            ..place(LOBBY)
        };
        own.follow(at(90_000), listener, &mirror(&[]));
        assert!(!own.wanted(at(90_000)));
        assert!(!own.unheard(at(90_000)), "a listener knows");
        own.follow(at(90_050), place(LOBBY), &mirror(&[]));
        assert!(own.wanted(at(90_050)));

        // The mirror says they may, the server says no: not asked in
        // circles, and asked in the next room.
        let attempt = own.asked();
        own.answered(attempt, Err(&denied()), true, at(90_100));
        own.follow(at(99_000), place(LOBBY), &mirror(&[]));
        assert!(!own.wanted(at(99_000)));
        own.follow(at(99_100), place(STAGE), &mirror(&[]));
        assert!(own.wanted(at(99_100)));
    }

    #[test]
    fn an_answer_for_the_last_room_is_not_taken_for_this_one() {
        let (mut own, first) = asked();
        own.follow(at(100), place(STAGE), &mirror(&[]));
        let second = own.asked();
        // The refusal of the first request overtakes everything, and its
        // track is one of the room before.
        assert!(!own.answered(first, Err(&denied()), true, at(110)));
        assert!(!own.answered(first, Ok(&track(3, LOBBY)), true, at(115)));
        assert!(own.awaits(second) && own.id().is_none());
        assert!(own.answered(second, Ok(&track(4, STAGE)), true, at(120)));
        assert_eq!(own.id(), Some(4));
    }

    #[test]
    fn a_request_that_reached_the_server_after_a_move_gives_the_track() {
        // A moderator moved the member while the request was on its way:
        // the first makes the track in the new room, the second conflicts.
        let (mut own, first) = asked();
        own.follow(at(100), place(STAGE), &mirror(&[]));
        let second = own.asked();
        assert!(own.answered(first, Ok(&track(3, STAGE)), true, at(110)));
        assert!(!own.answered(second, Err(&conflict()), true, at(111)));
        own.follow(at(120), place(STAGE), &mirror(&[track(3, STAGE)]));
        assert_eq!(own.id(), Some(3));
        assert!(!own.wanted(at(60_000)));
    }

    #[test]
    fn a_track_whose_answer_was_lost_is_found_in_the_mirror() {
        let (mut own, attempt) = asked();
        own.answered(attempt, Err(&conflict()), true, at(10));
        own.follow(at(20), place(LOBBY), &mirror(&[track(3, STAGE)]));
        assert_eq!(own.id(), None, "a track of another room");
        own.follow(at(30), place(LOBBY), &mirror(&[track(5, LOBBY)]));
        assert_eq!(own.id(), Some(5));
        // The server ends it: a new one is asked for at once.
        own.follow(at(40), place(LOBBY), &mirror(&[]));
        assert!(own.id().is_none() && own.wanted(at(40)));
    }

    #[test]
    fn a_track_that_is_missing_is_said_after_two_seconds_across_moves() {
        let (mut own, _) = asked();
        own.follow(at(1_500), place(STAGE), &mirror(&[]));
        assert!(!own.unheard(at(1_999)));
        assert!(own.unheard(at(2_000)));
        let nowhere = Place {
            channel: None,
            ..place(LOBBY)
        };
        own.follow(at(2_100), nowhere, &mirror(&[]));
        assert!(!own.unheard(at(9_000)), "not in a room");
    }
}
