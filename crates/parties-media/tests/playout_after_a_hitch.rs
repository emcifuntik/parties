//! What a viewer makes of a hitch of the sharer's graphics card: the frames
//! captured in it arrive together, and those after it are on time again.

mod common;

use common::{MS, frame_bytes, header};
use parties_media::{VideoReceiveRouter, VideoReceiveRouterConfig, VideoReceiveSink};
use parties_proto::ids::TrackId;
use parties_proto::media::VideoFrameHeader;

const STREAM: TrackId = TrackId(7);

#[derive(Default)]
struct Played {
    frames: Vec<u32>,
    keyframe_requests: usize,
}

impl VideoReceiveSink<Vec<u8>> for Played {
    fn deliver(&mut self, _track: TrackId, header: &VideoFrameHeader, _frame: Vec<u8>) {
        self.frames.push(header.frame_seq);
    }

    fn send_keyframe_request(&mut self, _track: TrackId) {
        self.keyframe_requests += 1;
    }
}

/// None is taken for lost, and the picture is as late as before once the
/// hitch left the window of the playout clock.
#[test]
fn the_late_frames_are_played_and_the_delay_goes_again() {
    for held in [3, 8] {
        let mut played = Played::default();
        let mut router = VideoReceiveRouter::new(VideoReceiveRouterConfig::default());
        router.open(STREAM, None);
        let capture_ms = |seq: u32| 1000 + seq * 16;
        let on_time = |seq: u32| i64::from(capture_ms(seq)) * MS + 40 * MS;
        let released = 20 + held;
        let last = released + 400;
        let mut longest_delay_us = 0;
        for seq in 0..=last {
            // What was captured in the hitch comes with the frame that ends it.
            let now = on_time(if seq < 20 { seq } else { seq.max(released) });
            let header = VideoFrameHeader {
                capture_ts_ms: capture_ms(seq),
                ..header(seq, seq == 0)
            };
            router.on_frame(STREAM, &header, frame_bytes(seq, 32, 0), now, &mut played);
            let _ = router.poll_playout(now, &mut played);
            router.tick(now, |_| false, &mut played);
            longest_delay_us = longest_delay_us.max(router.stats(STREAM).playout_delay_us);
        }
        assert!(longest_delay_us > 0, "{held}: the hitch was seen");
        assert_eq!(router.stats(STREAM).playout_delay_us, 0, "{held}");
        assert_eq!(router.pending_frames(STREAM), 0, "{held}");
        assert_eq!(played.frames, (0..=last).collect::<Vec<u32>>(), "{held}");
        assert_eq!(played.keyframe_requests, 0, "{held}");
    }
}
