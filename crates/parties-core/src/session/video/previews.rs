//! The preview pictures of the streams of a room, for the members who do
//! not watch them (`docs/architecture/03-protocol-v2.md` section 6.6,
//! `docs/architecture/08-client-design.md` section 5.5).
//!
//! # What a share sends
//!
//! A share that is live sends a small PNG of what it captured: the first
//! at once, then one an interval ([`StillSchedule`]). Each is made in
//! three steps, none of which the capture or the encoder waits for:
//!
//! 1. The capture keeps its next picture
//!    ([`PreviewSlot::want_still`](crate::video::PreviewSlot)): a copy of
//!    a picture in memory, or one read-back of a picture on the GPU. The
//!    task looks for it at its tick.
//! 2. The picture is scaled into 640 by 360 and encoded on the blocking
//!    pool (`parties_video::still`), made smaller until it is within the
//!    384 KiB of the protocol.
//! 3. The PNG is sent on a picture upload stream that names the track,
//!    with the priority of a file: below every frame of the video and
//!    every control message. The server answers on the stream.
//!
//! A picture that could not be made or was not taken is counted
//! ([`VideoCounters::previews_unsent`](crate::VideoCounters::previews_unsent))
//! and not tried again; the next is due at its time. A step that ends
//! after its share did changes nothing: each names the track it was for.
//!
//! The picture stays in the row of the user's own stream too
//! ([`VideoStream::preview`](crate::VideoStream::preview)): what the others
//! see of the share on a tile, for a caller that draws one like theirs.
//!
//! Whether a share sends previews at all is decided in one place,
//! [`SessionTask::video_stills_begin`]: today every share does.
//!
//! # What a session fetches
//!
//! The server says which preview of a track is current
//! (`Track::preview_version`, `TrackPreviewChanged`), never the picture.
//! The session fetches the picture of a stream only while its caller
//! shows it ([`VideoControl::show_previews`](crate::VideoControl::show_previews)),
//! with a bulk request, and puts it into the stream's row. A fetch that
//! failed is tried again after [`STREAM_PREVIEW_RETRY`]. What is held is
//! in memory only and bounded ([`MAX_HELD_STREAM_PREVIEWS`]); it leaves
//! with its stream, with the connection, and when there is no room for it
//! and the caller does not show it.
//!
//! The answer is held to the rules of the protocol before it is kept
//! (`parties_proto::bulk::track_preview`): a PNG signature, a header whose
//! size is within the limits, the bytes the page announces. It is not
//! decoded here.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use parties_proto::bulk;
use parties_proto::v2::{self, Response, client_frame::Body, response::Payload};
use parties_video::still::{Still, StillBounds, still_png};
use tokio::task::JoinError;
use tokio::time::{Instant, timeout};

use super::{Counters, ShareKind, StillDone, bump, share_kind};
use crate::error::RequestError;
use crate::limits::{
    MAX_HELD_STREAM_PREVIEWS, MAX_SHOWN_STREAM_PREVIEWS, MAX_STREAM_PREVIEW_FETCHES,
    STREAM_PREVIEW_RETRY, STREAM_PREVIEW_SEND_TIMEOUT,
};
use crate::session::task::SessionTask;
use crate::session::wire::{Answer, Live};
use crate::transfer::TransferError;
use crate::transfer::worker::{self, StreamFailure};
use crate::video::StreamPreview;
use crate::video::preview_slot::StillTaken;
use crate::video::still::StillSent;

/// What a session holds of the preview pictures of the streams of others.
#[derive(Default)]
pub(super) struct Previews {
    /// The tracks whose previews the caller shows: at most
    /// [`MAX_SHOWN_STREAM_PREVIEWS`].
    shown: BTreeSet<u32>,
    /// The pictures held, by track: at most [`MAX_HELD_STREAM_PREVIEWS`].
    held: BTreeMap<u32, StreamPreview>,
    /// The picture made last of each share of the user, by track, whether
    /// or not it reached the server: at most one a [`ShareKind`]. None of
    /// them is fetched.
    own: BTreeMap<u32, StreamPreview>,
    /// The fetches under way, by track: at most
    /// [`MAX_STREAM_PREVIEW_FETCHES`].
    fetching: BTreeSet<u32>,
    /// The tracks whose fetch brought nothing, and when each is asked for
    /// again: only tracks the caller shows.
    again: BTreeMap<u32, Instant>,
}

