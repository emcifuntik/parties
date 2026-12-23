//! An attachment that is fetched into memory while somebody waits for it:
//! how much of it has arrived, and asking for it again when it did not
//! come.

mod support;

use core::time::Duration;

use parties_core::{InlineLookup, SessionHandle};
use parties_proto::bytes::Bytes;
use parties_proto::v2;
use support::chat::ChatServer;
use support::{Client, soon};

/// The length of the file: several of the pieces the server sends.
const LEN: usize = 200 * 1024;

/// Waits until a condition holds.
async fn until(check: impl Fn() -> bool) {
    soon(async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
}

/// A server with one file, and a member of it.
async fn party() -> (ChatServer, Client, SessionHandle, v2::Attachment) {
    let server = ChatServer::start(1, "Night Shift");
    let client = Client::new(9);
    let session = client.join_link(&server.link()).await;
    let handle = client.engine.session(session).expect("the session");
    let bytes: Vec<u8> = (0..=u8::MAX).cycle().take(LEN).collect();
    let file = server.add_file("capture.png", Bytes::from(bytes));
    (server, client, handle, file)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fetch_into_memory_says_how_much_has_arrived() {
    let (server, client, member, file) = party().await;
    // Nobody asked for it yet, and asking how far it is asks for nothing.
    assert_eq!(member.inline_received(&file), None);
    assert!(server.asked().download_offsets.is_empty());

    // It stands still in the middle.
    let half = LEN as u64 / 2;
    server.knobs(|knobs| knobs.hold_download_at = Some(half));
    assert_eq!(member.inline_attachment(&file), InlineLookup::Pending);
    until(|| member.inline_received(&file).is_some_and(|held| held > 0)).await;
    assert!(member.inline_received(&file) < Some(LEN as u64));
    assert_eq!(member.inline_attachment(&file), InlineLookup::Pending);

    // There, and no longer on its way.
    server.knobs(|knobs| knobs.hold_download_at = None);
    until(|| matches!(member.inline_attachment(&file), InlineLookup::Ready(_))).await;
    assert_eq!(member.inline_received(&file), None);
    drop(client);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_that_did_not_come_is_asked_for_again_when_the_user_says_so() {
    let (server, client, member, file) = party().await;
    server.knobs(|knobs| knobs.corrupt_download = true);
    assert_eq!(member.inline_attachment(&file), InlineLookup::Pending);
    until(|| member.inline_attachment(&file) == InlineLookup::Unavailable).await;
    assert_eq!(member.inline_received(&file), None);

    // The party is well again. By itself the engine waits.
    server.knobs(|knobs| knobs.corrupt_download = false);
    assert_eq!(member.inline_attachment(&file), InlineLookup::Unavailable);
    assert_eq!(server.asked().download_offsets, [0]);
    // The user does not.
    assert_eq!(member.retry_inline_attachment(&file), InlineLookup::Pending);
    until(|| matches!(member.inline_attachment(&file), InlineLookup::Ready(_))).await;
    assert_eq!(server.asked().download_offsets, [0, 0]);
    // Of a file that is there nothing is asked again.
    assert!(matches!(
        member.retry_inline_attachment(&file),
        InlineLookup::Ready(_)
    ));
    assert_eq!(server.asked().download_offsets, [0, 0]);
    drop(client);
    server.shutdown().await;
}

/// The memory for files is the engine's and outlives the session: nothing
/// in it says that a fetch goes on that ended with the session.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_session_that_ends_during_a_fetch_leaves_no_count_of_it() {
    let (server, client, member, file) = party().await;
    server.knobs(|knobs| knobs.hold_download_at = Some(LEN as u64 / 2));
    assert_eq!(member.inline_attachment(&file), InlineLookup::Pending);
    until(|| member.inline_received(&file).is_some_and(|held| held > 0)).await;
    assert!(client.engine.disconnect(member.id()).await);
    assert_eq!(member.inline_received(&file), None);
    drop(client);
    server.shutdown().await;
}
