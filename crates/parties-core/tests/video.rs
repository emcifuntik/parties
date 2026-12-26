//! Video against the real server, in process: one engine shares a test
//! pattern into its voice room, others watch it, and what they are shown
//! is checked against what was shared (the pattern draws its number into
//! every picture).
//!
//! Nothing here touches a screen, a camera or a GPU: every engine runs on
//! the default video host, test patterns and the software codecs. The
//! tests that need the real things are in `video_devices.rs`, ignored.
//!
//! These run in real time, in debug builds and next to each other: the
//! pictures are small and the bounds generous.

mod support;

use core::time::Duration;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use parties_core::limits::LIMIT_RECOVERY;
use parties_core::video::{
    Codec, DisplayFrame, OpenedSource, Scale, SourceError, SyntheticSources,
};
use parties_core::{
    AppliedSettings, Change, ChangeStream, Connect, LeaveCause, RequestError, ServerRef,
    SessionHandle, SessionId, SessionReader, SessionState, ShareEnd, ShareKind, SharePhase,
    ShareSettings, ShareSource, ShareTargets, SyntheticPattern, Update, VideoControl, VideoError,
    VideoFrames, VideoHost, VideoSources, VideoStream, WatchState,
};
use parties_encdec::{CodecSet, I420Frame};
use parties_identity::JoinLink;
use parties_perm::{LimitKind, Permissions, RoleLimits};
use parties_proto::v2::{self, ChannelKind};
use parties_testkit::relay::{ImpairedRelay, LinkImpairment, Outage};
use parties_video::source::synthetic::{read_index, render};
use parties_video::{CapturedFrame, Codecs, SendDrop, SourceKind, SourceRequest, VideoSource};
use support::greedy::{Appetite, Told, greedy_host};
use support::real::RealServer;
use support::{Client, soon, wait_for};

/// The size of the pattern the tests share.
const SIZE: (u32, u32) = (320, 180);

/// A picture that came through the software codecs at a megabit is this
/// close to its original, or closer.
const PSNR_FLOOR_DB: f64 = 30.0;

struct Seat {
    client: Client,
    session: SessionId,
    handle: SessionHandle,
    reader: SessionReader,
    user_id: u64,
}

impl Seat {
    async fn connect(client: Client, reference: ServerRef) -> Self {
        let session = match soon(client.engine.connect(reference))
            .await
            .expect("the server admits the session")
        {
            Connect::Connected(session) => session,
            Connect::TrustNeeded(_) => panic!("a link vouches for the key"),
        };
        let handle = client.engine.session(session).expect("the session");
        let reader = client.reader(session);
        let user_id = handle.state().user_id;
        Self {
            client,
            session,
            handle,
            reader,
            user_id,
        }
    }

    fn video(&self) -> VideoControl {
        self.client.engine.video()
    }

    /// Joins a voice room, saying what this client can decode.
    async fn join(&mut self, room: u64) {
        let codecs = self.video().decode_codecs();
        soon(self.handle.join_voice(room, &codecs))
            .await
            .expect("joined");
        let own = self.handle.state().server_session_id;
        self.wait(|state| {
            state
                .voice_states
                .get(own)
                .is_some_and(|voice| voice.channel_id == room)
        })
        .await;
    }

    async fn wait(&mut self, wanted: impl FnMut(&SessionState) -> bool) -> Arc<SessionState> {
        wait_for(&mut self.reader, wanted).await
    }

    async fn share(&self, source: ShareSource, settings: ShareSettings) -> Result<(), VideoError> {
        soon(self.video().share(self.session, source, settings)).await
    }

    /// Shares a pattern and returns its track.
    async fn share_pattern(&mut self, kind: ShareKind, size: (u32, u32)) -> u32 {
        self.share(pattern(kind, size), settings())
            .await
            .expect("the share goes live");
        let state = self.handle.state();
        let share = state.shares.get(kind).expect("a row for the share");
        assert_eq!(share.phase, SharePhase::Live);
        share.track_id.expect("a live share has its track")
    }

    async fn watch(&mut self, track: u32) -> VideoFrames {
        // A stream can be watched once this session knows of it: the
        // server tells the room of a share after it told the one who
        // shares.
        self.wait(|state| state.streams.contains(track)).await;
        soon(self.video().watch(self.session, track))
            .await
            .expect("the server confirms the subscription");
        self.wait(|state| watching(state, track) == Some(WatchState::Watching))
            .await;
        self.video()
            .frames(self.session, track)
            .expect("a watched stream has a picture slot")
    }
}

fn watching(state: &SessionState, track: u32) -> Option<WatchState> {
    state.streams.get(track).map(|stream| stream.watch)
}

fn stream(state: &SessionState, track: u32) -> VideoStream {
    VideoStream::clone(state.streams.get(track).expect("the stream has a row"))
}

fn pattern(kind: ShareKind, (width, height): (u32, u32)) -> ShareSource {
    ShareSource::Synthetic(SyntheticPattern {
        kind,
        width,
        height,
        fps: 30,
        detail: 0,
    })
}

fn settings() -> ShareSettings {
    ShareSettings {
        scale: Scale::Full,
        max_height: None,
        fps: 30,
        bitrate_bps: 1_500_000,
        codec: Codec::Av1,
        audio: false,
    }
}

/// A server with an owner and a voice room.
struct Party {
    server: RealServer,
    room: u64,
    code: String,
}

impl Party {
    /// Starts a server; the owner comes in with the claim, makes a voice
    /// room and a join code for the others.
    async fn start(seed: u8, owner_seed: u8) -> (Self, Seat) {
        Self::start_on(RealServer::start(seed), owner_seed).await
    }

    /// [`Party::start`] on a server that measures video against the role
    /// limits in the time of the frames of shares of 30 frames a second
    /// ([`support::real::FrameClock`]).
    async fn start_in_frame_time(seed: u8, owner_seed: u8) -> (Self, Seat) {
        Self::start_on(RealServer::start_in_frame_time(seed, 30), owner_seed).await
    }

    async fn start_on(server: RealServer, owner_seed: u8) -> (Self, Seat) {
        let link = ServerRef::link(&server.link(None)).expect("a link");
        let owner = Seat::connect(
            Client::new(owner_seed),
            link.with_display_name("Mila")
                .with_join_code(server.owner_code()),
        )
        .await;
        let room = soon(owner.handle.request(v2::CreateChannel {
            kind: ChannelKind::Voice as i32,
            name: "stage".to_owned(),
            ..v2::CreateChannel::default()
        }))
        .await
        .expect("a voice room")
        .id;
        let code = soon(owner.handle.request(v2::CreateJoinCode {
            max_uses: 8,
            ..v2::CreateJoinCode::default()
        }))
        .await
        .expect("a join code")
        .code;
        (Self { server, room, code }, owner)
    }

    /// A member who comes in with the join code, through `link`.
    async fn member_through(&self, seed: u8, name: &str, link: &JoinLink) -> Seat {
        self.member_with(Client::new(seed), name, link).await
    }

    async fn member(&self, seed: u8, name: &str) -> Seat {
        self.member_through(seed, name, &self.server.link(None))
            .await
    }

    /// A member whose engine the test made (another video host), who
    /// comes in with the join code, through `link`.
    async fn member_with(&self, client: Client, name: &str, link: &JoinLink) -> Seat {
        let mut seat = Seat::connect(
            client,
            ServerRef::link(link)
                .expect("a link")
                .with_display_name(name)
                .with_join_code(support::real::secret(&self.code)),
        )
        .await;
        seat.wait(|state| state.channels.contains(self.room)).await;
        seat
    }

