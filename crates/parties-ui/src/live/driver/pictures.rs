//! The tasks that take live pictures to the window: those of the streams on
//! show ([`keep_pictures`]) and those of the camera preview
//! ([`keep_camera_preview`]).
//!
//! Both wait on the picture slots of the engine and are woken by the
//! picture itself, so none is older than the copy it takes. A timer runs
//! next to that for what wakes nobody ([`SURFACE_CHECK`]).

use core::future::poll_fn;
use core::task::Poll;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio::time::Instant;

use super::super::effect::{Outcome, ShownStream, StreamKey};
use super::super::limits::{MAX_UNDRAWN_REMEMBERED, SLOT_POLL, SURFACE_CHECK};
use super::super::project::stream_source;
use super::super::video::{Look, PictureSource, Surface};
use super::{Input, Shared, lock};
use crate::model::UserId;
use crate::view_model::{ShellModel, StreamSurface};

/// One stream on show: where its pictures are drawn, and how long it has
/// had none.
struct Drawn {
    stream: ShownStream,
    /// Which time of asking for the stream its pictures are of; 0 for a
    /// share of the user, which is not asked for.
    round: u64,
    surface: Surface,
    /// Where its pictures come from, as the diagnostics were told last.
    from: Option<PictureSource>,
    /// Since when it has had no new picture, or since the engine was asked
    /// about that last.
    quiet_since: Instant,
}

