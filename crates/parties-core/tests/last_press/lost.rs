//! Presses that meet a connection that ends, or one that is gone.

use parties_core::ConnectionState;

use super::*;

/// The user, in the lobby of a server.
pub struct Alone {
    pub client: Client,
    pub site: Site,
}

impl Alone {
    pub async fn in_the_lobby(seed: u8) -> Self {
        Self::in_the_lobby_with(seed, Client::new(seed)).await
    }

    pub async fn in_the_lobby_with(seed: u8, client: Client) -> Self {
        let site = Site::start(seed + 1, &client).await;
        let alone = Self { client, site };
        assert_eq!(soon(alone.handle().join_voice(LOBBY, &[])).await, Ok(()));
        alone
    }

    pub fn handle(&self) -> parties_core::SessionHandle {
        let session = self.client.engine.session(self.site.session);
        session.expect("the session")
    }

    /// Waits until the session is, or is not, connected.
    pub async fn is_connected(&self, connected: bool) {
        let mut reader = self.client.reader(self.site.session);
        support::wait_for(&mut reader, |state| {
            state.connection.is_connected() == connected
        })
        .await;
    }

    /// The connection ends and comes back; `joins` is what the session then
    /// asks for.
    pub async fn comes_back_to(&self, joins: &[u64], room: Option<u64>) {
        self.is_connected(true).await;
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(self.site.joins()[1..], *joins);
        assert_eq!(self.site.seat(), room.unwrap_or(0));
        let state = self.client.state(self.site.session);
        assert_eq!(state.voice.channel_id, room);
        let owner = room.map(|_| self.site.session);
        assert_eq!(self.client.engine.microphone_owner(), owner);
    }
}

/// "Leave" is pressed, the server does not answer or puts it off, and the
/// connection ends: the user is not brought back into the room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_the_connection_did_not_outlive_is_not_forgotten() {
    for silent in [Told::Nothing, Told::ToWait] {
        let alone = Alone::in_the_lobby(170).await;
        alone.site.tell(silent);
        let handle = alone.handle();
        let leave = tokio::spawn(async move { handle.leave_voice().await });
        alone.site.asked_to_leave(1).await;
        alone.site.close().await;
        alone.is_connected(false).await;
        alone.site.tell(Told::Everything);
        assert_eq!(soon(leave).await.expect("runs"), Ok(()), "{silent:?}");
        alone.comes_back_to(&[], None).await;
    }
}

/// The room asked for last is the one that is joined again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_join_the_connection_did_not_outlive_is_made_on_the_next() {
    let alone = Alone::in_the_lobby(174).await;
    alone.site.tell(Told::Nothing);
    let handle = alone.handle();
    let join = tokio::spawn(async move { handle.join_voice(STAGE, &[]).await });
    alone.site.asked_to_join(2).await;
    alone.site.close().await;
    alone.is_connected(false).await;
    alone.site.tell(Told::Everything);
    assert_eq!(soon(join).await.expect("runs"), Ok(()));
    alone.comes_back_to(&[STAGE, STAGE], Some(STAGE)).await;
}

/// The session of a server that is gone for a while.
async fn while_away(seed: u8, press: impl AsyncFnOnce(&Alone)) -> Alone {
    let alone = Alone::in_the_lobby(seed).await;
    // The next connection waits until the press is made: the server admits
    // it, and says nothing before that.
    alone.site.away(true).await;
    alone.site.close().await;
    alone.is_connected(false).await;
    press(&alone).await;
    let connection = alone.client.state(alone.site.session).connection.clone();
    assert!(
        matches!(connection, ConnectionState::Reconnecting { .. }),
        "the press was made while the session was away: {connection:?}"
    );
    alone.site.away(false).await;
    alone
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_pressed_while_reconnecting_counts() {
    let alone = while_away(178, async |alone| {
        assert_eq!(soon(alone.handle().leave_voice()).await, Ok(()));
        let state = alone.client.state(alone.site.session);
        assert_eq!(state.voice.channel_id, None);
        assert!(state.own_voice_state().is_none(), "nor for the window");
    })
    .await;
    alone.comes_back_to(&[], None).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_room_pressed_while_reconnecting_is_the_one_joined() {
    let alone = while_away(182, async |alone| {
        for room in [LOBBY, STAGE] {
            assert_eq!(soon(alone.handle().join_voice(room, &[])).await, Ok(()));
        }
    })
    .await;
    alone.comes_back_to(&[STAGE], Some(STAGE)).await;
}

/// The user is in a room of another server: a press on the one that is away
/// takes them nowhere, and the room they are in stays theirs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_room_of_a_server_that_is_away_takes_nobody_out_of_theirs() {
    let two = Two::start(186).await;
    let there = two.press(Press::Room(0)).await;
    assert_eq!(soon(there).await.expect("runs"), Ok(()));
    two.sites[1].away(true).await;
    two.sites[1].close().await;
    let mut reader = two.client.reader(two.session(1));
    support::wait_for(&mut reader, |state| !state.connection.is_connected()).await;
    let press = two.press(Press::Room(1)).await;
    assert_eq!(
        soon(press).await.expect("runs"),
        Err(RequestError::NotConnected)
    );
    two.sites[1].away(false).await;
    support::wait_for(&mut reader, |state| state.connection.is_connected()).await;
    assert!(two.ends_in(Press::Room(0).place()).await);
}

/// A room was left for one of another server while its own was away: it does
/// not take the user back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_that_comes_back_takes_nothing_from_a_later_press() {
    let two = Two::start(190).await;
    let there = two.press(Press::Room(0)).await;
    assert_eq!(soon(there).await.expect("runs"), Ok(()));
    two.sites[0].away(true).await;
    two.sites[0].close().await;
    let mut reader = two.client.reader(two.session(0));
    support::wait_for(&mut reader, |state| !state.connection.is_connected()).await;
    two.sites[1].tell(Told::Nothing);
    let press = two.press(Press::Room(1)).await;
    // The first one comes back while the second has not answered.
    two.sites[0].away(false).await;
    support::wait_for(&mut reader, |state| state.connection.is_connected()).await;
    tokio::time::sleep(Duration::from_millis(80)).await;
    two.sites[1].tell(Told::Everything);
    assert_eq!(soon(press).await.expect("runs"), Ok(()));
    assert!(two.ends_in(Press::Room(1).place()).await);
}

/// Two presses, and one of the connections ends after the first or after the
/// second, before any of them is answered.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn the_last_press_counts_when_a_connection_is_lost_on_the_way() {
    let mut runs = VecDeque::new();
    for number in 0..16 {
        let two = [number % 4, number / 4].map(|one| PRESSES[one]);
        for (after, lost) in [(1, 0), (1, 1), (2, 0), (2, 1)] {
            let mut steps: Vec<Step> = two.map(Step::Press).to_vec();
            steps.insert(after, Step::Lost(lost));
            steps.extend([answers(0), answers(1)]);
            for start in [None, Some(0)] {
                for silent in [Told::Nothing, Told::ToWait] {
                    runs.push_back((start, silent, steps.clone()));
                }
            }
        }
    }
    all_end_well(runs, false).await;
}
