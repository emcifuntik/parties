//! What the core asks the shell about files, against the scripted server:
//! how many a message takes, and where a download goes that failed once.

#![cfg(feature = "live")]

mod live_support;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use live_support::real::TempDir;
use live_support::{GENERAL, Live, Peer, Setup, TestServer, snapshot, soon};
use parties_core::PictureHash;
use parties_perm::Permissions;
use parties_proto::bytes::Bytes;
use parties_proto::frame::FrameCodec;
use parties_proto::stream::StreamType;
use parties_proto::v2;
use parties_transport::{FrameReader, FrameWriter};
use parties_ui::Command;
use parties_ui::live::{FileRequest, LiveOptions};
use parties_ui::model::{Attachment, Chat, ChatItem, ShellState, Transfer};

/// The id the scripted server gives the file of its message.
const FILE: u64 = 900;

/// A shell that keeps what it was asked, and answers every request with the
/// same paths.
#[derive(Default)]
struct Shell {
    asked: Mutex<Vec<FileRequest>>,
    paths: Mutex<Vec<PathBuf>>,
}

/// A client of `shell` in a chat whose one message has the file `content`.
async fn in_a_chat(shell: &Arc<Shell>, content: &[u8]) -> (TestServer, Peer, Live) {
    let mut ready = snapshot("Night Shift");
    let rights = Permissions::VIEW_CHANNEL | Permissions::SEND_MESSAGES | Permissions::ATTACH_FILES;
    ready.channel_permissions.push(v2::ChannelPermissions {
        channel_id: GENERAL,
        permissions: rights.bits(),
    });
    let mut server = TestServer::start(1, ready);
    let live = Live::with(Setup {
        options: LiveOptions {
            files: Some({
                let shell = Arc::clone(shell);
                Arc::new(move |request: &FileRequest, _: &dyn Fn()| {
                    shell.asked.lock().unwrap().push(request.clone());
                    shell.paths.lock().unwrap().clone()
                })
            }),
            ..LiveOptions::default()
        },
        ..Setup::default()
    })
    .await;
    live.join(&server).await;
    let mut peer = server.peer().await;
    let message = v2::Message {
        id: 400,
        channel_id: GENERAL,
        author_id: 8,
        text: "the notes".to_owned(),
        attachments: vec![v2::Attachment {
            id: FILE,
            name: "notes.bin".to_owned(),
            size: content.len() as u64,
            media_type: "application/octet-stream".to_owned(),
            sha512: Bytes::copy_from_slice(PictureHash::of(content).as_bytes()),
            ..v2::Attachment::default()
        }],
        ..v2::Message::default()
    };
    peer.any_bulk().await.history(vec![message], true).await;
    live.until("the first page", |state| download(state).is_some())
        .await;
    (server, peer, live)
}

/// How far the file of the message is saved.
fn download(state: &ShellState) -> Option<Transfer> {
    state.chat.items.iter().find_map(|item| match item {
        ChatItem::Message(message) => match message.attachments.first()? {
            Attachment::File { download, .. } => Some(*download),
            Attachment::Image { .. } => None,
        },
        _ => None,
    })
}

/// Takes the next download of the client and sends it `content` up to `end`,
/// from where the client asks: which is returned.
async fn serve(peer: &Peer, content: &[u8], end: usize) -> usize {
    let incoming = soon(peer.connection.accept_stream())
        .await
        .expect("the connection is good");
    let (stream_type, send, recv) = soon(incoming.accept())
        .await
        .expect("the stream has a type");
    assert_eq!(stream_type, StreamType::Download);
    let mut asked = FrameReader::<v2::DownloadHeader>::new(recv, FrameCodec::TRANSFER);
    let header = soon(asked.next())
        .await
        .expect("a good frame")
        .expect("the client says what it wants");
    assert_eq!(header.attachment_id, FILE);
    let accepted = v2::DownloadAccepted {
        size: content.len() as u64,
        offset: header.offset,
        sha512: Bytes::copy_from_slice(PictureHash::of(content).as_bytes()),
    };
    let mut reply = FrameWriter::<v2::DownloadReply>::new(send, FrameCodec::TRANSFER);
    soon(reply.send(&accepted.into()))
        .await
        .expect("the stream takes a frame");
    let start = usize::try_from(header.offset).expect("a small file");
    let stream = reply.stream_mut();
    soon(stream.write_all(&content[start..end]))
        .await
        .expect("the stream takes the file");
    stream.finish().expect("it ends once");
    start
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_download_that_failed_goes_on_where_it_stopped_if_the_shell_says_the_same_path() {
    let dir = TempDir::new("live-files-again");
    let content: Vec<u8> = (0..40_000_u32)
        .map(|at| (at.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect();
    let half = content.len() / 2;
    let saved = dir.file("notes.bin");
    let shell = Arc::new(Shell::default());
    shell.paths.lock().unwrap().push(saved.clone());
    let (server, peer, live) = in_a_chat(&shell, &content).await;
    let asks = |earlier: Option<&PathBuf>| {
        let asked = core::mem::take(&mut *shell.asked.lock().unwrap());
        let wanted = FileRequest::Save {
            name: "notes.bin".to_owned(),
            earlier: earlier.cloned(),
        };
        assert_eq!(asked, [wanted]);
    };

    live.dispatch(Command::DownloadAttachment(FILE));
    assert_eq!(serve(&peer, &content, half).await, 0);
    live.until("that it failed", |state| {
        download(state) == Some(Transfer::Failed)
    })
    .await;
    asks(None);

    live.dispatch(Command::DownloadAttachment(FILE));
    assert_eq!(serve(&peer, &content, content.len()).await, half);
    live.until("the saved file", |state| {
        download(state) == Some(Transfer::Done)
    })
    .await;
    asks(Some(&saved));
    assert_eq!(std::fs::read(&saved).expect("the file is there"), content);

    // Once more: that is another copy and no second try.
    live.dispatch(Command::DownloadAttachment(FILE));
    assert_eq!(serve(&peer, &content, content.len()).await, 0);
    asks(None);

    live.core.stop().await;
    server.shutdown().await;
}

fn said(state: &ShellState) -> Vec<&str> {
    let toasts = state.toasts.iter();
    toasts.map(|toast| toast.text.as_str()).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_user_is_told_of_the_files_the_message_does_not_take() {
    let dir = TempDir::new("live-files-many");
    let paths: Vec<PathBuf> = (0..Chat::MAX_UPLOADS - 2)
        .map(|index| dir.file(&format!("{index}.txt")))
        .collect();
    for path in &paths {
        std::fs::write(path, "a file").expect("the file is written");
    }
    let shell = Arc::new(Shell::default());
    *shell.paths.lock().unwrap() = paths.clone();
    let (server, peer, live) = in_a_chat(&shell, b"notes").await;

    live.dispatch(Command::AttachFile);
    live.until("the files", |state| state.chat.uploads.len() == paths.len())
        .await;
    live.settled().await;
    assert!(said(&live.state()).is_empty(), "the message takes them all");

    // It has room for two more.
    live.dispatch(Command::AttachFile);
    let state = live
        .until("a full message", |state| {
            state.chat.uploads.len() == Chat::MAX_UPLOADS && !state.toasts.is_empty()
        })
        .await;
    assert_eq!(said(&state), ["A message takes ten files at most."]);
    let asked = shell.asked.lock().unwrap().clone();
    let room = |room| FileRequest::Attach { room };
    assert_eq!(asked, [room(Chat::MAX_UPLOADS), room(2)]);

    drop(peer);
    live.core.stop().await;
    server.shutdown().await;
}
