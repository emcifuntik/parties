//! The presses that take the user into a voice room, out of it, and that
//! mute them: what they do while the server has not answered the one before,
//! or has put it off (`docs/architecture/08-client-design.md` section 2,
//! "From room to room").

use parties_core::limits::{MAX_IN_FLIGHT_REQUESTS, VOICE_REQUEST_RESERVE};
use parties_perm::Permissions;
use parties_proto::v2::ChannelPermissions;

use super::*;

impl Party {
    /// The session is in the lobby, at rest: its microphone's track was
    /// refused for good, so that it asks for nothing.
    async fn in_the_lobby() -> Self {
        let mut party = party().await;
        let join = press(&party.handle, LOBBY).await;
        let asked = party.peer.request().await;
        party.moved_to(LOBBY).await;
        party.peer.ok(asked.request_id, None).await;
        assert_eq!(soon(join).await.expect("runs"), Ok(()));
        let track = soon(party.microphone_request()).await;
        party.peer.refuse(track, StatusCode::PermissionDenied).await;
        party
    }

    /// The next request the server gets is this one: nothing was asked for
    /// before it.
    async fn next_is_a_kick(&mut self) {
        let handle = self.handle.clone();
        let (answer, ()) = tokio::join!(handle.request(v2::KickMember { user_id: 8 }), async {
            let next = self.peer.request().await;
            assert!(matches!(next.body, Some(Body::KickMember(_))), "{next:?}");
            self.peer.ok(next.request_id, None).await;
        });
        assert_eq!(answer, Ok(()));
    }
}

