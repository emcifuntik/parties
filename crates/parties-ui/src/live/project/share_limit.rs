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
//! | Source | It delivers under [`SHORT`] of the frame rate, or stood still for part of the last second | Good for a screen or a window, which is as fast as what it shows; Fair for a camera, which gives pictures all the time |
//! | Pacer | The source delivers enough, in bursts, and under [`SHORT`] of the frame rate can go on | Fair |
//! | Encoder | None could be made, it takes longer than a frame interval, or under [`SHORT`] of what it was given comes out while the connection holds nothing | Fair |
//! | Roles | They allow less bitrate, frame rate or height than was asked | Fair |
//! | Server | It refused frames, and the share runs under its configured ceiling | Fair |
//! | Connection | The encoder is set below the ceiling, or frames are held back before it | Fair |
//! | Viewer | Viewers asked for whole pictures [`ASKED_OFTEN`] times or more in the last [`ASKED_WINDOW`] samples | Fair |
//!
//! Pure: it reads one sample and says one line.

use parties_core::video::SendStats;
use parties_core::{Share, ShareCeiling, ShareKind as VideoKind};
use parties_perm::RoleLimits;

use super::super::text;
use crate::model::Health;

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
            format!("{} Mbps", tenths / 10)
        } else {
            format!("{}.{} Mbps", tenths / 10, tenths % 10)
        }
    } else {
        format!("{} kbps", (bits_per_second + 500) / 1000)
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
            format!("{} fps", limits.max_video_fps),
            format!("{} fps", share.settings.fps),
        )
    });
    // The height the roles left of the share: never the bound of what a
    // frame can announce, which is no height anybody set.
    let height = height_held.zip(share.applied.height_limit());
    match (bitrate, fps, height) {
        (Some((allowed, asked)), None, _) => {
            Some(format!("Your roles allow {allowed}; you asked for {asked}"))
        }
        (None, Some((allowed, asked)), _) => {
            Some(format!("Your roles allow {allowed}; you asked for {asked}"))
        }
        (Some((bitrate, asked_bitrate)), Some((fps, asked_fps)), _) => Some(format!(
            "Your roles allow {bitrate} and {fps}; you asked for {asked_bitrate} and {asked_fps}"
        )),
        (None, None, Some((captured, allowed))) => Some(format!(
            "Your roles allow {allowed}p; what you share is {captured}p"
        )),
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
        parts.push(format!("{} fps", limits.max_video_fps));
    }
    if limits.max_video_bitrate != u32::MAX {
        parts.push(text::bitrate(f64::from(limits.max_video_bitrate) * 1000.0));
    }
    if limits.max_video_height != u32::MAX {
        parts.push(format!("{}p", limits.max_video_height));
    }
    if parts.is_empty() {
        "no limit".to_owned()
    } else {
        parts.join(", ")
    }
}

/// The line, and the dot in front of it. See the
/// [module documentation](self).
pub(super) fn what_limits(facts: &Facts<'_>) -> (Health, String) {
    let Some(stats) = facts.stats else {
        return (Health::Good, "No numbers yet".to_owned());
    };
    if stats.holding {
        return (
            Health::Fair,
            "On hold: the server refused its frames".to_owned(),
        );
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
            return (
                Health::Good,
                "What you share stands still: there is nothing new to send".to_owned(),
            );
        }
        if screen && stats.moving_share < SHORT && !short(stats.fps_moving) {
            return (
                Health::Good,
                format!(
                    "What you share stood still for {still_part:.0} % of the last second: {:.0} fps while it moves",
                    stats.fps_moving
                ),
            );
        }
        if short(stats.fps_delivered) {
            return if screen {
                (
                    Health::Good,
                    format!(
                        "The source: what you share changes only {:.0} times a second; you asked for {} fps",
                        stats.fps_delivered, stats.target_fps
                    ),
                )
            } else {
                (
                    Health::Fair,
                    format!(
                        "The source: your camera gives only {:.0} pictures a second; you asked for {} fps",
                        stats.fps_delivered, stats.target_fps
                    ),
                )
            };
        }
        return (
            Health::Fair,
            format!(
                "The pacer: the source gives {:.0} pictures a second in bursts, and {:.0} of {} fps can go on",
                stats.fps_delivered, stats.fps_captured, stats.target_fps
            ),
        );
    }

    // The encoder. The connection holding frames back before it (its
    // admission) is not the encoder's doing.
    let connection_holds = stats.controller.bitrate_bps < stats.target_bitrate_bps;
    if stats.encoder.is_none() && stats.frames_paced > 0 {
        return (
            Health::Fair,
            "The encoder: none could be made on this device".to_owned(),
        );
    }
    let interval_us = 1_000_000 / i64::from(stats.target_fps.max(1));
    if stats.encode_mean_us > interval_us {
        return (
            Health::Fair,
            format!(
                "The encoder: {:.1} ms a picture is too slow for {} fps",
                stats.encode_mean_us as f64 / 1000.0,
                stats.target_fps
            ),
        );
    }
    let sent_short = stats.fps_captured > 0.0 && stats.fps_sent < stats.fps_captured * SHORT;
    if sent_short && !connection_holds {
        return (
            Health::Fair,
            format!(
                "The encoder: {:.0} of the {:.0} fps it is given come out",
                stats.fps_sent, stats.fps_captured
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
                (true, true) => format!(
                    "The server refused more: sent at up to {sent} and {} fps",
                    ceiling.fps
                ),
                (true, false) => {
                    format!("The server refused a higher bitrate: sent at up to {sent}")
                }
                (false, _) => format!(
                    "The server refused a higher frame rate: sent at up to {} fps",
                    ceiling.fps
                ),
            },
        );
    }

    // The connection.
    if connection_holds {
        return (
            Health::Fair,
            format!(
                "The connection: the encoder is held at {} of {}",
                bitrate_words(stats.controller.bitrate_bps),
                bitrate_words(stats.target_bitrate_bps)
            ),
        );
    }

    // The viewers.
    if facts.asked_lately >= ASKED_OFTEN {
        return (
            Health::Fair,
            format!(
                "A viewer keeps asking for whole pictures: {} times in the last {ASKED_WINDOW} s",
                facts.asked_lately
            ),
        );
    }
    (Health::Good, "Nothing holds this share back".to_owned())
}

