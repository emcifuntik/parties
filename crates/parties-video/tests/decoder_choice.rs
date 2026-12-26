//! Which decoder a stream gets, and how it falls back, with decoder doubles
//! registered under the names of the vendor backends: one that cannot be
//! made, one that fails on every frame, one that hands out NV12 as the
//! hardware decoders' system-memory paths do. No graphics card is touched.

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use parties_encdec::{Backend, Codec, CodecSet, DrawingCard, Platform, Registry};
use parties_proto::ids::TrackId;
use parties_video::receive::DECODE_FAILURES_BEFORE_FALLBACK;
use parties_video::{Anew, Codecs, DrawingCardSource, ReceiveConfig, ReceiveDrop, ReceiveStats};
use support::doubles::{DoubleCounters, RelabelledEncoderFactory, Script, ScriptedDecoderFactory};
use support::{
    LinkConfig, Session, Shown, codecs_with, collecting_receive, h264_send, software_codecs,
};

const SIZE: (u32, u32) = (320, 180);
/// How long a test may take on a busy machine to see what it needs: it
/// runs until it has seen it, not for a time.
const LIMIT: Duration = Duration::from_secs(60);
const PSNR_FLOOR_DB: f64 = 30.0;

/// The software codecs plus a scripted decoder under `backend`.
fn with_double(backend: Backend, script: Script) -> (Codecs, Arc<DoubleCounters>) {
    let counters = Arc::new(DoubleCounters::default());
    let codecs = codecs_with(|registry| {
        registry
            .register_decoder(Box::new(ScriptedDecoderFactory {
                backend,
                script,
                counters: Arc::clone(&counters),
            }))
            .expect("the backend is in the chain");
    });
    (codecs, counters)
}

fn start(track: u32, receive_codecs: Codecs) -> Session {
    Session::start(
        h264_send(TrackId(track), 30, 1_500_000),
        software_codecs(),
        collecting_receive(TrackId(track)),
        receive_codecs,
        LinkConfig::clean(u64::from(track), 10_000),
        SIZE,
        60,
    )
}

fn assert_shown_well(shown: &[Shown], what: &str) {
    assert!(shown.len() >= 30, "{what}: {} shown", shown.len());
    for s in shown {
        let db = s
            .psnr_db
            .unwrap_or_else(|| panic!("{what}: picture {} carries its index", s.frame_seq));
        assert!(
            db >= PSNR_FLOOR_DB,
            "{what}: picture {} at {db:.1} dB",
            s.frame_seq
        );
    }
}

/// A stream of "H.265", which is OpenH264 relabelled, on the track of
/// `receive`.
fn start_h265(
    made: &Arc<DoubleCounters>,
    receive: ReceiveConfig,
    receive_codecs: Codecs,
) -> Session {
    let send_codecs = codecs_with(|registry| {
        registry
            .register_encoder(Box::new(RelabelledEncoderFactory {
                counters: Arc::clone(made),
            }))
            .expect("the backend is in the chain");
    });
    let mut send = h264_send(receive.track, 30, 1_500_000);
    send.preferred_codec = Codec::H265;
    send.allowed_codecs = CodecSet::of(Codec::H265).with(Codec::H264);
    let link = LinkConfig::clean(u64::from(receive.track.0), 10_000);
    Session::start(send, send_codecs, receive, receive_codecs, link, SIZE, 60)
}

/// A window that draws from the card `low` and takes the newest picture.
fn on_a_card(track: u32, low: u32) -> ReceiveConfig {
    let mut receive = collecting_receive(TrackId(track));
    receive.picture_queue = 1;
    receive.card = Some(DrawingCardSource::new(move || {
        Some(DrawingCard::new((low, 0), true))
    }));
    receive
}

fn finish(session: Session, what: &str) -> (ReceiveStats, Vec<Shown>) {
    let receive = session.receive.stats();
    let shown = session.stop();
    println!("{what}: {receive:?}");
    (receive, shown)
}

