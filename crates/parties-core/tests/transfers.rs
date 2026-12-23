//! Uploads and downloads, end to end
//! (`docs/architecture/03-protocol-v2.md` section 7): a file of several
//! megabytes goes up with the right hash, shows its progress, survives a
//! reconnect by resuming, and leaves nothing when it is cancelled; a
//! download has the right bytes, is refused when it is not the attachment,
//! and continues behind what an earlier attempt left. An attachment that
//! is shown in place is fetched into memory once, checked the same way,
//! and never takes a file stream a transfer of the user waits for.
//!
//! Every file of these tests lives in a directory of its own under the
//! build's directory for test files, removed when the test ends.

mod support;

use core::time::Duration;
use std::path::Path;
use std::sync::Arc;

use parties_core::limits::{MAX_ACTIVE_UPLOADS, MAX_INLINE_LEN};
use parties_core::{
    Change, ChatError, Delivery, InlineLookup, NewMessage, NewUpload, PictureHash, RequestError,
    SessionHandle, SessionReader, SessionState, Transfer, TransferError, TransferId, TransferKind,
    TransferStatus, Update,
};
use parties_proto::bytes::Bytes;
use parties_proto::codes::CloseCode;
use parties_proto::v2::{self, StatusCode};
use sha2::{Digest, Sha512};
use support::chat::{ChatServer, RANDOM};
use support::real::TempDir;
use support::{Client, GENERAL, soon, wait_for};

const MIB: usize = 1024 * 1024;

/// Bytes that depend only on `seed`, and do not repeat within a file.
fn content(len: usize, seed: u64) -> Vec<u8> {
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut bytes = Vec::with_capacity(len + 8);
    while bytes.len() < len {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        bytes.extend_from_slice(&state.to_le_bytes());
    }
    bytes.truncate(len);
    bytes
}

struct Seat {
    client: Client,
    handle: SessionHandle,
    reader: SessionReader,
}

async fn seat(server: &ChatServer, seed: u8) -> Seat {
    let client = Client::new(seed);
    let session = client.join_link(&server.link()).await;
    let handle = client.engine.session(session).expect("the session");
    let reader = client.reader(session);
    Seat {
        client,
        handle,
        reader,
    }
}

fn transfer(state: &SessionState, id: TransferId) -> Option<Arc<Transfer>> {
    state.transfers.get(id).cloned()
}

async fn done(reader: &mut SessionReader, id: TransferId) -> Arc<Transfer> {
    let state = wait_for(reader, |state| {
        transfer(state, id).is_some_and(|row| {
            matches!(row.status, TransferStatus::Done | TransferStatus::Failed(_))
        })
    })
    .await;
    transfer(&state, id).expect("the row")
}

async fn failed(reader: &mut SessionReader, id: TransferId) -> TransferError {
    match done(reader, id).await.status.clone() {
        TransferStatus::Failed(error) => error,
        other => panic!("the transfer ended as {other:?}"),
    }
}

