//! A message that is on its way when the user goes to another channel,
//! against the scripted server.

#![cfg(feature = "live")]

mod live_support;

use live_support::{GENERAL, Live, ME, POLL, Peer, TestServer, channel, snapshot, soon};
use parties_proto::v2::client_frame::Body;
use parties_proto::v2::{self, ChannelKind, StatusCode, response};
use parties_ui::Command;
use parties_ui::model::{ChannelId, ChatItem, ShellState};

const KITCHEN: u64 = 52;

/// The text of the next message the client sends, and its request.
async fn sent(peer: &mut Peer) -> (u32, v2::SendMessage) {
    peer.expect(|body| match body {
        Body::SendMessage(send) => Some(send),
        _ => None,
    })
    .await
}

fn texts(state: &ShellState) -> Vec<String> {
    let rows = state.chat.items.iter().filter_map(|item| match item {
        ChatItem::Message(message) => Some(message.text.clone()),
        _ => None,
    });
    rows.collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_that_waits_for_the_budget_goes_after_its_channel_was_left() {
    let mut ready = snapshot("Night Shift");
    let kitchen = channel(KITCHEN, ChannelKind::Text, "kitchen");
    ready.channels.push(kitchen);
    let mut server = TestServer::start(1, ready);
    let live = Live::start().await;
    live.join(&server).await;
    let mut peer = server.peer().await;
    peer.any_bulk().await.history(Vec::new(), true).await;
    live.until("the open chat", |state| {
        state.chat.channel == ChannelId(GENERAL)
    })
    .await;

    // The chat takes nothing until its first page is there; the draft stays
    // until then.
    live.model.draft_signal().set("on my way".to_owned());
    soon(async {
        loop {
            live.dispatch(Command::SendDraft);
            if live.state().draft.is_empty() {
                break;
            }
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    let (request, _) = sent(&mut peer).await;
    let empty = v2::Status {
        code: StatusCode::RateLimited as i32,
        retry_after_ms: 1_000,
        ..v2::Status::default()
    };
    peer.status(request, empty).await;

    // The window closes the chat it leaves before it opens the other one.
    live.dispatch(Command::SelectChannel(ChannelId(KITCHEN)));
    peer.any_bulk().await.history(Vec::new(), true).await;

    let (request, send) = sent(&mut peer).await;
    assert_eq!(
        (send.channel_id, send.text.as_str()),
        (GENERAL, "on my way")
    );
    let message = v2::Message {
        id: 500,
        channel_id: GENERAL,
        author_id: ME,
        text: send.text,
        ..v2::Message::default()
    };
    let result = v2::MessageResult {
        message: Some(message.clone()),
        ..v2::MessageResult::default()
    };
    peer.ok(request, Some(response::Payload::SendMessage(result)))
        .await;

    // The chat went with its last message: it is fetched anew.
    live.dispatch(Command::SelectChannel(ChannelId(GENERAL)));
    peer.any_bulk().await.history(vec![message], true).await;
    let state = live
        .until("the message", |state| !texts(state).is_empty())
        .await;
    assert_eq!(texts(&state), ["on my way"]);
    assert!(state.toasts.is_empty());

    live.core.stop().await;
    server.shutdown().await;
}