#[test]
fn a_hardware_decoder_that_cannot_be_made_is_not_asked_again() {
    let (codecs, counters) = with_double(Backend::Nvdec, Script::CannotBeMade);
    let mut session = start(31, codecs);
    assert!(session.run_until(LIMIT, |shown| shown.len() >= 15));
    // A new size makes a new decoder: the double is not asked again.
    session.set_source_size(256, 144);
    let resized = |shown: &[Shown]| {
        shown.len() >= 30
            && shown
                .iter()
                .filter(|s| (s.width, s.height) == (256, 144))
                .count()
                >= 5
    };
    assert!(session.run_until(LIMIT, resized));
    let (receive, shown) = finish(session, "cannot be made");

    assert_eq!(counters.attempts(), 1, "asked once for the stream");
    assert_eq!(receive.decoders_excluded, 1);
    assert!(receive.decoders_created >= 2, "{receive:?}");
    assert_eq!(receive.decoder.map(|d| d.backend), Some(Backend::OpenH264));
    assert_eq!(
        receive.host_copies, 0,
        "the software decoder copies nothing"
    );
    assert_eq!(receive.drops.get(ReceiveDrop::NoDecoder), 0);
    assert!(shown.iter().any(|s| (s.width, s.height) == (256, 144)));
    assert_shown_well(&shown, "cannot be made");
}

#[test]
fn a_hardware_decoder_that_keeps_failing_gives_way_to_the_next() {
    let (codecs, counters) = with_double(Backend::Nvdec, Script::FailsEveryFrame);
    let mut session = start(32, codecs);
    assert!(session.run_until(LIMIT, |shown| shown.len() >= 30));
    let (receive, shown) = finish(session, "keeps failing");

    let limit = u64::from(DECODE_FAILURES_BEFORE_FALLBACK);
    assert_eq!(
        counters.created(),
        limit,
        "made until it failed {limit} times"
    );
    assert_eq!(counters.failures(), limit);
    assert_eq!(receive.decode_failures, limit);
    assert_eq!(receive.decoders_excluded, 1);
    assert_eq!(receive.decoder.map(|d| d.backend), Some(Backend::OpenH264));
    assert!(receive.drops.get(ReceiveDrop::DecodeFailed) >= limit);
    assert_shown_well(&shown, "keeps failing");
}

#[test]
fn a_software_decoder_is_never_left_out() {
    // The only H.264 decoder is a software one that fails on every frame:
    // it is made again at every keyframe, as the last resort.
    let counters = Arc::new(DoubleCounters::default());
    let mut registry = Registry::new(Platform::Windows);
    registry
        .register_decoder(Box::new(ScriptedDecoderFactory {
            backend: Backend::OpenH264,
            script: Script::FailsEveryFrame,
            counters: Arc::clone(&counters),
        }))
        .expect("OpenH264 is in the chain");
    let registry = Arc::new(registry);
    let mut session = start(33, Codecs::new(Arc::clone(&registry), registry));
    let limit = u64::from(DECODE_FAILURES_BEFORE_FALLBACK);
    let end = Instant::now() + LIMIT;
    while counters.created() <= limit + 1 && Instant::now() < end {
        session.run_for(Duration::from_millis(100));
    }
    // Nothing more arrives; the frame the decoder is failing on is
    // counted by the pipeline once it has failed.
    session.link.stop();
    while session.receive.stats().decode_failures != counters.failures() && Instant::now() < end {
        session.run_for(Duration::from_millis(20));
    }
    let (receive, shown) = finish(session, "software keeps failing");

    assert!(
        counters.created() > limit,
        "made again past the limit: {}",
        counters.created()
    );
    assert_eq!(receive.decoders_excluded, 0);
    assert_eq!(receive.decode_failures, counters.failures());
    assert!(shown.is_empty());
}

