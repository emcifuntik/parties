//! What the user wants outlives the request that says it: one that is given
//! up, refused, replaced or lost with its connection.

use super::lost::Alone;
use super::*;

/// A client that does not wait long for an answer.
fn impatient(seed: u8, patience: Duration) -> Client {
    let mut config = support::config();
    config.request_timeout = patience;
    Client::with_config(seed, config)
}

fn is_refused(answer: &Answer) -> bool {
    matches!(answer, Err(RequestError::PermissionDenied { .. }))
}

/// "Leave" in the moment the connection dies: it can not even be written.
/// When exactly that is differs, so it is tried around it.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn a_leave_a_dying_connection_does_not_take_is_not_forgotten() {
    let mut users = tokio::task::JoinSet::new();
    for user in 0..12_u8 {
        users.spawn(async move {
            let alone = Alone::in_the_lobby(user * 4).await;
            for attempt in 0..16_u64 {
                alone.site.close().await;
                let after = Duration::from_micros(40 * attempt + 3 * u64::from(user));
                let until = std::time::Instant::now() + after;
                while std::time::Instant::now() < until {
                    tokio::task::yield_now().await;
                }
                assert_eq!(soon(alone.handle().leave_voice()).await, Ok(()));
                // Whether the loss was seen by now or not: it comes back.
                let joined = alone.site.joins().len();
                alone
                    .site
                    .is_connected_for(usize::try_from(attempt).expect("few") + 2)
                    .await;
                alone.is_connected(true).await;
                let state = alone.client.state(alone.site.session);
                assert_eq!(state.voice.channel_id, None, "attempt {attempt}");
                // The server hears of a room the session joins by itself
                // before it hears of this one.
                assert_eq!(soon(alone.handle().join_voice(LOBBY, &[])).await, Ok(()));
                assert_eq!(alone.site.joins().len(), joined + 1, "attempt {attempt}");
            }
        });
    }
    users.join_all().await;
}

/// The user went from the first server to the second, and the first one does
/// not let them go yet.
async fn on_the_way_out(seed: u8, first: Told) -> Two {
    let two = Two::start(seed).await;
    let there = two.press(Press::Room(0)).await;
    assert_eq!(soon(there).await.expect("runs"), Ok(()));
    two.sites[0].tell(first);
    let away = two.press(Press::Room(1)).await;
    assert_eq!(soon(away).await.expect("runs"), Ok(()));
    two.sites[0].asked_to_leave(1).await;
    two
}

/// Then they ask for another room of the first one, which refuses: they are
/// in the room of the second, and leave the old one all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_room_left_for_another_server_is_left_though_the_next_one_refuses() {
    let two = on_the_way_out(20, Told::LeavesWait).await;
    let next = soon(two.press(Press::Stage(0)).await).await.expect("runs");
    assert!(is_refused(&next), "{next:?}");
    // The first server still has them, and the session goes on asking.
    assert_eq!(two.sites[0].seat(), LOBBY);
    assert_eq!(two.client.engine.microphone_owner(), Some(two.session(1)));
    two.sites[0].tell(Told::Everything);
    assert!(
        two.ends_in(Press::Room(1).place()).await,
        "{}",
        two.whereabouts()
    );
}

/// The same, and the connection ends instead: the session does not come back
/// to the old room, and the microphone stays where it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_room_left_for_another_server_is_not_joined_again() {
    let two = on_the_way_out(24, Told::LeavesWait).await;
    two.sites[0].tell(Told::Nothing);
    let joined = two.sites[0].joins().len();
    let next = two.press(Press::Stage(0)).await;
    two.sites[0].asked_to_join(joined + 1).await;
    two.sites[0].close().await;
    let next = soon(next).await.expect("runs");
    assert_eq!(next, Err(RequestError::Disconnected));
    two.sites[0].tell(Told::Everything);
    two.are_connected().await;
    assert!(
        two.ends_in(Press::Room(1).place()).await,
        "{}",
        two.whereabouts()
    );
    assert_eq!(two.sites[0].joins().len(), joined + 1);
}

/// "Leave" waits for the rate, another room takes its place and refuses: the
/// user is in no room, and whoever pressed "Leave" hears that it worked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_counts_though_the_room_asked_for_after_it_refuses() {
    let two = Two::start(28).await;
    let there = two.press(Press::Room(0)).await;
    assert_eq!(soon(there).await.expect("runs"), Ok(()));
    two.sites[0].tell(Told::LeavesWait);
    let leave = two.press(Press::Leave(0)).await;
    two.sites[0].asked_to_leave(1).await;
    let next = soon(two.press(Press::Stage(0)).await).await.expect("runs");
    assert!(is_refused(&next), "{next:?}");
    two.sites[0].tell(Told::Everything);
    assert!(two.ends_in(None).await, "{}", two.whereabouts());
    assert_eq!(soon(leave).await.expect("runs"), Ok(()));
}

