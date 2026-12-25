//! The picture of an image the user sends, against the scripted server:
//! when the window asks for it.
//!
//! A server hands out a file only once a message names it. The test holds
//! the answer to the send, so that the time before the message is delivered
//! is as long as the test wants it.

#![cfg(feature = "live")]

mod live_support;

use core::time::Duration;
use std::io::Cursor;
use std::path::PathBuf;

use live_support::real::TempDir;
use live_support::{GENERAL, Live, ME, Peer, Setup, TestServer, snapshot, soon};
use parties_perm::Permissions;
use parties_proto::bytes::{Bytes, BytesMut};
use parties_proto::frame::FrameCodec;
use parties_proto::stream::StreamType;
use parties_proto::v2::client_frame::Body;
use parties_proto::v2::{self, response};
use parties_transport::{FrameReader, FrameWriter, RecvStream, SendStream};
use parties_ui::Command;
use parties_ui::live::{FileRequest, LiveOptions};
use parties_ui::model::{Attachment, ChatItem, Delivery, Message, ShellState, Transfer};

/// How long the client is watched for a stream it must not open. Without
/// a message to wait for it asks within milliseconds.
const WATCHED: Duration = Duration::from_secs(1);

/// The other member of the party.
const JONAS: u64 = 8;

/// The id the scripted server gives the file.
const FILE: u64 = 900;

/// A client whose "attach a file" dialog returns `file`.
async fn attaching(file: PathBuf) -> Live {
    Live::with(Setup {
        options: LiveOptions {
            files: Some(std::sync::Arc::new(
                move |request: &FileRequest, _: &dyn Fn()| match request {
                    FileRequest::Attach { .. } => vec![file.clone()],
                    _ => Vec::new(),
                },
            )),
            ..LiveOptions::default()
        },
        ..Setup::default()
    })
    .await
}

/// A picture file.
fn png() -> Vec<u8> {
    let mut png = Vec::new();
    image::DynamicImage::new_rgb8(640, 480)
        .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
        .expect("a PNG");
    png
}

fn messages(state: &ShellState) -> impl Iterator<Item = &Message> {
    state.chat.items.iter().filter_map(|item| match item {
        ChatItem::Message(message) => Some(&**message),
        _ => None,
    })
}

/// The message of the user, once it is there.
fn own_message(state: &ShellState) -> Option<&Message> {
    messages(state).find(|message| message.mine)
}

/// The next stream the client opens, of the type `expected`.
async fn stream(peer: &Peer, expected: StreamType) -> (SendStream, RecvStream) {
    let incoming = soon(peer.connection.accept_stream())
        .await
        .expect("the connection is good");
    let (stream_type, send, recv) = soon(incoming.accept())
        .await
        .expect("the stream has a type");
    assert_eq!(stream_type, expected);
    (send, recv)
}

/// Takes the upload of the client: the record of the file, and its bytes.
async fn take_upload(peer: &mut Peer) -> (v2::Attachment, Bytes) {
    let (id, begin) = peer
        .expect(|body| match body {
            Body::BeginUpload(begin) => Some(begin),
            _ => None,
        })
        .await;
    let token = Bytes::from_static(&[0xA5; 16]);
    let announced = v2::BeginUploadResult {
        token: token.clone(),
    };
    peer.ok(id, Some(response::Payload::BeginUpload(announced)))
        .await;

    let (send, mut recv) = stream(peer, StreamType::Upload).await;
    let sent = soon(recv.read_to_end(1024 * 1024))
        .await
        .expect("the upload is whole");
    let mut sent = BytesMut::from(&*sent);
    let header = FrameCodec::TRANSFER
        .decode_message::<v2::UploadHeader>(&mut sent)
        .expect("a good frame")
        .expect("a whole header");
    assert_eq!(header.token, token);
    assert_eq!(sent.len() as u64, begin.size);

    let file = v2::Attachment {
        id: FILE,
        name: begin.name,
        size: begin.size,
        media_type: "image/png".to_owned(),
        sha512: begin.sha512,
        width: 0,
        height: 0,
    };
    let completed = v2::UploadCompleted {
        attachment: Some(file.clone()),
    };
    let mut replies = FrameWriter::<v2::UploadReply>::new(send, FrameCodec::TRANSFER);
    soon(replies.send(&completed.into()))
        .await
        .expect("the stream takes a frame");
    replies.stream_mut().finish().expect("it ends once");
    (file, sent.freeze())
}

