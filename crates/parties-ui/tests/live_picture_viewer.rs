//! The viewer of a picture against the scripted server: the file comes in
//! pieces, does not come and is asked for again, and is no picture. The
//! window, the engine and the fetch are the real ones.

#![cfg(feature = "live")]

mod live_support;

use core::time::Duration;
use std::io::Cursor;

use live_support::{BulkStream, GENERAL, Live, Peer, Setup, TestServer, snapshot, soon};
use parties_core::PictureHash;
use parties_proto::codes::CloseCode;
use parties_proto::frame::FrameCodec;
use parties_proto::stream::StreamType;
use parties_proto::v2::{self, StatusCode, download_reply};
use parties_transport::{FrameReader, FrameWriter, RecvStream, Refusal, SendStream};
use parties_ui::Command;
use parties_ui::model::{ChatItem, FullPicture, PictureViewer, ShellState};

/// The other member of the party.
const JONAS: u64 = 8;
/// The id of the file.
const FILE: u64 = 900;
/// The picture, in pixels.
const SIZE: (u32, u32) = (900, 500);

/// A picture file that no compression makes short: it comes in pieces.
fn png() -> Vec<u8> {
    let noise = image::RgbImage::from_fn(SIZE.0, SIZE.1, |x, y| {
        let mixed = (x ^ y.rotate_left(16)).wrapping_mul(0x9E37_79B1);
        let [red, green, blue, _] = (mixed ^ (mixed >> 15)).to_le_bytes();
        image::Rgb([red, green, blue])
    });
    let mut png = Vec::new();
    image::DynamicImage::from(noise)
        .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
        .expect("a PNG");
    png
}

/// The record of a file with these bytes, which is said to be a picture.
fn record(bytes: &[u8]) -> v2::Attachment {
    v2::Attachment {
        id: FILE,
        name: "capture.png".to_owned(),
        size: bytes.len() as u64,
        media_type: "image/png".to_owned(),
        sha512: PictureHash::of(bytes).as_bytes().to_vec().into(),
        width: SIZE.0,
        height: SIZE.1,
    }
}

/// The answer to a download that a test writes piece by piece.
struct Download {
    reply: FrameWriter<v2::DownloadReply>,
}

impl Download {
    /// The next download the client asks for.
    async fn asked(peer: &Peer) -> Self {
        let (stream_type, send, recv) = peer.any_stream().await;
        assert_eq!(stream_type, StreamType::Download);
        Self::read(send, recv).await
    }

    /// The download a client asks for when it is back after a loss. It
    /// fetches the page of the chat too, on a stream of its own, and
    /// either of the two may come first. The page has one message, which
    /// has `file`.
    async fn asked_after_a_loss(peer: &Peer, file: &v2::Attachment) -> Self {
        let mut download = None;
        let mut page_sent = false;
        while download.is_none() || !page_sent {
            let (stream_type, send, recv) = peer.any_stream().await;
            match stream_type {
                StreamType::Download if download.is_none() => {
                    download = Some(Self::read(send, recv).await);
                }
                StreamType::Bulk if !page_sent => {
                    let page = BulkStream::read(send, recv).await;
                    page.history(vec![message(file)], true).await;
                    page_sent = true;
                }
                other => panic!("one page and one download, and not another {other:?}"),
            }
        }
        download.expect("the loop ends with it")
    }

    /// Reads what a stream that was just accepted asks for.
    async fn read(send: SendStream, recv: RecvStream) -> Self {
        let mut asked = FrameReader::<v2::DownloadHeader>::new(recv, FrameCodec::TRANSFER);
        let header = soon(asked.next())
            .await
            .expect("a good frame")
            .expect("the client says what it wants");
        assert_eq!((header.attachment_id, header.offset), (FILE, 0));
        Self {
            reply: FrameWriter::new(send, FrameCodec::TRANSFER),
        }
    }

    async fn accept(&mut self, file: &v2::Attachment) {
        let accepted = v2::DownloadAccepted {
            size: file.size,
            offset: 0,
            sha512: file.sha512.clone(),
        };
        soon(self.reply.send(&accepted.into()))
            .await
            .expect("the stream takes a frame");
    }

    async fn write(&mut self, bytes: &[u8]) {
        soon(self.reply.stream_mut().write_all(bytes))
            .await
            .expect("the stream takes the file");
    }

