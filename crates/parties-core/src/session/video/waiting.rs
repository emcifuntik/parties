//! Which requests of the video still have something waiting for them. One
//! the server's rate held back is looked at again before it is sent
//! (`SessionTask::is_wanted`).

use super::{Sound, Watching};
use crate::session::task::SessionTask;
use crate::session::wire::Answer;
use crate::video::share::Phase;

impl SessionTask {
    /// Whether what a request of the video asks for is still wanted. Any
    /// other request is.
    pub(in crate::session) fn video_waits(&self, answer: &Answer) -> bool {
        match *answer {
            Answer::VideoPublish { kind, generation } => {
                let machine = &self.video.slots[kind.index()].machine;
                machine.generation() == generation && machine.phase() == Phase::Publishing
            }
            Answer::VideoAnnounce {
                kind,
                generation,
                format,
            } => {
                let slot = &self.video.slots[kind.index()];
                slot.machine.generation() == generation && slot.asked == format
            }
            Answer::VideoSound { kind, attempt } => matches!(
                self.video.slots[kind.index()].sound,
                Sound::Publishing { attempt: at, .. } if at == attempt
            ),
            Answer::Music { attempt } => self.video.music.waits(attempt),
            Answer::VideoSubscribe { track_id } => {
                self.video.watches.get(track_id) == Some(Watching::Subscribing)
            }
            _ => true,
        }
    }
}
