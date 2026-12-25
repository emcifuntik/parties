//! A hitch of the graphics card, through the real send pipeline: something
//! else holds the card for a moment, and the frames given to the encoder
//! meanwhile are done all at once afterwards. All of them go out then, in
//! order, and the share is as late as before the hitch; also when the
//! window stands still and no further frame comes.
//!
//! All fakes ([`support::held_card`]). Real time; nothing here loads the
//! machine, and no test has to be in time: what must happen at a certain
//! frame happens on the threads of the pipeline.

mod support;

use std::sync::atomic::Ordering;
use std::time::Duration;

use parties_encdec::limits::MAX_QUEUED_OUTPUTS;
use parties_media::{
    ConnectionStatsSample, SEND_DEFAULT_RTT_US, SEND_QUEUE_BUDGET_MS, VIDEO_DEFAULT_BITRATE,
};
use parties_video::SendDrop;
use parties_video::clock::now_us;
use parties_video::limits::ENCODE_TICK;
use parties_video::refusal::REFUSAL_HOLD_US;
use support::held_card::{After, Answers, BOTH, Share, lock};

/// Statistics of everything that happened until now.
fn with_new_statistics(share: &Share) {
    let now = now_us();
    share.until("new statistics", |share| share.pipeline.stats().at_us > now);
}

#[test]
fn what_a_hitch_left_goes_out_at_once_and_the_share_is_as_late_as_before() {
    for hears in BOTH {
        for (fps, frames) in [(60, 3), (60, 6), (15, 3), (15, 5)] {
            let what = format!("{hears:?}, {fps} a second, {frames} frames");
            let share = Share::start(hears, fps);
            let released = share.hitch(frames, After::TheCardIsFree) + frames;
            share.until(&what, |share| share.given().len() >= released + 20);
            share.everything_is_out(&what);
            // How many frames had gone in after each when it came out.
            let late = share.sent()[released..]
                .iter()
                .zip(released + 1..)
                .map(|(frame, place)| frame.given - place)
                .max();
            assert!(late <= Some(1), "{what}: {late:?} frames late");
            // Nothing of it is taken for a loss, or for a jam of the path.
            with_new_statistics(&share);
            let stats = share.pipeline.stats();
            assert_eq!(stats.keyframes_sent, 1, "{what}");
            for reason in [
                SendDrop::Admission,
                SendDrop::EncodeFailed,
                SendDrop::EncoderSkipped,
            ] {
                assert_eq!(stats.drops.get(reason), 0, "{what}: {stats:?}");
            }
            assert_eq!(stats.frames_encoded, stats.frames_submitted, "{what}");
        }
    }
}

#[test]
fn the_last_pictures_of_a_window_that_stopped_in_a_hitch_come_without_another() {
    for hears in BOTH {
        let what = format!("{hears:?}");
        let share = Share::start(hears, 30);
        let before = share.hitch(4, After::TheWindowStops);
        let last = share.stop_the_window();
        // The card is held for a while longer, and no frame comes.
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(share.sent().len(), before, "{what}: nothing is done yet");
        share.world.busy.store(false, Ordering::Release);
        let released_us = now_us();
        share.everything_is_out(&what);
        let given = share.given();
        assert_eq!(given.last(), Some(&last), "{what}: no picture came again");
        let took_us = share.sent()[given.len() - 1].at_us - released_us;
        println!("{what}: the last picture {took_us} us after the card was free");
        assert!(took_us < 500_000, "{what}: {took_us} us");

        // The share is at rest: it asks on the turns it makes anyway.
        let from_us = now_us();
        let asked = share.world.asked.load(Ordering::Acquire);
        std::thread::sleep(Duration::from_millis(500));
        let asked = share.world.asked.load(Ordering::Acquire) - asked;
        let turns = (now_us() - from_us) / ENCODE_TICK.as_micros() as i64;
        assert!(asked as i64 <= turns + 2, "{what}: {asked} in {turns}");
    }
}

#[test]
fn a_hitch_too_long_for_the_queue_ends_in_a_keyframe_also_of_a_still_window() {
    for hears in BOTH {
        let what = format!("{hears:?}");
        let share = Share::start(hears, 60);
        let before = share.hitch(MAX_QUEUED_OUTPUTS + 3, After::TheWindowStops);
        let last = share.stop_the_window();
        assert_eq!(share.sent().len(), before, "{what}: nothing is done yet");
        share.world.busy.store(false, Ordering::Release);
        let keyframe = |share: &Share| {
            let sent = share.sent();
            sent[before..].iter().position(|frame| frame.keyframe)
        };
        share.until(&what, |share| keyframe(share).is_some());
        // The oldest were given up, and the last picture came again.
        let sent = &share.sent()[before..];
        let (late, again) = sent.split_at(keyframe(&share).expect("it came"));
        let late: Vec<u32> = late.iter().map(|frame| frame.capture_ms).collect();
        let given = &share.given()[..again[0].given - 1];
        assert_eq!(late, given[given.len() - MAX_QUEUED_OUTPUTS..], "{what}");
        assert_eq!(late.last(), Some(&last), "{what}");
        assert!(again[0].capture_ms > last, "{what}");
        assert_eq!(share.pipeline.refusal_episodes(), 0, "{what}");
    }
}

