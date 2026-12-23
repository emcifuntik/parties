//! Which streams the user watches, and where an incoming frame goes: pure
//! logic, without a pipeline or a connection.
//!
//! - [`WatchSet`]: the subscriptions of a session, with their bound.
//! - [`Carried`]: what the server is asked to send of a watched stream.
//!   Watching is the user's choice; whether the pictures are wanted is the
//!   caller's, which knows whether anything of the stream is on show. A
//!   stream whose pictures are off is still heard, so the server goes on
//!   sending its sound; one that has no sound to play then costs nothing.
//! - [`RouteTable`]: what the receive side looks a frame's track up in.
//!   A frame belongs to a stream the user watches, to a stream of the
//!   room the user does not watch (a frame that was on its way when the
//!   subscription ended, or a server that forwards what nobody asked
//!   for), or to no stream the session knows.

use std::collections::{BTreeMap, BTreeSet};

/// Where a subscription stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Watching {
    /// `Subscribe` is under way. Frames are taken already: the server
    /// forwards from the moment it carried the request out, and its answer
    /// may come after the first frame.
    Subscribing,
    /// The server confirmed the subscription.
    Confirmed,
}

/// What the server is asked to send of a watched stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Carried {
    /// Nothing: the stream is watched and not subscribed to. Its pictures
    /// are off and it has no sound to play.
    Nothing,
    /// The sound only (`Subscribe::audio_only`): no frame is sent.
    Sound,
    /// The frames, and the sound with them.
    Pictures,
}

/// What a watched stream is asked of the server for: its frames while the
/// pictures are wanted; else its sound, while it has one and the user has
/// not muted it; else nothing.
pub(crate) const fn carried(pictures: bool, has_sound: bool, sound_muted: bool) -> Carried {
    if pictures {
        Carried::Pictures
    } else if has_sound && !sound_muted {
        Carried::Sound
    } else {
        Carried::Nothing
    }
}

/// Why a stream cannot be watched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WatchRefusal {
    /// As many streams are watched as the set holds.
    Full,
}

/// What adding a stream to the set did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Added {
    /// The stream is new in the set: subscribe to it.
    New,
    /// The stream was in the set already.
    Already(Watching),
}

/// The streams a session watches, at most `limit` of them.
#[derive(Clone, Debug)]
pub(crate) struct WatchSet {
    limit: usize,
    watched: BTreeMap<u32, Watching>,
}

impl WatchSet {
    pub(crate) const fn new(limit: usize) -> Self {
        Self {
            limit,
            watched: BTreeMap::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.watched.len()
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.watched.is_empty()
    }

    pub(crate) fn get(&self, track: u32) -> Option<Watching> {
        self.watched.get(&track).copied()
    }

    /// The watched streams, by track.
    pub(crate) fn tracks(&self) -> impl Iterator<Item = u32> + '_ {
        self.watched.keys().copied()
    }

    /// Adds a stream.
    ///
    /// # Errors
    ///
    /// [`WatchRefusal::Full`] when the set holds as many as it may; the
    /// set is unchanged.
    pub(crate) fn add(&mut self, track: u32) -> Result<Added, WatchRefusal> {
        if let Some(watching) = self.watched.get(&track) {
            return Ok(Added::Already(*watching));
        }
        if self.watched.len() >= self.limit {
            return Err(WatchRefusal::Full);
        }
        self.watched.insert(track, Watching::Subscribing);
        Ok(Added::New)
    }

    /// The server confirmed a subscription. Returns whether that changed
    /// anything: a stream that left the set meanwhile stays out.
    pub(crate) fn confirm(&mut self, track: u32) -> bool {
        match self.watched.get_mut(&track) {
            Some(watching @ Watching::Subscribing) => {
                *watching = Watching::Confirmed;
                true
            }
            Some(Watching::Confirmed) | None => false,
        }
    }

    /// Takes a stream out. Returns whether it was in.
    pub(crate) fn remove(&mut self, track: u32) -> bool {
        self.watched.remove(&track).is_some()
    }

    /// Takes out every stream `exists` does not hold for, and returns
    /// them: streams that ended.
    pub(crate) fn retain(&mut self, mut exists: impl FnMut(u32) -> bool) -> Vec<u32> {
        let gone: Vec<u32> = self
            .watched
            .keys()
            .copied()
            .filter(|track| !exists(*track))
            .collect();
        for track in &gone {
            self.watched.remove(track);
        }
        gone
    }

    /// Takes every stream out, and returns them.
    pub(crate) fn clear(&mut self) -> Vec<u32> {
        let gone = self.watched.keys().copied().collect();
        self.watched.clear();
        gone
    }
}

/// Where the frame of a track goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Routed<T> {
    /// To the receive pipeline of a watched stream.
    Deliver(T),
    /// Nowhere: a stream of the room the user does not watch.
    Unsubscribed,
    /// Nowhere: no stream of the user's room has this track.
    Unknown,
}

/// The lookup of the receive side: the pipelines of the watched streams
/// by track, and the tracks of the other streams of the room.
#[derive(Clone, Debug)]
pub(crate) struct RouteTable<T> {
    watched: BTreeMap<u32, T>,
    known: BTreeSet<u32>,
}

impl<T> Default for RouteTable<T> {
    fn default() -> Self {
        Self {
            watched: BTreeMap::new(),
            known: BTreeSet::new(),
        }
    }
}