impl Previews {
    /// The caller shows the previews of these streams now, and of no
    /// others.
    pub(super) fn show(&mut self, tracks: Vec<u32>) {
        self.shown = tracks.into_iter().take(MAX_SHOWN_STREAM_PREVIEWS).collect();
        let shown = &self.shown;
        self.again.retain(|track, _| shown.contains(track));
    }

    /// The preview held of a stream: of somebody else, or of the user.
    pub(super) fn held(&self, track_id: u32) -> Option<StreamPreview> {
        let held = self.held.get(&track_id);
        held.or_else(|| self.own.get(&track_id)).cloned()
    }

    /// Keeps the picture that was made of a share of the user, in the
    /// place of the one before it.
    fn keep_own(&mut self, track_id: u32, still: &Still) {
        let version = self.own.get(&track_id).map_or(0, |held| held.version);
        self.own.insert(
            track_id,
            StreamPreview {
                version: version.wrapping_add(1),
                width: still.width,
                height: still.height,
                png: still.png.clone(),
            },
        );
    }

    /// Keeps what belongs to the streams `live` says there are.
    pub(super) fn keep(&mut self, live: impl Fn(u32) -> bool) {
        self.held.retain(|track, _| live(*track));
        self.own.retain(|track, _| live(*track));
        self.again.retain(|track, _| live(*track));
    }

    /// Whether a fetch waits to be tried again: the task's tick then
    /// looks at the clock.
    pub(super) fn waiting(&self) -> bool {
        !self.again.is_empty()
    }

    /// The connection is gone, and what was being fetched on it. What is
    /// held leaves with the rows of its streams.
    pub(super) fn disconnected(&mut self) {
        self.fetching.clear();
        self.again.clear();
    }

    /// Whether the preview of a track is to be fetched now: the caller
    /// shows it, the server holds a picture other than the one held here,
    /// and no fetch of it is under way or waits for its time.
    fn wanted(&self, track_id: u32, version: u32, now: Instant) -> bool {
        version != 0
            && self.shown.contains(&track_id)
            && self
                .held
                .get(&track_id)
                .is_none_or(|held| held.version != version)
            && !self.fetching.contains(&track_id)
            && self.again.get(&track_id).is_none_or(|at| *at <= now)
    }

    /// Takes a fetched preview. Beyond the bound a preview the caller
    /// does not show leaves first; the caller shows no more streams than
    /// the session holds previews.
    fn insert(&mut self, track_id: u32, preview: StreamPreview) {
        self.held.insert(track_id, preview);
        while self.held.len() > MAX_HELD_STREAM_PREVIEWS {
            let leaving = self
                .held
                .keys()
                .copied()
                .find(|track| !self.shown.contains(track) && *track != track_id)
                .or_else(|| self.held.keys().copied().find(|track| *track != track_id));
            match leaving {
                Some(track) => self.held.remove(&track),
                None => break,
            };
        }
    }
}

/// How a preview picture ended at the server, for the schedule.
fn still_sent(result: &Result<(), StreamFailure>) -> StillSent {
    match result {
        Ok(()) => StillSent::Stored,
        Err(StreamFailure::Failed(TransferError::Refused(RequestError::RateLimited {
            retry_after,
            ..
        }))) => StillSent::TooSoon(*retry_after),
        Err(_) => StillSent::Failed,
    }
}

impl SessionTask {
    // -----------------------------------------------------------------
    // The preview pictures of the user's shares
    // -----------------------------------------------------------------

    /// A share is live: its first preview picture is due now, and one an
    /// interval after that.
    ///
    /// This is where a share that sends no previews would be left out: a
    /// setting of the user ("do not send a preview of what I share")
    /// decides here, and nothing else of the share depends on it.
    pub(super) fn video_stills_begin(&mut self, kind: ShareKind) {
        let interval = self.shared.video.host().preview_interval;
        self.video.slots[kind.index()]
            .stills
            .start(interval, Instant::now());
    }

