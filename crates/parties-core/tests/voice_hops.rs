//! Jumping between voice rooms as fast as one can press, against the real
//! server: with the budgets it has, and with the ones of 2.0.0-beta.2, which
//! a few hops used up. At the end the member is in the room they asked for
//! last and is heard there, whatever was refused on the way
//! (`docs/architecture/08-client-design.md` section 2).

mod support;

use core::time::Duration;

use parties_core::{Connect, RequestError, ServerRef, SessionHandle};
use parties_proto::limits::{RateClass, RateLimit};
use parties_proto::v2::{self, ChannelKind};
use parties_server::net::limits::NetLimits;
use parties_server::net::rate::RateBudgets;
use support::real::RealServer;
use support::voice::Voice;
use support::{soon, wait_for};

const A_HZ: f64 = 440.0;

/// How many times the member jumps.
const HOPS: usize = 10;

/// The budgets of 2.0.0-beta.2: servers of that version are in use.
fn beta_2_budgets() -> NetLimits {
    let rate_budgets = RateBudgets::default()
        .with(RateClass::Presence, RateLimit::per_second(5, 10))
        .with(RateClass::Join, RateLimit::per_second(1, 5))
        .with(RateClass::Pages, RateLimit::per_second(2, 4));
    NetLimits {
        rate_budgets,
        ..NetLimits::default()
    }
}

/// Budgets that let a session into one room, and nowhere else for longer
/// than a listener is given to hear nothing. The wait is one a caller has
/// the time for: a press that cannot be carried out in time fails, and the
/// user stays, and is heard, where they are.
fn one_room() -> NetLimits {
    let join = RateLimit {
        count: 1,
        period: Duration::from_secs(25),
        // The join and the microphone's track.
        burst: 2,
    };
    NetLimits {
        rate_budgets: RateBudgets::default().with(RateClass::Join, join),
        ..NetLimits::default()
    }
}

/// The room the ten hops end in, of the four there are.
const LAST: usize = HOPS % 4;

/// A party with voice rooms, its owner, who jumps, and a member who
/// listens.
struct Rooms {
    server: RealServer,
    jumper: Voice,
    listener: Voice,
    rooms: Vec<u64>,
}

async fn sign_in(seed: u8, reference: ServerRef) -> Voice {
    let (client, devices, audio) = Voice::engine(seed);
    let connected = soon(client.engine.connect(reference))
        .await
        .expect("the server admits the session");
    let Connect::Connected(session) = connected else {
        panic!("a link vouches for the key");
    };
    let mut reader = client.reader(session);
    wait_for(&mut reader, |state| state.connection.is_connected()).await;
    let user_id = client.state(session).user_id;
    Voice {
        client,
        devices,
        audio,
        session,
        user_id,
    }
}

impl Rooms {
    /// The jumper is in the first room, the listener in room `listens_in`.
    async fn start(seed: u8, limits: NetLimits, listens_in: usize) -> Self {
        let server = RealServer::start_with_limits(seed, limits);
        let link = || ServerRef::link(&server.link(None)).expect("a link");
        let owner = link()
            .with_display_name("Mila")
            .with_join_code(server.owner_code());
        let jumper = sign_in(seed + 1, owner).await;
        let handle = handle(&jumper);
        let mut rooms = Vec::new();
        for name in ["one", "two", "three", "four"] {
            let made = soon(handle.request(v2::CreateChannel {
                kind: ChannelKind::Voice as i32,
                name: name.to_owned(),
                ..v2::CreateChannel::default()
            }))
            .await
            .expect("a voice room");
            rooms.push(made.id);
        }
        let code = soon(handle.request(v2::CreateJoinCode {
            max_uses: 1,
            ..v2::CreateJoinCode::default()
        }))
        .await
        .expect("a join code")
        .code;
        let guest = link()
            .with_display_name("Jonas")
            .with_join_code(support::real::secret(&code));
        let listener = sign_in(seed + 2, guest).await;
        listener.join(rooms[listens_in]).await;
        jumper.join(rooms[0]).await;
        Self {
            server,
            jumper,
            listener,
            rooms,
        }
    }