/// Presses "Leave", as [`press`] does a room.
async fn press_leave(handle: &SessionHandle) -> tokio::task::JoinHandle<Answer> {
    let handle = handle.clone();
    let leave = tokio::spawn(async move { handle.leave_voice().await });
    tokio::time::sleep(Duration::from_millis(30)).await;
    leave
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn back_to_the_room_one_is_in_while_the_other_join_is_under_way() {
    let mut party = Party::in_the_lobby().await;
    let away = press(&party.handle, STAGE).await;
    let asked = party.peer.request().await;
    assert_eq!(joined_room(asked.body.as_ref()), Some(STAGE));
    let back = press(&party.handle, LOBBY).await;

    // The server took the user to the stage: they are brought back.
    party.moved_to(STAGE).await;
    party.peer.ok(asked.request_id, None).await;
    let asked = party.peer.request().await;
    assert_eq!(joined_room(asked.body.as_ref()), Some(LOBBY));
    party.moved_to(LOBBY).await;
    party.peer.ok(asked.request_id, None).await;
    for press in [away, back] {
        assert_eq!(soon(press).await.expect("runs"), Ok(()));
    }
    assert_eq!(party.handle.state().voice.channel_id, Some(LOBBY));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn back_to_the_room_one_is_in_while_the_other_join_waits() {
    let mut party = Party::in_the_lobby().await;
    let away = press(&party.handle, STAGE).await;
    let asked = party.peer.request().await;
    party.peer.status(asked.request_id, put_off()).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    let back = press(&party.handle, LOBBY).await;
    // The user never left: there is nothing to ask the server for.
    for press in [away, back] {
        assert_eq!(soon(press).await.expect("runs"), Ok(()));
    }
    tokio::time::sleep(2 * WAIT).await;
    party.next_is_a_kick().await;
    assert_eq!(party.handle.state().voice.channel_id, Some(LOBBY));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn leave_while_the_first_join_waits_or_is_under_way() {
    let mut party = party().await;
    let join = press(&party.handle, LOBBY).await;
    let asked = party.peer.request().await;
    party.peer.status(asked.request_id, put_off()).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    let leave = press_leave(&party.handle).await;
    // The join never reached the server, and never does.
    for press in [join, leave] {
        assert_eq!(soon(press).await.expect("runs"), Ok(()));
    }
    tokio::time::sleep(2 * WAIT).await;
    party.next_is_a_kick().await;
    assert_eq!(party.handle.state().voice.channel_id, None);

    // One that is under way may still take the user in: they are taken out.
    let join = press(&party.handle, LOBBY).await;
    let asked = party.peer.request().await;
    let leave = press_leave(&party.handle).await;
    party.moved_to(LOBBY).await;
    party.peer.ok(asked.request_id, None).await;
    let asked = party.peer.request().await;
    assert!(matches!(asked.body, Some(Body::LeaveVoice(_))), "{asked:?}");
    party.moved_to(0).await;
    party.peer.ok(asked.request_id, None).await;
    for press in [join, leave] {
        assert_eq!(soon(press).await.expect("runs"), Ok(()));
    }
    assert_eq!(party.handle.state().voice.channel_id, None);
}

/// The window sends every press: which one changes something is known here.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_that_changes_nothing_asks_the_server_for_nothing() {
    let mut party = party().await;
    assert_eq!(soon(party.handle.leave_voice()).await, Ok(()));
    party.next_is_a_kick().await;
    let mut party = Party::in_the_lobby().await;
    assert_eq!(soon(party.handle.join_voice(LOBBY, &[])).await, Ok(()));
    party.next_is_a_kick().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_goes_before_what_waits_in_its_lane() {
    let mut party = Party::in_the_lobby().await;
    let mut before = tokio::task::JoinSet::new();
    for track_id in 1..=3 {
        let handle = party.handle.clone();
        before.spawn(async move { handle.request(v2::UnpublishTrack { track_id }).await });
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    for _ in 0..3 {
        let asked = party.peer.request().await;
        party.peer.status(asked.request_id, put_off()).await;
    }
    let leave = press_leave(&party.handle).await;
    let asked = party.peer.request().await;
    assert!(matches!(asked.body, Some(Body::LeaveVoice(_))), "{asked:?}");
    party.moved_to(0).await;
    party.peer.ok(asked.request_id, None).await;
    assert_eq!(soon(leave).await.expect("runs"), Ok(()));
    for _ in 0..3 {
        let asked = party.peer.request().await;
        assert!(matches!(asked.body, Some(Body::UnpublishTrack(_))));
        party.peer.ok(asked.request_id, None).await;
    }
    assert!(before.join_all().await.iter().all(Result::is_ok));
}

/// On one thread the session sees both presses only after both were made.
#[tokio::test]
async fn a_mute_right_before_a_join_is_not_undone_by_it() {
    let mut party = party().await;
    let handle = party.handle.clone();
    let (muted, joined, ()) = tokio::join!(
        biased;
        handle.set_muted(true),
        handle.join_voice(LOBBY, &[]),
        async {
            let asked = party.peer.request().await;
            assert!(
                matches!(asked.body, Some(Body::JoinVoice(join)) if join.self_muted),
                "the server is told that the user is muted"
            );
            party.moved_to(LOBBY).await;
            party.peer.ok(asked.request_id, None).await;
        }
    );
    assert_eq!((muted, joined), (Ok(()), Ok(())));
    assert!(party.handle.state().voice.muted, "the user's word stands");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mute_finds_room_however_many_requests_wait() {
    let mut party = Party::in_the_lobby().await;
    let mut kicks = tokio::task::JoinSet::new();
    for user_id in 1_000..1_100 {
        let handle = party.handle.clone();
        kicks.spawn(async move { handle.request(v2::KickMember { user_id }).await });
    }
    // The session takes no more of them.
    let refused = soon(kicks.join_next()).await.expect("one").expect("runs");
    assert_eq!(refused, Err(RequestError::Busy));
    let handle = party.handle.clone();
    let mute = tokio::spawn(async move { handle.set_muted(true).await });
    let told = loop {
        let next = party.peer.request().await;
        if let Some(Body::SetVoiceState(flags)) = next.body {
            assert_eq!(flags.self_muted, Some(true));
            break next.request_id;
        }
    };
    party.peer.ok(told, None).await;
    assert_eq!(soon(mute).await.expect("runs"), Ok(()));
    assert!(party.handle.state().voice.muted);
}

/// The room kept for presses about the voice has an end as well.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_room_kept_for_the_voice_has_a_bound() {
    let party = Party::in_the_lobby().await;
    let ask = |requests: &mut tokio::task::JoinSet<Answer>, count: usize| {
        for _ in 0..count {
            let handle = party.handle.clone();
            let flags = v2::SetVoiceState::default();
            requests.spawn(async move { handle.request(flags).await });
        }
    };
    let mut requests = tokio::task::JoinSet::new();
    ask(
        &mut requests,
        MAX_IN_FLIGHT_REQUESTS + VOICE_REQUEST_RESERVE + 5,
    );
    for _ in 0..5 {
        let refused = soon(requests.join_next()).await.expect("one");
        assert_eq!(refused.expect("runs"), Err(RequestError::Busy));
    }
    // The others wait for the server, which does not answer.
    let more = tokio::time::timeout(Duration::from_millis(100), requests.join_next());
    assert!(more.await.is_err(), "no other is refused");
}

/// A typing notice is not made again: who asked for it hears why.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_typing_notice_that_is_dropped_says_so() {
    let mut party = party().await;
    let notice = || {
        party.handle.request(v2::Typing {
            channel_id: GENERAL,
        })
    };
    let class = RateClass::Presence;
    let over_the_rate = Err(RequestError::RateLimited {
        retry_after: WAIT,
        class,
    });
    let (answer, ()) = tokio::join!(notice(), async {
        let asked = party.peer.request().await;
        party.peer.status(asked.request_id, put_off()).await;
    });
    assert_eq!(answer, over_the_rate);
    // The next one is not even sent.
    assert_eq!(soon(notice()).await, over_the_rate);
}

/// Slow mode does not bind a member who may ignore it: what the server
/// refuses is the rate, and the message is made again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn who_ignores_slow_mode_is_not_held_by_it() {
    let mut ready = snapshot("Night Shift");
    for channel in &mut ready.channels {
        channel.slow_mode_seconds = 30;
    }
    ready.channel_permissions.push(ChannelPermissions {
        channel_id: GENERAL,
        permissions: Permissions::BYPASS_SLOW_MODE.bits(),
    });
    let mut party = party_of(ready, Client::new(9)).await;
    let handle = party.handle.clone();
    let opened = tokio::spawn({
        let handle = handle.clone();
        async move { handle.open_chat(GENERAL).await }
    });
    let history = v2::HistoryPage {
        reached_start: true,
        reached_end: true,
        ..v2::HistoryPage::default()
    };
    answer_bulk(&mut party.peer, Payload::FetchHistory(history)).await;
    soon(opened).await.expect("runs").expect("opens");
    soon(handle.send_message(GENERAL, NewMessage::text("one")))
        .await
        .expect("queued");
    let (_, body) = party.put_off_once().await;
    assert!(matches!(body, Body::SendMessage(send) if send.text == "one"));
}
