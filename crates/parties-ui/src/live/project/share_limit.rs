//! What limits a share of the user: the one line under the readings of
//! its card.
//!
//! A share goes through its source, the pacer, the encoder, the limits of
//! the user's roles, the server's refusals, the connection and the
//! viewers, in that order, and the line names the **first** of them that
//! holds it below what was asked. "Nothing holds this share back" is said
//! only when none does: a share whose source gives 30 pictures of the 60
//! asked for used to say it too.
//!
//! | Stage | Holds the share when | Health |
//! |---|---|---|
//! | The computer | The share has fallen behind (`parties_core::KeepingUp`): its frames wait, or are replaced, for lack of time on it | Fair |
//! | Source | It delivers under [`SHORT`] of the frame rate, or stood still for part of the last second | Good for a screen or a window, which is as fast as what it shows; Fair for a camera, which gives pictures all the time |
//! | Pacer | The source delivers enough, in bursts, and under [`SHORT`] of the frame rate can go on | Fair |
//! | Encoder | None could be made, it takes longer than a frame interval, or under [`SHORT`] of what it was given comes out while the connection holds nothing | Fair |
//! | Roles | They allow less bitrate, frame rate or height than was asked | Fair |
//! | Server | It refused frames, and the share runs under its configured ceiling | Fair |
//! | Connection | The encoder is set below the ceiling, or frames are held back before it | Fair |
//! | Viewer | Viewers asked for whole pictures [`ASKED_OFTEN`] times or more in the last [`ASKED_WINDOW`] samples | Fair |
//!
//! The computer comes before the stages it runs. It is judged over several
//! seconds, so it is still said when the last one was good, and in a burst
//! whose mean encode time looks well. And a card that is too busy for the
//! encoder slows the source too, which is then not the reason.
//!
//! Pure: it reads one sample and says one line.

use parties_core::video::SendStats;
use parties_core::{Share, ShareCeiling, ShareKind as VideoKind};
use parties_perm::RoleLimits;

use super::super::text;
use crate::l10n::{decimal, number, row};
use crate::model::Health;
use crate::msg;

/// A rate under this part of what it should be is short of it.
pub(super) const SHORT: f64 = 0.9;

/// A source that moved for less than this part of the last second stood
/// still.
const STILL: f64 = 0.1;

/// How many of the newest samples the requests of viewers are counted
/// over: ten seconds.
pub(super) const ASKED_WINDOW: usize = 10;

/// This many requests for a whole picture in that time is a viewer that
/// keeps asking: the sender answers one a second at most.
const ASKED_OFTEN: u32 = 5;

/// What the line is made from.
#[derive(Clone, Copy, Debug)]
pub(super) struct Facts<'a> {
    /// A screen or a camera.
    pub kind: VideoKind,
    /// What the pipeline of the share measures; `None` before the first
    /// sample.
    pub stats: Option<&'a SendStats>,
    /// The share: what was asked and what the roles left of it.
    pub share: Option<&'a Share>,
    /// What the refusals of the server left of that.
    pub ceiling: Option<&'a ShareCeiling>,
    /// The limits of the user's roles where the user shares.
    pub limits: &'a RoleLimits,
    /// The height of what is captured, when the height of the roles is
    /// why the share goes out lower (`Share::height_held_by_roles`).
    pub height_held: Option<u32>,
    /// How often viewers asked for a whole picture in the last
    /// [`ASKED_WINDOW`] samples.
    pub asked_lately: u32,
}

/// A bitrate in the words of a sentence: "8 Mbps", "2.5 Mbps", "640 kbps".
pub(in crate::live) fn bitrate_words(bits_per_second: u32) -> String {
    if bits_per_second >= 1_000_000 {
        let tenths = (u64::from(bits_per_second) + 50_000) / 100_000;
        if tenths.is_multiple_of(10) {
            msg::common_mbps(tenths / 10)
        } else {
            msg::common_mbps(number(&format!("{}.{}", tenths / 10, tenths % 10)))
        }
    } else {
        msg::common_kbps((bits_per_second + 500) / 1000)
    }
}

/// What the roles allow of the three things they limit, when that is less
/// than was asked: "Your roles allow 8 Mbps; you asked for 20 Mbps".
/// `height_held` is the height of the picture that is captured, when the
/// roles' height is why it is scaled down. `None` when the roles hold
/// nothing of this share.
pub(in crate::live) fn role_limit_words(
    share: &Share,
    limits: &RoleLimits,
    height_held: Option<u32>,
) -> Option<String> {
    // The limit is in kbit/s.
    let allowed_bitrate = limits.max_video_bitrate.saturating_mul(1000);
    let bitrate = (allowed_bitrate < share.settings.bitrate_bps).then(|| {
        (
            bitrate_words(allowed_bitrate),
            bitrate_words(share.settings.bitrate_bps),
        )
    });
    let fps = (limits.max_video_fps < share.settings.fps).then(|| {
        (
            msg::common_fps(limits.max_video_fps),
            msg::common_fps(share.settings.fps),
        )
    });
    // The height the roles left of the share: never the bound of what a
    // frame can announce, which is no height anybody set.
    let height = height_held.zip(share.applied.height_limit());
    match (bitrate, fps, height) {
        (Some((allowed, asked)), None, _) => Some(msg::share_limit_roles(&allowed, &asked)),
        (None, Some((allowed, asked)), _) => Some(msg::share_limit_roles(&allowed, &asked)),
        (Some((bitrate, asked_bitrate)), Some((fps, asked_fps)), _) => Some(
            msg::share_limit_roles_both(&bitrate, &fps, &asked_bitrate, &asked_fps),
        ),
        (None, None, Some((captured, allowed))) => {
            Some(msg::share_limit_roles_height(allowed, captured))
        }
        (None, None, None) => None,
    }
}

