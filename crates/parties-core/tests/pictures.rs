//! Profile pictures, end to end
//! (`docs/architecture/13-profiles-access-and-hardware-keys.md` section 3):
//! a picture is fetched once however many members use it, checked against
//! its hash, and kept in a bounded cache; the user's own is checked before
//! it is stored and sent.

mod support;

use core::time::Duration;

use parties_core::{
    Change, ChangeStream, Picture, PictureError, PictureHash, PictureLookup, SessionHandle, Update,
};
use parties_proto::bytes::Bytes;
use parties_proto::v2::PictureFormat;
use support::chat::ChatServer;
use support::{Client, soon};

/// A file that starts as a PNG of this size does, padded to `len` bytes.
/// The engine reads headers and decodes nothing, so this is a picture to
/// it.
fn png(width: u32, height: u32, len: usize, salt: u8) -> Bytes {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    bytes.extend_from_slice(&13_u32.to_be_bytes());
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.resize(len.max(bytes.len() + 1), salt);
    Bytes::from(bytes)
}

struct Seat {
    client: Client,
    handle: SessionHandle,
    user_id: u64,
}

async fn seat(server: &ChatServer, seed: u8) -> Seat {
    let client = Client::new(seed);
    let session = client.join_link(&server.link()).await;
    let handle = client.engine.session(session).expect("the session");
    let user_id = handle.state().user_id;
    Seat {
        client,
        handle,
        user_id,
    }
}

/// Waits until the session says that the fetch of a picture ended.
async fn fetched(changes: &mut ChangeStream, hash: PictureHash) {
    soon(async {
        loop {
            match changes.next().await {
                Some(Update::Batch(batch)) => {
                    if batch.changes.contains(&Change::Picture(hash)) {
                        return;
                    }
                }
                other => panic!("a batch of changes was expected, not {other:?}"),
            }
        }
    })
    .await;
}

