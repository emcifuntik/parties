//! The live core behind the headless element tree: a real control is
//! clicked, the request arrives at the scripted server, and the text of an
//! element follows what the server says.
//!
//! The tree is built and laid out without a window, as in `tests/common`;
//! here it is built on the view model of a live core.

#![cfg(feature = "live")]

mod live_support;

use live_support::{GENERAL, LOBBY, Live, ME, TestServer, channel, snapshot};
use lurq::app::{App, Tree, events::MouseButton};
use parties_proto::codes::CloseCode;
use parties_proto::v2::client_frame::Body;
use parties_proto::v2::{self, ChannelKind, StatusCode, event};
use parties_ui::model::View;
use parties_ui::{Shell, ShellModel, theme};

const WIDTH: u32 = 1440;
const HEIGHT: u32 = 900;

/// The element tree of the window, without a window.
struct Window {
    app: App,
    tree: Tree,
}

impl Window {
    fn on(model: &ShellModel) -> Self {
        let mut app = App::new();
        theme::install(&mut app);
        let mut tree = Tree::new();
        tree.resize(WIDTH, HEIGHT);
        tree.mount_root::<Shell>(&mut app, model.clone());
        let mut window = Self { app, tree };
        window.pass();
        window
    }

    fn pass(&mut self) {
        self.tree.pass_headless(&mut self.app);
    }

    fn exists(&mut self, id: &str) -> bool {
        self.tree.get_element_by_id(id).is_some()
    }

    fn text(&mut self, id: &str) -> String {
        self.tree
            .get_element_by_id(id)
            .unwrap_or_else(|| panic!("no element with id {id}"))
            .text_content()
            .unwrap_or_default()
            .to_owned()
    }

    /// A left click in the middle of the element, through hit testing.
    fn click(&mut self, id: &str) {
        let bounds = self
            .tree
            .get_element_by_id_mut(id)
            .unwrap_or_else(|| panic!("no element with id {id}"))
            .bounds()
            .unwrap_or_else(|| panic!("element {id} is not laid out"));
        let (x, y) = (
            bounds.x + bounds.width / 2.0,
            bounds.y + bounds.height / 2.0,
        );
        self.tree.mouse_move(x, y);
        self.tree.mouse_down(x, y, MouseButton::Left);
        self.tree.mouse_up(x, y, MouseButton::Left);
        self.pass();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_click_reaches_the_server_and_its_answer_reaches_the_elements() {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let live = Live::start().await;
    let mut window = Window::on(&live.model);

    // Home, with no party yet. The join dialog opens from its button.
    assert!(window.exists("home-add-by-address"));
    assert!(!window.exists("join-continue"));
    window.click("home-add-by-address");
    assert!(window.exists("join-continue"));
    // The address field is a text input over this signal.
    live.model
        .join_address_signal()
        .set(server.link(None).to_uri().as_str().to_owned());
    window.pass();
    window.click("join-continue");

    // The session signs in; the driver applies the party's state from its
    // own thread, and the tree draws it on its next pass.
    let mut peer = server.peer().await;
    live.until("the party", |state| {
        matches!(state.switcher.view, View::Party(_)) && !state.party.name.is_empty()
    })
    .await;
    window.pass();
    assert!(!window.exists("join-continue"), "the dialog is closed");
    assert_eq!(window.text("chat-title"), "general");
    let room = format!("room-{LOBBY}");
    assert!(window.exists(&room));
    assert!(window.exists(&format!("channel-{GENERAL}")));

    // A click on the room is a request to join it.
    window.click(&room);
    let (id, join) = peer
        .expect(|body| match body {
            Body::JoinVoice(join) => Some(join),
            _ => None,
        })
        .await;
    assert_eq!(join.channel_id, LOBBY);
    peer.event(event::Body::VoiceStateUpdated(v2::VoiceStateUpdated {
        state: Some(v2::VoiceState {
            session_id: peer.session_id,
            user_id: ME,
            channel_id: LOBBY,
            ..v2::VoiceState::default()
        }),
    }))
    .await;
    peer.ok(id, None).await;
    live.until("the user in the room", |state| state.me.room.is_some())
        .await;
    window.pass();
    assert!(
        window.exists("leave-button"),
        "the voice block shows the room"
    );
    // The room took the place of the chat in the middle; its button
    // brings the chat back.
    assert!(!window.exists("chat-title"));
    window.click("room-chat");
    assert_eq!(window.text("chat-title"), "general");

    // The microphone button is a request too.
    window.click("mic-button");
    let (id, flags) = peer
        .expect(|body| match body {
            Body::SetVoiceState(flags) => Some(flags),
            _ => None,
        })
        .await;
    assert_eq!(flags.self_muted, Some(true));
    peer.ok(id, None).await;
    live.until("the user muted", |state| state.me.muted).await;

    // An event of the server changes the text of an element.
    peer.event(event::Body::ChannelUpdated(v2::ChannelUpdated {
        channels: vec![channel(GENERAL, ChannelKind::Text, "lounge")],
    }))
    .await;
    live.until("the new name", |state| state.chat.name == "lounge")
        .await;
    window.pass();
    assert_eq!(window.text("chat-title"), "lounge");

    // Leaving the room is refused: the notice is an element with the
    // sentence.
    window.click("leave-button");
    let (id, _) = peer
        .expect(|body| match body {
            Body::LeaveVoice(leave) => Some(leave),
            _ => None,
        })
        .await;
    peer.refuse(id, StatusCode::Internal).await;
    let state = live
        .until("the notice", |state| !state.toasts.is_empty())
        .await;
    window.pass();
    assert_eq!(
        window.text(&format!("toast-{}-text", state.toasts[0].id)),
        "Could not leave the room. The party had a problem. Nothing was changed."
    );

    // The connection is lost: the banner is drawn.
    server.script(|script| script.refusal = Some(parties_transport::Refusal::ServerFull));
    peer.close(CloseCode::ServerShutdown);
    live.until("the banner", |state| state.reconnecting.is_some())
        .await;
    window.pass();
    assert!(
        window
            .text("reconnecting-title")
            .starts_with("Reconnecting to Night Shift")
    );
}
