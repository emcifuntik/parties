//! Preview pictures of video tracks in the world
//! (`docs/rust-rewrite/03-protocol-v2.md` section 6.6): what the server
//! takes and from whom, what it refuses and with which status, what it
//! holds and for how long, who learns of a preview and who may fetch one.
//! `tests/net.rs` sends one over a real connection.

mod common;

use core::time::Duration;

use common::{Client, Harness, SECOND, code};
use parties_perm::{ChannelId, Permissions};
use parties_proto::bulk;
use parties_proto::bytes::Bytes;
use parties_proto::ids::TrackId;
use parties_proto::limits::{
    MAX_TRACK_PREVIEW_HEIGHT, MAX_TRACK_PREVIEW_LEN, MAX_TRACK_PREVIEW_WIDTH,
    MIN_TRACK_PREVIEW_INTERVAL, TRACK_PREVIEW_INTERVAL,
};
use parties_proto::v2::{self, StatusCode, client_frame::Body, event, response::Payload};

/// The minimum interval of a server as it ships.
const MIN_INTERVAL: Duration = MIN_TRACK_PREVIEW_INTERVAL;

/// A PNG as far as the server looks: the signature, the header chunk with
/// this size, and `len` bytes in all that depend on `seed`.
fn png(width: u32, height: u32, len: usize, seed: u8) -> Bytes {
    let mut data = b"\x89PNG\r\n\x1a\n".to_vec();
    data.extend_from_slice(&13_u32.to_be_bytes());
    data.extend_from_slice(b"IHDR");
    data.extend_from_slice(&width.to_be_bytes());
    data.extend_from_slice(&height.to_be_bytes());
    data.extend((data.len()..len).map(|index| index.to_le_bytes()[0] ^ seed));
    data.truncate(len);
    Bytes::from(data)
}

/// Three members in the voice channel: `a` shares, `b` and `c` are there.
/// `d` is a member who is in no voice channel.
struct Room {
    h: Harness,
    owner: Client,
    a: Client,
    b: Client,
    c: Client,
    d: Client,
    channel: ChannelId,
}

fn room() -> Room {
    let (mut h, owner) = Harness::open();
    let channel = h.channel("General");
    let a = h.join(2, "A");
    let b = h.join(3, "B");
    let c = h.join(4, "C");
    let d = h.join(5, "D");
    for client in [a, b, c] {
        h.join_voice(client, channel);
    }
    h.check();
    Room {
        h,
        owner,
        a,
        b,
        c,
        d,
        channel,
    }
}

impl Room {
    /// The network part asks before it reads a byte, then hands the bytes
    /// over: both, as one upload.
    fn send(&mut self, from: Client, track: TrackId, data: &Bytes) -> Result<u32, v2::Status> {
        self.h
            .world
            .preview_ticket(from.session, track, MIN_INTERVAL, self.h.now)?;
        self.store(from, track, data)
    }

    /// The bytes handed over without the question before them.
    fn store(&mut self, from: Client, track: TrackId, data: &Bytes) -> Result<u32, v2::Status> {
        let (result, outcome) = self.h.world.preview_stored(
            from.session,
            track,
            data.clone(),
            MIN_INTERVAL,
            self.h.now,
        );
        self.h.absorb(outcome);
        result
    }

    #[track_caller]
    fn refused(&mut self, from: Client, track: TrackId, data: &Bytes, expected: StatusCode) {
        let before = self.h.world.previews_held();
        let status = self
            .send(from, track, data)
            .expect_err("the preview is refused");
        assert_eq!(status.code, expected as i32, "{status:?}");
        assert_eq!(self.h.world.previews_held(), before, "nothing was kept");
    }

    fn fetch(&mut self, client: Client, track: TrackId) -> v2::Response {
        self.h.bulk(
            client,
            Body::FetchTrackPreview(v2::FetchTrackPreview { track_id: track.0 }),
        )
    }

