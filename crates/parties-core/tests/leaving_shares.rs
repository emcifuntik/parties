//! What the user shares ends for the room at the press of "Leave", as their
//! microphone does, though the server puts the leave off
//! (`docs/architecture/08-client-design.md` section 2, "From room to room").

mod support;

use core::time::Duration;
use std::sync::Arc;

use parties_audio::device::virtual_device::VirtualBackend;
use parties_core::video::{Codec, Scale};
use parties_core::{
    Connect, RequestError, ServerRef, SessionHandle, SessionReader, ShareKind, ShareSettings,
    ShareSource, SyntheticPattern, VideoHost,
};
use parties_proto::limits::{RateClass, RateLimit};
use parties_proto::v2::{self, ChannelKind};
use parties_server::net::limits::NetLimits;
use parties_server::net::rate::RateBudgets;
use parties_video::stream_audio::SyntheticStreamAudio;
use support::real::RealServer;
use support::sound::peak;
use support::{Client, soon, wait_for};

/// Longer than anything of a share waits on its way.
const QUIET: Duration = Duration::from_millis(600);

/// How long the server puts a leave off at most: longer than it takes to see
/// that nothing comes.
const PUT_OFF: Duration = Duration::from_secs(6);

struct Seat {
    client: Client,
    devices: VirtualBackend,
    handle: SessionHandle,
    reader: SessionReader,
}

impl Seat {
    async fn connect(seed: u8, reference: ServerRef) -> Self {
        let devices = VirtualBackend::null();
        devices.record_playback(true);
        let sound = Arc::new(SyntheticStreamAudio::default());
        let video = VideoHost::synthetic().with_stream_audio(sound);
        let client = Client::with_audio_and_video(seed, devices.clone(), video);
        let connected = soon(client.engine.connect(reference)).await;
        let Connect::Connected(session) = connected.expect("admitted") else {
            panic!("a link vouches for the key");
        };
        Self {
            handle: client.engine.session(session).expect("the session"),
            reader: client.reader(session),
            client,
            devices,
        }
    }

    async fn join(&self, room: u64) {
        let codecs = self.client.engine.video().decode_codecs();
        assert_eq!(soon(self.handle.join_voice(room, &codecs)).await, Ok(()));
    }

    fn frames(&self) -> u64 {
        let counters = self.handle.video_diagnostics().counters;
        counters.frames_received + counters.frames_unsubscribed
    }

    /// The loudest the speakers get during `time`.
    async fn loudest(&self, time: Duration) -> f32 {
        let _ = self.devices.take_played();
        tokio::time::sleep(time).await;
        peak(&self.devices.take_played())
    }

    /// Waits until pictures come and the sound with them.
    async fn sees_and_hears(&self) {
        soon(async {
            loop {
                let before = self.frames();
                let loudest = self.loudest(QUIET / 2).await;
                if self.frames() > before + 3 && loudest > 0.05 {
                    return;
                }
            }
        })
        .await;
    }

    /// Waits until neither comes any more.
    async fn neither_sees_nor_hears(&self) {
        soon(async {
            loop {
                let before = self.frames();
                let loudest = self.loudest(QUIET).await;
                if self.frames() == before && loudest < 0.001 {
                    return;
                }
            }
        })
        .await;
    }
}

/// Asks for what the server refuses until it answers no more: the budget
/// for joins and leaves is used up.
async fn use_up_the_budget(handle: &SessionHandle) {
    loop {
        let nothing = handle.request(v2::UnpublishTrack { track_id: u32::MAX });
        let answer = tokio::time::timeout(Duration::from_millis(400), nothing).await;
        match answer {
            Ok(answer) => assert!(answer.is_err(), "there is no such track"),
            Err(_) => return,
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_the_user_shares_is_not_sent_after_the_press_of_leave() {
    let join = RateLimit {
        count: 1,
        period: PUT_OFF,
        burst: 12,
    };
    let limits = NetLimits {
        rate_budgets: RateBudgets::default().with(RateClass::Join, join),
        ..NetLimits::default()
    };
    let server = RealServer::start_with_limits(120, limits);
    let link = || ServerRef::link(&server.link(None)).expect("a link");
    let owner = link()
        .with_display_name("Mila")
        .with_join_code(server.owner_code());
    let mila = Seat::connect(121, owner).await;
    let room = soon(mila.handle.request(v2::CreateChannel {
        kind: ChannelKind::Voice as i32,
        name: "stage".to_owned(),
        ..v2::CreateChannel::default()
    }))
    .await
    .expect("a voice room")
    .id;
    let code = soon(mila.handle.request(v2::CreateJoinCode {
        max_uses: 1,
        ..v2::CreateJoinCode::default()
    }))
    .await
    .expect("a join code")
    .code;
    let guest = link()
        .with_display_name("Jonas")
        .with_join_code(support::real::secret(&code));
    let mut jonas = Seat::connect(122, guest).await;
    mila.join(room).await;
    jonas.join(room).await;

    let source = ShareSource::Synthetic(SyntheticPattern {
        kind: ShareKind::Screen,
        width: 320,
        height: 180,
        fps: 30,
        detail: 0,
    });
    let settings = ShareSettings {
        scale: Scale::Full,
        max_height: None,
        fps: 30,
        bitrate_bps: 1_000_000,
        codec: Codec::Av1,
        audio: true,
    };
    let session = mila.handle.id();
    let video = mila.client.engine.video();
    let shared = soon(video.share(session, source, settings)).await;
    assert_eq!(shared, Ok(()));
    let listed = wait_for(&mut jonas.reader, |state| {
        let mut streams = state.streams.values();
        streams.any(|stream| stream.audio_track.is_some())
    })
    .await;
    let screen = listed.streams.ids().next().expect("the stream");
    let watched = soon(jonas.client.engine.video().watch(jonas.handle.id(), screen)).await;
    assert_eq!(watched, Ok(()));
    jonas.sees_and_hears().await;

    // A room that does not take the user: they stay, and so does the share.
    let refused = soon(mila.handle.join_voice(1, &[])).await;
    assert!(matches!(refused, Err(RequestError::NotFound { .. })));
    jonas.sees_and_hears().await;

    use_up_the_budget(&mila.handle).await;
    let handle = mila.client.engine.session(session).expect("the session");
    let leave = tokio::spawn(async move { handle.leave_voice().await });
    jonas.neither_sees_nor_hears().await;
    assert!(!leave.is_finished(), "it was put off");
    let there = jonas.reader.snapshot().streams.get(screen).is_some();
    assert!(there, "for the server the share goes on");

    // Another room takes the place of the leave and refuses. The leave waits
    // again, and nothing of the share is sent meanwhile.
    let refused = tokio::time::timeout(PUT_OFF * 4, mila.handle.join_voice(1, &[])).await;
    let refused = refused.expect("answered");
    assert!(matches!(refused, Err(RequestError::NotFound { .. })));
    jonas.neither_sees_nor_hears().await;
    assert!(!leave.is_finished(), "it was put off again");
    let there = jonas.reader.snapshot().streams.get(screen).is_some();
    assert!(there, "for the server the share still goes on");
    let left = tokio::time::timeout(PUT_OFF * 4, leave).await;
    assert_eq!(left.expect("answered").expect("runs"), Ok(()));
    wait_for(&mut jonas.reader, |state| {
        state.streams.get(screen).is_none()
    })
    .await;
    server.shutdown().await;
}
