//! What the log says of the shares and of the watched streams while they
//! run, and how it writes its values.

use parties_video::SendDrop;
use tokio::time::Instant;

use super::super::task::SessionTask;
use crate::video::{ShareKind, ShareSource};

/// How often the log gets a line of what each share and each watched
/// stream does.
const VIDEO_LOG_INTERVAL: core::time::Duration = core::time::Duration::from_secs(10);

/// A size as the log prints it: `1986x1080`.
struct Size(u32, u32);

impl core::fmt::Display for Size {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}x{}", self.0, self.1)
    }
}

/// A rate or a time as the log prints it: one decimal.
pub(super) struct Rate(pub(super) f64);

impl core::fmt::Display for Rate {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{:.1}", self.0)
    }
}

/// The highest picture of a share as the log writes it: the pixels, or
/// `none` where nothing bounds the height (never the bound of what a
/// frame can announce, which reads as a height nobody set).
pub(super) struct Height(pub(super) Option<u32>);

impl core::fmt::Display for Height {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.0 {
            Some(height) => write!(f, "{height}"),
            None => f.write_str("none"),
        }
    }
}

/// A time in microseconds as the log writes it: milliseconds with one
/// decimal.
pub(super) struct Millis(pub(super) i64);

impl core::fmt::Display for Millis {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{:.1}", self.0 as f64 / 1000.0)
    }
}

/// A value the source of a share may not tell, as the log writes it:
/// the value, or `unknown`. Never a number that stands for "not known".
struct Known<T>(Option<T>);

impl<T: core::fmt::Display> core::fmt::Display for Known<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match &self.0 {
            Some(value) => value.fmt(f),
            None => f.write_str("unknown"),
        }
    }
}

/// A share as the log names it.
pub(super) const fn share_name(kind: ShareKind) -> &'static str {
    match kind {
        ShareKind::Screen => "screen",
        ShareKind::Camera => "camera",
    }
}

/// What kind of source a share has, for the log: never its name, which is
/// the title of a window.
pub(super) const fn source_name(source: &ShareSource) -> &'static str {
    match source {
        ShareSource::Screen { .. } => "screen",
        ShareSource::Window { .. } => "window",
        ShareSource::Camera { .. } => "camera",
        ShareSource::Synthetic(_) => "synthetic",
    }
}