    fn finish(mut self) {
        self.reply.stream_mut().finish().expect("it ends once");
    }

    async fn refuse(mut self) {
        let refused = v2::DownloadReply {
            kind: Some(download_reply::Kind::Refused(v2::Status {
                code: StatusCode::NotFound.into(),
                ..v2::Status::default()
            })),
        };
        soon(self.reply.send(&refused))
            .await
            .expect("the stream takes a frame");
        self.finish();
    }
}

/// The message that has `file`.
fn message(file: &v2::Attachment) -> v2::Message {
    v2::Message {
        id: 400,
        channel_id: GENERAL,
        author_id: JONAS,
        attachments: vec![file.clone()],
        ..v2::Message::default()
    }
}

/// A client on a chat with one message, which has `file`.
async fn on_chat(server: &mut TestServer, file: &v2::Attachment) -> (Live, Peer) {
    let live = Live::with(Setup::default()).await;
    live.join(server).await;
    let mut peer = server.peer().await;
    peer.any_bulk()
        .await
        .history(vec![message(file)], true)
        .await;
    live.until("the message", |state| {
        state
            .chat
            .items
            .iter()
            .any(|item| matches!(item, ChatItem::Message(_)))
    })
    .await;
    (live, peer)
}

fn viewer(state: &ShellState) -> Option<&PictureViewer> {
    state.chat.viewer.as_ref()
}

