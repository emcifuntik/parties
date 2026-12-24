//! What of a stream becomes a crash report: a decoder or an encoder that
//! worked and then kept failing, once; one that this computer does not have,
//! never. The backends are doubles, no graphics card is touched.
//!
//! There is one reporter in a process, so this file has one test. The
//! address the reports go to is a port of this machine nobody listens on.

mod support;

use std::net::TcpListener;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use parties_crash::{Program, Setup};
use parties_encdec::{Backend, Codec, CodecSet};
use parties_proto::ids::TrackId;
use parties_video::{Codecs, ReceiveDrop, SendConfig, SendDrop};
use support::doubles::{
    DoubleCounters, FailingEncoderFactory, Failure, RelabelledEncoderFactory, Script,
    ScriptedDecoderFactory,
};
use support::{LinkConfig, Session, codecs_with, collecting_receive, h264_send, software_codecs};

const LIMIT: Duration = Duration::from_secs(60);

fn session(send: SendConfig, encoders: Codecs, decoders: Codecs) -> Session {
    let track = send.track;
    Session::start(
        send,
        encoders,
        collecting_receive(track),
        decoders,
        LinkConfig::clean(u64::from(track.0), 10_000),
        (320, 180),
        60,
    )
}

/// Codecs with a decoder under the name of NVDEC.
fn with_decoder(script: Script) -> Codecs {
    codecs_with(|registry| {
        let double = ScriptedDecoderFactory {
            backend: Backend::Nvdec,
            script,
            counters: Arc::new(DoubleCounters::default()),
        };
        registry
            .register_decoder(Box::new(double))
            .expect("the backend is in the chain");
    })
}

/// A stream of a codec that only the sender claims to have.
fn only(track: u32, codec: Codec) -> SendConfig {
    let mut send = h264_send(TrackId(track), 30, 1_500_000);
    send.preferred_codec = codec;
    send.allowed_codecs = CodecSet::of(codec);
    send
}

/// What the reports that wait say went wrong.
fn reports(folder: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(folder).expect("the folder").flatten();
    let mut said: Vec<String> = entries
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ending| ending == "report"))
        .map(|path| std::fs::read_to_string(path).expect("a report"))
        .map(|text| {
            let line = text.lines().find(|line| line.starts_with("given-up "));
            line.expect("a part that gave up").to_owned()
        })
        .collect();
    said.sort();
    said
}

#[test]
fn what_fails_is_reported_once_and_what_is_not_there_never() {
    let temp = tempfile::tempdir().expect("a directory");
    let folder = temp.path().join("crash-reports");
    let nobody = TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = nobody.local_addr().expect("its number").port();
    drop(nobody);
    let started = parties_crash::start(&Setup {
        program: Program::Client,
        version: "2.0.1",
        channel: "stable",
        dsn: Some(&format!("http://0a1b@127.0.0.1:{port}/1")),
        folder: folder.clone(),
        enabled: true,
    });
    assert!(started.expect("started"));

    // A decoder that is registered and cannot be made on this computer.
    let h264 = |track| h264_send(TrackId(track), 30, 1_500_000);
    let missing = with_decoder(Script::CannotBeMade);
    let mut stream = session(h264(41), software_codecs(), missing);
    assert!(stream.run_until(LIMIT, |shown| shown.len() >= 5));
    stream.stop();
    // A codec no decoder takes.
    let encoders = codecs_with(|registry| {
        let relabelled = RelabelledEncoderFactory {
            counters: Arc::new(DoubleCounters::default()),
        };
        registry
            .register_encoder(Box::new(relabelled))
            .expect("the backend is in the chain");
    });
    let mut stream = session(only(42, Codec::H265), encoders, software_codecs());
    let is_refused = |stream: &Session| {
        let drops = stream.receive.stats().drops;
        drops.get(ReceiveDrop::NoDecoder) > 0
    };
    assert!(stream.run_until_with(LIMIT, is_refused));
    stream.stop();
    // A codec nothing encodes, not even in software.
    let mut stream = session(only(43, Codec::Av1), software_codecs(), software_codecs());
    let is_refused = |stream: &Session| stream.send.stats().drops.get(SendDrop::NoEncoder) > 0;
    assert!(stream.run_until_with(LIMIT, is_refused));
    stream.stop();
    assert_eq!(reports(&folder), [] as [&str; 0]);

    // A decoder that fails on every frame, in two streams.
    for track in [44, 45] {
        let failing = with_decoder(Script::FailsEveryFrame);
        let mut stream = session(h264(track), software_codecs(), failing);
        assert!(stream.run_until(LIMIT, |shown| shown.len() >= 5));
        assert_eq!(stream.receive.stats().decoders_excluded, 1);
        stream.stop();
    }
    let decoder = r#"given-up {"names":["NVDEC","H.264"],"part":"video decoder"}"#;
    assert_eq!(reports(&folder), [decoder]);

    // An encoder whose graphics card went away.
    let failing = codecs_with(|registry| {
        let double = FailingEncoderFactory {
            failure: Failure::DeviceLostAfter(5),
            counters: Arc::new(DoubleCounters::default()),
        };
        registry
            .register_encoder(Box::new(double))
            .expect("the backend is in the chain");
    });
    let mut stream = session(h264(46), failing, software_codecs());
    assert!(stream.run_until_with(LIMIT, |stream| stream.send.stats().software_fallback));
    stream.stop();
    let encoder = r#"given-up {"names":["NVENC","H.264"],"part":"video encoder"}"#;
    assert_eq!(reports(&folder), [decoder, encoder]);
}