/// "Leave" gives its place to a room, that one is given up, and the next one
/// lets the user in: whoever pressed "Leave" is not left waiting.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn who_pressed_leave_hears_of_it_though_the_room_after_it_is_given_up() {
    let _calm = CALM.read().await;
    let two = Two::with(48, impatient(48, Duration::from_secs(1))).await;
    let there = two.press(Press::Room(0)).await;
    assert_eq!(soon(there).await.expect("runs"), Ok(()));
    two.sites[0].tell(Told::LeavesWait);
    let leave = two.press(Press::Leave(0)).await;
    two.sites[0].asked_to_leave(1).await;
    two.sites[0].tell(Told::Nothing);
    let joined = two.sites[0].joins().len();
    let given_up = two.press(Press::Stage(0)).await;
    two.sites[0].asked_to_join(joined + 1).await;
    // It has more time left than the one before it.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let last = two.press(Press::Room(0)).await;
    let given_up = soon(given_up).await.expect("runs");
    assert_eq!(given_up, Err(RequestError::TimedOut));
    two.sites[0].tell(Told::Everything);
    assert_eq!(soon(last).await.expect("runs"), Ok(()));
    assert_eq!(soon(leave).await.expect("runs"), Ok(()));
    assert!(two.ends_in(Press::Room(0).place()).await);
}

/// A join was given up, and the server carries it out later. "Leave" was
/// pressed in between: the user is in no room for the server either.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_after_a_join_that_was_given_up_reaches_the_server() {
    let _calm = CALM.read().await;
    let two = Two::with(32, impatient(32, Duration::from_millis(400))).await;
    two.sites[0].tell(Told::Nothing);
    let join = soon(two.press(Press::Room(0)).await).await.expect("runs");
    assert_eq!(join, Err(RequestError::TimedOut));
    let leave = two.press(Press::Leave(0)).await;
    // First the join, and then what came after it.
    two.sites[0].tell(Told::Everything);
    let left = soon(leave).await.expect("runs");
    assert!(
        matches!(left, Ok(()) | Err(RequestError::TimedOut)),
        "{left:?}"
    );
    two.sites[0].asked_to_leave(1).await;
    assert!(two.ends_in(None).await, "{}", two.whereabouts());
}

/// A "Leave" that was given up, and then the connection ends: the user is
/// not brought back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_that_was_given_up_is_not_forgotten_with_the_connection() {
    let _calm = CALM.read().await;
    let client = impatient(36, Duration::from_millis(200));
    let alone = Alone::in_the_lobby_with(36, client).await;
    alone.site.tell(Told::Nothing);
    let left = soon(alone.handle().leave_voice()).await;
    assert_eq!(left, Err(RequestError::TimedOut));
    alone.site.close().await;
    alone.is_connected(false).await;
    alone.site.tell(Told::Everything);
    alone.comes_back_to(&[], None).await;
}

/// One the server refused is another matter: the user is still in the room,
/// hears so, and comes back to it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn who_is_not_let_go_is_still_in_the_room() {
    let alone = Alone::in_the_lobby(40).await;
    alone.site.tell(Told::RefuseLeaves);
    let left = soon(alone.handle().leave_voice()).await;
    assert!(is_refused(&left), "{left:?}");
    let owner = alone.client.engine.microphone_owner();
    assert_eq!(owner, Some(alone.site.session));
    alone.site.close().await;
    alone.is_connected(false).await;
    alone.comes_back_to(&[LOBBY], Some(LOBBY)).await;
}

/// The session leaves by itself after the user went to another server. A
/// server that refuses, or does not answer, is asked again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_of_the_session_itself_is_asked_for_again() {
    let _calm = CALM.read().await;
    for first in [Told::RefuseLeaves, Told::Forget] {
        let two = Two::with(44, impatient(44, Duration::from_millis(200))).await;
        let there = two.press(Press::Room(0)).await;
        assert_eq!(soon(there).await.expect("runs"), Ok(()));
        two.sites[0].tell(first);
        let away = two.press(Press::Room(1)).await;
        assert_eq!(soon(away).await.expect("runs"), Ok(()));
        two.sites[0].asked_to_leave(2).await;
        two.sites[0].tell(Told::Everything);
        assert!(
            two.ends_in(Press::Room(1).place()).await,
            "{first:?}: {}",
            two.whereabouts()
        );
    }
}

/// The server lets the session back into its room, and its answer does not
/// come in time: the user is there all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_room_joined_again_without_an_answer_is_the_room_of_the_user() {
    let _calm = CALM.read().await;
    let client = impatient(52, Duration::from_millis(200));
    let alone = Alone::in_the_lobby_with(52, client).await;
    alone.site.tell(Told::Unsaid);
    alone.site.close().await;
    alone.site.asked_to_join(2).await;
    // Until the session has given up on the answer, and longer.
    tokio::time::sleep(Duration::from_millis(400)).await;
    let state = alone.client.state(alone.site.session);
    assert_eq!(state.voice.channel_id, Some(LOBBY));
    let owner = alone.client.engine.microphone_owner();
    assert_eq!(owner, Some(alone.site.session));
}

/// The session sees at the press of "Leave" that its room is over, and hears
/// of the press itself right after: it tells the server once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_press_of_leave_is_one_leave_for_the_server() {
    let alone = Alone::in_the_lobby(56).await;
    for press in 1..=200 {
        assert_eq!(soon(alone.handle().leave_voice()).await, Ok(()));
        assert_eq!(soon(alone.handle().join_voice(LOBBY, &[])).await, Ok(()));
        assert_eq!(alone.site.leaves(), press);
    }
}