    /// The jumper asks for one room after the other, `gap` apart, without
    /// waiting for an answer: ten presses. The last one is the room the
    /// listener is in.
    async fn hop(&self, gap: Duration) -> Vec<Result<(), RequestError>> {
        let handle = handle(&self.jumper);
        let mut presses = tokio::task::JoinSet::new();
        for hop in 1..=HOPS {
            let handle = handle.clone();
            let room = self.rooms[hop % self.rooms.len()];
            // The press is made here, in this order; only its answer is
            // waited for next to the others.
            let mut press = Box::pin(async move { handle.join_voice(room, &[]).await });
            let first = core::future::poll_fn(|context| {
                core::task::Poll::Ready(press.as_mut().poll(context))
            })
            .await;
            presses.spawn(async move {
                match first {
                    core::task::Poll::Ready(answer) => answer,
                    core::task::Poll::Pending => press.await,
                }
            });
            tokio::time::sleep(gap).await;
        }
        presses.join_all().await
    }

    /// The jumper is in the room of the last press, the server lists the
    /// microphone's track there, the session sends into that very track, and
    /// the listener hears it.
    async fn is_heard_in_the_last_room(&self) {
        let last = self.rooms[LAST];
        let mut reader = self.jumper.client.reader(self.jumper.session);
        let state = wait_for(&mut reader, |state| {
            state.own_voice_state().map(|own| own.channel_id) == Some(last)
                && state
                    .tracks_in(last)
                    .any(|track| track.session_id == state.server_session_id)
        })
        .await;
        let listed = state
            .tracks_in(last)
            .find(|track| track.session_id == state.server_session_id)
            .map(|track| track.id);
        self.jumper.diagnosed(|voice| voice.track == listed).await;
        self.jumper.talk(A_HZ);
        self.listener.hears(A_HZ).await;
        assert!(self.jumper.state().connection.is_connected());
    }
}

fn handle(voice: &Voice) -> SessionHandle {
    let engine = &voice.client.engine;
    engine.session(voice.session).expect("the session")
}

/// Ten presses `gap` apart, and what became of them.
async fn ten_hops(seed: u8, limits: NetLimits, gap: Duration) {
    let party = Rooms::start(seed, limits, LAST).await;
    let answers = soon(party.hop(gap)).await;
    party.is_heard_in_the_last_room().await;
    // A press that another one replaced is no failure to tell the user.
    assert!(answers.iter().all(Result::is_ok), "{answers:?}");
    party.server.shutdown().await;
}

