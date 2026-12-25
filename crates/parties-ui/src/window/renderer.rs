//! The renderer of a window: lurq's, kept from ending the client.
//!
//! - Its glyphs come from a texture with a bound ([`super::glyph_sheet`]).
//! - An error of the graphics card in the middle of a frame ends no
//!   program. lurq answers such an error with a panic, which on its render
//!   thread is the end of every window. Here the renderer that failed is let
//!   go of and says that it is lost, and the toolkit makes another in its
//!   place, as it does after the driver was updated. The panic is in the
//!   log, for the hook of the shell runs before it is caught, and in a crash
//!   report, if the user lets the client send any. After
//!   [`MAX_FAILED_FRAMES`] failures, none [`FAILURE_FORGOTTEN`] after the
//!   one before it, no renderer is made again: the panic goes on, and the
//!   client ends with it.
//! - Whoever waits for a picture of the window hears of it when there is
//!   none.

use std::{
    panic::resume_unwind,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

#[cfg(feature = "capture")]
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(feature = "timings")]
use lurq::app::profiler::{LayerProfile, ProfileContext, RenderProfile};
#[cfg(feature = "capture")]
use lurq::app::render_engine::{RenderCaptureTarget, RenderFrameCapture};
use lurq::{
    app::render_engine::RenderEngine,
    canvas::CanvasHandle,
    layout::render_list::RenderList,
    raw_window_handle::{DisplayHandle, WindowHandle},
};
use parties_crash::{Part, caught, given_up};

use super::glyph_sheet::GlyphSheet;

/// How many frames may fail one after another. Another renderer is made at
/// most once a second, so a card that draws nothing is given up after a few
/// seconds.
pub const MAX_FAILED_FRAMES: u32 = 5;

/// How long after a failure the next one is the first of a new count. A
/// good frame begins no new count: a window that draws says nothing of the
/// one beside it, and each failure takes the renderers of both.
pub const FAILURE_FORGOTTEN: Duration = Duration::from_secs(30);

/// The frames that failed one after another, counted over all windows of a
/// tree and the renderers that took one another's place in them.
#[derive(Clone, Debug, Default)]
pub struct FailedFrames(Arc<Mutex<Option<Failures>>>);

#[derive(Clone, Copy, Debug)]
struct Failures {
    count: u32,
    last: Instant,
}

impl FailedFrames {
    /// Counts a failure at `now`; gives how many that makes.
    fn add(&self, now: Instant) -> u32 {
        let mut failures = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let before = failures
            .filter(|before| now.saturating_duration_since(before.last) < FAILURE_FORGOTTEN)
            .map_or(0, |before| before.count);
        let count = before + 1;
        *failures = Some(Failures { count, last: now });
        count
    }
}

/// See the module.
pub struct Renderer {
    /// lurq's; `None` once it failed, or was moved to the thread it draws on.
    engine: Option<Box<dyn RenderEngine + Send>>,
    sheet: Option<GlyphSheet>,
    failed: FailedFrames,
    lost: bool,
}

impl Renderer {
    /// `engine` with the bound and the way back; `failed` is one for all
    /// the renderers of a tree, those of its pop-outs too.
    pub fn new(engine: impl RenderEngine + Send + 'static, failed: FailedFrames) -> Self {
        Self {
            engine: Some(Box::new(engine)),
            sheet: None,
            failed,
            lost: false,
        }
    }

    /// Has the engine draw `list` as `draw` says; whether it did. `failed`
    /// is called when there is no engine, or none any more.
    fn drawn(
        &mut self,
        list: &RenderList,
        draw: impl FnOnce(&mut dyn RenderEngine, &RenderList) -> bool,
        failed: impl FnOnce(),
    ) -> bool {
        let Some(engine) = &mut self.engine else {
            failed();
            return false;
        };
        let redrawn = GlyphSheet::redrawn(&mut self.sheet, list);
        let list = redrawn.as_ref().unwrap_or(list);
        // The engine is not used again after a panic.
        match caught(Part::Renderer, || draw(engine.as_mut(), list)) {
            Ok(drawn) => drawn,
            Err(panic) => {
                failed();
                let failures = self.failed.add(Instant::now());
                if failures >= MAX_FAILED_FRAMES {
                    given_up(Part::Renderer, ["every-frame", "failed"]);
                    resume_unwind(panic);
                }
                tracing::error!(
                    failures,
                    "a frame could not be drawn; the renderer is made again"
                );
                self.lost = true;
                let engine = self.engine.take();
                // What it asks of the card as it goes may fail as well.
                let _ = caught(Part::Renderer, || drop(engine));
                false
            }
        }
    }