/// Serves the download of `file` the client asks for.
async fn serve_download(peer: &Peer, file: &v2::Attachment, bytes: &[u8]) {
    let (send, recv) = stream(peer, StreamType::Download).await;
    let mut asked = FrameReader::<v2::DownloadHeader>::new(recv, FrameCodec::TRANSFER);
    let header = soon(asked.next())
        .await
        .expect("a good frame")
        .expect("the client says what it wants");
    assert_eq!((header.attachment_id, header.offset), (file.id, 0));
    let accepted = v2::DownloadAccepted {
        size: file.size,
        offset: 0,
        sha512: file.sha512.clone(),
    };
    let mut reply = FrameWriter::<v2::DownloadReply>::new(send, FrameCodec::TRANSFER);
    soon(reply.send(&accepted.into()))
        .await
        .expect("the stream takes a frame");
    let stream = reply.stream_mut();
    soon(stream.write_all(bytes))
        .await
        .expect("the stream takes the file");
    stream.finish().expect("it ends once");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_picture_of_an_own_image_is_asked_for_once_the_party_has_the_message() {
    let dir = TempDir::new("live-own-image");
    let photo = dir.file("holiday.png");
    std::fs::write(&photo, png()).expect("the file is written");
    let mut ready = snapshot("Night Shift");
    let rights = Permissions::VIEW_CHANNEL | Permissions::SEND_MESSAGES | Permissions::ATTACH_FILES;
    ready.channel_permissions.push(v2::ChannelPermissions {
        channel_id: GENERAL,
        permissions: rights.bits(),
    });
    let mut server = TestServer::start(1, ready);
    let live = attaching(photo).await;
    live.join(&server).await;
    let mut peer = server.peer().await;
    // A chat takes a file once its first page is there: the message on
    // that page says when.
    let hello = v2::Message {
        id: 400,
        channel_id: GENERAL,
        author_id: JONAS,
        text: "hello".to_owned(),
        ..v2::Message::default()
    };
    peer.any_bulk().await.history(vec![hello], true).await;
    live.until("the first page", |state| messages(state).count() == 1)
        .await;

    live.dispatch(Command::AttachFile);
    let (file, bytes) = take_upload(&mut peer).await;
    live.until(
        "the upload",
        |state| matches!(state.chat.uploads.as_slice(), [upload] if upload.state == Transfer::Done),
    )
    .await;
    live.dispatch(Command::SendDraft);
    let (request, send) = peer
        .expect(|body| match body {
            Body::SendMessage(send) => Some(send),
            _ => None,
        })
        .await;
    assert_eq!(send.attachment_ids, [FILE]);

    // The party has not answered: the message is on its way with the frame
    // of its picture, and the file is not asked for.
    live.until("the message on its way", |state| {
        own_message(state).is_some_and(|message| {
            message.delivery == Delivery::Sending
                && matches!(
                    message.attachments.as_slice(),
                    [Attachment::Image { picture: None, .. }]
                )
        })
    })
    .await;
    let early = tokio::time::timeout(WATCHED, peer.connection.accept_stream()).await;
    assert!(
        early.is_err(),
        "a stream was opened while the party did not have the message"
    );

    // The party has it: the file is asked for, and the picture is there.
    let message = v2::Message {
        id: 500,
        channel_id: GENERAL,
        author_id: ME,
        attachments: vec![file.clone()],
        ..v2::Message::default()
    };
    let result = response::Payload::SendMessage(v2::MessageResult {
        message: Some(message),
        former_members: Vec::new(),
    });
    peer.ok(request, Some(result)).await;
    serve_download(&peer, &file, &bytes).await;
    live.until("the picture", |state| {
        own_message(state).is_some_and(|message| {
            message.delivery == Delivery::Sent
                && matches!(
                    message.attachments.as_slice(),
                    [Attachment::Image {
                        picture: Some(_),
                        ..
                    }]
                )
        })
    })
    .await;

    live.core.stop().await;
    server.shutdown().await;
}