#[test]
fn an_h265_stream_no_decoder_takes_is_undecodable_until_the_codec_changes() {
    // The receiver has the software decoders only, and none of them takes
    // H.265: the machine whose hardware decoder went away.
    let made = Arc::new(DoubleCounters::default());
    let receive = collecting_receive(TrackId(35));
    let mut session = start_h265(&made, receive, software_codecs());
    let end = Instant::now() + LIMIT;
    let refused = |receive: &ReceiveStats| {
        receive.frames_received > 0 && receive.drops.get(ReceiveDrop::NoDecoder) > 0
    };
    while !refused(&session.receive.stats()) && Instant::now() < end {
        session.run_for(Duration::from_millis(100));
    }
    let receive = session.receive.stats();
    println!("H.265: {receive:?}");
    assert_eq!(session.receive.undecodable(), Some(Codec::H265));
    assert_eq!(session.receive.input().undecodable(), Some(Codec::H265));
    assert_eq!(receive.undecodable, Some(Codec::H265));
    assert_eq!(receive.decoders_created, 0);
    assert_eq!(receive.decoder, None);
    assert!(receive.frames_received > 0, "{receive:?}");
    assert!(receive.drops.get(ReceiveDrop::NoDecoder) > 0, "{receive:?}");
    // Nothing is left out: there was nothing to leave out.
    assert_eq!(receive.decoders_excluded, 0);
    assert!(session.shown().is_empty(), "nothing is shown");

    // The publisher goes on in H.264, as it does once the room is told
    // that H.265 is withdrawn: a new encoder, which starts with a
    // keyframe, and the stream decodes again.
    session
        .send
        .set_codecs(Codec::H264, CodecSet::of(Codec::H264));
    assert!(session.run_until(LIMIT, |shown| shown.len() >= 30));
    let (receive, shown) = finish(session, "H.265, then H.264");
    assert_eq!(receive.undecodable, None);
    assert_eq!(receive.decoder.map(|d| d.codec), Some(Codec::H264));
    assert_eq!(made.created(), 2, "an encoder for each codec");
    assert!(shown.len() >= 30, "{} shown", shown.len());
    assert_shown_well(&shown, "after the switch");
}

#[test]
fn nv12_pictures_of_a_hardware_decoder_are_shown_and_counted() {
    let (codecs, counters) = with_double(Backend::Nvdec, Script::Nv12);
    // The pictures are taken as a window takes them: the newest one, and
    // no queue of them. A queue that keeps every picture until the test
    // looks at it would keep the pool's buffers for as long as a busy
    // machine keeps the test from looking, which no window does.
    let mut receive = collecting_receive(TrackId(34));
    receive.picture_queue = 1;
    let mut session = Session::start(
        h264_send(TrackId(34), 30, 1_500_000),
        software_codecs(),
        receive,
        codecs,
        LinkConfig::clean(34, 10_000),
        SIZE,
        60,
    );
    session.run_until(Duration::from_secs(60), |shown| shown.len() >= 30);
    let (receive, shown) = finish(session, "NV12");

    assert_eq!(receive.decoder.map(|d| d.backend), Some(Backend::Nvdec));
    assert_eq!(receive.decoders_created, 1);
    assert_eq!(receive.decode_failures, 0);
    assert_eq!(receive.decoders_excluded, 0);
    assert!(receive.pictures_decoded > 0);
    assert_eq!(
        receive.host_copies, receive.pictures_decoded,
        "every picture of the hardware path was copied off the card once"
    );
    assert_eq!(
        counters
            .exhausted
            .load(std::sync::atomic::Ordering::Acquire),
        0,
        "the pipeline gives the pool's buffers back"
    );
    assert_shown_well(&shown, "NV12");
}