    /// A link to the server by way of a relay in front of it.
    fn link_through(&self, relay: &ImpairedRelay) -> JoinLink {
        format!(
            "parties://{}#h={}",
            relay.front_addr(),
            parties_identity::KeyHash::of(&self.server.key.public_key())
        )
        .parse()
        .expect("a join link")
    }
}

/// The peak signal-to-noise ratio of the luma of two pictures, in dB.
fn psnr(shown: &I420Frame, original: &I420Frame) -> f64 {
    assert_eq!(
        (shown.width(), shown.height()),
        (original.width(), original.height())
    );
    let squared: u64 = shown
        .y()
        .iter()
        .zip(original.y())
        .map(|(a, b)| {
            let difference = u64::from(a.abs_diff(*b));
            difference * difference
        })
        .sum();
    if squared == 0 {
        return f64::INFINITY;
    }
    let mean = squared as f64 / shown.y().len() as f64;
    10.0 * (255.0_f64 * 255.0 / mean).log10()
}

/// Checks a picture against the pattern it was made from, and returns the
/// number the pattern drew into it.
fn check_picture(frame: &DisplayFrame, size: (u32, u32)) -> u32 {
    assert_eq!((frame.width(), frame.height()), size);
    let planes = frame.planes().expect("the software decoders give planes");
    let index = read_index(planes).expect("the pattern carries its number");
    let original = render(index, size.0, size.1).expect("the pattern renders");
    let db = psnr(planes, &original);
    assert!(
        db >= PSNR_FLOOR_DB,
        "picture {} (number {index}) is {db:.1} dB from what was shared",
        frame.frame_seq
    );
    index
}

/// How long a picture took from its capture to its decoder, in
/// milliseconds. Both ends run in this process, on one clock.
fn latency_ms(frame: &DisplayFrame) -> u32 {
    let decoded = parties_video::clock::wire_ms(frame.decoded_at_us);
    decoded.wrapping_sub(frame.capture_ts_ms)
}

/// Reads the slot of a watched stream as a renderer does, until it has
/// seen `count` pictures.
async fn pictures(frames: &VideoFrames, count: usize) -> Vec<Arc<DisplayFrame>> {
    pictures_within(frames, count, support::STEP).await
}

