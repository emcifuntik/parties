//! What the window of a popped-out stream is drawn again for, behind the
//! window and end to end: the driver says of each picture it drew into the
//! surface of a stream that it did, and says nothing while none come.
//!
//! What that does to the window is tested on its tree (`tests/pop_out.rs`).
//! Nothing here opens a window, a screen, a camera or a graphics card: the
//! clients share small test patterns and run on the software codecs. The
//! test runs in real time and in a debug build, so the bound of anything
//! that has to happen is generous ([`live_support::STEP`]).

#![cfg(feature = "live")]

mod live_support;

use core::time::Duration;

use live_support::video::*;
use live_support::{Live, POLL, soon};
use parties_ui::Command;
use parties_ui::model::StreamSource;

/// How long nothing must happen for it to count as not happening: a
/// stream on show delivers a dozen pictures in this time.
const QUIET: Duration = Duration::from_millis(500);

/// Waits until `live` has announced `count` pictures more than now.
async fn announced(live: &Live, count: u64) {
    let before = live.model.pictures_drawn();
    soon(async {
        while live.model.pictures_drawn() < before + count {
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
}

/// Waits until `live` draws no stream, and checks that it announces nothing
/// from then on, and had announced each picture it drew exactly once.
async fn quiet(live: &Live) {
    soon(async {
        while !live.model.stream_surfaces().is_empty() {
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    // The driver may be between the last surface and the last word of it.
    tokio::time::sleep(POLL).await;
    let last = live.model.pictures_drawn();
    tokio::time::sleep(QUIET).await;
    assert_eq!(live.model.pictures_drawn(), last, "no picture came");
    let drawn = live.core.picture_counters();
    assert_eq!(last, drawn.copied + drawn.on_card, "one word a picture");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn each_picture_of_a_popped_out_stream_is_announced_and_nothing_else_is() {
    let stage = Stage::start(90).await;
    let (mila, jonas) = (&stage.mila, &stage.jonas);
    let mila_id = mila.state().me.user;
    share(mila, StreamSource::Screen).await;
    jonas
        .until("the screen of Mila, live", |state| {
            stream_of(state, mila_id, StreamSource::Screen)
                .is_some_and(|stream| stream.quality.ends_with("H.264"))
        })
        .await;
    assert_eq!(jonas.model.pictures_drawn(), 0, "nothing is on show");

    jonas.dispatch(Command::WatchStream(mila_id, StreamSource::Screen));
    jonas.dispatch(Command::PopOutStream);
    surface(&jonas.model, mila_id, StreamSource::Screen).await;
    announced(jonas, 10).await;

    // The stream stays on show, out of view: its pictures are not taken.
    jonas.dispatch(Command::ReturnStream);
    jonas.dispatch(Command::ShowChat);
    quiet(jonas).await;
    assert!(jonas.state().stream_view.is_some());

    // In its window they come again, whatever the main window shows; and
    // then the stream ends.
    jonas.dispatch(Command::PopOutStream);
    announced(jonas, 10).await;
    mila.dispatch(Command::ChooseShare(StreamSource::Screen));
    quiet(jonas).await;
    stage.stop().await;
}