/// Waits until the server holds a condition.
async fn until(check: impl Fn() -> bool) {
    soon(async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
}

fn exists(path: &Path) -> bool {
    path.try_exists().expect("the path can be looked at")
}

fn part_of(path: &Path) -> std::path::PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".part");
    name.into()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_of_several_megabytes_is_uploaded_and_sent_with_a_message() {
    let dir = TempDir::new("upload");
    let server = ChatServer::start(1, "Night Shift");
    let mut mila = seat(&server, 9).await;
    let mut jonas = seat(&server, 10).await;
    soon(mila.handle.open_chat(GENERAL)).await.expect("opens");
    soon(jonas.handle.open_chat(GENERAL)).await.expect("opens");

    let bytes = content(5 * MIB + 123, 1);
    let path = dir.file("holiday photos.bin");
    std::fs::write(&path, &bytes).expect("the file is written");
    let hash = Sha512::digest(&bytes);

    // The server stops reading in the middle, so that the test can look.
    server.knobs(|knobs| knobs.hold_upload_at = Some(MIB as u64));
    let id = soon(mila.handle.upload(GENERAL, NewUpload::file(&path)))
        .await
        .expect("the upload starts");
    let state = mila.handle.state();
    let row = transfer(&state, id).expect("the row is there at once");
    assert_eq!(
        row.kind,
        TransferKind::Upload {
            channel_id: GENERAL
        }
    );
    assert_eq!(row.name, "holiday photos.bin");
    assert_eq!(&*state.chats.get(GENERAL).unwrap().uploads, [id]);

    // Progress is state: bytes have moved, and not all of them.
    let state = wait_for(&mut mila.reader, |state| {
        transfer(state, id)
            .is_some_and(|row| row.status == TransferStatus::Active && row.transferred > 0)
    })
    .await;
    let row = transfer(&state, id).unwrap();
    assert_eq!(row.size, bytes.len() as u64);
    assert!(row.transferred <= row.size);
    until(|| server.uploads().iter().any(|(held, _)| *held >= MIB as u64)).await;
    assert!(
        server.uploads()[0].0 < bytes.len() as u64,
        "the upload is held in the middle"
    );

    // A message that names the upload waits for it.
    let message = NewMessage {
        text: "here they are".to_owned(),
        attachments: vec![id],
        ..NewMessage::default()
    };
    let key = soon(mila.handle.send_message(GENERAL, message))
        .await
        .expect("queued");
    let state = mila.handle.state();
    let chat = state.chats.get(GENERAL).unwrap();
    assert_eq!(chat.messages.get(key).unwrap().delivery, Delivery::Sending);
    assert!(chat.uploads.is_empty(), "the upload is the message's now");
    assert!(server.messages(GENERAL).is_empty());

    // The server reads on: the upload completes and the message goes out.
    server.knobs(|knobs| knobs.hold_upload_at = None);
    let state = wait_for(&mut jonas.reader, |state| {
        state
            .chats
            .get(GENERAL)
            .is_some_and(|chat| chat.messages.len() == 1)
    })
    .await;
    let chat = state.chats.get(GENERAL).unwrap();
    let row = chat.messages.values().next().unwrap();
    assert_eq!(row.text, "here they are");
    let attachment = &row.attachments[0];
    assert_eq!(attachment.name, "holiday photos.bin");
    assert_eq!(attachment.size, bytes.len() as u64);
    assert_eq!(attachment.sha512.as_ref(), hash.as_slice());
    // What the server holds is the file.
    assert_eq!(
        server.file(attachment.id).as_deref(),
        Some(bytes.as_slice())
    );

    // On the sender's side the row is the server's message, and the
    // upload is no transfer any more.
    let state = wait_for(&mut mila.reader, |state| {
        state.chats.get(GENERAL).is_some_and(|chat| {
            chat.messages.len() == 1
                && chat
                    .messages
                    .values()
                    .all(|row| row.delivery == Delivery::Sent)
        }) && state.transfers.is_empty()
    })
    .await;
    assert_eq!(
        state
            .chats
            .get(GENERAL)
            .unwrap()
            .messages
            .values()
            .next()
            .unwrap()
            .attachments
            .len(),
        1
    );

    // The other engine fetches it to a path of its choosing.
    let target = dir.file("fetched.bin");
    let download = soon(jonas.handle.download(attachment, &target))
        .await
        .expect("the download starts");
    let row = done(&mut jonas.reader, download).await;
    assert_eq!(row.status, TransferStatus::Done);
    assert_eq!(row.transferred, bytes.len() as u64);
    assert_eq!(std::fs::read(&target).expect("the file"), bytes);
    assert!(!exists(&part_of(&target)));
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_upload_survives_a_reconnect_by_resuming() {
    let dir = TempDir::new("resume");
    let server = ChatServer::start(1, "Night Shift");
    let mut mila = seat(&server, 9).await;
    soon(mila.handle.open_chat(GENERAL)).await.expect("opens");

    let bytes = content(6 * MIB, 2);
    let path = dir.file("big.bin");
    std::fs::write(&path, &bytes).expect("the file is written");

    server.knobs(|knobs| knobs.hold_upload_at = Some(2 * MIB as u64));
    let id = soon(mila.handle.upload(GENERAL, NewUpload::file(&path)))
        .await
        .expect("the upload starts");
    until(|| {
        server
            .uploads()
            .iter()
            .any(|(held, _)| *held >= 2 * MIB as u64)
    })
    .await;
    let held = server.uploads()[0].0;
    assert!(held < bytes.len() as u64);

    // The connection goes away in the middle of the file.
    server.close_all(CloseCode::ServerShutdown);
    server.knobs(|knobs| knobs.hold_upload_at = None);

    // The session comes back and the upload goes on where the server
    // says it is: the bytes it holds are not sent again.
    let row = done(&mut mila.reader, id).await;
    assert_eq!(row.status, TransferStatus::Done);
    let attachment = row.attachment.clone().expect("the attachment");
    assert_eq!(
        attachment.sha512.as_ref(),
        Sha512::digest(&bytes).as_slice()
    );
    let resumes = server.asked().upload_resumes;
    assert_eq!(resumes.len(), 1, "one stream resumed");
    assert!(resumes[0] >= held && resumes[0] < bytes.len() as u64);
    assert_eq!(server.uploads(), [(bytes.len() as u64, true)]);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancelled_upload_leaves_nothing() {
    let server = ChatServer::start(1, "Night Shift");
    let mut mila = seat(&server, 9).await;
    soon(mila.handle.open_chat(GENERAL)).await.expect("opens");

    // From bytes the caller holds: more of them than the transport takes
    // while the server does not read.
    let bytes = Bytes::from(content(8 * MIB, 3));
    server.knobs(|knobs| knobs.hold_upload_at = Some(MIB as u64));
    let id = soon(
        mila.handle
            .upload(GENERAL, NewUpload::bytes("paste.bin", bytes)),
    )
    .await
    .expect("the upload starts");
    until(|| server.uploads().iter().any(|(held, _)| *held >= MIB as u64)).await;

    // Cancelled in the middle: the row goes, the draft is empty, and the
    // server drops what it held.
    assert!(soon(mila.handle.cancel_transfer(id)).await);
    let state = wait_for(&mut mila.reader, |state| state.transfers.is_empty()).await;
    assert!(state.chats.get(GENERAL).unwrap().uploads.is_empty());
    // The scripted server finds the reset when it reads on.
    server.knobs(|knobs| knobs.hold_upload_at = None);
    until(|| server.uploads().is_empty()).await;
    assert_eq!(server.asked().uploads_cancelled, 1);
    assert!(!soon(mila.handle.cancel_transfer(id)).await);

    // A message cannot name it any more.
    let message = NewMessage {
        attachments: vec![id],
        ..NewMessage::default()
    };
    assert_eq!(
        soon(mila.handle.send_message(GENERAL, message)).await,
        Err(ChatError::NoSuchUpload)
    );

    // An upload that is complete and never sent goes with its chat.
    server.knobs(|knobs| knobs.hold_upload_at = None);
    let small = soon(mila.handle.upload(
        GENERAL,
        NewUpload::bytes("note.txt", Bytes::from_static(b"a note")).with_media_type("text/plain"),
    ))
    .await
    .expect("the upload starts");
    assert_eq!(
        done(&mut mila.reader, small).await.status,
        TransferStatus::Done
    );
    soon(mila.handle.close_chat(GENERAL)).await;
    wait_for(&mut mila.reader, |state| {
        state.transfers.is_empty() && state.chats.is_empty()
    })
    .await;

    // An upload needs an open chat.
    assert_eq!(
        soon(
            mila.handle
                .upload(GENERAL, NewUpload::bytes("x", Bytes::new()))
        )
        .await,
        Err(TransferError::NotOpen)
    );
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn size_and_quota_refusals_are_typed() {
    let dir = TempDir::new("refusals");
    let server = ChatServer::start(1, "Night Shift");
    let mut mila = seat(&server, 9).await;
    soon(mila.handle.open_chat(GENERAL)).await.expect("opens");
    soon(mila.handle.open_chat(RANDOM)).await.expect("opens");

    // Larger than the member may upload in that channel, as the mirror
    // knows the limit: refused here, and the server never hears of it.
    let large = Bytes::from(content(MIB + 1, 4));
    let id = soon(
        mila.handle
            .upload(RANDOM, NewUpload::bytes("large.bin", large)),
    )
    .await
    .expect("the upload starts");
    assert_eq!(
        failed(&mut mila.reader, id).await,
        TransferError::TooLarge {
            size: MIB as u64 + 1,
            max: MIB as u64
        }
    );
    assert!(server.uploads().is_empty());

    // A message that names a failed upload fails with it.
    let message = NewMessage {
        attachments: vec![id],
        ..NewMessage::default()
    };
    let key = soon(mila.handle.send_message(RANDOM, message))
        .await
        .expect("queued");
    let state = wait_for(&mut mila.reader, |state| {
        state.chats.get(RANDOM).is_some_and(|chat| {
            chat.messages
                .get(key)
                .is_some_and(|row| matches!(row.delivery, Delivery::Failed(_)))
        })
    })
    .await;
    assert!(matches!(
        state
            .chats
            .get(RANDOM)
            .unwrap()
            .messages
            .get(key)
            .unwrap()
            .delivery,
        Delivery::Failed(ChatError::Upload(TransferError::TooLarge { .. }))
    ));
    soon(mila.handle.discard_message(RANDOM, key))
        .await
        .expect("discarded");
    wait_for(&mut mila.reader, |state| state.transfers.is_empty()).await;

    // The server's own refusal: a quota is used up.
    server.knobs(|knobs| knobs.refuse_upload = Some(StatusCode::LimitExceeded));
    let id = soon(mila.handle.upload(
        GENERAL,
        NewUpload::bytes("small.bin", Bytes::from_static(b"small")),
    ))
    .await
    .expect("the upload starts");
    assert!(matches!(
        failed(&mut mila.reader, id).await,
        TransferError::Refused(RequestError::LimitExceeded { .. })
    ));
    // The row of a failed transfer is removed by cancelling it.
    assert!(soon(mila.handle.cancel_transfer(id)).await);
    wait_for(&mut mila.reader, |state| state.transfers.is_empty()).await;
    server.knobs(|knobs| knobs.refuse_upload = None);

    // A file that is not there, a name that is nothing once it is
    // cleaned, a media type that is none.
    let missing = soon(
        mila.handle
            .upload(GENERAL, NewUpload::file(dir.file("missing.bin"))),
    )
    .await
    .expect("the upload starts");
    assert_eq!(
        failed(&mut mila.reader, missing).await,
        TransferError::Io(std::io::ErrorKind::NotFound)
    );
    assert!(matches!(
        soon(
            mila.handle
                .upload(GENERAL, NewUpload::bytes("///", Bytes::new()))
        )
        .await,
        Err(TransferError::Name(_))
    ));
    assert!(matches!(
        soon(mila.handle.upload(
            GENERAL,
            NewUpload::bytes("a.txt", Bytes::new()).with_media_type("nonsense")
        ))
        .await,
        Err(TransferError::MediaType(_))
    ));
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_so_many_uploads_run_at_once() {
    let server = ChatServer::start(1, "Night Shift");
    let mut mila = seat(&server, 9).await;
    soon(mila.handle.open_chat(GENERAL)).await.expect("opens");

    server.knobs(|knobs| knobs.hold_upload_at = Some(1));
    let mut uploads = Vec::new();
    for n in 0..MAX_ACTIVE_UPLOADS + 2 {
        let bytes = Bytes::from(content(64 * 1024, 10 + n as u64));
        let id = soon(
            mila.handle
                .upload(GENERAL, NewUpload::bytes(format!("file {n}"), bytes)),
        )
        .await
        .expect("the upload starts");
        uploads.push(id);
    }
    // As many as may run are on the wire, the oldest first; the others
    // wait.
    let state = wait_for(&mut mila.reader, |state| {
        uploads[..MAX_ACTIVE_UPLOADS]
            .iter()
            .all(|id| transfer(state, *id).is_some_and(|row| row.status == TransferStatus::Active))
    })
    .await;
    for id in &uploads[MAX_ACTIVE_UPLOADS..] {
        assert_eq!(
            transfer(&state, *id).unwrap().status,
            TransferStatus::Queued
        );
    }
    until(|| server.uploads().len() == MAX_ACTIVE_UPLOADS).await;

    // The server reads on: every one of them completes.
    server.knobs(|knobs| knobs.hold_upload_at = None);
    for id in &uploads {
        assert_eq!(
            done(&mut mila.reader, *id).await.status,
            TransferStatus::Done
        );
    }
    // All of them go out with one message.
    let message = NewMessage {
        attachments: uploads.clone(),
        ..NewMessage::default()
    };
    soon(mila.handle.send_message(GENERAL, message))
        .await
        .expect("queued");
    let state = wait_for(&mut mila.reader, |state| state.transfers.is_empty()).await;
    let chat = state.chats.get(GENERAL).unwrap();
    assert_eq!(
        chat.messages.values().next().unwrap().attachments.len(),
        uploads.len()
    );
    server.shutdown().await;
}

/// Windows warns before it runs a file that came from elsewhere, when the
/// file says that it did. A download says so, and says nothing of where
/// from.
#[cfg(windows)]
#[track_caller]
fn assert_marked_as_downloaded(path: &Path) {
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    let mark = std::fs::read_to_string(stream).expect("the mark");
    assert_eq!(mark, "[ZoneTransfer]\r\nZoneId=3\r\n");
}

#[cfg(not(windows))]
fn assert_marked_as_downloaded(_: &Path) {}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_download_is_checked_against_its_attachment() {
    let dir = TempDir::new("download");
    let server = ChatServer::start(1, "Night Shift");
    let mut mila = seat(&server, 9).await;
    let bytes = content(2 * MIB + 77, 5);
    // The name is the server's, and looks like a path. It is shown and
    // nothing else: the file goes where the caller says.
    let attachment = server.add_file("..\\..\\evil.exe", Bytes::from(bytes.clone()));

    let good = dir.file("good.bin");
    let id = soon(mila.handle.download(&attachment, &good))
        .await
        .expect("the download starts");
    let row = done(&mut mila.reader, id).await;
    assert_eq!(row.status, TransferStatus::Done);
    assert_eq!(
        row.kind,
        TransferKind::Download {
            attachment_id: attachment.id
        }
    );
    assert_eq!(std::fs::read(&good).expect("the file"), bytes);
    assert_marked_as_downloaded(&good);
    let entries: Vec<_> = std::fs::read_dir(dir.path())
        .expect("the directory")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    assert_eq!(entries, ["good.bin"], "nothing else was written");

    // A server that sends other bytes: refused, and no file is left.
    server.knobs(|knobs| knobs.corrupt_download = true);
    let bad = dir.file("bad.bin");
    let id = soon(mila.handle.download(&attachment, &bad))
        .await
        .expect("the download starts");
    assert_eq!(
        failed(&mut mila.reader, id).await,
        TransferError::HashMismatch
    );
    assert!(!exists(&bad) && !exists(&part_of(&bad)));
    server.knobs(|knobs| knobs.corrupt_download = false);

    // A server that sends more than it announced: the stream is stopped,
    // and no file is left.
    server.knobs(|knobs| knobs.download_extra = 1_000);
    let long = dir.file("long.bin");
    let id = soon(mila.handle.download(&attachment, &long))
        .await
        .expect("the download starts");
    assert_eq!(failed(&mut mila.reader, id).await, TransferError::Overrun);
    assert!(!exists(&long) && !exists(&part_of(&long)));
    server.knobs(|knobs| knobs.download_extra = 0);
    assert_eq!(mila.handle.chat_diagnostics().transfers_refused, 2);
    assert!(mila.handle.state().connection.is_connected());

    // An attachment the server does not hold, and one without a hash.
    let mut gone = attachment.clone();
    gone.id = 424_242;
    let id = soon(mila.handle.download(&gone, dir.file("gone.bin")))
        .await
        .expect("the download starts");
    assert!(matches!(
        failed(&mut mila.reader, id).await,
        TransferError::Refused(RequestError::NotFound { .. })
    ));
    let mut hashless = attachment.clone();
    hashless.sha512 = Bytes::new();
    assert_eq!(
        soon(mila.handle.download(&hashless, dir.file("x.bin"))).await,
        Err(TransferError::BadAttachment)
    );
    drop(mila.client);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_download_continues_behind_a_partial_file() {
    let dir = TempDir::new("partial");
    let server = ChatServer::start(1, "Night Shift");
    let mut mila = seat(&server, 9).await;
    let bytes = content(3 * MIB, 6);
    let attachment = server.add_file("video.bin", Bytes::from(bytes.clone()));

    // An earlier attempt left the first megabyte.
    let target = dir.file("video.bin");
    std::fs::write(part_of(&target), &bytes[..MIB]).expect("the partial file");
    let id = soon(mila.handle.download(&attachment, &target))
        .await
        .expect("the download starts");
    assert_eq!(
        done(&mut mila.reader, id).await.status,
        TransferStatus::Done
    );
    assert_eq!(std::fs::read(&target).expect("the file"), bytes);
    assert_marked_as_downloaded(&target);
    assert!(!exists(&part_of(&target)));
    assert_eq!(server.asked().download_offsets, [MIB as u64]);

    // A partial file that is not the start of the attachment: the whole
    // is refused in the end, and nothing is left.
    let wrong = dir.file("wrong.bin");
    std::fs::write(part_of(&wrong), vec![0xEE; MIB]).expect("the partial file");
    let id = soon(mila.handle.download(&attachment, &wrong))
        .await
        .expect("the download starts");
    assert_eq!(
        failed(&mut mila.reader, id).await,
        TransferError::HashMismatch
    );
    assert!(!exists(&wrong) && !exists(&part_of(&wrong)));

    // The connection is lost in the middle: the download goes on with the
    // next one, behind what it has.
    server.knobs(|knobs| knobs.hold_download_at = Some(MIB as u64));
    let again = dir.file("again.bin");
    let id = soon(mila.handle.download(&attachment, &again))
        .await
        .expect("the download starts");
    wait_for(&mut mila.reader, |state| {
        transfer(state, id).is_some_and(|row| row.transferred >= (MIB / 2) as u64)
    })
    .await;
    server.close_all(CloseCode::ServerShutdown);
    server.knobs(|knobs| knobs.hold_download_at = None);
    assert_eq!(
        done(&mut mila.reader, id).await.status,
        TransferStatus::Done
    );
    assert_eq!(std::fs::read(&again).expect("the file"), bytes);
    let offsets = server.asked().download_offsets;
    let resumed = *offsets.last().expect("an offset");
    assert!(
        resumed > 0 && resumed < bytes.len() as u64,
        "resumed at {resumed}"
    );

    // Cancelled in the middle: the row and the partial file go.
    server.knobs(|knobs| knobs.hold_download_at = Some(MIB as u64));
    let never = dir.file("never.bin");
    let id = soon(mila.handle.download(&attachment, &never))
        .await
        .expect("the download starts");
    // One file, one download at a time.
    assert_eq!(
        soon(mila.handle.download(&attachment, &never)).await,
        Err(TransferError::PathInUse)
    );
    wait_for(&mut mila.reader, |state| {
        transfer(state, id).is_some_and(|row| row.transferred > 0)
    })
    .await;
    assert!(exists(&part_of(&never)));
    assert!(soon(mila.handle.cancel_transfer(id)).await);
    wait_for(&mut mila.reader, |state| transfer(state, id).is_none()).await;
    assert!(!exists(&never) && !exists(&part_of(&never)));
    server.shutdown().await;
}

/// Asks for an attachment in memory until the engine has an answer that
/// is not "not yet".
async fn inline(handle: &SessionHandle, attachment: &v2::Attachment) -> InlineLookup {
    soon(async {
        loop {
            match handle.inline_attachment(attachment) {
                InlineLookup::Pending => tokio::time::sleep(Duration::from_millis(5)).await,
                answer => return answer,
            }
        }
    })
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_attachment_is_fetched_into_memory_once_and_checked() {
    let server = ChatServer::start(1, "Night Shift");
    let mila = seat(&server, 9).await;
    let bytes = content(300 * 1024 + 5, 11);
    let attachment = server.add_file("capture.png", Bytes::from(bytes.clone()));
    assert_eq!(mila.client.engine.inline_cache_usage(), (0, 0));

    // The first question starts the fetch; the session says when it ended.
    let mut changes = mila.handle.reader().changes();
    assert_eq!(
        mila.handle.inline_attachment(&attachment),
        InlineLookup::Pending
    );
    let hash = PictureHash::from_slice(&attachment.sha512).expect("a hash");
    soon(async {
        loop {
            match changes.next().await {
                Some(Update::Batch(batch)) => {
                    if batch.changes.contains(&Change::Inline(hash)) {
                        return;
                    }
                }
                other => panic!("a batch of changes was expected, not {other:?}"),
            }
        }
    })
    .await;
    assert_eq!(
        mila.handle.inline_attachment(&attachment),
        InlineLookup::Ready(Bytes::from(bytes.clone()))
    );
    assert_eq!(mila.client.engine.inline_cache_usage(), (1, bytes.len()));
    // No row: nobody asked for a file.
    assert_eq!(mila.handle.state().transfers.len(), 0);

    // Asked again, and under another record with the same content: the
    // engine holds the bytes, and the server is not asked.
    let twin = server.add_file("the same again.png", Bytes::from(bytes.clone()));
    assert_ne!(twin.id, attachment.id);
    for record in [&attachment, &twin] {
        assert_eq!(
            mila.handle.inline_attachment(record),
            InlineLookup::Ready(Bytes::from(bytes.clone()))
        );
    }
    assert_eq!(server.asked().download_offsets, [0]);

    // What cannot be had is said at once, and nothing is asked: a file
    // longer than the engine holds in memory, an empty one, a record
    // without an id or a hash.
    let mut long = attachment.clone();
    long.size = MAX_INLINE_LEN + 1;
    let mut empty = attachment.clone();
    empty.size = 0;
    let mut nameless = attachment.clone();
    nameless.id = 0;
    let mut hashless = attachment.clone();
    hashless.sha512 = Bytes::new();
    for record in [&long, &empty, &nameless, &hashless] {
        assert_eq!(
            mila.handle.inline_attachment(record),
            InlineLookup::Unavailable
        );
    }
    assert_eq!(server.asked().download_offsets, [0]);

    // A server that sends other bytes, and one that sends more than it
    // announced: nothing is handed out, it is counted, and the file is
    // not asked for again at once.
    server.knobs(|knobs| knobs.corrupt_download = true);
    let other = server.add_file("other.png", Bytes::from(content(64 * 1024, 12)));
    assert_eq!(
        inline(&mila.handle, &other).await,
        InlineLookup::Unavailable
    );
    server.knobs(|knobs| {
        knobs.corrupt_download = false;
        knobs.download_extra = 1_000;
    });
    let longer = server.add_file("longer.png", Bytes::from(content(64 * 1024, 13)));
    assert_eq!(
        inline(&mila.handle, &longer).await,
        InlineLookup::Unavailable
    );
    server.knobs(|knobs| knobs.download_extra = 0);
    // The cache says so as soon as the fetch ended; the counters are
    // published with the change that announces it, a moment later.
    until(|| mila.handle.chat_diagnostics().transfers_refused == 2).await;
    for record in [&other, &longer] {
        assert_eq!(
            mila.handle.inline_attachment(record),
            InlineLookup::Unavailable
        );
    }
    assert_eq!(server.asked().download_offsets, [0, 0, 0]);
    assert_eq!(mila.client.engine.inline_cache_usage(), (1, bytes.len()));
    assert!(mila.handle.state().connection.is_connected());
    drop(mila.client);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fetches_into_memory_leave_the_file_streams_to_the_transfers() {
    let dir = TempDir::new("inline");
    let server = ChatServer::start(1, "Night Shift");
    let mut mila = seat(&server, 9).await;
    let big = server.add_file("big.bin", Bytes::from(content(MIB, 21)));
    let pictures: Vec<_> = (0..4)
        .map(|n| server.add_file("picture.png", Bytes::from(content(40 * 1024, 30 + n))))
        .collect();

    // Two downloads and two fetches into memory stand still on the four
    // file streams of the connection.
    server.knobs(|knobs| knobs.hold_download_at = Some(16 * 1024));
    let mut downloads = Vec::new();
    for name in ["one.bin", "two.bin"] {
        let id = soon(mila.handle.download(&big, dir.file(name)))
            .await
            .expect("the download starts");
        downloads.push(id);
    }
    for id in &downloads {
        wait_for(&mut mila.reader, |state| {
            transfer(state, *id).is_some_and(|row| row.status == TransferStatus::Active)
        })
        .await;
    }
    for picture in &pictures {
        assert_eq!(
            mila.handle.inline_attachment(picture),
            InlineLookup::Pending
        );
    }
    until(|| server.asked().download_offsets.len() == 4).await;
    // The other two wait: no fifth stream is opened, however long.
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(server.asked().download_offsets.len(), 4);

    // A third download waits as well, behind the two that run.
    let third = soon(mila.handle.download(&big, dir.file("three.bin")))
        .await
        .expect("the download is queued");
    assert_eq!(
        transfer(&mila.handle.state(), third)
            .expect("the row")
            .status,
        TransferStatus::Queued
    );

    // Everything arrives once the streams move again.
    server.knobs(|knobs| knobs.hold_download_at = None);
    for picture in &pictures {
        assert!(matches!(
            inline(&mila.handle, picture).await,
            InlineLookup::Ready(_)
        ));
    }
    for id in downloads.into_iter().chain([third]) {
        assert_eq!(
            done(&mut mila.reader, id).await.status,
            TransferStatus::Done
        );
    }
    assert_eq!(server.asked().download_offsets.len(), 7);
    drop(mila.client);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fetch_into_memory_goes_on_after_a_reconnect() {
    let server = ChatServer::start(1, "Night Shift");
    let mila = seat(&server, 9).await;
    let bytes = content(200 * 1024, 41);
    let attachment = server.add_file("capture.png", Bytes::from(bytes.clone()));

    server.knobs(|knobs| knobs.hold_download_at = Some(32 * 1024));
    assert_eq!(
        mila.handle.inline_attachment(&attachment),
        InlineLookup::Pending
    );
    until(|| server.asked().download_offsets.len() == 1).await;
    server.close_all(CloseCode::ServerShutdown);
    server.knobs(|knobs| knobs.hold_download_at = None);
    // Nothing was said about the file: it is fetched again, whole.
    assert_eq!(
        inline(&mila.handle, &attachment).await,
        InlineLookup::Ready(Bytes::from(bytes))
    );
    assert_eq!(server.asked().download_offsets, [0, 0]);
    drop(mila.client);
    server.shutdown().await;
}