    /// What `client` gets when it fetches the preview of `track`.
    #[track_caller]
    fn fetched(&mut self, client: Client, track: TrackId) -> Option<bulk::FetchedTrackPreview> {
        let response = self.fetch(client, track);
        assert_eq!(code(&response), StatusCode::Ok, "{:?}", response.status);
        let Some(Payload::FetchTrackPreview(page)) = response.payload else {
            panic!("the page of a preview");
        };
        bulk::track_preview(page).expect("a page that keeps the rules")
    }

    /// What `Subscribe` answers `client` for `track`: who may watch.
    fn subscribe(&mut self, client: Client, track: TrackId) -> StatusCode {
        let response = self.h.request(
            client,
            Body::Subscribe(v2::Subscribe {
                track_id: track.0,
                audio_only: false,
            }),
        );
        let answer = code(&response);
        if answer == StatusCode::Ok {
            self.h.ok(
                client,
                Body::Unsubscribe(v2::Unsubscribe { track_id: track.0 }),
            );
        }
        answer
    }

    fn version_seen(&self, client: Client, track: TrackId) -> u32 {
        self.h.mirror(client).tracks[&track.0].preview_version
    }
}

#[test]
fn the_publisher_sends_a_preview_and_everyone_who_sees_the_track_learns_of_it() {
    let mut r = room();
    let screen = r.h.publish(r.a, v2::TrackKind::Screen, None);
    assert_eq!(r.h.world.previews_held(), (0, 0));
    assert_eq!(r.version_seen(r.b, screen), 0);
    assert_eq!(r.fetched(r.b, screen), None, "none yet");

    let marks = [r.a, r.b, r.c, r.d].map(|client| r.h.mark(client));
    let first = png(640, 360, 90_000, 1);
    assert_eq!(r.send(r.a, screen, &first), Ok(1));
    assert_eq!(r.h.world.previews_held(), (1, 90_000));
    // The event names the track and the version, and carries no picture.
    for (client, mark) in [r.a, r.b, r.c, r.d].into_iter().zip(marks) {
        assert_eq!(
            r.h.mirror(client).kinds_since(mark),
            ["TrackPreviewChanged"]
        );
        let event = r.h.mirror(client).events.last().expect("the event");
        assert_eq!(
            event.body,
            Some(event::Body::TrackPreviewChanged(v2::TrackPreviewChanged {
                track_id: screen.0,
                version: 1,
            }))
        );
        assert_eq!(r.version_seen(client, screen), 1);
    }

    // Who may watch fetches the bytes as they were sent.
    let fetched = r.fetched(r.b, screen).expect("the preview");
    assert_eq!(
        (fetched.version, fetched.width, fetched.height),
        (1, 640, 360)
    );
    assert_eq!(fetched.data, first);

    // A minute later the next one takes its place.
    r.h.advance(TRACK_PREVIEW_INTERVAL.as_secs() * SECOND);
    let second = png(480, 270, 40_000, 2);
    assert_eq!(r.send(r.a, screen, &second), Ok(2));
    assert_eq!(r.h.world.previews_held(), (1, 40_000), "one a track");
    let fetched = r.fetched(r.c, screen).expect("the preview");
    assert_eq!(
        (fetched.version, fetched.width, fetched.height),
        (2, 480, 270)
    );
    assert_eq!(fetched.data, second);

    // Someone who signs in later finds the version in the snapshot.
    let late = r.h.join(6, "Late");
    assert_eq!(r.version_seen(late, screen), 2);
    r.h.check();
}

#[test]
fn a_camera_has_a_preview_as_a_screen_has() {
    let mut r = room();
    let screen = r.h.publish(r.a, v2::TrackKind::Screen, None);
    let camera = r.h.publish(r.a, v2::TrackKind::Camera, None);
    let of_screen = png(640, 360, 50_000, 1);
    let of_camera = png(203, 360, 30_000, 2);
    assert_eq!(r.send(r.a, screen, &of_screen), Ok(1));
    // Each track has its own interval and its own versions.
    assert_eq!(r.send(r.a, camera, &of_camera), Ok(1));
    assert_eq!(r.h.world.previews_held(), (2, 80_000));
    assert_eq!(r.fetched(r.b, screen).expect("one").data, of_screen);
    let fetched = r.fetched(r.b, camera).expect("one");
    assert_eq!((fetched.width, fetched.height), (203, 360));
    assert_eq!(fetched.data, of_camera);
    r.h.check();
}