/// The jumper talks in the first room, asks to go elsewhere, and the server
/// puts that off: nobody there hears them from the press on.
async fn not_heard_after_the_press(seed: u8, press: impl AsyncFnOnce(SessionHandle, &[u64])) {
    let party = Rooms::start(seed, one_room(), 0).await;
    party.jumper.talk(A_HZ);
    party.listener.hears(A_HZ).await;
    let (jumper, rooms) = (handle(&party.jumper), &party.rooms);
    // What the caller hears in the end is not what this is about: only the
    // listener decides.
    let pressed = async {
        press(jumper, rooms).await;
        core::future::pending::<()>().await;
    };
    tokio::select! {
        () = pressed => {}
        () = party.listener.hears_no(A_HZ) => {}
    }
    let listener = party.listener.state();
    let still_there = listener
        .voice_states
        .values()
        .any(|state| state.user_id == party.jumper.user_id && state.channel_id == rooms[0]);
    assert!(still_there, "for the server they are in the room");
    party.server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn who_pressed_leave_is_not_heard_while_the_leave_waits() {
    not_heard_after_the_press(70, async |jumper, _| {
        let _ = jumper.leave_voice().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn who_goes_to_another_room_is_not_heard_while_the_join_waits() {
    not_heard_after_the_press(80, async |jumper, rooms| {
        let _ = jumper.join_voice(rooms[1], &[]).await;
    })
    .await;
}

/// A room that does not take the user leaves them where they are, and heard.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn who_was_not_let_in_elsewhere_is_heard_where_they_are() {
    let party = Rooms::start(90, NetLimits::default(), 0).await;
    party.jumper.talk(A_HZ);
    party.listener.hears(A_HZ).await;
    let refused = soon(handle(&party.jumper).join_voice(1, &[])).await;
    assert!(
        matches!(refused, Err(RequestError::NotFound { .. })),
        "{refused:?}"
    );
    let _ = party.listener.listen(Duration::from_millis(500)).await;
    party.listener.hears(A_HZ).await;
    party.server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ten_hops_at_once_end_in_the_last_room_and_heard() {
    ten_hops(30, NetLimits::default(), Duration::ZERO).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ten_hops_at_the_pace_of_a_hand_end_in_the_last_room_and_heard() {
    ten_hops(40, NetLimits::default(), Duration::from_millis(120)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ten_hops_at_once_on_a_server_of_beta_2_end_heard() {
    ten_hops(50, beta_2_budgets(), Duration::ZERO).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ten_hops_at_the_pace_of_a_hand_on_a_server_of_beta_2_end_heard() {
    ten_hops(60, beta_2_budgets(), Duration::from_millis(120)).await;
}

/// A second server, which never lets a session into a room. The jumper is on
/// it too: their session there, and its room.
async fn elsewhere(party: &Rooms, seed: u8) -> (RealServer, SessionHandle, u64) {
    let closed = RateLimit::per_second(1, 0);
    let limits = NetLimits {
        rate_budgets: RateBudgets::default().with(RateClass::Join, closed),
        ..NetLimits::default()
    };
    let other = RealServer::start_with_limits(seed, limits);
    let owner = ServerRef::link(&other.link(None))
        .expect("a link")
        .with_display_name("Mila")
        .with_join_code(other.owner_code());
    let engine = &party.jumper.client.engine;
    let connected = soon(engine.connect(owner)).await.expect("admitted");
    let Connect::Connected(session) = connected else {
        panic!("a link vouches for the key");
    };
    let there = engine.session(session).expect("the session");
    let made = soon(there.request(v2::CreateChannel {
        kind: ChannelKind::Voice as i32,
        name: "elsewhere".to_owned(),
        ..v2::CreateChannel::default()
    }))
    .await
    .expect("a voice room");
    (other, there, made.id)
}

/// There is one microphone: a room of another server is another room.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn who_goes_to_a_room_of_another_server_is_not_heard_in_this_one() {
    let party = Rooms::start(100, NetLimits::default(), 0).await;
    party.jumper.talk(A_HZ);
    party.listener.hears(A_HZ).await;
    let (other, there, room) = elsewhere(&party, 110).await;
    let away = tokio::spawn({
        let there = there.clone();
        async move { there.join_voice(room, &[]).await }
    });
    party.listener.hears_no(A_HZ).await;
    assert!(!away.is_finished(), "it was put off");
    // The user thought better of it: they are heard where they still are.
    let here = handle(&party.jumper);
    let back = here.join_voice(party.rooms[0], &[]);
    assert_eq!(soon(back).await, Ok(()));
    assert_eq!(soon(away).await.expect("runs"), Ok(()));
    party.listener.hears(A_HZ).await;
    party.server.shutdown().await;
    other.shutdown().await;
}

/// A join on another server waits, and the user goes to another room of this
/// one instead: the last press counts, and they are heard there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn who_goes_to_another_room_here_instead_is_heard_there() {
    let party = Rooms::start(130, NetLimits::default(), 1).await;
    party.jumper.talk(A_HZ);
    let (other, there, room) = elsewhere(&party, 140).await;
    let away = tokio::spawn({
        let there = there.clone();
        async move { there.join_voice(room, &[]).await }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    let here = handle(&party.jumper);
    let instead = here.join_voice(party.rooms[1], &[]);
    assert_eq!(soon(instead).await, Ok(()));
    party.listener.hears(A_HZ).await;
    assert_eq!(soon(away).await.expect("runs"), Ok(()));

    // "Leave" is out of every room, whichever session it reaches.
    assert_eq!(soon(there.leave_voice()).await, Ok(()));
    party.listener.hears_no(A_HZ).await;
    assert_eq!(party.jumper.state().voice.channel_id, None);
    party.server.shutdown().await;
    other.shutdown().await;
}
