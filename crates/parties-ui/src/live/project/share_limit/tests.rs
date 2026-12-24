//! The line for shares that are held in every way there is.

use parties_core::video::ShareSettings;
use parties_core::{AppliedSettings, KeepingUp, ShareSound};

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
        keeping_up: KeepingUp::default(),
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
    let limits =
        RoleLimits::EVERYONE_DEFAULT.with(parties_perm::LimitKind::MaxVideoBitrate, 12_000);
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
        "60 fps, 40.0 Mbps, 2160p"
    );
    let no_height = RoleLimits {
        max_video_height: u32::MAX,
        ..RoleLimits::EVERYONE_DEFAULT
    };
    assert_eq!(role_limits_words(&no_height), "60 fps, 40.0 Mbps");
    assert_eq!(bitrate_words(640_400), "640 kbps");
    assert_eq!(bitrate_words(2_000_000), "2 Mbps");
    assert_eq!(bitrate_words(2_540_000), "2.5 Mbps");
    assert_eq!(bitrate_words(u32::MAX), "4295 Mbps");
}

#[test]
fn a_computer_that_does_not_keep_up_is_said_through_a_good_second() {
    // The last second was as it should be, or its source was slow with
    // the rest: the share has fallen behind all the same.
    let mut slow_source = healthy(20_000_000);
    slow_source.fps_delivered = 21.0;
    slow_source.fps_captured = 21.0;
    let mut share = share(&RoleLimits::UNLIMITED);
    share.keeping_up = KeepingUp {
        behind: true,
        notices: 1,
    };
    for stats in [healthy(20_000_000), slow_source] {
        let line = |share: &Share, stats: &SendStats| {
            what_limits(&Facts {
                kind: VideoKind::Screen,
                stats: Some(stats),
                share: Some(share),
                ceiling: None,
                limits: &RoleLimits::EVERYONE_DEFAULT,
                height_held: None,
                asked_lately: 0,
            })
        };
        let said = "This computer: it is too busy, and pictures wait too long before they are sent";
        assert_eq!(line(&share, &stats), (Health::Fair, said.to_owned()));
        // A share on hold sends nothing at all: that is said first.
        let held = SendStats {
            holding: true,
            ..stats
        };
        assert_eq!(
            line(&share, &held).1,
            "On hold: the server refused its frames"
        );
    }
}
