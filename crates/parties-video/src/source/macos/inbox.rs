//! Where the queue of the system leaves a picture for the capture thread:
//! one place, and a newer picture takes it from an older one.

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use objc2_core_media::{CMClock, CMSampleBuffer};
use parties_encdec::backends::video_toolbox::CoreVideoBuffer;
use parties_encdec::{GpuFrame, NativeHandle, PixelBuffer, PixelFormat, Surface, SurfaceLayout};

use crate::clock::now_us;
use crate::source::{CapturedFrame, FrameDetail, SourceError};

/// A picture that says it was made longer ago than this, in microseconds,
/// or in the future, has no known time.
const MAX_PLAUSIBLE_LAG_US: i64 = 10_000_000;

/// A picture as the queue of the system gave it.
pub(super) struct Drawn {
    pub(super) buffer: CoreVideoBuffer,
    /// When it was made, on the pipelines' clock.
    pub(super) at_us: Option<i64>,
    /// The share of its area that changed, where the system says.
    pub(super) changed: Option<f32>,
}

/// When `sample` was made, on the pipelines' clock.
pub(super) fn made_at_us(sample: &CMSampleBuffer) -> Option<i64> {
    // SAFETY: a live sample and the clock of the system, which its times
    // are readings of.
    #[allow(unsafe_code)]
    let lag = unsafe {
        CMClock::host_time_clock().time().seconds() - sample.presentation_time_stamp().seconds()
    };
    let lag = (lag * 1e6) as i64;
    (lag.unsigned_abs() < MAX_PLAUSIBLE_LAG_US.unsigned_abs())
        .then(|| now_us().saturating_sub(lag.max(0)))
}

/// `buffer`, captured now, as a source hands it on.
pub(super) fn captured(buffer: CoreVideoBuffer) -> CapturedFrame {
    let capture_us = now_us();
    let (width, height) = buffer.size();
    CapturedFrame {
        frame: GpuFrame {
            timestamp: capture_us.saturating_mul(10),
            width,
            height,
            surface: Surface::PixelBuffer(PixelBuffer {
                buffer: NativeHandle::new(buffer),
                layout: SurfaceLayout::uncropped(width, height, PixelFormat::Nv12),
            }),
        },
        capture_us,
    }
}

#[derive(Default)]
struct Waiting {
    newest: Option<Drawn>,
    /// Pictures that were replaced by a newer one before they were taken.
    merged: u32,
    /// Why the system ended the capture.
    ended: Option<SourceError>,
}

#[derive(Default)]
pub(super) struct Inbox {
    waiting: Mutex<Waiting>,
    arrived: Condvar,
}

impl Inbox {
    fn lock(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn put(&self, drawn: Drawn) {
        let mut waiting = self.lock();
        if waiting.newest.replace(drawn).is_some() {
            waiting.merged = waiting.merged.saturating_add(1);
        }
        drop(waiting);
        self.arrived.notify_one();
    }

    pub(super) fn end(&self, why: SourceError) {
        self.lock().ended.get_or_insert(why);
        self.arrived.notify_one();
    }

    /// Forgets what waits.
    pub(super) fn clear(&self) {
        *self.lock() = Waiting::default();
    }

    /// The newest picture and what is known of it, waited for at most
    /// `wait`.
    pub(super) fn take(
        &self,
        wait: Duration,
    ) -> Result<Option<(CoreVideoBuffer, FrameDetail)>, SourceError> {
        let mut waiting = self
            .arrived
            .wait_timeout_while(self.lock(), wait, |waiting| {
                waiting.newest.is_none() && waiting.ended.is_none()
            })
            .unwrap_or_else(PoisonError::into_inner)
            .0;
        if let Some(why) = &waiting.ended {
            return Err(why.clone());
        }
        Ok(waiting.newest.take().map(|drawn| {
            let detail = FrameDetail {
                composed_us: drawn.at_us,
                changed: drawn.changed,
                merged: core::mem::take(&mut waiting.merged),
            };
            (drawn.buffer, detail)
        }))
    }
}