#[test]
fn a_preview_is_taken_only_from_who_shares_the_track_while_it_is_live() {
    let mut r = room();
    let screen = r.h.publish(r.a, v2::TrackKind::Screen, None);
    let good = png(640, 360, 20_000, 1);

    // The track of somebody else: another member of the room, the owner
    // of the server, a member outside the room.
    for other in [r.b, r.owner, r.d] {
        r.refused(other, screen, &good, StatusCode::NotFound);
    }
    // A track that never was.
    r.refused(r.a, TrackId(4000), &good, StatusCode::NotFound);
    r.refused(r.a, TrackId(0), &good, StatusCode::NotFound);
    // A track that is no video.
    let voice = r.h.publish(r.a, v2::TrackKind::Voice, None);
    r.refused(r.a, voice, &good, StatusCode::Invalid);
    let audio = r.h.publish(r.a, v2::TrackKind::ScreenAudio, Some(screen));
    r.refused(r.a, audio, &good, StatusCode::Invalid);

    // A track that ended: unpublished, and the same after its publisher
    // left the room.
    assert_eq!(r.send(r.a, screen, &good), Ok(1));
    r.h.ok(
        r.a,
        Body::UnpublishTrack(v2::UnpublishTrack { track_id: screen.0 }),
    );
    r.refused(r.a, screen, &good, StatusCode::NotFound);
    let camera = r.h.publish(r.a, v2::TrackKind::Camera, None);
    r.h.ok(r.a, Body::LeaveVoice(v2::LeaveVoice {}));
    r.refused(r.a, camera, &good, StatusCode::NotFound);
    r.h.check();
}

#[test]
fn what_is_no_preview_is_refused_with_a_status_that_says_why() {
    let mut r = room();
    let screen = r.h.publish(r.a, v2::TrackKind::Screen, None);

    // No PNG: a JPEG, noise, a PNG cut off inside its header.
    let mut jpeg = b"\xff\xd8\xff\xe0\x00\x10JFIF".to_vec();
    jpeg.resize(5_000, 7);
    r.refused(r.a, screen, &Bytes::from(jpeg), StatusCode::Invalid);
    r.refused(
        r.a,
        screen,
        &Bytes::from(vec![0_u8; 300]),
        StatusCode::Invalid,
    );
    r.refused(r.a, screen, &png(640, 360, 20, 1), StatusCode::Invalid);

    // A PNG whose header states a size over the limit, in either
    // direction, or no size.
    for (width, height) in [
        (MAX_TRACK_PREVIEW_WIDTH + 1, MAX_TRACK_PREVIEW_HEIGHT),
        (MAX_TRACK_PREVIEW_WIDTH, MAX_TRACK_PREVIEW_HEIGHT + 1),
        (3840, 2160),
        (u32::MAX, u32::MAX),
        (0, 360),
        (640, 0),
    ] {
        r.refused(
            r.a,
            screen,
            &png(width, height, 5_000, 1),
            StatusCode::LimitExceeded,
        );
    }

    // More bytes than a preview has; none at all.
    r.refused(
        r.a,
        screen,
        &png(640, 360, MAX_TRACK_PREVIEW_LEN + 1, 1),
        StatusCode::LimitExceeded,
    );
    r.refused(r.a, screen, &Bytes::new(), StatusCode::LimitExceeded);

    // The largest one there is passes, after all that was refused: a
    // refusal does not count against the interval.
    assert_eq!(
        r.send(
            r.a,
            screen,
            &png(
                MAX_TRACK_PREVIEW_WIDTH,
                MAX_TRACK_PREVIEW_HEIGHT,
                MAX_TRACK_PREVIEW_LEN,
                1
            )
        ),
        Ok(1)
    );
    assert_eq!(r.h.world.previews_held(), (1, MAX_TRACK_PREVIEW_LEN));
    r.h.check();
}