/// Waits until one of `surfaces` has a picture it has not drawn; without a
/// surface, for ever.
async fn next_picture<'a>(surfaces: impl Iterator<Item = &'a Surface> + Clone) {
    poll_fn(|context| {
        // Up to the first that is ready: only a wait that goes on has to be
        // known to all of them.
        if surfaces
            .clone()
            .any(|surface| surface.poll_picture(context).is_ready())
        {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await;
}

/// Takes the pictures of the streams on show from the picture slots of the
/// engine to the pictures the window draws. No turn, no projection: a frame
/// is not state.
///
/// While a stream is on show each new picture in its slot wakes the task.
/// What wakes nobody is looked for every [`SURFACE_CHECK`]. While no stream
/// is on show, nothing runs.
pub(in crate::live) async fn keep_pictures(shared: Arc<Shared>, model: ShellModel) {
    let mut shown = shared.streams_shown.subscribe();
    let mut asked = shared.stream_asked.subscribe();
    let mut camera = shared.camera_asked.subscribe();
    let mut stopped = shared.stopped();
    // At most `MAX_SHOWN_STREAMS`: the list of the streams on show is.
    let mut drawn: Vec<Drawn> = Vec::new();
    // The streams it was said of that their pictures cannot be drawn.
    let mut undrawn: VecDeque<StreamKey> = VecDeque::new();
    loop {
        if *stopped.borrow() {
            break;
        }
        // The user's own shares, and of the streams of others the ones
        // the engine is asked for right now (the stream on show, and the
        // camera in its corner): a stream that was given back and is not
        // asked for again yet has only its last picture to show.
        let watched = [*asked.borrow_and_update(), *camera.borrow_and_update()];
        // Which time of asking for a stream its pictures are of; `None`
        // for one that is not asked for.
        let round = |stream: &ShownStream| {
            if stream.own {
                return Some(0);
            }
            watched
                .iter()
                .find(|asked| asked.stream == Some(stream.stream))
                .map(|asked| asked.round)
        };
        let wanted: Vec<ShownStream> = shown
            .borrow_and_update()
            .iter()
            .filter(|stream| round(stream).is_some())
            .copied()
            .collect();
        // A stream that left the show gives its surface up: the last
        // picture of a stream does not outlive its place in the window.
        // So does a stream that was given back and asked for again,
        // however quickly: its surface held the pictures of the
        // subscription before.
        let before = drawn.len();
        drawn.retain(|entry| {
            wanted.contains(&entry.stream) && Some(entry.round) == round(&entry.stream)
        });
        let mut changed = drawn.len() != before;
        if changed {
            // The count of a stream leaves with its surface.
            lock(&shared.shown_counts)
                .retain(|stream, _| drawn.iter().any(|entry| entry.stream.stream == *stream));
        }
        let now = Instant::now();
        // A stream that came gets one once the engine has its pictures.
        for stream in &wanted {
            if drawn.iter().any(|entry| entry.stream == *stream) {
                continue;
            }
            if let (Some(round), Some(frames)) = (round(stream), shared.frames_of(stream.stream)) {
                drawn.push(Drawn {
                    stream: *stream,
                    round,
                    surface: Surface::new(frames, &shared.options.card),
                    from: None,
                    quiet_since: now,
                });
            }
        }
        let mut gone = Vec::new();
        let mut new_pictures = 0;
        for (index, entry) in drawn.iter_mut().enumerate() {
            match entry.surface.look() {
                Look::Nothing => {}
                look @ (Look::Drawn | Look::Remade) => {
                    entry.quiet_since = now;
                    changed |= look == Look::Remade;
                    new_pictures += 1;
                    shared.count_picture(&entry.surface);
                    lock(&shared.shown_counts)
                        .entry(entry.stream.stream)
                        .or_default()
                        .drawn += 1;
                }
                Look::Left => {
                    entry.quiet_since = now;
                    changed = true;
                }
                Look::Undrawable { news } => {
                    entry.quiet_since = now;
                    shared.pictures_undrawable.fetch_add(1, Ordering::Relaxed);
                    // Said once for a stream, however often it comes on
                    // show.
                    if news && !undrawn.contains(&entry.stream.stream) {
                        undrawn.push_back(entry.stream.stream);
                        if undrawn.len() > MAX_UNDRAWN_REMEMBERED {
                            undrawn.pop_front();
                        }
                        shared.background(
                            &model,
                            Input::Outcome(Outcome::Undrawable {
                                own: entry.stream.own,
                            }),
                        );
                    }
                }
            }
            // The toolkit says how it draws a picture after it was given
            // one: with the last picture of a stream that stands still too.
            let from = entry.surface.source();
            if from != entry.from {
                entry.from = from;
                if let Some(shown) = lock(&shared.shown_counts).get_mut(&entry.stream.stream) {
                    shown.from = from;
                }
            }
            // A stream that has been quiet for a while may have another
            // slot by now (it was given back and asked for again), or
            // none: the engine is asked. By the clock and not by the count
            // of looks, which another stream decides.
            if now.duration_since(entry.quiet_since) >= SURFACE_CHECK {
                entry.quiet_since = now;
                match shared.frames_of(entry.stream.stream) {
                    Some(frames) if entry.surface.reads(&frames) => {}
                    Some(frames) => {
                        entry.surface = Surface::new(frames, &shared.options.card);
                        changed = true;
                    }
                    None => gone.push(index),
                }
            }
        }
        for index in gone.into_iter().rev() {
            drawn.remove(index);
            changed = true;
        }
        if changed {
            shared.show_surfaces(
                &model,
                drawn
                    .iter()
                    .filter_map(|entry| {
                        Some(StreamSurface {
                            owner: UserId(entry.stream.owner),
                            source: stream_source(entry.stream.kind),
                            image: entry.surface.image()?,
                        })
                    })
                    .collect(),
            );
        }
        // After the surfaces: a picture that made a new one is in it.
        if new_pictures > 0 {
            shared.announce_pictures(&model, new_pictures);
        }
        // Nothing on show: nothing looks until something comes on show.
        // Something on show whose pictures the engine does not have yet:
        // no slot can say when it has, so it is asked again soon.
        let wait = if wanted.is_empty() {
            None
        } else if drawn.len() < wanted.len() {
            Some(SLOT_POLL)
        } else {
            Some(SURFACE_CHECK)
        };
        tokio::select! {
            _ = stopped.changed() => break,
            changed = shown.changed() => {
                if changed.is_err() {
                    break;
                }
            }
            changed = asked.changed() => {
                if changed.is_err() {
                    break;
                }
            }
            changed = camera.changed() => {
                if changed.is_err() {
                    break;
                }
            }
            () = next_picture(drawn.iter().map(|entry| &entry.surface)) => {}
            () = tokio::time::sleep(wait.unwrap_or(Duration::MAX)), if wait.is_some() => {}
        }
    }
    // The pictures leave the window with the core.
    shared.show_surfaces(&model, Vec::new());
}

/// Follows the camera preview of the engine: where it stands is a turn,
/// and its pictures are copied into the picture the Video and sharing
/// page draws, as the pictures of a stream are ([`keep_pictures`]).
///
/// While a preview runs each new picture in its slot wakes the task, which
/// looks every [`SURFACE_CHECK`] besides: the engine keeps the pictures of a
/// preview only while somebody reads them. While none runs, the task waits
/// for the engine to say that one was started. The picture leaves the window
/// when the preview ends, and when another one takes its place: the last
/// picture of a camera is never shown as the first of the next.
pub(in crate::live) async fn keep_camera_preview(shared: Arc<Shared>, model: ShellModel) {
    let Some(engine) = shared.engine() else {
        return;
    };
    let mut state = engine.video().camera_preview();
    drop(engine);
    let mut stopped = shared.stopped();
    let mut surface: Option<Surface> = None;
    // Whether the window has a picture of the preview.
    let mut shown = false;
    // Whether the engine said something since its word was last read:
    // what it says before anything changed is read too.
    let mut told = true;
    loop {
        if *stopped.borrow() {
            break;
        }
        // Looked at when the engine said something, and never for a
        // frame: every start says so, a start in place of another too.
        if told {
            told = false;
            let now = state.borrow_and_update().clone();
            let frames = now
                .active()
                .then(|| shared.engine()?.video().camera_preview_frames())
                .flatten();
            let same = match (&surface, &frames) {
                (Some(surface), Some(frames)) => surface.reads(frames),
                (None, None) => true,
                _ => false,
            };
            if !same {
                surface = frames.map(|frames| Surface::new(frames, &shared.options.card));
                if shown {
                    shown = false;
                    shared.show_preview(&model, None);
                }
            }
            shared.background(&model, Input::CameraPreview(now));
        }
        if let Some(surface) = &mut surface {
            match surface.look() {
                Look::Remade => {
                    shown = true;
                    shared.count_picture(surface);
                    shared.show_preview(&model, surface.image());
                }
                Look::Drawn => shared.count_picture(surface),
                // A camera's pictures are in memory; one that cannot be
                // drawn is skipped, and the next one is looked at.
                Look::Nothing | Look::Undrawable { .. } | Look::Left => {}
            }
        }
        tokio::select! {
            _ = stopped.changed() => break,
            changed = state.changed() => {
                if changed.is_err() {
                    break;
                }
                told = true;
            }
            () = next_picture(surface.iter()) => {}
            () = tokio::time::sleep(SURFACE_CHECK), if surface.is_some() => {}
        }
    }
    // The picture leaves the window with the core.
    shared.show_preview(&model, None);
}