impl<T: Clone> RouteTable<T> {
    /// Where a frame of `track` goes.
    pub(crate) fn route(&self, track: u32) -> Routed<T> {
        match self.watched.get(&track) {
            Some(target) => Routed::Deliver(target.clone()),
            None if self.known.contains(&track) => Routed::Unsubscribed,
            None => Routed::Unknown,
        }
    }

    /// Frames of `track` go to `target` from now on.
    pub(crate) fn watch(&mut self, track: u32, target: T) {
        self.watched.insert(track, target);
    }

    /// Frames of `track` go nowhere from now on.
    pub(crate) fn unwatch(&mut self, track: u32) -> Option<T> {
        self.watched.remove(&track)
    }

    /// Replaces the video tracks of the room.
    pub(crate) fn set_known(&mut self, tracks: impl IntoIterator<Item = u32>) {
        self.known = tracks.into_iter().collect();
    }

    /// Forgets everything: the room or the connection is gone.
    pub(crate) fn clear(&mut self) {
        self.watched.clear();
        self.known.clear();
    }

    /// The targets of the watched streams.
    #[cfg(test)]
    pub(crate) fn targets(&self) -> impl Iterator<Item = (u32, &T)> {
        self.watched.iter().map(|(track, target)| (*track, target))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_set_holds_as_many_streams_as_its_bound() {
        let mut set = WatchSet::new(3);
        assert!(set.is_empty());
        for track in [5, 6, 7] {
            assert_eq!(set.add(track), Ok(Added::New));
        }
        assert_eq!(set.len(), 3);
        // One more is refused and changes nothing; one that is in is not
        // one more.
        assert_eq!(set.add(8), Err(WatchRefusal::Full));
        assert_eq!(set.get(8), None);
        assert_eq!(set.add(6), Ok(Added::Already(Watching::Subscribing)));
        assert_eq!(set.len(), 3);
        // Room comes back when a stream goes.
        assert!(set.remove(5));
        assert!(!set.remove(5));
        assert_eq!(set.add(8), Ok(Added::New));
        assert_eq!(set.tracks().collect::<Vec<_>>(), [6, 7, 8]);
    }

    #[test]
    fn a_subscription_is_confirmed_once_and_only_while_it_is_wanted() {
        let mut set = WatchSet::new(4);
        set.add(5).expect("room");
        assert!(set.confirm(5));
        assert_eq!(set.get(5), Some(Watching::Confirmed));
        assert!(!set.confirm(5), "confirmed already");
        assert_eq!(set.add(5), Ok(Added::Already(Watching::Confirmed)));
        // The answer to a subscription the user took back changes nothing.
        set.add(6).expect("room");
        set.remove(6);
        assert!(!set.confirm(6));
        assert_eq!(set.get(6), None);
    }

    #[test]
    fn a_watched_stream_is_asked_for_what_can_be_seen_or_heard_of_it() {
        // Pictures on: the frames, whatever the sound.
        for (has_sound, muted) in [(false, false), (true, false), (true, true)] {
            assert_eq!(carried(true, has_sound, muted), Carried::Pictures);
        }
        // Pictures off: the sound goes on while there is some to play.
        assert_eq!(carried(false, true, false), Carried::Sound);
        // And a stream nothing is seen or heard of costs nothing.
        assert_eq!(carried(false, false, false), Carried::Nothing);
        assert_eq!(carried(false, true, true), Carried::Nothing);
        assert_eq!(carried(false, false, true), Carried::Nothing);
    }

    #[test]
    fn streams_that_ended_leave_the_set() {
        let mut set = WatchSet::new(8);
        for track in 1..=5 {
            set.add(track).expect("room");
        }
        let gone = set.retain(|track| track % 2 == 1);
        assert_eq!(gone, [2, 4]);
        assert_eq!(set.tracks().collect::<Vec<_>>(), [1, 3, 5]);
        assert!(set.retain(|_| true).is_empty());
        assert_eq!(set.clear(), [1, 3, 5]);
        assert!(set.is_empty());
        assert!(set.clear().is_empty());
    }

    #[test]
    fn a_frame_goes_to_its_pipeline_or_nowhere() {
        let mut routes: RouteTable<&'static str> = RouteTable::default();
        assert_eq!(routes.route(5), Routed::Unknown);
        routes.set_known([5, 6]);
        assert_eq!(routes.route(5), Routed::Unsubscribed);
        routes.watch(5, "five");
        assert_eq!(routes.route(5), Routed::Deliver("five"));
        assert_eq!(routes.route(6), Routed::Unsubscribed);
        assert_eq!(routes.route(7), Routed::Unknown);
        assert_eq!(routes.targets().collect::<Vec<_>>(), [(5, &"five")]);

        // The subscription ends: what is still on its way is a frame of
        // the room, not of a stranger.
        assert_eq!(routes.unwatch(5), Some("five"));
        assert_eq!(routes.unwatch(5), None);
        assert_eq!(routes.route(5), Routed::Unsubscribed);

        // The stream ends: its track is nobody's.
        routes.set_known([6]);
        assert_eq!(routes.route(5), Routed::Unknown);

        // A watched stream is found whether or not the room lists it yet:
        // the first frame may overtake the event that announces the track.
        routes.watch(9, "nine");
        assert_eq!(routes.route(9), Routed::Deliver("nine"));
        routes.clear();
        assert_eq!(routes.route(9), Routed::Unknown);
        assert_eq!(routes.route(6), Routed::Unknown);
    }
}