#[cfg(test)]
mod tests {
    use parties_core::video::ShareSettings;
    use parties_core::{AppliedSettings, ShareSound};

    use super::*;

    /// A share of a screen that asks for 60 fps and 20 Mbit/s.
    fn asked() -> ShareSettings {
        ShareSettings {
            fps: 60,
            bitrate_bps: 20_000_000,
            ..ShareSettings::screen()
        }
    }

    fn share(limits: &RoleLimits) -> Share {
        let settings = asked();
        Share {
            kind: VideoKind::Screen,
            source: parties_core::ShareSource::Screen { id: 1 },
            settings,
            applied: AppliedSettings {
                fps: settings.fps.min(limits.max_video_fps),
                bitrate_bps: settings
                    .bitrate_bps
                    .min(limits.max_video_bitrate.saturating_mul(1000)),
                max_height: limits.max_video_height.min(65_534),
            },
            phase: parties_core::SharePhase::Live,
            track_id: Some(9),
            sound: ShareSound::Off,
        }
    }

    /// A share that runs as it was asked: 60 fps from a source that
    /// delivers 144, the encoder at its ceiling.
    fn healthy(ceiling_bps: u32) -> SendStats {
        let mut stats = SendStats {
            target_fps: 60,
            target_bitrate_bps: ceiling_bps,
            fps_delivered: 144.0,
            fps_captured: 60.0,
            fps_moving: 60.0,
            moving_share: 1.0,
            fps_sent: 60.0,
            frames_delivered: 14_400,
            frames_paced: 6_000,
            encode_mean_us: 2_400,
            encoder: Some(parties_encdec::EncoderInfo {
                backend: parties_encdec::Backend::Nvenc,
                codec: parties_encdec::Codec::Av1,
                width: 1920,
                height: 1080,
            }),
            ..SendStats::default()
        };
        stats.controller.bitrate_bps = ceiling_bps;
        stats
    }

    fn line(stats: &SendStats, limits: &RoleLimits) -> (Health, String) {
        let share = share(limits);
        what_limits(&Facts {
            kind: VideoKind::Screen,
            stats: Some(stats),
            share: Some(&share),
            ceiling: None,
            limits,
            height_held: None,
            asked_lately: 0,
        })
    }

    #[test]
    fn nothing_holds_a_share_that_runs_as_it_was_asked() {
        assert_eq!(
            line(&healthy(20_000_000), &RoleLimits::UNLIMITED),
            (Health::Good, "Nothing holds this share back".to_owned())
        );
        let none = what_limits(&Facts {
            kind: VideoKind::Screen,
            stats: None,
            share: None,
            ceiling: None,
            limits: &RoleLimits::UNLIMITED,
            height_held: None,
            asked_lately: 0,
        });
        assert_eq!(none, (Health::Good, "No numbers yet".to_owned()));
    }