    /// The tick of a share that runs: asks the capture for a picture when
    /// a preview is due, and hands the picture on once the capture has it.
    pub(super) fn video_still_tick(&mut self, kind: ShareKind, now: Instant) {
        let slot = &mut self.video.slots[kind.index()];
        let (Some(running), Some(track)) = (&slot.running, slot.machine.track()) else {
            return;
        };
        if slot.stills.due(now) {
            running.preview.want_still();
        }
        if !slot.stills.capturing() {
            return;
        }
        match running.preview.take_still() {
            StillTaken::NotYet => {}
            StillTaken::Unavailable => {
                // Pictures on the GPU that cannot be read back: the share
                // has no previews.
                tracing::debug!(
                    session = self.id.get(),
                    track,
                    "the share has no pictures in memory: it sends no previews"
                );
                slot.stills.stop();
            }
            StillTaken::Picture(picture) => {
                slot.stills.captured();
                // Scaling and encoding take tens of milliseconds: on the
                // blocking pool, away from the capture, the encoder and
                // this task.
                self.video.still_jobs.spawn_blocking_on(
                    move || StillDone::Made {
                        kind,
                        track,
                        result: still_png(&picture.frame, StillBounds::TRACK_PREVIEW),
                    },
                    &self.shared.runtime,
                );
            }
        }
    }

    /// A step of a preview picture ended.
    pub(in crate::session) fn video_still_done(&mut self, done: Result<StillDone, JoinError>) {
        let Ok(done) = done else {
            // The step panicked, which none does. A share that waits for
            // a step then waits for nothing: its picture was not sent.
            if self.video.still_jobs.is_empty() {
                let now = Instant::now();
                for kind in ShareKind::ALL {
                    let stills = &mut self.video.slots[kind.index()].stills;
                    if stills.encoding() || stills.sending() {
                        bump(&self.video.counters.previews_unsent);
                    }
                    stills.encoded(false, now);
                    stills.sent(StillSent::Failed, now);
                }
            }
            return;
        };
        let now = Instant::now();
        match done {
            StillDone::Made {
                kind,
                track,
                result,
            } => {
                let slot = &mut self.video.slots[kind.index()];
                // The share ended meanwhile, or is another one by now.
                if slot.machine.track() != Some(track) || !slot.stills.encoding() {
                    return;
                }
                if let Ok(still) = &result {
                    // The row of the user's own stream carries it.
                    self.video.previews.keep_own(track, still);
                    self.video.stale = true;
                }
                // None for a room the user is leaving.
                let link = self.video.link.as_ref();
                let link = link.filter(|_| !*self.video.leaving.borrow());
                let connection = link.map(|link| link.connection.clone());
                match (result, connection) {
                    (Ok(still), Some(connection)) => {
                        slot.stills.encoded(true, now);
                        self.video.still_jobs.spawn_on(
                            async move {
                                let sent = timeout(
                                    STREAM_PREVIEW_SEND_TIMEOUT,
                                    worker::upload_preview(connection, track, still.png),
                                )
                                .await
                                .unwrap_or(Err(StreamFailure::Failed(TransferError::TimedOut)));
                                StillDone::Sent {
                                    kind,
                                    track,
                                    result: sent,
                                }
                            },
                            &self.shared.runtime,
                        );
                        // Nothing is counted yet.
                        return;
                    }
                    (made, _) => {
                        if let Err(error) = made {
                            tracing::debug!(
                                session = self.id.get(),
                                track,
                                %error,
                                "no preview picture could be made of the share"
                            );
                        }
                        slot.stills.encoded(false, now);
                        bump(&self.video.counters.previews_unsent);
                    }
                }
            }
            StillDone::Sent {
                kind,
                track,
                result,
            } => {
                let slot = &mut self.video.slots[kind.index()];
                if slot.machine.track() != Some(track) || !slot.stills.sending() {
                    return;
                }
                slot.stills.sent(still_sent(&result), now);
                match result {
                    Ok(()) => bump(&self.video.counters.previews_sent),
                    Err(error) => {
                        tracing::debug!(
                            session = self.id.get(),
                            track,
                            ?error,
                            "the preview picture of the share did not reach the server"
                        );
                        bump(&self.video.counters.previews_unsent);
                    }
                }
            }
        }
        // The numbers are read by whoever counts previews, also when
        // nothing else of the video changes. The statistics are not
        // sampled for it: their clock goes on as it went.
        self.video_report_counters();
    }