fn is(state: &ShellState, full: FullPicture) -> bool {
    viewer(state).is_some_and(|viewer| viewer.full == full)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_full_picture_comes_with_its_progress_and_goes_with_the_viewer() {
    let bytes = png();
    let file = record(&bytes);
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let (live, peer) = on_chat(&mut server, &file).await;
    // The message wants its small copy: the viewer waits for the same
    // file, which is fetched once.
    let mut download = Download::asked(&peer).await;
    live.dispatch(Command::OpenPicture(FILE));
    download.accept(&file).await;
    let half = bytes.len() / 2;
    download.write(&bytes[..half]).await;
    let state = live
        .until("half of the picture", |state| {
            viewer(state).is_some_and(
                |viewer| matches!(viewer.full, FullPicture::Coming(percent) if percent >= 40),
            )
        })
        .await;
    let looked_at = viewer(&state).expect("the viewer");
    assert!(matches!(looked_at.full, FullPicture::Coming(..=50)));
    assert_eq!(looked_at.pixels, Some(SIZE));
    assert!(live.model.full_picture(FILE).is_none());

    download.write(&bytes[half..]).await;
    download.finish();
    live.until("the picture", |state| is(state, FullPicture::Ready))
        .await;
    // The pixels were there before the state said so, at their own size.
    let pixels = live.model.full_picture(FILE).expect("the pixels");
    assert_eq!((pixels.whole().width(), pixels.whole().height()), SIZE);

    live.dispatch(Command::ClosePicture);
    live.until("no viewer", |state| viewer(state).is_none())
        .await;
    soon(async {
        while live.model.full_picture(FILE).is_some() {
            tokio::time::sleep(live_support::POLL).await;
        }
    })
    .await;

    // Again: the engine still holds the file, nothing is asked.
    live.dispatch(Command::OpenPicture(FILE));
    live.until("the picture again", |state| is(state, FullPicture::Ready))
        .await;
    assert!(live.model.full_picture(FILE).is_some());
    live.core.stop().await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_picture_that_did_not_come_comes_when_the_user_asks_again() {
    let bytes = png();
    let file = record(&bytes);
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let (live, peer) = on_chat(&mut server, &file).await;
    let refused = Download::asked(&peer).await;
    live.dispatch(Command::OpenPicture(FILE));
    live.until("the viewer", |state| viewer(state).is_some())
        .await;
    refused.refuse().await;
    live.until("the failure", |state| is(state, FullPicture::Failed))
        .await;

    live.dispatch(Command::RetryPicture);
    let mut download = Download::asked(&peer).await;
    download.accept(&file).await;
    download.write(&bytes).await;
    download.finish();
    live.until("the picture", |state| is(state, FullPicture::Ready))
        .await;
    assert!(live.model.full_picture(FILE).is_some());
    live.core.stop().await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_that_only_says_it_is_a_picture_is_not_shown() {
    let bytes = vec![0x5A; 4096];
    let file = record(&bytes);
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let (live, peer) = on_chat(&mut server, &file).await;
    let mut download = Download::asked(&peer).await;
    live.dispatch(Command::OpenPicture(FILE));
    live.until("the viewer", |state| viewer(state).is_some())
        .await;
    download.accept(&file).await;
    download.write(&bytes).await;
    download.finish();
    live.until("the word about it", |state| {
        is(state, FullPicture::NotShown)
    })
    .await;
    assert!(live.model.full_picture(FILE).is_none());
    live.core.stop().await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_picture_that_is_opened_while_it_is_open_stays() {
    let bytes = png();
    let file = record(&bytes);
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let (live, peer) = on_chat(&mut server, &file).await;
    let mut download = Download::asked(&peer).await;
    live.dispatch(Command::OpenPicture(FILE));
    download.accept(&file).await;
    download.write(&bytes).await;
    download.finish();
    live.until("the picture", |state| is(state, FullPicture::Ready))
        .await;
    live.dispatch(Command::OpenPicture(FILE));
    // The menu says that the turn of the command before it is over.
    live.dispatch(Command::OpenPictureMenu(FILE));
    let state = live
        .until("the menu", |state| state.chat.picture_menu == Some(FILE))
        .await;
    assert!(is(&state, FullPicture::Ready), "{:?}", viewer(&state));
    live.core.stop().await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lost_connection_leaves_the_viewer_and_the_picture_goes_on() {
    let bytes = png();
    let file = record(&bytes);
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let (live, peer) = on_chat(&mut server, &file).await;
    let mut download = Download::asked(&peer).await;
    live.dispatch(Command::OpenPicture(FILE));
    download.accept(&file).await;
    download.write(&bytes[..bytes.len() / 2]).await;
    live.until("a part of the picture", |state| {
        viewer(state).is_some_and(
            |viewer| matches!(viewer.full, FullPicture::Coming(percent) if percent > 0),
        )
    })
    .await;
    // The server stops, and lets nobody in for a while.
    server.script(|script| script.refusal = Some(Refusal::ServerFull));
    peer.close(CloseCode::ServerShutdown);
    let state = live
        .until("the loss", |state| state.reconnecting.is_some())
        .await;
    let looked_at = viewer(&state).expect("the viewer stays");
    assert!(
        matches!(looked_at.full, FullPicture::Coming(_)),
        "{looked_at:?}"
    );

    // It is back: the picture goes on by itself.
    server.script(|script| script.refusal = None);
    let peer = server.peer().await;
    let mut download = Download::asked_after_a_loss(&peer, &file).await;
    download.accept(&file).await;
    download.write(&bytes).await;
    download.finish();
    let state = live
        .until("the picture or no viewer", |state| {
            is(state, FullPicture::Ready) || viewer(state).is_none()
        })
        .await;
    assert!(is(&state, FullPicture::Ready), "{:?}", viewer(&state));

    // It is over for good: the viewer goes with the party.
    peer.close(CloseCode::Kicked);
    live.until("the viewer closed", |state| viewer(state).is_none())
        .await;
    soon(async {
        while live.model.full_picture(FILE).is_some() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    live.core.stop().await;
    server.shutdown().await;
}

/// The fetch ends with the loss, and the file is not to be had after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_picture_that_does_not_come_after_a_loss_can_be_asked_for_again() {
    let bytes = png();
    let file = record(&bytes);
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let (live, peer) = on_chat(&mut server, &file).await;
    let _lost = Download::asked(&peer).await;
    live.dispatch(Command::OpenPicture(FILE));
    live.until("the viewer", |state| viewer(state).is_some())
        .await;
    peer.close(CloseCode::ServerShutdown);

    let peer = server.peer().await;
    let again = Download::asked_after_a_loss(&peer, &file).await;
    again.refuse().await;
    live.until("the failure", |state| is(state, FullPicture::Failed))
        .await;
    live.dispatch(Command::RetryPicture);
    let mut download = Download::asked(&peer).await;
    download.accept(&file).await;
    download.write(&bytes).await;
    download.finish();
    live.until("the picture", |state| is(state, FullPicture::Ready))
        .await;
    live.core.stop().await;
    server.shutdown().await;
}