    #[test]
    fn a_source_that_gives_half_the_frames_is_what_holds_the_share() {
        // The card said "Nothing holds this share back" to this.
        let mut stats = healthy(20_000_000);
        stats.fps_delivered = 30.0;
        stats.fps_captured = 30.0;
        stats.fps_moving = 30.0;
        stats.fps_sent = 30.0;
        assert_eq!(
            line(&stats, &RoleLimits::UNLIMITED),
            (
                Health::Good,
                "The source: what you share changes only 30 times a second; you asked for 60 fps"
                    .to_owned()
            )
        );
        // It is named before the limit of the roles, which holds too.
        assert_eq!(
            line(&stats, &RoleLimits::EVERYONE_DEFAULT).1,
            "The source: what you share changes only 30 times a second; you asked for 60 fps"
        );
        let share = share(&RoleLimits::UNLIMITED);
        let camera = what_limits(&Facts {
            kind: VideoKind::Camera,
            stats: Some(&stats),
            share: Some(&share),
            ceiling: None,
            limits: &RoleLimits::UNLIMITED,
            height_held: None,
            asked_lately: 0,
        });
        assert_eq!(
            camera,
            (
                Health::Fair,
                "The source: your camera gives only 30 pictures a second; you asked for 60 fps"
                    .to_owned()
            )
        );
        // A camera does not "stand still": one that gives nothing gives
        // no pictures, and is said so.
        let mut dark = stats;
        dark.fps_delivered = 0.0;
        dark.fps_captured = 0.0;
        dark.moving_share = 0.0;
        let camera = what_limits(&Facts {
            kind: VideoKind::Camera,
            stats: Some(&dark),
            share: Some(&share),
            ceiling: None,
            limits: &RoleLimits::UNLIMITED,
            height_held: None,
            asked_lately: 0,
        });
        assert_eq!(
            camera.1,
            "The source: your camera gives only 0 pictures a second; you asked for 60 fps"
        );
    }

    #[test]
    fn a_source_that_stands_still_part_of_the_time_is_as_fast_as_it_moves() {
        // The owner's log: 95.7 delivered, 42.0 paced, of a window that
        // moved for seven tenths of the second.
        let mut stats = healthy(20_000_000);
        stats.fps_delivered = 95.7;
        stats.fps_captured = 42.0;
        stats.fps_sent = 42.0;
        stats.moving_share = 0.7;
        stats.fps_moving = 60.0;
        assert_eq!(
            line(&stats, &RoleLimits::UNLIMITED),
            (
                Health::Good,
                "What you share stood still for 30 % of the last second: 60 fps while it moves"
                    .to_owned()
            )
        );
        // The same counts of a source that never stood still: its
        // pictures come in bursts, and the pacer is where they are lost.
        stats.moving_share = 1.0;
        stats.fps_moving = 42.0;
        assert_eq!(
            line(&stats, &RoleLimits::UNLIMITED),
            (
                Health::Fair,
                "The pacer: the source gives 96 pictures a second in bursts, and 42 of 60 fps can go on"
                    .to_owned()
            )
        );
        // And one that does not move at all.
        stats.moving_share = 0.0;
        stats.fps_moving = 0.0;
        stats.fps_delivered = 0.0;
        stats.fps_captured = 0.0;
        assert_eq!(
            line(&stats, &RoleLimits::UNLIMITED),
            (
                Health::Good,
                "What you share stands still: there is nothing new to send".to_owned()
            )
        );
    }

    #[test]
    fn the_encoder_is_named_when_it_is_too_slow_or_missing() {
        let mut stats = healthy(20_000_000);
        stats.encode_mean_us = 21_300;
        stats.fps_sent = 45.0;
        assert_eq!(
            line(&stats, &RoleLimits::UNLIMITED),
            (
                Health::Fair,
                "The encoder: 21.3 ms a picture is too slow for 60 fps".to_owned()
            )
        );
        let mut stats = healthy(20_000_000);
        stats.fps_sent = 40.0;
        assert_eq!(
            line(&stats, &RoleLimits::UNLIMITED).1,
            "The encoder: 40 of the 60 fps it is given come out"
        );
        let mut stats = healthy(20_000_000);
        stats.encoder = None;
        assert_eq!(
            line(&stats, &RoleLimits::UNLIMITED).1,
            "The encoder: none could be made on this device"
        );
    }

