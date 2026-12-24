//! Whose voice the audio thread carries: the route of the session that has
//! the microphone.
//!
//! Sessions run beside each other, and the microphone goes from one to
//! another and back in between two rounds of either. So a session does not
//! remember what it told: it says its route in every round, and whether that
//! is news, and whether the session may still say it, is decided here, in
//! one place and under one lock. Otherwise a session that wrote late would
//! take the route from the one the user is on now, and one that got the
//! microphone back before it noticed the loss would think that all was told:
//! the user would be in a room, unmuted, and heard by nobody.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::{AudioService, lock};
use crate::audio::UserAudio;
use crate::engine::SessionId;

/// The voice of the session that has the microphone, as the audio thread
/// needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Route {
    /// The session.
    pub session: SessionId,
    /// The track the server gave the microphone.
    pub track: Option<u32>,
    /// The session may send: everything of the gating table but the input
    /// gate, which the service knows itself.
    pub send: bool,
    /// The session plays what it receives.
    pub play: bool,
    /// The voice tracks of the room with the member each belongs to. At
    /// most [`MAX_ROUTED_TRACKS`](crate::limits::MAX_ROUTED_TRACKS).
    pub tracks: Arc<BTreeMap<u32, u64>>,
    /// The tracks of the sound of the streams the session watches, with
    /// the member who shares each. At most
    /// [`MAX_WATCHED_STREAMS`](crate::limits::MAX_WATCHED_STREAMS).
    pub streams: Arc<BTreeMap<u32, u64>>,
    /// The tracks of the music the members of the room share, with the
    /// member each belongs to. Among the routed tracks: at most
    /// [`MAX_ROUTED_TRACKS`](crate::limits::MAX_ROUTED_TRACKS).
    pub music: Arc<BTreeMap<u32, u64>>,
}

impl Route {
    /// The volumes the user set for the members `tracks` belong to; a track
    /// that is not named has the default.
    pub(in crate::audio) fn volumes(
        &self,
        tracks: &BTreeMap<u32, u64>,
        set: &BTreeMap<(SessionId, u64), UserAudio>,
    ) -> impl Iterator<Item = (u32, f32)> {
        tracks.iter().filter_map(|(&track, &user)| {
            let audio = set.get(&(self.session, user))?;
            Some((track, audio.volume))
        })
    }
}

impl AudioService {
    /// The session that has the microphone says where its voice stands.
    /// `has_microphone` is asked where no other session can say it.
    pub(crate) fn set_route(&self, route: Route, has_microphone: impl FnOnce() -> bool) {
        if lock(&self.inner.wanted).route.as_ref() == Some(&route) {
            return;
        }
        self.change(
            |wanted| {
                if has_microphone() {
                    wanted.route = Some(route);
                }
            },
            |_, _| {},
        );
    }

    /// A session has no voice to route any more. Nothing changes when the
    /// route is another session's by now.
    pub(crate) fn clear_route(&self, session: SessionId) {
        let is_routed =
            |route: &Option<Route>| route.as_ref().is_some_and(|route| route.session == session);
        if !is_routed(&lock(&self.inner.wanted).route) {
            return;
        }
        self.change(
            |wanted| {
                if is_routed(&wanted.route) {
                    wanted.route = None;
                }
            },
            |_, _| {},
        );
    }
}

#[cfg(test)]
mod tests {
    use parties_store::settings::VoiceSettings;

    use super::*;
    use crate::audio::AudioHost;

    const NIGHT: SessionId = SessionId(1);
    const DAY: SessionId = SessionId(2);

    fn route(session: SessionId) -> Route {
        Route {
            session,
            track: Some(7),
            send: true,
            play: true,
            tracks: Arc::default(),
            streams: Arc::default(),
            music: Arc::default(),
        }
    }

    /// The session whose voice is carried.
    fn routed(audio: &AudioService) -> Option<SessionId> {
        let wanted = lock(&audio.inner.wanted);
        wanted.route.as_ref().map(|route| route.session)
    }

    /// The one that lost the microphone says its route late, and then that it
    /// has none: the route of the one that has it now stays.
    #[test]
    fn a_session_that_lost_the_microphone_does_not_take_the_route() {
        let audio = AudioService::new(&VoiceSettings::default(), Box::new(AudioHost::silent));
        audio.shutdown();
        audio.set_route(route(NIGHT), || true);
        audio.set_route(route(DAY), || true);
        audio.set_route(route(NIGHT), || false);
        audio.clear_route(NIGHT);
        assert_eq!(routed(&audio), Some(DAY));
        assert!(audio.may_send());
        audio.clear_route(DAY);
        assert_eq!(routed(&audio), None);
        assert!(!audio.may_send());
    }
}