impl SessionTask {
    /// Writes one line per share and per watched stream to the log every
    /// [`VIDEO_LOG_INTERVAL`]: the frames at each stage since the start,
    /// the rates of the last second, the rhythm of the source's
    /// deliveries and the bitrates asked for, allowed, aimed at and
    /// reached. Where a stream loses its frames or its bits is read from
    /// two such lines.
    pub(super) fn video_log(&mut self, now: Instant) {
        if self
            .video
            .logged_at
            .is_some_and(|at| now.duration_since(at) < VIDEO_LOG_INTERVAL)
        {
            return;
        }
        self.video.logged_at = Some(now);
        for kind in ShareKind::ALL {
            let slot = &self.video.slots[kind.index()];
            let (Some(running), Some((_, settings))) = (&slot.running, &slot.wanted) else {
                self.video.logged[kind.index()] = None;
                continue;
            };
            let stats = running.pipeline.stats();
            // Over the time since the line before, as the counts are; a
            // share that started anew since counts from nothing again.
            let before = self.video.logged[kind.index()].filter(|before| {
                before.at_us <= stats.at_us && before.frames_delivered <= stats.frames_delivered
            });
            let (moving, fps_moving) = before
                .map_or((stats.moving_share, stats.fps_moving), |before| {
                    stats.moving_since(&before)
                });
            let handover_us = stats
                .handover
                .mean_since(&before.unwrap_or_default().handover);
            self.video.logged[kind.index()] = Some(stats);
            tracing::info!(
                session = self.id.get(),
                share = share_name(kind),
                size = %Size(stats.width, stats.height),
                encoder = %stats.encoder.map_or_else(
                    || String::from("none"),
                    |info| format!("{} {}", info.backend, info.codec)
                ),
                fps_asked = settings.fps,
                fps_target = stats.target_fps,
                fps_source = %Rate(stats.fps_delivered),
                fps_paced = %Rate(stats.fps_captured),
                fps_sent = %Rate(stats.fps_sent),
                // The rhythm of the source: for how much of the time
                // since the line before it moved and the rate of the
                // share over that part; the time between two deliveries
                // (median, 95th percentile, longest, without the gaps it
                // stood still in) and on whose clock; how long a picture
                // waited for the capture thread. `unknown`: the source
                // does not tell.
                moving_pct = %Rate(moving * 100.0),
                fps_moving = %Rate(fps_moving),
                interval_ms_p50 = %Millis(stats.delivery.interval_p50_us),
                interval_ms_p95 = %Millis(stats.delivery.interval_p95_us),
                interval_ms_max = %Millis(stats.delivery.interval_max_us),
                interval_clock = if stats.delivery.composed_clock { "system" } else { "pickup" },
                lag_ms_p50 = %Known(stats.delivery.lag_p50_us.map(Millis)),
                lag_ms_p95 = %Known(stats.delivery.lag_p95_us.map(Millis)),
                delivered = stats.frames_delivered,
                // Since the start: deliveries within 4 ms of the one
                // before, gaps of more than 100 ms and the seconds in
                // them, deliveries a newer one replaced before the
                // capture thread took them, deliveries of which under
                // 1 % of the picture changed and of which nothing did.
                close = stats.delivery.close,
                stills = stats.delivery.stills,
                still_s = %Rate(stats.delivery.still_us as f64 / 1e6),
                merged = stats.delivery.merged,
                small = %Known(stats.delivery.small),
                unchanged = %Known(stats.delivery.unchanged),
                paced = stats.frames_paced,
                held = stats.frames_held,
                stalls = stats.pacer_stalls,
                submitted = stats.frames_submitted,
                encoded = stats.frames_encoded,
                sent = stats.frames_sent,
                keyframes = stats.keyframes_sent,
                dropped = stats.drops.total(),
                // Of those, since the start: replaced while the encoder
                // was busy, held back for the connection, refused by the
                // server or held after a refusal.
                superseded = stats.drops.get(SendDrop::Superseded),
                admission = stats.drops.get(SendDrop::Admission),
                refused = stats.drops.get(SendDrop::Refused)
                    + stats.drops.get(SendDrop::LimitHold),
                kbps_asked = settings.bitrate_bps / 1000,
                kbps_allowed = slot.applied.bitrate_bps / 1000,
                kbps_ceiling = stats.target_bitrate_bps / 1000,
                kbps_encoder = stats.controller.bitrate_bps / 1000,
                kbps_sent = stats.bitrate_sent_bps as u64 / 1000,
                queue_ms = stats.controller.queue_delay_ms,
                encode_ms = %Rate(stats.encode_mean_us as f64 / 1000.0),
                // From the capture to the transport: the mean since the
                // line before, the longest of the last second, and the
                // frames of over two seconds since the start.
                handover_ms = %Millis(handover_us),
                handover_ms_max = %Millis(stats.handover.max_us),
                handover_stalls = stats.handover.stalls,
                behind = slot.lag.state().behind,
                "share"
            );
        }
        for (track, watch) in &self.video.pipelines {
            let Some(pipeline) = &watch.pipeline else {
                continue;
            };
            let stats = pipeline.stats();
            tracing::info!(
                session = self.id.get(),
                track,
                size = %Size(stats.width, stats.height),
                decoder = %stats.decoder.map_or_else(
                    || String::from("none"),
                    |info| format!("{} {}", info.backend, info.codec)
                ),
                fps_received = %Rate(stats.fps_received),
                fps_decoded = %Rate(stats.fps_decoded),
                received = stats.frames_received,
                keyframes = stats.keyframes_received,
                decoded = stats.pictures_decoded,
                dropped = stats.drops.total(),
                lost = stats.frames_lost,
                freezes = stats.freezes,
                kbps_received = stats.bitrate_received_bps as u64 / 1000,
                jitter_ms = stats.router.jitter_us / 1000,
                playout_ms = stats.router.playout_delay_us / 1000,
                decode_ms = %Rate(stats.decode_mean_us as f64 / 1000.0),
                "watched stream"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::AppliedSettings;

    #[test]
    fn what_is_no_limit_or_not_known_is_written_in_words() {
        // The log of a share said `allowed_max_height=65534` of a member
        // whose roles limit no height: the bound of what a frame can
        // announce is not a height.
        let unlimited = AppliedSettings {
            fps: 60,
            bitrate_bps: 2_000_000,
            max_height: crate::video::share::MAX_ANNOUNCED_SIDE,
        };
        assert_eq!(Height(unlimited.height_limit()).to_string(), "none");
        let limited = AppliedSettings {
            max_height: 1080,
            ..unlimited
        };
        assert_eq!(Height(limited.height_limit()).to_string(), "1080");
        assert_eq!(Height(None).to_string(), "none");
        // And what a source does not tell is not a number either.
        assert_eq!(Known(Some(Millis(1_240))).to_string(), "1.2");
        assert_eq!(Known(Some(57_u64)).to_string(), "57");
        assert_eq!(Known::<u64>(None).to_string(), "unknown");
    }
}