/// [`pictures`], waiting up to `limit`.
async fn pictures_within(
    frames: &VideoFrames,
    count: usize,
    limit: Duration,
) -> Vec<Arc<DisplayFrame>> {
    let slot = Arc::clone(frames.received().expect("a watched stream"));
    let shown = tokio::time::timeout(limit, async move {
        let mut seen = slot.generation();
        let mut shown = Vec::new();
        while shown.len() < count {
            if let Some((generation, frame)) = slot.newer_than(seen) {
                seen = generation;
                shown.push(frame);
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        shown
    })
    .await;
    shown.unwrap_or_else(|_| panic!("{count} pictures within {limit:?}"))
}

/// The next share of `kind` that ended by itself.
async fn ended(changes: &mut ChangeStream, kind: ShareKind) -> ShareEnd {
    soon(async {
        loop {
            match changes.next().await {
                Some(Update::Batch(batch)) => {
                    for change in batch.changes.iter() {
                        if let Change::ShareEnded { kind: what, reason } = change
                            && *what == kind
                        {
                            return reason.clone();
                        }
                    }
                }
                Some(Update::Resync) => {}
                None => panic!("the session ended"),
            }
        }
    })
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_share_reaches_the_member_who_watches_it_and_nobody_else() {
    let (party, mut mila) = Party::start(210, 31).await;
    let mut jonas = party.member(32, "Jonas").await;
    let mut ada = party.member(33, "Ada").await;
    for seat in [&mut mila, &mut jonas, &mut ada] {
        seat.join(party.room).await;
    }

    // Mila shares. The share is hers, and live.
    let track = mila.share_pattern(ShareKind::Screen, SIZE).await;
    let state = mila.wait(|state| state.streams.contains(track)).await;
    let own = stream(&state, track);
    assert!(own.own && own.kind == ShareKind::Screen);
    assert_eq!(own.user_id, mila.user_id);
    assert_eq!(own.watch, WatchState::NotWatching);

    // The others see who shares what, once the encoder has said its codec
    // and size: H.264, the one codec the software encoders have.
    for seat in [&mut jonas, &mut ada] {
        let state = seat
            .wait(|state| state.streams.get(track).is_some_and(|stream| stream.live))
            .await;
        let row = stream(&state, track);
        assert!(!row.own);
        assert_eq!((row.kind, row.user_id), (ShareKind::Screen, mila.user_id));
        assert_eq!(row.codec, Some(Codec::H264));
        assert_eq!((row.width, row.height), SIZE);
        // Who watches is told to the publisher only.
        assert_eq!((row.viewers, row.watch), (None, WatchState::NotWatching));
        assert!(seat.video().frames(seat.session, track).is_none());
    }

    // Jonas watches; Mila is told that somebody does.
    let frames = jonas.watch(track).await;
    mila.wait(|state| stream(state, track).viewers == Some(1))
        .await;

    // What Jonas is shown is what Mila shared, in order, every picture
    // of it; and in time: a run of 60 pictures whose middle one took less
    // than 300 ms from capture, and nine in ten less than 600. A machine
    // that keeps the debug codecs from running in time makes a run late,
    // which says nothing of the pipeline: then the next run is looked at.
    soon(async {
        loop {
            let shown = pictures(&frames, 60).await;
            let mut numbers = Vec::new();
            let mut latencies = Vec::new();
            for frame in &shown {
                assert_eq!(frame.track.0, track);
                numbers.push(check_picture(frame, SIZE));
                latencies.push(latency_ms(frame));
            }
            assert!(
                shown
                    .windows(2)
                    .all(|pair| pair[1].frame_seq > pair[0].frame_seq),
                "pictures are shown in order"
            );
            assert!(numbers.windows(2).all(|pair| pair[1] > pair[0]));
            latencies.sort_unstable();
            let median = latencies[latencies.len() / 2];
            println!(
                "capture to picture: median {median} ms, max {} ms",
                latencies[latencies.len() - 1]
            );
            if median < 300 && latencies[latencies.len() * 9 / 10] < 600 {
                return;
            }
        }
    })
    .await;

    // Mila sees her own share as it was captured, without the network.
    let preview = mila
        .video()
        .frames(mila.session, track)
        .expect("a live share has a preview");
    assert!(preview.received().is_none());
    let captured = soon(async {
        let slot = Arc::clone(preview.preview().expect("the preview slot"));
        loop {
            if let Some(frame) = slot.latest() {
                return frame;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    assert_eq!((captured.frame.width, captured.frame.height), SIZE);
    assert!(captured.frame.as_i420().and_then(read_index).is_some());

    // The statistics of both ends, as a diagnostics card shows them.
    let sample = soon(jonas.reader.video_diagnostics_changed())
        .await
        .expect("the session is alive");
    let watched = sample.watched(track).expect("the watched stream");
    assert_eq!(
        (watched.kind, watched.user_id),
        (ShareKind::Screen, mila.user_id)
    );
    assert_eq!(watched.codec(), Some(Codec::H264));
    assert!(!watched.hardware());
    assert_eq!((watched.stats.width, watched.stats.height), SIZE);
    assert!(watched.stats.pictures_decoded > 0 && watched.stats.keyframes_received > 0);
    assert!(sample.counters.frames_received > 0);
    assert_eq!(
        (
            sample.counters.frames_unknown,
            sample.counters.frames_unsubscribed,
            sample.counters.frames_malformed,
        ),
        (0, 0, 0)
    );
    let sample = mila.handle.video_diagnostics();
    let sent = sample.sent(ShareKind::Screen).expect("the share");
    assert_eq!(sent.track_id, track);
    assert_eq!(sent.codec(), Some(Codec::H264));
    assert!(!sent.hardware());
    assert!(sent.stats.frames_sent > 0 && sent.stats.keyframes_sent > 0);
    assert!(sample.counters.frames_delivered > 0);

    // Mila stops: the stream leaves every mirror, and Jonas's slot goes.
    let frames_sent = mila
        .handle
        .video_diagnostics()
        .sent(ShareKind::Screen)
        .map_or(0, |sent| sent.stats.frames_sent);
    soon(mila.video().stop_share(mila.session, ShareKind::Screen))
        .await
        .expect("stopped");
    for seat in [&mut mila, &mut jonas, &mut ada] {
        seat.wait(|state| state.streams.is_empty()).await;
    }
    assert!(mila.handle.state().shares.is_empty());
    assert!(jonas.video().frames(jonas.session, track).is_none());
    assert!(mila.video().frames(mila.session, track).is_none());
    assert_eq!(
        soon(mila.video().stop_share(mila.session, ShareKind::Screen)).await,
        Err(VideoError::NotSharing)
    );

    // Ada never watched, and got nothing: the server forwarded every
    // frame to at most one viewer, and her session counted no frame of
    // any kind.
    let forwarded = party.server.server.probe().video_forwarded;
    assert!(forwarded > 0);
    assert!(
        forwarded <= frames_sent + 30,
        "{forwarded} frames forwarded of about {frames_sent} sent"
    );
    assert!(soon(ada.client.engine.disconnect(ada.session)).await);
    let counted = ada.reader.video_diagnostics().counters;
    assert_eq!(counted, parties_core::VideoCounters::default());
    party.server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn leaving_the_room_ends_the_share_and_the_subscription() {
    let (party, mut mila) = Party::start(211, 34).await;
    let mut jonas = party.member(35, "Jonas").await;
    mila.join(party.room).await;
    jonas.join(party.room).await;
    let mut changes = mila.reader.changes();

    // Outside a room there is nothing to share into, or to watch.
    let outsider = party.member(36, "Ada").await;
    assert_eq!(
        outsider
            .share(pattern(ShareKind::Screen, SIZE), settings())
            .await,
        Err(VideoError::NotInRoom)
    );
    assert!(outsider.handle.state().streams.is_empty());

    let track = mila.share_pattern(ShareKind::Screen, SIZE).await;
    let frames = jonas.watch(track).await;
    pictures(&frames, 5).await;

    // Mila leaves the room: her share ends, and says why.
    soon(mila.handle.leave_voice()).await.expect("left");
    assert_eq!(
        ended(&mut changes, ShareKind::Screen).await,
        ShareEnd::LeftRoom(LeaveCause::User)
    );
    mila.wait(|state| state.shares.is_empty() && state.streams.is_empty())
        .await;
    jonas.wait(|state| state.streams.is_empty()).await;
    assert!(jonas.video().frames(jonas.session, track).is_none());
    assert_eq!(
        soon(jonas.video().unwatch(jonas.session, track)).await,
        Err(VideoError::NoSuchStream)
    );

    // The room goes on. Jonas shares into it, and Ada, who comes in now,
    // sees his stream from its first keyframe.
    let again = jonas.share_pattern(ShareKind::Screen, SIZE).await;
    assert_ne!(again, track);
    let mut ada = outsider;
    ada.join(party.room).await;
    let frames = ada.watch(again).await;
    for frame in pictures(&frames, 5).await {
        check_picture(&frame, SIZE);
    }

    // The watcher leaves: her subscription ends with her room.
    soon(ada.handle.leave_voice()).await.expect("left");
    ada.wait(|state| state.streams.is_empty()).await;
    assert!(ada.video().frames(ada.session, again).is_none());
    jonas
        .wait(|state| stream(state, again).viewers == Some(0))
        .await;
    party.server.shutdown().await;
}

/// What the session said of a leave of its room: the room, where it went,
/// why, the shares that ended with it, and why those ended.
#[derive(Debug, PartialEq, Eq)]
struct Departed {
    name: String,
    to: Option<u64>,
    cause: LeaveCause,
    shares: Vec<ShareKind>,
    ended: Vec<(ShareKind, ShareEnd)>,
}

/// The next leave of a room the session tells, with the ends of the
/// shares told in the same batch.
async fn departed(changes: &mut ChangeStream) -> Departed {
    soon(async {
        loop {
            match changes.next().await {
                Some(Update::Batch(batch)) => {
                    let mut left = None;
                    let mut ended = Vec::new();
                    for change in batch.changes.iter() {
                        match change {
                            Change::LeftRoom {
                                name,
                                to,
                                cause,
                                shares,
                                ..
                            } => {
                                // The room first, then its shares.
                                assert!(ended.is_empty(), "the shares came first");
                                left = Some((name.clone(), *to, *cause, shares.clone()));
                            }
                            Change::ShareEnded { kind, reason } => {
                                ended.push((*kind, reason.clone()));
                            }
                            _ => {}
                        }
                    }
                    if let Some((name, to, cause, shares)) = left {
                        return Departed {
                            name,
                            to,
                            cause,
                            shares,
                            ended,
                        };
                    }
                    assert!(ended.is_empty(), "a share ended before its room: {ended:?}");
                }
                Some(Update::Resync) => {}
                None => panic!("the session ended"),
            }
        }
    })
    .await
}

/// Makes a request of the voice until the server's limit of joins lets it
/// through.
async fn patiently<F, R>(mut request: impl FnMut() -> F) -> R
where
    F: Future<Output = Result<R, RequestError>>,
{
    loop {
        match soon(request()).await {
            Err(RequestError::RateLimited { retry_after, .. }) => {
                tokio::time::sleep(retry_after).await;
            }
            answered => return answered.expect("the server carries it out"),
        }
    }
}

/// Joins a room and shares a pattern into it, waiting out the server's
/// limit of joins and publishes: the test makes more of them in a row than
/// a member does.
async fn join_and_share(seat: &mut Seat, room: u64, kind: ShareKind) {
    let codecs = seat.video().decode_codecs();
    patiently(|| seat.handle.join_voice(room, &codecs)).await;
    loop {
        match seat.share(pattern(kind, SIZE), settings()).await {
            Err(VideoError::Request(RequestError::RateLimited { retry_after, .. })) => {
                tokio::time::sleep(retry_after).await;
            }
            shared => {
                shared.expect("the share goes live");
                break;
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_leave_of_the_room_says_who_caused_it() {
    let (party, mila) = Party::start(222, 41).await;
    let mut jonas = party.member(42, "Jonas").await;
    let lounge = soon(mila.handle.request(v2::CreateChannel {
        kind: ChannelKind::Voice as i32,
        name: "lounge".to_owned(),
        ..v2::CreateChannel::default()
    }))
    .await
    .expect("a second voice room")
    .id;
    jonas.wait(|state| state.channels.contains(lounge)).await;
    let mut changes = jonas.reader.changes();

    // A moderator moves Jonas while he shares: the share ends with the
    // room, and both say that he was moved, and where to.
    join_and_share(&mut jonas, party.room, ShareKind::Screen).await;
    soon(mila.handle.request(v2::MoveMember {
        user_id: jonas.user_id,
        channel_id: lounge,
        session_id: 0,
    }))
    .await
    .expect("moved");
    assert_eq!(
        departed(&mut changes).await,
        Departed {
            name: "stage".to_owned(),
            to: Some(lounge),
            cause: LeaveCause::Moved,
            shares: vec![ShareKind::Screen],
            ended: vec![(ShareKind::Screen, ShareEnd::LeftRoom(LeaveCause::Moved))],
        }
    );
    jonas.wait(|state| state.shares.is_empty()).await;

    // A moderator takes him out of voice: no room follows, the room
    // stays, and the grace says it was a removal.
    soon(mila.handle.request(v2::DisconnectMember {
        user_id: jonas.user_id,
        session_id: 0,
    }))
    .await
    .expect("taken out");
    assert_eq!(
        departed(&mut changes).await,
        Departed {
            name: "lounge".to_owned(),
            to: None,
            cause: LeaveCause::Removed,
            shares: Vec::new(),
            ended: Vec::new(),
        }
    );

    // The room he is in, with his camera on, is deleted: the room is
    // gone from the state, and its name is told all the same.
    join_and_share(&mut jonas, lounge, ShareKind::Camera).await;
    soon(
        mila.handle
            .request(v2::DeleteChannel { channel_id: lounge }),
    )
    .await
    .expect("deleted");
    assert_eq!(
        departed(&mut changes).await,
        Departed {
            name: "lounge".to_owned(),
            to: None,
            cause: LeaveCause::Deleted,
            shares: vec![ShareKind::Camera],
            ended: vec![(ShareKind::Camera, ShareEnd::LeftRoom(LeaveCause::Deleted))],
        }
    );

    // His own leave is his.
    let codecs = jonas.video().decode_codecs();
    patiently(|| jonas.handle.join_voice(party.room, &codecs)).await;
    patiently(|| jonas.handle.leave_voice()).await;
    assert_eq!(departed(&mut changes).await.cause, LeaveCause::User);
    party.server.shutdown().await;
}

/// Replaces what the `@everyone` role grants and allows.
async fn set_everyone(
    owner: &mut Seat,
    permissions: impl FnOnce(Permissions) -> Permissions,
    limits: impl FnOnce(&mut v2::RoleLimits),
) {
    let state = owner.handle.state();
    let role = state
        .roles
        .get(state.everyone_role_id)
        .expect("the role every member has");
    let mut new_limits = role.limits.unwrap_or_default();
    limits(&mut new_limits);
    let granted = permissions(Permissions::from_bits_truncate(role.permissions));
    soon(owner.handle.request(v2::UpdateRole {
        role_id: role.id,
        base_revision: role.revision,
        permissions: Some(granted.bits()),
        limits: Some(new_limits),
        ..v2::UpdateRole::default()
    }))
    .await
    .expect("the owner changes the role");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_roles_decide_who_shares_and_how_much() {
    let (party, mut mila) = Party::start(212, 37).await;
    let mut jonas = party.member(38, "Jonas").await;
    mila.join(party.room).await;
    jonas.join(party.room).await;
    let mut changes = jonas.reader.changes();

    // Without the permission to share a screen the server refuses, and
    // says which permission is missing. Nothing is shared.
    set_everyone(
        &mut mila,
        |granted| granted.difference(Permissions::STREAM_SCREEN),
        |_| {},
    )
    .await;
    jonas
        .wait(|state| {
            !state
                .server_permissions
                .contains(Permissions::STREAM_SCREEN)
        })
        .await;
    match jonas
        .share(pattern(ShareKind::Screen, SIZE), settings())
        .await
    {
        Err(VideoError::Request(RequestError::PermissionDenied { missing, .. })) => {
            assert!(missing.contains(Permissions::STREAM_SCREEN));
        }
        other => panic!("a refusal for the missing permission was expected, not {other:?}"),
    }
    let state = jonas.handle.state();
    assert!(state.shares.is_empty() && state.streams.is_empty());

    // The camera is another permission.
    let camera = jonas.share_pattern(ShareKind::Camera, SIZE).await;
    let state = jonas.handle.state();
    assert_eq!(
        state
            .shares
            .get(ShareKind::Camera)
            .map(|share| share.applied),
        Some(AppliedSettings {
            fps: 30,
            bitrate_bps: 1_500_000,
            max_height: RoleLimits::EVERYONE_DEFAULT.max_video_height,
        }),
        "the settings within the default limits of a new server"
    );
    mila.wait(|state| state.streams.get(camera).is_some_and(|stream| stream.live))
        .await;
    // Within the limits nothing holds the picture: it goes out as it was
    // captured.
    let sample = jonas.handle.video_diagnostics();
    assert_eq!(
        sample.sent(ShareKind::Camera).and_then(|sent| state
            .shares
            .get(ShareKind::Camera)?
            .height_held_by_roles(sent)),
        None
    );

    // The limits change while the camera runs: the share follows. The
    // frame rate and the bitrate are clamped, and the picture is scaled
    // under the height, which the server sees announced.
    set_everyone(
        &mut mila,
        |granted| granted.union(Permissions::STREAM_SCREEN),
        |limits| {
            limits.max_video_height = 90;
            limits.max_video_fps = 10;
            limits.max_video_bitrate = 300;
            limits.max_published_video_tracks = 1;
        },
    )
    .await;
    let state = jonas
        .wait(|state| {
            state
                .shares
                .get(ShareKind::Camera)
                .is_some_and(|share| share.applied.max_height == 90)
        })
        .await;
    assert_eq!(
        state
            .shares
            .get(ShareKind::Camera)
            .map(|share| share.applied),
        Some(AppliedSettings {
            fps: 10,
            bitrate_bps: 300_000,
            max_height: 90,
        })
    );
    // What the user set is kept: it applies again when the limits rise.
    assert_eq!(
        state
            .shares
            .get(ShareKind::Camera)
            .map(|share| share.settings),
        Some(settings())
    );
    let state = mila
        .wait(|state| {
            state
                .streams
                .get(camera)
                .is_some_and(|stream| stream.height == 90)
        })
        .await;
    assert_eq!(stream(&state, camera).width, 160);
    // The sharer is told what holds the picture: it is captured at 180
    // lines and goes out at 90, because the roles allow no more.
    let held = soon(async {
        loop {
            let state = jonas.handle.state();
            let sample = jonas.handle.video_diagnostics();
            if let (Some(share), Some(sent)) = (
                state.shares.get(ShareKind::Camera),
                sample.sent(ShareKind::Camera),
            ) && let Some(height) = share.height_held_by_roles(sent)
            {
                return (sent.captured, height);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    assert_eq!(held, (Some(SIZE), 90));

    // One video track a member now: the server refuses a second share.
    jonas
        .wait(|state| {
            state
                .server_permissions
                .contains(Permissions::STREAM_SCREEN)
        })
        .await;
    match jonas
        .share(pattern(ShareKind::Screen, SIZE), settings())
        .await
    {
        Err(VideoError::Request(RequestError::LimitExceeded { .. })) => {}
        other => panic!("a refusal for the limit was expected, not {other:?}"),
    }
    assert!(jonas.handle.state().shares.get(ShareKind::Screen).is_none());
    // And one share of a kind at a time, whatever the roles say.
    assert_eq!(
        jonas
            .share(pattern(ShareKind::Camera, SIZE), settings())
            .await,
        Err(VideoError::Busy)
    );

    // A limit that leaves nothing ends the share, and refuses a new one
    // before the server is asked.
    set_everyone(
        &mut mila,
        |granted| granted,
        |limits| {
            limits.max_video_height = 32;
        },
    )
    .await;
    assert_eq!(
        ended(&mut changes, ShareKind::Camera).await,
        ShareEnd::Limit(LimitKind::MaxVideoHeight)
    );
    jonas.wait(|state| state.shares.is_empty()).await;
    mila.wait(|state| state.streams.is_empty()).await;
    assert_eq!(
        jonas
            .share(pattern(ShareKind::Camera, SIZE), settings())
            .await,
        Err(VideoError::Limit(LimitKind::MaxVideoHeight))
    );
    party.server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_screen_and_a_camera_are_two_streams() {
    const CAMERA_SIZE: (u32, u32) = (192, 144);
    let (party, mut mila) = Party::start(213, 39).await;
    let mut jonas = party.member(40, "Jonas").await;
    mila.join(party.room).await;
    jonas.join(party.room).await;

    let screen = mila.share_pattern(ShareKind::Screen, SIZE).await;
    let camera = mila.share_pattern(ShareKind::Camera, CAMERA_SIZE).await;
    assert_ne!(screen, camera);
    let state = mila.handle.state();
    assert_eq!(state.shares.len(), 2);
    let state = jonas
        .wait(|state| state.streams.len() == 2 && state.streams.values().all(|row| row.live))
        .await;
    assert_eq!(stream(&state, screen).kind, ShareKind::Screen);
    assert_eq!(stream(&state, camera).kind, ShareKind::Camera);
    assert_eq!(
        (stream(&state, camera).width, stream(&state, camera).height),
        CAMERA_SIZE
    );

    // Each stream has its own slot, and its own pictures.
    let screen_frames = jonas.watch(screen).await;
    let camera_frames = jonas.watch(camera).await;
    let (screen_shown, camera_shown) =
        tokio::join!(pictures(&screen_frames, 20), pictures(&camera_frames, 20));
    for frame in &screen_shown {
        assert_eq!(frame.track.0, screen);
        check_picture(frame, SIZE);
    }
    for frame in &camera_shown {
        assert_eq!(frame.track.0, camera);
        check_picture(frame, CAMERA_SIZE);
    }
    let sample = soon(jonas.reader.video_diagnostics_changed())
        .await
        .expect("the session is alive");
    assert_eq!(sample.watched.len(), 2);
    assert_eq!(
        sample.watched(camera).map(|stream| stream.kind),
        Some(ShareKind::Camera)
    );

    // One stops, the other goes on.
    soon(jonas.video().unwatch(jonas.session, screen))
        .await
        .expect("unwatched");
    jonas
        .wait(|state| watching(state, screen) == Some(WatchState::NotWatching))
        .await;
    assert!(jonas.video().frames(jonas.session, screen).is_none());
    soon(mila.video().stop_share(mila.session, ShareKind::Camera))
        .await
        .expect("stopped");
    let state = jonas.wait(|state| state.streams.len() == 1).await;
    assert!(state.streams.contains(screen));
    assert!(jonas.video().frames(jonas.session, camera).is_none());
    assert_eq!(
        mila.handle.state().shares.ids().collect::<Vec<_>>(),
        [ShareKind::Screen]
    );

    // The screen can be watched again, from a keyframe.
    let frames = jonas.watch(screen).await;
    for frame in pictures(&frames, 5).await {
        check_picture(&frame, SIZE);
    }
    party.server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_watcher_behind_a_bad_path_asks_for_a_keyframe_and_recovers() {
    let (party, mut mila) = Party::start(214, 41).await;
    // Jonas reaches the server through a relay.
    let relay = ImpairedRelay::start(party.server.address, 9).expect("a relay on loopback");
    let link: JoinLink = format!(
        "parties://{}#h={}",
        relay.front_addr(),
        parties_identity::KeyHash::of(&party.server.key.public_key())
    )
    .parse()
    .expect("a join link");
    let mut jonas = party.member_through(42, "Jonas", &link).await;
    mila.join(party.room).await;
    jonas.join(party.room).await;

    let track = mila.share_pattern(ShareKind::Screen, SIZE).await;
    let frames = jonas.watch(track).await;
    for frame in pictures(&frames, 15).await {
        check_picture(&frame, SIZE);
    }
    let before = jonas.handle.video_diagnostics();
    let keyframes_before = mila
        .handle
        .video_diagnostics()
        .sent(ShareKind::Screen)
        .map_or(0, |sent| sent.stats.keyframes_sent);

    // The path toward Jonas loses most of what it carries, for a while:
    // frames arrive late or not at all, and the server gives up on them.
    relay.set_downlink(LinkImpairment::impair(0.6, 40, 20, 0.0));
    tokio::time::sleep(Duration::from_secs(3)).await;
    relay.clear();

    // Jonas has asked for a keyframe, Mila has made one, and the pictures
    // are whole again: every one of them is checked.
    let asked = soon(async {
        loop {
            let sample = jonas.handle.video_diagnostics();
            let requests = sample
                .watched(track)
                .map_or(0, |stream| stream.stats.router.requests_sent);
            let earlier = before
                .watched(track)
                .map_or(0, |stream| stream.stats.router.requests_sent);
            if requests > earlier
                && sample.counters.keyframe_requests_sent > before.counters.keyframe_requests_sent
            {
                return sample;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    println!(
        "after the loss: {:?}; relay dropped {}",
        asked.counters,
        relay.downlink_stats().dropped()
    );
    assert!(relay.downlink_stats().dropped() > 0);
    soon(async {
        loop {
            let keyframes = mila
                .handle
                .video_diagnostics()
                .sent(ShareKind::Screen)
                .map_or(0, |sent| sent.stats.keyframes_sent);
            if keyframes > keyframes_before {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    // What is still on its way from the bad time passes first, however
    // long that takes on this machine; then the pictures come without the
    // backlog of the bad time. Every picture on the way is whole and in
    // order.
    let median = soon(async {
        loop {
            let recovered = pictures(&frames, 30).await;
            for frame in &recovered {
                check_picture(frame, SIZE);
            }
            assert!(
                recovered
                    .windows(2)
                    .all(|pair| pair[1].frame_seq > pair[0].frame_seq)
            );
            let mut latencies: Vec<u32> = recovered.iter().map(|frame| latency_ms(frame)).collect();
            latencies.sort_unstable();
            let median = latencies[latencies.len() / 2];
            if median < 400 {
                return median;
            }
        }
    })
    .await;
    println!("median latency after the loss: {median} ms");
    party.server.shutdown().await;
}

/// A capture that ends by itself after some pictures: a window that is
/// closed while it is shared.
struct ClosingSource {
    inner: Box<dyn VideoSource>,
    left: u32,
}

impl VideoSource for ClosingSource {
    fn kind(&self) -> SourceKind {
        self.inner.kind()
    }

    fn start(&mut self, request: &SourceRequest) -> Result<(), SourceError> {
        self.inner.start(request)
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Option<CapturedFrame>, SourceError> {
        if self.left == 0 {
            return Err(SourceError::Closed(SourceKind::Window));
        }
        let frame = self.inner.next_frame(timeout)?;
        if frame.is_some() {
            self.left -= 1;
        }
        Ok(frame)
    }

    fn set_rate(&mut self, fps: u32) {
        self.inner.set_rate(fps);
    }

    fn stop(&mut self) {
        self.inner.stop();
    }
}

/// Test patterns that end after `pictures` pictures.
struct ClosingSources {
    pictures: u32,
}

impl VideoSources for ClosingSources {
    fn targets(&self) -> ShareTargets {
        SyntheticSources.targets()
    }

    fn open(&self, source: &ShareSource) -> Result<OpenedSource, SourceError> {
        let opened = SyntheticSources::open_pattern(source)?;
        Ok(OpenedSource {
            source: Box::new(ClosingSource {
                inner: opened.source,
                left: self.pictures,
            }),
            device: opened.device,
            scaler: opened.scaler,
            preview: opened.preview,
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_share_whose_source_ends_says_so_and_gives_its_track_back() {
    let (party, mut mila) = Party::start(218, 49).await;
    // Jonas's captures end after four seconds of pictures.
    let host = VideoHost::new(
        Codecs::software(),
        CodecSet::of(Codec::H264),
        ClosingSources { pictures: 120 },
    );
    let mut jonas = party
        .member_with(
            Client::with_video(50, host),
            "Jonas",
            &party.server.link(None),
        )
        .await;
    mila.join(party.room).await;
    jonas.join(party.room).await;
    let mut changes = jonas.reader.changes();

    let track = jonas.share_pattern(ShareKind::Screen, SIZE).await;
    let frames = mila.watch(track).await;
    for frame in pictures(&frames, 10).await {
        check_picture(&frame, SIZE);
    }
    assert!(jonas.video().frames(jonas.session, track).is_some());

    // The window is closed: the share ends by itself, and says why.
    assert_eq!(
        ended(&mut changes, ShareKind::Screen).await,
        ShareEnd::Source(SourceError::Closed(SourceKind::Window))
    );
    // Its row is gone, its preview is gone, and the track was given back:
    // the stream leaves the viewer's mirror, and her slot with it.
    jonas
        .wait(|state| state.shares.is_empty() && state.streams.is_empty())
        .await;
    assert!(jonas.video().frames(jonas.session, track).is_none());
    mila.wait(|state| state.streams.is_empty()).await;
    assert!(mila.video().frames(mila.session, track).is_none());
    assert_eq!(
        soon(jonas.video().stop_share(jonas.session, ShareKind::Screen)).await,
        Err(VideoError::NotSharing)
    );

    // Nothing of it is left in the way of the next share, which is a new
    // track and shows pictures again.
    let again = jonas.share_pattern(ShareKind::Screen, SIZE).await;
    assert_ne!(again, track);
    let frames = mila.watch(again).await;
    for frame in pictures(&frames, 5).await {
        check_picture(&frame, SIZE);
    }
    // And it ends the same way.
    assert_eq!(
        ended(&mut changes, ShareKind::Screen).await,
        ShareEnd::Source(SourceError::Closed(SourceKind::Window))
    );
    mila.wait(|state| state.streams.is_empty()).await;
    party.server.shutdown().await;
}

/// The place of the bitrate in the server's count of refused frames
/// (`parties_server::net::Probe::video_limited`).
const LIMITED_BITRATE: usize = 0;

/// How a publisher reaches the server in the tests of refused frames.
///
/// The server tells a publisher of a refused frame in two ways. The stop
/// of the frame's stream arrives only while the frame is not acknowledged
/// whole: on loopback a frame of a few kilobytes is acknowledged before
/// the server has looked at its header (measured: the share saw one stop
/// in 250 refusals), and a real uplink spreads a frame over some
/// milliseconds, so that the stop comes in time. The `FramesRefused` event
/// arrives on both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Path {
    /// Directly, on loopback: the event is what tells the share.
    Loopback,
    /// Behind an uplink of 4 Mbit/s with 10 ms of delay each way: the
    /// stops are seen as well.
    Uplink,
}

/// A member whose encoder makes more than its target
/// ([`support::greedy`]): what makes a real server refuse frames of a share
/// that clamps itself.
async fn greedy_member(
    party: &Party,
    seed: u8,
    name: &str,
    appetite: Appetite,
    path: Path,
) -> (Seat, Arc<Told>, Option<ImpairedRelay>) {
    let (host, told) = greedy_host(appetite);
    let relay = (path == Path::Uplink).then(|| {
        let relay = ImpairedRelay::start(party.server.address, u64::from(seed))
            .expect("a relay on loopback");
        relay.set_uplink(LinkImpairment::impair(0.0, 10, 0, 4_000_000.0));
        relay.set_downlink(LinkImpairment::impair(0.0, 10, 0, 0.0));
        relay
    });
    let link = relay.as_ref().map_or_else(
        || party.server.link(None),
        |relay| party.link_through(relay),
    );
    let seat = party
        .member_with(Client::with_video(seed, host), name, &link)
        .await;
    (seat, told, relay)
}

/// The next time the server tells a session that it refused frames of
/// `track`.
async fn told_of_refusal(changes: &mut ChangeStream, track: u32) -> v2::FramesRefused {
    soon(async {
        loop {
            match changes.next().await {
                Some(Update::Batch(batch)) => {
                    for change in batch.changes.iter() {
                        if let Change::Event(body) = change
                            && let v2::event::Body::FramesRefused(refused) = &**body
                            && refused.track_id == track
                        {
                            return *refused;
                        }
                    }
                }
                Some(Update::Resync) => {}
                None => panic!("the session ended"),
            }
        }
    })
    .await
}

/// The first picture a slot shows that was captured at or after `at_us`
/// ([`parties_video::clock::now_us`]).
async fn picture_captured_since(frames: &VideoFrames, at_us: i64) -> Arc<DisplayFrame> {
    let slot = Arc::clone(frames.received().expect("a watched stream"));
    let at_ms = parties_video::clock::wire_ms(at_us);
    soon(async move {
        let mut seen = slot.generation();
        loop {
            if let Some((generation, frame)) = slot.newer_than(seen) {
                if frame.capture_ts_ms.wrapping_sub(at_ms).cast_signed() >= 0 {
                    return frame;
                }
                seen = generation;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_share_whose_frames_the_server_refuses_holds_lowers_its_rate_and_goes_on() {
    a_refused_share_lowers_its_rate(Path::Loopback, [216, 45, 46]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_share_behind_an_uplink_sees_the_stops_and_does_the_same() {
    a_refused_share_lowers_its_rate(Path::Uplink, [219, 51, 52]).await;
}

/// The server refuses frames of a share whose encoder makes two and a
/// half times its target. The share is told, holds, sends one keyframe
/// and lowers its rate until nothing is refused, and its viewer has
/// pictures again.
async fn a_refused_share_lowers_its_rate(path: Path, [server, owner, member]: [u8; 3]) {
    // The server measures in the time of the share's frames: what it
    // refuses is what the encoder makes, not how late, or how much of it,
    // a busy machine lets arrive.
    let (party, mut mila) = Party::start_in_frame_time(server, owner).await;
    // 600 kbit/s for everyone but the owner: the server lets 750 pass.
    set_everyone(
        &mut mila,
        |granted| granted,
        |limits| {
            limits.max_video_bitrate = 600;
        },
    )
    .await;
    // Jonas's encoder makes two and a half times what it is asked for.
    let (mut jonas, told, _relay) =
        greedy_member(&party, member, "Jonas", Appetite::Percent(250), path).await;
    let mut changes = jonas.reader.changes();
    jonas
        .wait(|state| state.limits.max_video_bitrate == 600)
        .await;
    mila.join(party.room).await;
    jonas.join(party.room).await;

    // The share clamps itself: 600 kbit/s of the 1500 it was set to.
    let track = jonas.share_pattern(ShareKind::Screen, SIZE).await;
    let clamp = AppliedSettings {
        fps: 30,
        bitrate_bps: 600_000,
        max_height: RoleLimits::EVERYONE_DEFAULT.max_video_height,
    };
    assert_eq!(
        jonas
            .handle
            .state()
            .shares
            .get(ShareKind::Screen)
            .map(|share| share.applied),
        Some(clamp)
    );
    let frames = mila.watch(track).await;
    for frame in pictures(&frames, 10).await {
        check_picture(&frame, SIZE);
    }
    let sent = |seat: &Seat| {
        seat.handle
            .video_diagnostics()
            .sent(ShareKind::Screen)
            .map(|sent| sent.stats)
            .expect("the share runs")
    };

    // 1500 kbit/s leave, and after about two seconds the server's budget
    // is spent: it refuses a frame.
    let limited = || party.server.server.probe().video_limited[LIMITED_BITRATE];
    soon(async {
        while limited() == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    let refused_at = std::time::Instant::now();
    let refused_us = parties_video::clock::now_us();
    let before = sent(&jonas);

    // The share is told, whatever the path: the first refusal of a track
    // at once, so within a round trip, and never later than the second the
    // server coalesces over, its tick of 100 ms and a round trip.
    let first = told_of_refusal(&mut changes, track).await;
    let told_after = refused_at.elapsed();
    assert_eq!(
        (first.reason, first.count >= 1),
        (v2::FrameRefusalReason::Bitrate as i32, true),
        "{first:?}"
    );
    assert!(
        told_after < Duration::from_millis(1_500),
        "told {told_after:?} after the refusal"
    );

    // The viewer has pictures again within three seconds. What was on its
    // way when the frame was refused arrives first, however late a busy
    // machine lets it, and so may frames captured right after it that the
    // server read before the refused one; then the share holds for a
    // second, and goes on from a keyframe. Nothing captured in the half
    // second after the refusal is sent.
    let resumed = picture_captured_since(&frames, refused_us + 500_000).await;
    let frozen = refused_at.elapsed();
    check_picture(&resumed, SIZE);
    assert!(
        Duration::from_millis(900) < frozen && frozen < Duration::from_secs(3),
        "pictures again {frozen:?} after the refusal"
    );

    // The share says that it is held back, and by how much.
    let sample = jonas.handle.video_diagnostics();
    let ceiling = *sample.ceiling(ShareKind::Screen).expect("the ceiling");
    assert!(ceiling.held_back() && ceiling.refusals >= 1, "{ceiling:?}");
    assert_eq!(ceiling.configured, clamp);
    assert!(sample.counters.refusal_events >= 1);
    assert!(sample.counters.frames_refused_told >= 1);
    if path == Path::Uplink {
        // Behind an uplink the stop of the stream arrives too.
        assert!(sample.counters.frames_refused >= 1);
    }

    // It lowers its rate until the server refuses nothing more: 420 kbit/s
    // still makes 1050, 294 makes 735. The end is five quiet seconds under
    // the 750 that pass, and not above them: a busy machine lets fewer
    // frames out, and the refusal that is due at 420 comes later than that.
    let mut refused = limited();
    let mut quiet_since = std::time::Instant::now();
    let mut settled = before.frames_sent;
    let mut passes = false;
    while !passes || quiet_since.elapsed() < Duration::from_secs(5) {
        // A ceiling rises again after this long: no refusal came in time.
        assert!(quiet_since.elapsed() < LIMIT_RECOVERY, "over 750 still");
        tokio::time::sleep(Duration::from_millis(50)).await;
        let now = limited();
        if now != refused {
            refused = now;
            quiet_since = std::time::Instant::now();
            settled = sent(&jonas).frames_sent;
        }
        // Never above the clamp, whatever happens.
        if let Some(ceiling) = jonas.handle.video_diagnostics().ceiling(ShareKind::Screen) {
            assert!(ceiling.bitrate_bps <= clamp.bitrate_bps && ceiling.fps <= clamp.fps);
            assert!(ceiling.refusals <= 4, "still refused: {ceiling:?}");
            passes = u64::from(ceiling.bitrate_bps) * 250 / 100 <= 750_000;
        }
    }
    let settled = settled - before.frames_sent;
    let stats = sent(&jonas);
    let sample = jonas.handle.video_diagnostics();
    let ceiling = *sample.ceiling(ShareKind::Screen).expect("the ceiling");
    let keyframes = stats.keyframes_sent - before.keyframes_sent;
    println!(
        "refused ({path:?}): {refused} frames at the server, {} stops seen, {} told in {} \
         events, the first after {told_after:?}; settled after {settled} frames; {keyframes} \
         keyframes; {ceiling:?}; pictures again after {frozen:?}",
        sample.counters.frames_refused,
        sample.counters.frames_refused_told,
        sample.counters.refusal_events,
    );
    println!("refused ({path:?}): {stats:?}");
    // Every refused frame was told, and none for another track.
    assert_eq!(sample.counters.frames_refused_told, refused);
    assert_eq!(sample.counters.refusal_events_unknown, 0);
    // Fifteen seconds of frames, the time the server measures in.
    assert!(settled < 15 * 30, "settled after {settled} frames");
    // The bitrate came down, to seven tenths per episode, and the frame
    // rate stayed: the share sent no more frames than it may.
    let mut expected = clamp.bitrate_bps;
    for _ in 0..ceiling.refusals {
        expected = (expected * 7 / 10).max(200_000);
    }
    assert_eq!((ceiling.bitrate_bps, ceiling.fps), (expected, 30));
    assert_eq!(stats.target_bitrate_bps, expected);
    assert_eq!(stats.target_fps, 30);
    assert!(told.target_bps.load(Ordering::SeqCst) <= expected);
    // What the user set and what the roles leave of it are as they were.
    let state = jonas.handle.state();
    let share = state.shares.get(ShareKind::Screen).expect("the share");
    assert_eq!((share.applied, share.phase), (clamp, SharePhase::Live));
    // One keyframe per episode, and at most one more that a viewer asked
    // for: five at most in the time it took, and no storm. A keyframe per
    // refused frame would be one for each frame the server refused, and
    // more with every keyframe it refused in turn.
    assert_eq!(stats.refusal_episodes, u64::from(ceiling.refusals));
    assert!(
        keyframes <= u64::from(ceiling.refusals) + 1,
        "{keyframes} keyframes for {} episodes",
        ceiling.refusals
    );
    assert!(keyframes <= 5);
    assert!(stats.drops.get(SendDrop::LimitHold) > 0);
    // Few frames were sent only to be refused.
    assert!(refused <= 40, "{refused} frames refused");
    // It is not the path's doing.
    assert_eq!(stats.controller.decreases, 0);

    // And the pictures are whole and in order. A busy machine may keep a
    // share behind an uplink to a few frames a second: they are what the
    // share sends, not a time of the test's.
    let shown = pictures_within(&frames, 45, Duration::from_secs(60)).await;
    for frame in &shown {
        check_picture(frame, SIZE);
    }
    assert!(
        shown
            .windows(2)
            .all(|pair| pair[1].frame_seq > pair[0].frame_seq)
    );
    assert_eq!(limited(), refused, "nothing more was refused");
    party.server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_share_that_cannot_get_under_its_limit_ends() {
    a_share_over_its_limit_ends(Path::Loopback, [217, 47, 48]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_share_behind_an_uplink_that_cannot_get_under_its_limit_ends() {
    a_share_over_its_limit_ends(Path::Uplink, [220, 53, 54]).await;
}

/// The server refuses frames of a share whose encoder makes 1500 kbit/s
/// whatever it is asked for. The share lowers its ceiling to the floor,
/// is refused there three times more, and ends.
async fn a_share_over_its_limit_ends(path: Path, [server, owner, member]: [u8; 3]) {
    let (party, mut mila) = Party::start_in_frame_time(server, owner).await;
    // 300 kbit/s: the server lets 375 pass.
    set_everyone(
        &mut mila,
        |granted| granted,
        |limits| {
            limits.max_video_bitrate = 300;
        },
    )
    .await;
    // Jonas's encoder makes 1500 kbit/s whatever it is asked for.
    let (mut jonas, told, _relay) =
        greedy_member(&party, member, "Jonas", Appetite::Fixed(1_500_000), path).await;
    jonas
        .wait(|state| state.limits.max_video_bitrate == 300)
        .await;
    mila.join(party.room).await;
    jonas.join(party.room).await;
    let mut changes = jonas.reader.changes();

    let track = jonas.share_pattern(ShareKind::Camera, SIZE).await;
    let frames = mila.watch(track).await;
    pictures(&frames, 5).await;

    // The share lowers its ceiling twice, to the floor of 200 kbit/s, and
    // is refused there three times more. Each episode is one hold and one
    // keyframe; the holds grow from one second to four.
    let began = std::time::Instant::now();
    let mut lowest = u32::MAX;
    let mut episodes = 0;
    let mut keyframes = 0;
    let mut holds = 0;
    // The viewers' keyframe requests the cooldown let through, and the
    // frames the connection lost: each is a keyframe too.
    let mut requested = 0;
    let mut failures = 0;
    while jonas.handle.state().shares.get(ShareKind::Camera).is_some() {
        assert!(
            began.elapsed() < Duration::from_secs(40),
            "the share goes on: {episodes} episodes, lowest ceiling {lowest}"
        );
        let sample = jonas.handle.video_diagnostics();
        if let (Some(ceiling), Some(sent)) = (
            sample.ceiling(ShareKind::Camera),
            sample.sent(ShareKind::Camera),
        ) {
            assert!(ceiling.bitrate_bps <= ceiling.configured.bitrate_bps);
            lowest = lowest.min(ceiling.bitrate_bps);
            episodes = episodes.max(ceiling.refusals);
            keyframes = keyframes.max(sent.stats.keyframes_sent);
            holds = holds.max(sent.stats.refusal_episodes);
            requested = requested
                .max(sent.stats.keyframe_requests - sent.stats.keyframe_requests_coalesced);
            failures = failures.max(u64::from(sent.stats.controller.send_failures));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let lasted = began.elapsed();
    let refused = party.server.server.probe().video_limited[LIMITED_BITRATE];
    println!(
        "over the limit ({path:?}): ended after {lasted:?}; {episodes} episodes seen, {holds} \
         holds, {keyframes} keyframes, {requested} requests let through, {failures} send \
         failures, lowest ceiling {lowest}, {refused} frames refused"
    );

    // It ends, and says why.
    assert_eq!(
        ended(&mut changes, ShareKind::Camera).await,
        ShareEnd::Limit(LimitKind::MaxVideoBitrate)
    );
    assert_eq!(lowest, 200_000, "the floor was reached");
    assert_eq!(told.target_bps.load(Ordering::SeqCst), 200_000);
    // Five episodes: two that lowered the ceiling, three strikes. The last
    // ends the share before a sample shows it.
    assert!((3..=5).contains(&episodes), "{episodes} episodes");
    // No storm on the way: the keyframe of the start, one per hold, and
    // one per request of the viewer that the cooldown let through, at most
    // one a second; a busy machine makes the viewer ask more often. A
    // keyframe per refused frame would be one for each of them.
    assert!(
        keyframes <= 1 + holds + requested + failures,
        "{keyframes} keyframes for {holds} holds, {requested} requests and {failures} failures"
    );
    assert!(requested <= lasted.as_secs() + 1, "{requested} requests");
    assert!(refused > 0 && refused <= 60, "{refused} frames refused");
    // The track is given back: the stream leaves every mirror.
    mila.wait(|state| state.streams.is_empty()).await;
    jonas.wait(|state| state.streams.is_empty()).await;
    assert!(mila.video().frames(mila.session, track).is_none());

    // The diagnostics say nothing of a share that is over.
    let sample = jonas.handle.video_diagnostics();
    assert!(sample.ceilings.is_empty() && sample.sent.is_empty());

    // The next share starts at its clamp again.
    jonas.share_pattern(ShareKind::Camera, SIZE).await;
    let ceiling = soon(async {
        loop {
            let sample = jonas.handle.video_diagnostics();
            if let Some(ceiling) = sample.ceiling(ShareKind::Camera) {
                return *ceiling;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert_eq!(ceiling.configured.bitrate_bps, 300_000);
    assert!(ceiling.refusals <= 1, "{ceiling:?}");
    soon(jonas.video().stop_share(jonas.session, ShareKind::Camera))
        .await
        .expect("stopped");
    party.server.shutdown().await;
}

/// The place of the frame rate in the server's count of refused frames.
const LIMITED_FRAME_RATE: usize = 1;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn frames_that_arrive_in_a_burst_lower_the_frame_rate_on_the_servers_word() {
    let (party, mut mila) = Party::start(221, 55).await;
    // Ten frames a second for everyone but the owner: the server lets
    // twelve and a half pass, with a burst of as many.
    set_everyone(
        &mut mila,
        |granted| granted,
        |limits| {
            limits.max_video_fps = 10;
        },
    )
    .await;
    // Jonas reaches the server through a relay; his encoder is an
    // ordinary one.
    let relay = ImpairedRelay::start(party.server.address, 56).expect("a relay on loopback");
    let mut jonas = party
        .member_through(56, "Jonas", &party.link_through(&relay))
        .await;
    jonas.wait(|state| state.limits.max_video_fps == 10).await;
    mila.join(party.room).await;
    jonas.join(party.room).await;
    let mut changes = jonas.reader.changes();

    // The share clamps itself to ten frames a second, and sends no more.
    let track = jonas.share_pattern(ShareKind::Screen, SIZE).await;
    let clamp = AppliedSettings {
        fps: 10,
        bitrate_bps: 1_500_000,
        max_height: RoleLimits::EVERYONE_DEFAULT.max_video_height,
    };
    let applied = |seat: &Seat| {
        seat.handle
            .state()
            .shares
            .get(ShareKind::Screen)
            .map(|share| share.applied)
    };
    assert_eq!(applied(&jonas), Some(clamp));
    let frames = mila.watch(track).await;
    for frame in pictures(&frames, 10).await {
        check_picture(&frame, SIZE);
    }
    let limited = |reason: usize| party.server.server.probe().video_limited[reason];
    assert_eq!(
        (limited(LIMITED_BITRATE), limited(LIMITED_FRAME_RATE)),
        (0, 0)
    );

    // His uplink carries nothing for two and a half seconds. The frames of
    // that time wait in the connection and reach the server together when
    // the path is back: more at once than the server lets pass.
    relay.set_uplink(LinkImpairment::NONE.with_outage(Outage {
        starts_after: Duration::ZERO,
        lasts: Duration::from_millis(2_500),
    }));
    let refused = told_of_refusal(&mut changes, track).await;
    assert_eq!(
        refused.reason,
        v2::FrameRefusalReason::FrameRate as i32,
        "{refused:?}"
    );
    assert!(limited(LIMITED_FRAME_RATE) >= 1);

    // By its own count the share sent what it may: ten frames a second,
    // and a fraction of its bitrate. Only the server's word says that the
    // frame rate was over, and so the frame rate comes down, to seven
    // tenths, and the bitrate stays.
    let ceiling = soon(async {
        loop {
            let sample = jonas.handle.video_diagnostics();
            if let Some(ceiling) = sample.ceiling(ShareKind::Screen)
                && ceiling.held_back()
            {
                return *ceiling;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    println!(
        "burst: {refused:?}; {} frames refused for the frame rate, {} for the bitrate; \
         {ceiling:?}; relay dropped {}",
        limited(LIMITED_FRAME_RATE),
        limited(LIMITED_BITRATE),
        relay.uplink_stats().dropped()
    );
    assert_eq!(
        (ceiling.bitrate_bps, ceiling.fps, ceiling.configured),
        (1_500_000, 7, clamp)
    );
    assert_eq!(limited(LIMITED_BITRATE), 0);
    assert_eq!(applied(&jonas), Some(clamp), "the clamp is as it was");

    // The pipeline runs at the lower rate, and the viewer has pictures
    // again, whole and in order.
    soon(async {
        loop {
            let sample = jonas.handle.video_diagnostics();
            if sample
                .sent(ShareKind::Screen)
                .is_some_and(|sent| sent.stats.target_fps == 7 && !sent.stats.holding)
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    let shown = pictures(&frames, 10).await;
    for frame in &shown {
        check_picture(frame, SIZE);
    }
    assert!(
        shown
            .windows(2)
            .all(|pair| pair[1].frame_seq > pair[0].frame_seq)
    );
    party.server.shutdown().await;
}
