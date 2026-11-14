//! Starting and stopping pipelines leaves no thread behind. In a binary of
//! its own, because the count of live threads is process-wide and the other
//! tests run in parallel.

mod support;

use std::time::Duration;

use parties_proto::ids::TrackId;
use parties_video::source::synthetic::SyntheticSource;
use parties_video::{ReceiveConfig, ReceivePipeline, SendPipeline, live_threads};
use support::{Link, LinkConfig, RequestRelay, h264_send, software_codecs};

#[test]
fn start_and_stop_a_hundred_times_without_leaking_threads() {
    let codecs = software_codecs();
    let mut frames = 0_u64;
    for round in 0..100_u32 {
        let track = TrackId(round + 1);
        let relay = RequestRelay::new();
        let receive = ReceivePipeline::start(
            ReceiveConfig::new(track),
            codecs.clone(),
            Box::new(relay.clone()),
        )
        .expect("starts");
        let mut link = Link::new(LinkConfig::clean(u64::from(round), 1_000), receive.input());
        let send = SendPipeline::start(
            h264_send(track, 30, 1_000_000),
            Box::new(SyntheticSource::new(160, 96, 60)),
            codecs.clone(),
            Box::new(link.transport()),
        )
        .expect("starts");
        relay.connect(send.handle());
        assert_eq!(live_threads(), 4);
        // Some rounds stop at once, some after frames went through, and
        // the order of the stops varies.
        if round % 3 != 0 {
            std::thread::sleep(Duration::from_millis(u64::from(round % 5) * 15));
        }
        if round % 2 == 0 {
            drop(send);
            link.stop();
            frames += receive.latest().generation();
            drop(receive);
        } else {
            frames += receive.latest().generation();
            drop(receive);
            drop(send);
            drop(link);
        }
        assert_eq!(live_threads(), 0, "round {round}");
    }
    println!("{frames} pictures were shown in 100 rounds");
    assert!(frames > 0, "pictures were shown in some rounds");
}