    #[test]
    fn the_limit_of_the_roles_is_said_in_words() {
        // Asked for 20 Mbit/s, a member's roles allow 12.
        let limits = RoleLimits::EVERYONE_DEFAULT;
        assert_eq!(
            line(&healthy(12_000_000), &limits),
            (
                Health::Fair,
                "Your roles allow 12 Mbps; you asked for 20 Mbps".to_owned()
            )
        );
        let slow = RoleLimits {
            max_video_fps: 30,
            ..RoleLimits::UNLIMITED
        };
        let mut stats = healthy(20_000_000);
        stats.target_fps = 30;
        stats.fps_captured = 30.0;
        stats.fps_sent = 30.0;
        assert_eq!(
            line(&stats, &slow).1,
            "Your roles allow 30 fps; you asked for 60 fps"
        );
        let both = RoleLimits {
            max_video_fps: 30,
            max_video_bitrate: 2_500,
            ..RoleLimits::UNLIMITED
        };
        stats.target_bitrate_bps = 2_500_000;
        stats.controller.bitrate_bps = 2_500_000;
        assert_eq!(
            line(&stats, &both).1,
            "Your roles allow 2.5 Mbps and 30 fps; you asked for 20 Mbps and 60 fps"
        );
        // The height alone.
        let low = RoleLimits {
            max_video_height: 720,
            ..RoleLimits::UNLIMITED
        };
        let free = share(&RoleLimits::UNLIMITED);
        let share = share(&low);
        let stats = healthy(20_000_000);
        let held = what_limits(&Facts {
            kind: VideoKind::Screen,
            stats: Some(&stats),
            share: Some(&share),
            ceiling: None,
            limits: &low,
            height_held: Some(1440),
            asked_lately: 0,
        });
        assert_eq!(held.1, "Your roles allow 720p; what you share is 1440p");
        // A share without a limit of its height says no such thing,
        // whatever it is told was captured.
        assert_eq!(
            role_limit_words(&free, &RoleLimits::UNLIMITED, Some(1440)),
            None
        );
    }

    #[test]
    fn the_server_the_connection_and_the_viewers_come_last() {
        let limits = RoleLimits::UNLIMITED;
        let share = share(&limits);
        let stats = healthy(20_000_000);
        let ceiling = ShareCeiling {
            kind: VideoKind::Screen,
            configured: share.applied,
            bitrate_bps: 14_000_000,
            fps: 60,
            refusals: 1,
        };
        let facts = Facts {
            kind: VideoKind::Screen,
            stats: Some(&stats),
            share: Some(&share),
            ceiling: Some(&ceiling),
            limits: &limits,
            height_held: None,
            asked_lately: 7,
        };
        assert_eq!(
            what_limits(&facts),
            (
                Health::Fair,
                "The server refused a higher bitrate: sent at up to 14 Mbps".to_owned()
            )
        );
        // The connection holds the encoder below its ceiling.
        let mut held = healthy(20_000_000);
        held.controller.bitrate_bps = 11_900_000;
        held.fps_sent = 40.0;
        let facts = Facts {
            stats: Some(&held),
            ceiling: None,
            ..facts
        };
        assert_eq!(
            what_limits(&facts).1,
            "The connection: the encoder is held at 11.9 Mbps of 20 Mbps"
        );
        // Nothing else: the viewers who keep asking.
        let facts = Facts {
            stats: Some(&stats),
            ..facts
        };
        assert_eq!(
            what_limits(&facts).1,
            "A viewer keeps asking for whole pictures: 7 times in the last 10 s"
        );
        let facts = Facts {
            asked_lately: 4,
            ..facts
        };
        assert_eq!(what_limits(&facts).1, "Nothing holds this share back");
        // A hold of the server is said before everything.
        let mut holding = stats;
        holding.holding = true;
        holding.fps_delivered = 0.0;
        let facts = Facts {
            stats: Some(&holding),
            ..facts
        };
        assert_eq!(
            what_limits(&facts),
            (
                Health::Fair,
                "On hold: the server refused its frames".to_owned()
            )
        );
    }

    #[test]
    fn a_limit_that_is_none_is_never_a_number() {
        assert_eq!(role_limits_words(&RoleLimits::UNLIMITED), "no limit");
        assert_eq!(
            role_limits_words(&RoleLimits::EVERYONE_DEFAULT),
            "60 fps, 12.0 Mbps, 1440p"
        );
        let no_height = RoleLimits {
            max_video_height: u32::MAX,
            ..RoleLimits::EVERYONE_DEFAULT
        };
        assert_eq!(role_limits_words(&no_height), "60 fps, 12.0 Mbps");
        assert_eq!(bitrate_words(640_400), "640 kbps");
        assert_eq!(bitrate_words(2_000_000), "2 Mbps");
        assert_eq!(bitrate_words(2_540_000), "2.5 Mbps");
        assert_eq!(bitrate_words(u32::MAX), "4295 Mbps");
    }
}