    // -----------------------------------------------------------------
    // The preview pictures of the streams of others
    // -----------------------------------------------------------------

    /// Fetches the previews the caller shows and the session does not
    /// hold, as far as the fetches at once allow.
    pub(super) fn video_previews_pump(&mut self, live: &mut Live) {
        let now = Instant::now();
        let own = self.state.server_session_id;
        let room = self.video.channel;
        // A wait that is over is over: its stream is fetched below, or
        // when a fetch is free.
        self.video.previews.again.retain(|_, at| *at > now);
        let previews = &self.video.previews;
        let free = MAX_STREAM_PREVIEW_FETCHES.saturating_sub(previews.fetching.len());
        if free == 0 || previews.shown.is_empty() {
            return;
        }
        let due: Vec<u32> = previews
            .shown
            .iter()
            .copied()
            .filter(|track_id| {
                self.state.tracks.get(*track_id).is_some_and(|track| {
                    // A stream of the room the user is in, of somebody
                    // else: the user's own is shown as it was captured.
                    track.session_id != own
                        && Some(track.channel_id) == room
                        && share_kind(track.kind).is_some()
                        && previews.wanted(*track_id, track.preview_version, now)
                })
            })
            .take(free)
            .collect();
        for track_id in due {
            self.video.previews.again.remove(&track_id);
            self.video.previews.fetching.insert(track_id);
            self.send(
                live,
                Body::FetchTrackPreview(v2::FetchTrackPreview { track_id }),
                String::new(),
                Answer::StreamPreview { track_id },
            );
        }
    }

    /// The fetch of the preview of a stream ended.
    pub(in crate::session) fn video_preview_fetched(
        &mut self,
        track_id: u32,
        result: Result<Response, RequestError>,
    ) {
        let counters: Arc<Counters> = Arc::clone(&self.video.counters);
        self.video.previews.fetching.remove(&track_id);
        let page = match result {
            Ok(Response {
                payload: Some(Payload::FetchTrackPreview(page)),
                ..
            }) => Ok(page),
            Ok(_) => Err(RequestError::MalformedResponse),
            Err(error) => Err(error),
        };
        // A page that breaks the rules of the protocol is no preview.
        let fetched = page.and_then(|page| {
            bulk::track_preview(page).map_err(|_| RequestError::MalformedResponse)
        });
        let listed = self.state.tracks.contains(track_id);
        match fetched {
            Ok(Some(fetched)) if listed => {
                bump(&counters.previews_fetched);
                self.video.previews.insert(
                    track_id,
                    StreamPreview {
                        version: fetched.version,
                        width: fetched.width,
                        height: fetched.height,
                        png: fetched.data,
                    },
                );
                // The row of the stream carries the picture.
                self.video.stale = true;
            }
            // The stream ended while its preview was on its way.
            Ok(Some(_)) => {}
            // The server holds none after all: the stream ended, or its
            // picture went with a change the mirror hears of next.
            Ok(None) => {
                if listed {
                    self.video
                        .previews
                        .again
                        .insert(track_id, Instant::now() + STREAM_PREVIEW_RETRY);
                }
            }
            Err(error) => {
                bump(&counters.previews_unfetched);
                tracing::debug!(
                    session = self.id.get(),
                    track_id,
                    %error,
                    "the preview picture of a stream was not fetched"
                );
                if listed && self.video.previews.shown.contains(&track_id) {
                    self.video
                        .previews
                        .again
                        .insert(track_id, Instant::now() + STREAM_PREVIEW_RETRY);
                }
            }
        }
        self.video_report_counters();
    }
}

#[cfg(test)]
mod tests {
    use parties_proto::bytes::Bytes;

    use super::*;

    fn preview(version: u32) -> StreamPreview {
        StreamPreview {
            version,
            width: 640,
            height: 360,
            png: Bytes::from_static(b"png"),
        }
    }