/// Waits until a member of the mirror has a picture hash.
async fn has_picture(handle: &SessionHandle, user_id: u64) {
    let mut reader = handle.reader();
    soon(reader.wait_for(|state| {
        state
            .member(user_id)
            .is_some_and(|member| !member.picture_sha512.is_empty())
    }))
    .await
    .expect("the session is alive");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_picture_is_fetched_once_for_everyone_who_uses_it() {
    let server = ChatServer::start(1, "Night Shift");
    let mila = seat(&server, 9).await;
    server.add_member(2_001, "Ada");
    server.add_member(2_002, "Grace");
    server.add_member(2_003, "Nobody");
    let data = png(256, 256, 40_000, 1);
    let hash = server.give_picture(2_001, PictureFormat::Png, data.clone());
    server.give_picture(2_002, PictureFormat::Png, data.clone());
    has_picture(&mila.handle, 2_002).await;
    let hash = PictureHash::from_slice(&hash).expect("a hash");

    // A member without a picture, and a member nobody knows.
    assert_eq!(mila.handle.picture_of(2_003), PictureLookup::None);
    assert_eq!(mila.handle.picture_of(999_999), PictureLookup::None);

    // Asked for both members: not yet, and a fetch is under way.
    let mut changes = mila.handle.reader().changes();
    assert_eq!(mila.handle.picture_of(2_001), PictureLookup::Pending);
    assert_eq!(mila.handle.picture_of(2_002), PictureLookup::Pending);
    assert_eq!(mila.handle.picture_of(2_001), PictureLookup::Pending);
    fetched(&mut changes, hash).await;

    // Both have it now, and the server was asked once, for one hash.
    let expected = PictureLookup::Ready(Picture {
        format: PictureFormat::Png,
        bytes: data.clone(),
    });
    assert_eq!(mila.handle.picture_of(2_001), expected);
    assert_eq!(mila.handle.picture_of(2_002), expected);
    assert_eq!(mila.handle.picture(hash), expected);
    let asked = server.asked().pictures;
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].len(), 1);
    assert_eq!(mila.client.engine.picture_cache_usage(), (1, data.len()));

    // A second engine has a cache of its own; a second session of the
    // same engine would share this one.
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(server.asked().pictures.len(), 1);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_picture_that_is_not_the_one_asked_for_is_refused() {
    let server = ChatServer::start(1, "Night Shift");
    let mila = seat(&server, 9).await;
    server.add_member(2_001, "Ada");
    server.add_member(2_002, "Grace");
    server.add_member(2_003, "Nobody");
    let wrong = server.give_picture(2_001, PictureFormat::Png, png(256, 256, 3_000, 1));
    let huge = server.give_picture(2_002, PictureFormat::Png, png(256, 256, 70_000, 2));
    // A picture that states more pixels than a picture has.
    let wide = server.give_picture(2_003, PictureFormat::Png, png(4_096, 4_096, 3_000, 3));
    has_picture(&mila.handle, 2_003).await;
    let [wrong, huge, wide] =
        [wrong, huge, wide].map(|hash| PictureHash::from_slice(&hash).expect("a hash"));

    // Other bytes than the hash names.
    server.knobs(|knobs| knobs.wrong_picture = true);
    let mut changes = mila.handle.reader().changes();
    assert_eq!(mila.handle.picture_of(2_001), PictureLookup::Pending);
    fetched(&mut changes, wrong).await;
    assert_eq!(mila.handle.picture_of(2_001), PictureLookup::Unavailable);
    assert_eq!(mila.handle.chat_diagnostics().pictures_refused, 1);
    server.knobs(|knobs| knobs.wrong_picture = false);

    // A picture announced as larger than a picture may be.
    server.knobs(|knobs| knobs.huge_picture = true);
    assert_eq!(mila.handle.picture_of(2_002), PictureLookup::Pending);
    fetched(&mut changes, huge).await;
    assert_eq!(mila.handle.picture_of(2_002), PictureLookup::Unavailable);
    assert_eq!(mila.handle.chat_diagnostics().pictures_refused, 2);
    server.knobs(|knobs| knobs.huge_picture = false);

    // The right bytes of a picture that is no profile picture.
    assert_eq!(mila.handle.picture_of(2_003), PictureLookup::Pending);
    fetched(&mut changes, wide).await;
    assert_eq!(mila.handle.picture_of(2_003), PictureLookup::Unavailable);
    assert_eq!(mila.handle.chat_diagnostics().pictures_refused, 3);

    // Nothing of it is held, nothing is asked for again for now, and the
    // session is still there.
    assert_eq!(mila.client.engine.picture_cache_usage(), (0, 0));
    let asked = server.asked().pictures.len();
    assert_eq!(mila.handle.picture_of(2_001), PictureLookup::Unavailable);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(server.asked().pictures.len(), asked);
    assert!(mila.handle.state().connection.is_connected());

    // A hash the server does not hold at all.
    let unknown = PictureHash::of(b"nobody has this");
    assert_eq!(mila.handle.picture(unknown), PictureLookup::Pending);
    fetched(&mut changes, unknown).await;
    assert_eq!(mila.handle.picture(unknown), PictureLookup::Unavailable);
    // Missing is not refused: the server said so itself.
    assert_eq!(mila.handle.chat_diagnostics().pictures_refused, 3);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_own_picture_is_checked_stored_and_sent() {
    let server = ChatServer::start(1, "Night Shift");
    let mila = seat(&server, 9).await;
    let jonas = seat(&server, 10).await;

    // What is not a profile picture is refused before anything is stored
    // or sent.
    let refused = [
        (Bytes::new(), PictureError::Empty),
        (
            Bytes::from_static(b"GIF89a, not a picture"),
            PictureError::Format,
        ),
        (
            png(512, 512, 2_000, 1),
            PictureError::Dimensions {
                width: 512,
                height: 512,
            },
        ),
        (
            png(256, 256, 128 * 1024 + 1, 1),
            PictureError::TooLarge {
                len: 128 * 1024 + 1,
                max: 128 * 1024,
            },
        ),
    ];
    for (bytes, error) in refused {
        assert_eq!(
            soon(mila.client.engine.set_picture(bytes)).await,
            Err(error)
        );
    }
    assert!(server.picture_of(mila.user_id).is_empty());
    assert_eq!(server.asked().pictures_uploaded, 0);

    // A picture: stored, announced, and sent because the server asks.
    let data = png(256, 256, 100_000, 7);
    let update = soon(mila.client.engine.set_picture(data.clone()))
        .await
        .expect("a picture");
    let hash = update.hash.expect("the hash of the picture");
    assert_eq!(hash, PictureHash::of(&data));
    assert_eq!(update.sessions.len(), 1);
    assert_eq!(update.sessions[0].1, Ok(()));
    assert_eq!(server.picture_of(mila.user_id).as_ref(), hash.as_bytes());
    assert_eq!(server.asked().pictures_uploaded, 1);
    let stored = mila
        .client
        .store(|store| store.profile_picture())
        .await
        .expect("the store reads")
        .expect("a picture is stored");
    assert_eq!(stored.bytes, data);

    // The other member sees the hash, and gets the bytes by it.
    has_picture(&jonas.handle, mila.user_id).await;
    let mut changes = jonas.handle.reader().changes();
    assert_eq!(
        jonas.handle.picture_of(mila.user_id),
        PictureLookup::Pending
    );
    fetched(&mut changes, hash).await;
    assert_eq!(
        jonas.handle.picture_of(mila.user_id),
        PictureLookup::Ready(Picture {
            format: PictureFormat::Png,
            bytes: data.clone(),
        })
    );
    // The owner of the picture never has to fetch it.
    assert!(matches!(
        mila.handle.picture_of(mila.user_id),
        PictureLookup::Ready(_)
    ));

    // The same picture again: the server holds it and asks for nothing.
    let again = soon(mila.client.engine.set_picture(data.clone()))
        .await
        .expect("a picture");
    assert_eq!(again.sessions[0].1, Ok(()));
    assert_eq!(server.asked().pictures_uploaded, 1);

    // No picture.
    let removed = soon(mila.client.engine.remove_picture())
        .await
        .expect("removed");
    assert_eq!(removed.hash, None);
    assert_eq!(removed.sessions[0].1, Ok(()));
    assert!(server.picture_of(mila.user_id).is_empty());
    let stored = mila
        .client
        .store(|store| store.profile_picture())
        .await
        .expect("the store reads");
    assert!(stored.is_none());
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_picture_set_before_connecting_is_sent_at_sign_in() {
    let server = ChatServer::start(1, "Night Shift");
    let client = Client::new(9);
    // No session yet: the picture is stored, and nobody is told.
    let data = png(256, 256, 9_000, 4);
    let update = soon(client.engine.set_picture(data.clone()))
        .await
        .expect("a picture");
    assert!(update.sessions.is_empty());

    // The sign-in presents the hash; the server does not hold it and asks
    // for the bytes; the session sends them by itself.
    let session = client.join_link(&server.link()).await;
    let user_id = client.state(session).user_id;
    soon(async {
        while server.picture_of(user_id).is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    assert_eq!(
        server.picture_of(user_id).as_ref(),
        PictureHash::of(&data).as_bytes()
    );
    assert_eq!(server.asked().pictures_uploaded, 1);
    server.shutdown().await;
}