/// The limits of the user's roles on a share, each that is one, as the
/// readings beside it are written: "60 fps, 8.0 Mbps, 1080p". A value
/// without a limit is left out, and "no limit" stands for none at all:
/// the largest number a limit can hold is not a bitrate or a height
/// anybody set.
pub(super) fn role_limits_words(limits: &RoleLimits) -> String {
    let mut parts = Vec::new();
    if limits.max_video_fps != u32::MAX {
        parts.push(msg::common_fps(limits.max_video_fps));
    }
    if limits.max_video_bitrate != u32::MAX {
        parts.push(text::bitrate(f64::from(limits.max_video_bitrate) * 1000.0));
    }
    if limits.max_video_height != u32::MAX {
        parts.push(format!("{}p", limits.max_video_height));
    }
    if parts.is_empty() {
        msg::share_no_limit().to_owned()
    } else {
        row(&parts)
    }
}

/// The line, and the dot in front of it. See the
/// [module documentation](self).
pub(super) fn what_limits(facts: &Facts<'_>) -> (Health, String) {
    let Some(stats) = facts.stats else {
        return (Health::Good, msg::reading_none_yet().to_owned());
    };
    if stats.holding {
        return (Health::Fair, msg::share_limit_on_hold().to_owned());
    }
    if facts.share.is_some_and(|share| share.keeping_up.behind) {
        return (Health::Fair, msg::share_limit_behind().to_owned());
    }
    let target = f64::from(stats.target_fps.max(1));
    let short = |rate: f64| rate < target * SHORT;
    // A screen or a window gives a picture when it changes, so one that
    // gives few stands still, which is no fault. A camera gives pictures
    // all the time: few of them is a camera that is slow.
    let screen = facts.kind == VideoKind::Screen;

    // The source, and the pacer behind it. Nothing is said of a share
    // that has not delivered a frame yet: its rates are not measured.
    if stats.frames_delivered > 0 && (short(stats.fps_delivered) || short(stats.fps_captured)) {
        let still_part = ((1.0 - stats.moving_share) * 100.0).round();
        if screen && stats.moving_share < STILL {
            return (Health::Good, msg::share_limit_still().to_owned());
        }
        if screen && stats.moving_share < SHORT && !short(stats.fps_moving) {
            return (
                Health::Good,
                msg::share_limit_part_still(decimal(still_part, 0), decimal(stats.fps_moving, 0)),
            );
        }
        if short(stats.fps_delivered) {
            return if screen {
                (
                    Health::Good,
                    msg::share_limit_source_screen(
                        decimal(stats.fps_delivered, 0),
                        stats.target_fps,
                    ),
                )
            } else {
                (
                    Health::Fair,
                    msg::share_limit_source_camera(
                        decimal(stats.fps_delivered, 0),
                        stats.target_fps,
                    ),
                )
            };
        }
        return (
            Health::Fair,
            msg::share_limit_pacer(
                decimal(stats.fps_delivered, 0),
                decimal(stats.fps_captured, 0),
                stats.target_fps,
            ),
        );
    }

    // The encoder. The connection holding frames back before it (its
    // admission) is not the encoder's doing.
    let connection_holds = stats.controller.bitrate_bps < stats.target_bitrate_bps;
    if stats.encoder.is_none() && stats.frames_paced > 0 {
        return (Health::Fair, msg::share_limit_no_encoder().to_owned());
    }
    let interval_us = 1_000_000 / i64::from(stats.target_fps.max(1));
    if stats.encode_mean_us > interval_us {
        return (
            Health::Fair,
            msg::share_limit_encoder_slow(
                decimal(stats.encode_mean_us as f64 / 1000.0, 1),
                stats.target_fps,
            ),
        );
    }
    let sent_short = stats.fps_captured > 0.0 && stats.fps_sent < stats.fps_captured * SHORT;
    if sent_short && !connection_holds {
        return (
            Health::Fair,
            msg::share_limit_encoder_drops(
                decimal(stats.fps_sent, 0),
                decimal(stats.fps_captured, 0),
            ),
        );
    }

    // The limits of the roles.
    if let Some(words) = facts
        .share
        .and_then(|share| role_limit_words(share, facts.limits, facts.height_held))
    {
        return (Health::Fair, words);
    }

    // The refusals of the server.
    if let Some(ceiling) = facts.ceiling.filter(|ceiling| ceiling.held_back()) {
        let bitrate = ceiling.bitrate_bps < ceiling.configured.bitrate_bps;
        let fps = ceiling.fps < ceiling.configured.fps;
        let sent = bitrate_words(ceiling.bitrate_bps);
        return (
            Health::Fair,
            match (bitrate, fps) {
                (true, true) => msg::share_limit_server_both(&sent, ceiling.fps),
                (true, false) => msg::share_limit_server_bitrate(&sent),
                (false, _) => msg::share_limit_server_fps(ceiling.fps),
            },
        );
    }

    // The connection.
    if connection_holds {
        return (
            Health::Fair,
            msg::share_limit_connection(
                &bitrate_words(stats.controller.bitrate_bps),
                &bitrate_words(stats.target_bitrate_bps),
            ),
        );
    }

    // The viewers.
    if facts.asked_lately >= ASKED_OFTEN {
        return (
            Health::Fair,
            msg::share_limit_viewer(facts.asked_lately, ASKED_WINDOW),
        );
    }
    (Health::Good, msg::share_limit_none().to_owned())
}

#[cfg(test)]
mod tests;