    #[test]
    fn a_preview_is_wanted_only_while_it_is_shown_and_not_the_one_held() {
        let now = Instant::now();
        let mut previews = Previews::default();
        assert!(!previews.wanted(7, 1, now), "nobody shows it");
        previews.show(vec![7, 8]);
        assert!(previews.wanted(7, 1, now));
        assert!(!previews.wanted(7, 0, now), "the server holds none");
        assert!(!previews.wanted(9, 1, now));

        previews.fetching.insert(7);
        assert!(!previews.wanted(7, 1, now), "one fetch at a time");
        previews.fetching.clear();
        previews.insert(7, preview(1));
        assert!(!previews.wanted(7, 1, now), "held already");
        assert!(previews.wanted(7, 2, now), "a newer one is there");

        // A fetch that brought nothing waits for its time.
        previews.again.insert(8, now + STREAM_PREVIEW_RETRY);
        assert!(previews.waiting());
        assert!(!previews.wanted(8, 1, now));
        assert!(previews.wanted(8, 1, now + STREAM_PREVIEW_RETRY));
        // What is no longer shown is not waited for.
        previews.show(vec![7]);
        assert!(!previews.waiting());
    }

    #[test]
    fn what_is_held_is_bounded_and_what_is_shown_stays() {
        let mut previews = Previews::default();
        let shown: Vec<u32> = (1000..1000 + MAX_SHOWN_STREAM_PREVIEWS as u32).collect();
        // Previews of streams that were shown before.
        for track in 0..MAX_HELD_STREAM_PREVIEWS as u32 {
            previews.insert(track, preview(1));
        }
        assert_eq!(previews.held.len(), MAX_HELD_STREAM_PREVIEWS);
        previews.show(shown.clone());
        for track in &shown {
            previews.insert(*track, preview(1));
            assert!(previews.held.len() <= MAX_HELD_STREAM_PREVIEWS);
        }
        // Every one that is shown is held; the others made room.
        assert!(shown.iter().all(|track| previews.held(*track).is_some()));
        assert_eq!(previews.held.len(), MAX_HELD_STREAM_PREVIEWS);

        // More than the bound is never shown.
        previews.show((0..1000).collect());
        assert_eq!(previews.shown.len(), MAX_SHOWN_STREAM_PREVIEWS);

        // A stream that ended takes its preview with it.
        previews.keep(|track| track != shown[0]);
        assert!(previews.held(shown[0]).is_none());
        assert_eq!(previews.held.len(), MAX_HELD_STREAM_PREVIEWS - 1);
    }

    #[test]
    fn the_pictures_of_the_own_shares_are_held_beside_those_of_the_others() {
        let still = |width| Still {
            width,
            height: 90,
            png: Bytes::from_static(b"own"),
            steps: 0,
        };
        let mut previews = Previews::default();
        previews.keep_own(1, &still(160));
        assert_eq!(previews.held(1).expect("the first").version, 1);
        // A tile full of others does not push it out, nor it one of them.
        previews.show((1000..2000).collect());
        for track in 1000..1000 + MAX_HELD_STREAM_PREVIEWS as u32 {
            previews.insert(track, preview(1));
        }
        previews.keep_own(1, &still(120));
        let own = previews.held(1).expect("the second");
        assert_eq!((own.version, own.width, own.height), (2, 120, 90));
        assert_eq!(previews.held.len(), MAX_HELD_STREAM_PREVIEWS);
        // It leaves with its stream.
        previews.keep(|track| track != 1);
        assert!(previews.held(1).is_none());
    }

    #[test]
    fn a_refusal_that_says_when_is_told_to_the_schedule() {
        use core::time::Duration;
        use parties_proto::limits::RateClass;

        assert_eq!(still_sent(&Ok(())), StillSent::Stored);
        let too_soon = Err(StreamFailure::Failed(TransferError::Refused(
            RequestError::RateLimited {
                retry_after: Duration::from_secs(7),
                class: RateClass::Pages,
            },
        )));
        assert_eq!(
            still_sent(&too_soon),
            StillSent::TooSoon(Duration::from_secs(7))
        );
        assert_eq!(still_sent(&Err(StreamFailure::Lost)), StillSent::Failed);
        assert_eq!(
            still_sent(&Err(StreamFailure::Failed(TransferError::TimedOut))),
            StillSent::Failed
        );
    }
}