    /// [`Self::drawn`] for a frame that somebody may wait for a picture of:
    /// `capture` is answered once, whatever becomes of the engine.
    #[cfg(feature = "capture")]
    fn captured(
        &mut self,
        list: &RenderList,
        mut capture: Option<RenderFrameCapture>,
        draw: impl FnOnce(&mut dyn RenderEngine, &RenderList, Option<RenderFrameCapture>) -> bool,
    ) -> bool {
        let waiting = capture.as_mut().map(|capture| {
            capture.target = answered_once(capture.target.clone());
            capture.target.clone()
        });
        self.drawn(
            list,
            |engine, list| draw(engine, list, capture),
            || {
                if let Some(waiting) = waiting {
                    waiting.fail("the renderer of the window failed");
                }
            },
        )
    }
}

/// `target`, which hears the first answer only: an engine that fails may
/// have begun to read the picture back, and answer after we did.
#[cfg(feature = "capture")]
fn answered_once(target: RenderCaptureTarget) -> RenderCaptureTarget {
    match target {
        RenderCaptureTarget::Path(path) => RenderCaptureTarget::Path(path),
        RenderCaptureTarget::Bytes(answer) => {
            let answered = AtomicBool::new(false);
            RenderCaptureTarget::Bytes(Arc::new(move |picture| {
                if !answered.swap(true, Ordering::Relaxed) {
                    answer(picture);
                }
            }))
        }
    }
}

impl RenderEngine for Renderer {
    fn profile_backend(&self) -> &'static str {
        self.engine
            .as_ref()
            .map_or("none", |engine| engine.profile_backend())
    }

    #[cfg(feature = "timings")]
    fn set_profile_context(&mut self, context: ProfileContext) {
        if let Some(engine) = &mut self.engine {
            engine.set_profile_context(context);
        }
    }

    fn resize(&mut self, width: u32, height: u32) {
        if let Some(engine) = &mut self.engine {
            engine.resize(width, height);
        }
    }

    fn set_scale_factor(&mut self, scale_factor: f32) {
        if let Some(engine) = &mut self.engine {
            engine.set_scale_factor(scale_factor);
        }
    }

    fn set_transparent(&mut self, transparent: bool) {
        if let Some(engine) = &mut self.engine {
            engine.set_transparent(transparent);
        }
    }

    fn presents_alpha(&self) -> Option<bool> {
        self.engine.as_ref()?.presents_alpha()
    }

    fn draws_tooling(&mut self) {
        if let Some(engine) = &mut self.engine {
            engine.draws_tooling();
        }
    }

    fn prepare_canvases(&mut self, canvases: &[CanvasHandle]) {
        if let Some(engine) = &mut self.engine {
            engine.prepare_canvases(canvases);
        }
    }

    fn render(
        &mut self,
        list: &RenderList,
        window: WindowHandle<'_>,
        display: DisplayHandle<'_>,
    ) -> bool {
        self.drawn(
            list,
            |engine, list| engine.render(list, window, display),
            || (),
        )
    }

    #[cfg(feature = "capture")]
    fn supports_frame_capture(&self) -> bool {
        self.engine
            .as_ref()
            .is_some_and(|engine| engine.supports_frame_capture())
    }

    #[cfg(feature = "capture")]
    fn render_with_capture(
        &mut self,
        list: &RenderList,
        window: WindowHandle<'_>,
        display: DisplayHandle<'_>,
        capture: Option<RenderFrameCapture>,
    ) -> bool {
        self.captured(list, capture, |engine, list, capture| {
            engine.render_with_capture(list, window, display, capture)
        })
    }

    fn release_window_surface(&mut self) {
        if let Some(engine) = &mut self.engine {
            engine.release_window_surface();
        }
    }

    fn lost(&self) -> bool {
        self.lost || self.engine.as_ref().is_some_and(|engine| engine.lost())
    }

    fn wants_redraw(&self) -> bool {
        self.engine
            .as_ref()
            .is_some_and(|engine| engine.wants_redraw())
    }

    fn take_send(&mut self) -> Option<Box<dyn RenderEngine + Send>> {
        Some(Box::new(Self {
            engine: self.engine.take(),
            sheet: self.sheet.take(),
            failed: self.failed.clone(),
            lost: self.lost,
        }))
    }

    #[cfg(windows)]
    fn frame_slot_waitable(&self) -> Option<std::os::windows::io::RawHandle> {
        self.engine.as_ref()?.frame_slot_waitable()
    }

    fn frame_slot_taken(&mut self) {
        if let Some(engine) = &mut self.engine {
            engine.frame_slot_taken();
        }
    }

    #[cfg(feature = "timings")]
    fn last_profile(&self) -> Option<RenderProfile> {
        self.engine.as_ref()?.last_profile()
    }

    #[cfg(feature = "timings")]
    fn layer_profile(&self) -> Option<LayerProfile> {
        self.engine.as_ref()?.layer_profile()
    }
}

#[cfg(test)]
mod tests;