#[test]
fn a_preview_sent_too_soon_after_the_last_is_refused() {
    let mut r = room();
    let screen = r.h.publish(r.a, v2::TrackKind::Screen, None);
    let first = png(640, 360, 20_000, 1);
    let next = png(640, 360, 20_000, 2);
    assert_eq!(r.send(r.a, screen, &first), Ok(1));

    // At once, and a moment before the interval is over: refused before a
    // byte would be read, with the time to wait.
    let status = r.send(r.a, screen, &next).expect_err("too soon");
    assert_eq!(status.code, StatusCode::RateLimited as i32);
    assert_eq!(u128::from(status.retry_after_ms), MIN_INTERVAL.as_millis());
    let interval = u64::try_from(MIN_INTERVAL.as_millis()).expect("fits");
    r.h.advance(interval - 1);
    let status = r.send(r.a, screen, &next).expect_err("too soon");
    assert_eq!(status.code, StatusCode::RateLimited as i32);
    assert_eq!(status.retry_after_ms, 1);
    // Two streams that both passed the question: the second to arrive is
    // refused when its bytes are handed over.
    let status = r.store(r.a, screen, &next).expect_err("too soon");
    assert_eq!(status.code, StatusCode::RateLimited as i32);
    assert_eq!(r.fetched(r.b, screen).expect("the first").data, first);
    assert_eq!(r.version_seen(r.b, screen), 1);

    // On the interval it is taken.
    r.h.advance(1);
    assert_eq!(r.send(r.a, screen, &next), Ok(2));
    assert_eq!(r.fetched(r.b, screen).expect("the next").data, next);

    // The interval is the track's: a share that starts anew is a new
    // track, and its first preview is taken at once.
    r.h.ok(
        r.a,
        Body::UnpublishTrack(v2::UnpublishTrack { track_id: screen.0 }),
    );
    let again = r.h.publish(r.a, v2::TrackKind::Screen, None);
    assert_eq!(r.send(r.a, again, &first), Ok(1));
    r.h.check();
}

#[test]
fn the_preview_is_gone_with_the_track() {
    let mut r = room();
    let good = png(640, 360, 20_000, 1);

    // The publisher unpublishes.
    let screen = r.h.publish(r.a, v2::TrackKind::Screen, None);
    assert_eq!(r.send(r.a, screen, &good), Ok(1));
    assert_eq!(r.h.world.previews_held(), (1, 20_000));
    r.h.ok(
        r.a,
        Body::UnpublishTrack(v2::UnpublishTrack { track_id: screen.0 }),
    );
    assert_eq!(r.h.world.previews_held(), (0, 0));
    assert_eq!(code(&r.fetch(r.b, screen)), StatusCode::NotFound);

    // The publisher leaves the room.
    let screen = r.h.publish(r.a, v2::TrackKind::Screen, None);
    assert_eq!(r.send(r.a, screen, &good), Ok(1));
    r.h.ok(r.a, Body::LeaveVoice(v2::LeaveVoice {}));
    assert_eq!(r.h.world.previews_held(), (0, 0));
    assert_eq!(code(&r.fetch(r.b, screen)), StatusCode::NotFound);

    // The publisher's connection ends.
    r.h.join_voice(r.a, r.channel);
    let camera = r.h.publish(r.a, v2::TrackKind::Camera, None);
    assert_eq!(r.send(r.a, camera, &good), Ok(1));
    assert_eq!(r.h.world.previews_held(), (1, 20_000));
    r.h.disconnect(r.a);
    assert_eq!(r.h.world.previews_held(), (0, 0));
    assert_eq!(code(&r.fetch(r.b, camera)), StatusCode::NotFound);

    // The publisher loses the permission to share.
    let screen = r.h.publish(r.b, v2::TrackKind::Screen, None);
    assert_eq!(r.send(r.b, screen, &good), Ok(1));
    let everyone = r.h.everyone();
    r.h.overwrite_role(
        r.owner,
        r.channel,
        everyone,
        Permissions::EMPTY,
        Permissions::STREAM_SCREEN,
    );
    assert_eq!(r.h.world.previews_held(), (0, 0));
    r.h.check();
}