#[test]
fn a_keyframe_that_comes_late_is_not_asked_for_again() {
    for hears in BOTH {
        let what = format!("{hears:?}");
        let share = Share::start(hears, 60);
        share.everything_is_out(&what);
        // A viewer comes to the still window while the card is held: the
        // picture is given again, and its call ends without a unit.
        std::thread::sleep(Duration::from_millis(1100));
        let before = share.sent().len();
        share.hitch_from_the_next(1, After::TheCardIsFree);
        let _ = share.pipeline.request_keyframe();
        assert_eq!(share.hitch_is_over(), before, "{what}");
        share.until(&what, |share| share.sent().len() > before);
        let answer = share.sent()[before];
        assert!(answer.keyframe, "{what}: {answer:?}");
        // From then on none is asked for.
        std::thread::sleep(Duration::from_millis(400));
        let asked = lock(&share.world.keyframes_asked).clone();
        assert!(
            asked.iter().all(|index| *index < answer.given),
            "{what}: {asked:?}, {answer:?}"
        );
    }
}

#[test]
fn the_picture_after_a_burst_is_not_lost_to_it() {
    /// A tenth of a second of the bitrate.
    const FRAME: usize = VIDEO_DEFAULT_BITRATE as usize / 80;
    for hears in BOTH {
        let what = format!("{hears:?}");
        let share = Share::start(hears, 60);
        // With a round trip of 400 ms, 520 ms of the bitrate may be under
        // way. The burst is 600, and none of it is acknowledged before the
        // next picture has gone in.
        share.pipeline.on_connection_stats(ConnectionStatsSample {
            rtt_us: 400_000,
            ..ConnectionStatsSample::default()
        });
        *lock(&share.world.answers) = Answers::WithTheNext;
        share.world.frame_bytes.store(FRAME, Ordering::Release);
        let released = share.hitch(6, After::TheCardIsFree) + 6;
        share.until("a picture after the burst", |share| {
            share.given().len() > released + 1
        });
        // The window stops, and its last picture arrives.
        share.everything_is_out(&what);
        with_new_statistics(&share);
        let refused = share.pipeline.stats().drops.get(SendDrop::Admission);
        assert_eq!(refused, 0, "{what}");
    }
}

#[test]
fn a_share_that_keeps_up_is_no_burst_and_is_refused_at_the_usual_allowance() {
    /// 20 ms of the bitrate.
    const FRAME: usize = VIDEO_DEFAULT_BITRATE as usize / 8 / 50;
    let allowed_ms = SEND_DEFAULT_RTT_US / 1_000 + SEND_QUEUE_BUDGET_MS;
    let allowed = (VIDEO_DEFAULT_BITRATE / 8 / 1_000 * allowed_ms) as usize;
    for hears in BOTH {
        let what = format!("{hears:?}");
        let share = Share::start(hears, 60);
        // The connection takes nothing more. The encoder gives one unit for
        // each frame, and they pile up.
        *lock(&share.world.answers) = Answers::Never;
        share.world.frame_bytes.store(FRAME, Ordering::Release);
        share.until("many frames refused", |share| {
            share.pipeline.stats().drops.get(SendDrop::Admission) >= 60
        });
        let sent = share.sent();
        let under_way = sent.iter().map(|frame| frame.bytes);
        let under_way: usize = under_way.filter(|bytes| *bytes >= FRAME).sum();
        let most = allowed + sent.last().expect("frames").bytes;
        assert!(under_way > allowed / 2, "{what}: {under_way} of {allowed}");
        assert!(under_way <= most, "{what}: {under_way} of {allowed}");
    }
}

#[test]
fn the_last_picture_comes_also_when_the_encoder_is_made_anew_with_it_inside() {
    for hears in BOTH {
        let what = format!("{hears:?}");
        let share = Share::start(hears, 30);
        let _ = share.hitch(4, After::TheWindowStops);
        let last = share.stop_the_window();
        share.world.wants_anew.store(true, Ordering::Release);
        share.until("another encoder", |share| {
            !share.world.wants_anew.load(Ordering::Acquire)
        });
        share.world.busy.store(false, Ordering::Release);
        share.until(&what, |share| {
            let mut sent = share.sent().into_iter();
            sent.any(|frame| frame.keyframe && frame.capture_ms >= last)
        });
    }
}

#[test]
fn what_comes_late_into_a_hold_is_not_sent() {
    for hears in BOTH {
        let what = format!("{hears:?}");
        let share = Share::start(hears, 30);
        let before = share.hitch(4, After::TheWindowStops);
        let _ = share.stop_the_window();
        // The server refused the last frame that was sent.
        let refused = share.sent()[before - 1].seq;
        share.pipeline.on_refusal_reported(refused);
        share.until("the hold", |share| share.pipeline.refusal_episodes() == 1);
        share.world.busy.store(false, Ordering::Release);
        share.world.moving.store(true, Ordering::Release);
        share.until("the keyframe after it", |share| share.sent().len() > before);
        let next = share.sent()[before];
        assert!(next.keyframe, "{what}: {next:?}");
        let waited_us = next.at_us - share.pipeline.refusal_episode_us();
        assert!(waited_us > REFUSAL_HOLD_US / 2, "{what}: {waited_us} us");
        // The late ones keep their numbers: viewers see that they miss.
        assert!(next.seq >= before as u32 + 4, "{what}: {next:?}");
        assert_eq!(share.pipeline.refusal_episodes(), 1, "{what}");
    }
}
