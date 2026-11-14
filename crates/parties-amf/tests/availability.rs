//! Loading the runtime on a machine that may or may not have it. These tests
//! run everywhere: they must pass with and without an AMD driver, and on
//! targets where the crate has no AMF support at all.

use parties_amf::{Error, MINIMUM_RUNTIME_VERSION, Runtime, Unavailable};

/// Whether this build can load AMF at all. `--cfg parties_amf_stub` builds
/// the crate the way a target without AMF sees it.
fn supported() -> bool {
    cfg!(all(windows, not(parties_amf_stub)))
}

#[test]
fn loading_gives_a_runtime_or_a_typed_reason() {
    match Runtime::load() {
        Ok(runtime) => {
            assert!(
                supported(),
                "a runtime was loaded on a target without AMF support"
            );
            assert!(runtime.version() >= MINIMUM_RUNTIME_VERSION);
        }
        Err(Error::NotAvailable(reason)) => {
            if !supported() {
                assert_eq!(reason, Unavailable::UnsupportedPlatform);
            } else {
                // No AMD driver on this machine: the reason names what was
                // missing.
                assert_ne!(reason, Unavailable::UnsupportedPlatform);
            }
            assert!(!reason.to_string().is_empty());
        }
        Err(other) => panic!("loading may only fail with NotAvailable, not with {other}"),
    }
}

#[test]
fn loading_twice_gives_the_same_answer() {
    let first = Runtime::load().map(|runtime| runtime.version());
    let second = Runtime::load().map(|runtime| runtime.version());
    assert_eq!(first, second);
}

#[test]
fn loading_from_several_threads_at_once_is_safe() {
    let answers: Vec<_> = (0..8)
        .map(|_| std::thread::spawn(|| Runtime::load().map(|runtime| runtime.version())))
        .collect::<Vec<_>>()
        .into_iter()
        .map(|thread| thread.join().expect("no panic while loading"))
        .collect();
    for answer in &answers {
        assert_eq!(answer, &answers[0]);
    }
}

/// The handles are meant to cross threads: an encoder is driven from a
/// capture thread, a decoded surface is dropped by a renderer.
#[test]
fn thread_safety_markers_are_what_the_documentation_says() {
    fn send<T: Send>() {}
    fn send_sync<T: Send + Sync>() {}
    send_sync::<Runtime>();
    send_sync::<parties_amf::Context>();
    send_sync::<parties_amf::Component>();
    send::<parties_amf::Surface>();
    send::<parties_amf::Buffer>();
    send::<parties_amf::Data>();
    send::<parties_amf::Encoder>();
    send::<parties_amf::Decoder>();
    send::<parties_amf::EncodedFrame>();
}