#[test]
fn what_draws_has_the_decoder_made_anew_at_a_keyframe() {
    let (codecs, counters) = with_double(Backend::Nvdec, Script::Nv12);
    // The card that draws, asked for every decoder.
    let card = Arc::new(AtomicU32::new(1));
    let asked = Arc::clone(&card);
    let mut receive = collecting_receive(TrackId(36));
    receive.picture_queue = 1;
    receive.card = Some(DrawingCardSource::new(move || {
        Some(DrawingCard::new((asked.load(Ordering::Acquire), 0), true))
    }));
    let mut session = Session::start(
        h264_send(TrackId(36), 30, 1_500_000),
        software_codecs(),
        receive,
        codecs,
        LinkConfig::clean(36, 10_000),
        SIZE,
        60,
    );
    let on = |low| Some(DrawingCard::new((low, 0), true));
    let made = |session: &mut Session, count: u64| {
        let end = Instant::now() + LIMIT;
        while counters.created() < count && Instant::now() < end {
            session.run_for(Duration::from_millis(20));
        }
        let shown = session.shown().len();
        assert!(session.run_until(LIMIT, |now| now.len() >= shown + 10));
    };
    made(&mut session, 1);
    // Another card draws now: nothing changes until what draws says so.
    card.store(2, Ordering::Release);
    session.run_for(Duration::from_millis(100));
    assert_eq!(counters.cards(), [on(1)]);
    let keyframes = session.receive.stats().keyframes_received;
    session.receive.latest().ask_anew(Anew::OnThisCard);
    made(&mut session, 2);
    assert_eq!(counters.cards(), [on(1), on(2)]);
    assert!(
        session.receive.stats().keyframes_received > keyframes,
        "a keyframe was asked for: the stream has none of its own so soon"
    );
    // The card's pictures cannot be drawn: in memory from now on, for a
    // decoder that is made for another reason too.
    session.receive.latest().ask_anew(Anew::InMemory);
    made(&mut session, 3);
    session.set_source_size(256, 144);
    made(&mut session, 4);
    let (receive, shown) = finish(session, "made anew");
    assert_eq!(counters.cards(), [on(1), on(2), None, None]);
    assert_eq!(receive.decode_failures, 0);
    assert_eq!(receive.drops.get(ReceiveDrop::NoDecoder), 0);
    assert_shown_well(&shown, "made anew");
}

/// Nothing but the card is wrong: the same decoder is made again without it,
/// which counts for H.265, that has no other here.
#[test]
fn a_decoder_that_cannot_leave_its_pictures_on_the_card_is_made_again_without_it() {
    let (codecs, counters) = with_double(Backend::Nvdec, Script::NotOnTheCard);
    let mut session = start_h265(&Arc::default(), on_a_card(37, 1), codecs);
    assert!(session.run_until(LIMIT, |shown| shown.len() >= 30));
    let card = Some(DrawingCard::new((1, 0), true));
    assert_eq!(counters.cards(), [card, None], "made again once");
    // The stream goes on in memory, whatever a decoder is made for.
    session.set_source_size(256, 144);
    assert!(session.run_until(LIMIT, |shown| {
        shown.iter().any(|s| (s.width, s.height) == (256, 144))
    }));
    let (receive, shown) = finish(session, "not on the card");

    assert_eq!(counters.cards(), [card, None, None]);
    assert_eq!(counters.failures(), 1);
    assert_eq!(receive.decode_failures, 0, "no failure of the backend");
    assert_eq!(receive.decoders_excluded, 0);
    assert_eq!(receive.undecodable, None);
    let decoder = receive.decoder.map(|d| (d.backend, d.codec));
    assert_eq!(decoder, Some((Backend::Nvdec, Codec::H265)));
    assert_shown_well(&shown, "not on the card");
}

/// Without a card the excuse is one no more: a decoder that goes on with it
/// gives way as any that keeps failing, and is not made for ever.
#[test]
fn a_decoder_that_blames_a_card_it_was_not_told_of_gives_way() {
    let (codecs, counters) = with_double(Backend::Nvdec, Script::NeverOnACard);
    let mut session = Session::start(
        h264_send(TrackId(38), 30, 1_500_000),
        software_codecs(),
        on_a_card(38, 1),
        codecs,
        LinkConfig::clean(38, 10_000),
        SIZE,
        60,
    );
    assert!(session.run_until(LIMIT, |shown| shown.len() >= 30));
    let (receive, shown) = finish(session, "blames the card");

    let limit = u64::from(DECODE_FAILURES_BEFORE_FALLBACK);
    assert_eq!(counters.created(), 1 + limit);
    assert_eq!(receive.decode_failures, limit);
    assert_eq!(receive.decoders_excluded, 1);
    assert_eq!(receive.decoder.map(|d| d.backend), Some(Backend::OpenH264));
    assert_shown_well(&shown, "blames the card");
}