#[test]
fn who_may_watch_a_stream_may_fetch_its_preview_and_nobody_else() {
    let mut r = room();
    let screen = r.h.publish(r.a, v2::TrackKind::Screen, None);
    let voice = r.h.publish(r.a, v2::TrackKind::Voice, None);
    let picture = png(640, 360, 70_000, 1);
    assert_eq!(r.send(r.a, screen, &picture), Ok(1));

    // A second room, with a member in it.
    let other =
        r.h.create_channel(r.owner, v2::ChannelKind::Voice, "Other", None);
    let e = r.h.join(6, "E");
    r.h.join_voice(e, other);

    // Whoever asks, the answer is the answer of `Subscribe`.
    let cases = [
        // A member of the room.
        (r.b, screen, StatusCode::Ok),
        (r.c, screen, StatusCode::Ok),
        // The publisher itself: nobody watches their own stream.
        (r.a, screen, StatusCode::Invalid),
        // A member who is in no room, the owner of the server included.
        (r.d, screen, StatusCode::FailedPrecondition),
        (r.owner, screen, StatusCode::FailedPrecondition),
        // A member of another room.
        (e, screen, StatusCode::NotFound),
        // No video track, and no track at all.
        (r.b, voice, StatusCode::Invalid),
        (r.b, TrackId(4000), StatusCode::NotFound),
    ];
    for (client, track, expected) in cases {
        let response = r.fetch(client, track);
        assert_eq!(code(&response), expected, "{client:?} {track:?}");
        assert_eq!(
            r.subscribe(client, track),
            expected,
            "{client:?} {track:?}: as Subscribe"
        );
        if expected == StatusCode::Ok {
            assert_eq!(r.fetched(client, track).expect("one").data, picture);
        } else {
            assert!(response.payload.is_none(), "a refusal carries no picture");
        }
    }

    // A member who may not enter the room cannot watch, and cannot fetch.
    let everyone = r.h.everyone();
    let guests = r.h.create_role(r.owner, "Guests", Permissions::EMPTY);
    r.h.assign(r.owner, r.d, guests);
    r.h.overwrite_role(
        r.owner,
        r.channel,
        guests,
        Permissions::EMPTY,
        Permissions::CONNECT,
    );
    let _ = everyone;
    let refused = r.h.request(
        r.d,
        Body::JoinVoice(v2::JoinVoice {
            channel_id: r.channel.0,
            decode_codecs: vec![v2::VideoCodec::H264 as i32],
            ..Default::default()
        }),
    );
    assert_eq!(code(&refused), StatusCode::PermissionDenied);
    assert_eq!(code(&r.fetch(r.d, screen)), StatusCode::FailedPrecondition);

    // A member of the room who is moved out of it may no longer.
    assert_eq!(code(&r.fetch(r.c, screen)), StatusCode::Ok);
    r.h.join_voice(r.c, other);
    assert_eq!(code(&r.fetch(r.c, screen)), StatusCode::NotFound);
    r.h.check();
}

#[test]
fn the_request_travels_on_a_bulk_stream_only() {
    let mut r = room();
    let screen = r.h.publish(r.a, v2::TrackKind::Screen, None);
    r.h.refused(
        r.b,
        Body::FetchTrackPreview(v2::FetchTrackPreview { track_id: screen.0 }),
        StatusCode::Invalid,
    );
}

#[test]
fn a_clock_that_went_back_does_not_lock_a_track_out() {
    let mut r = room();
    let screen = r.h.publish(r.a, v2::TrackKind::Screen, None);
    let good = png(640, 360, 20_000, 1);
    assert_eq!(r.send(r.a, screen, &good), Ok(1));
    // The question with a time before the last preview: allowed.
    let earlier = parties_perm::Timestamp(r.h.now.0 - 5 * SECOND);
    assert_eq!(
        r.h.world
            .preview_ticket(r.a.session, screen, MIN_INTERVAL, earlier),
        Ok(())
    );
}
