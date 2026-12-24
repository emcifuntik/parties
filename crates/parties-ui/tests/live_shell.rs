//! The live core behind the headless element tree: a real control is
//! clicked, the request arrives at the scripted server, and the text of an
//! element follows what the server says.
//!
//! The tree is built and laid out without a window, as in `tests/common`;
//! here it is built on the view model of a live core.

#![cfg(feature = "live")]

mod live_support;

use live_support::room::RoomServer;
use live_support::{GENERAL, LOBBY, Live, ME, Setup, TestServer, channel, snapshot};
use lurq::app::{App, Tree, events::MouseButton};
use parties_audio::device::virtual_device::VirtualBackend;
use parties_audio::device::{DeviceId, DeviceInfo, DeviceList, Direction};
use parties_proto::codes::CloseCode;
use parties_proto::v2::client_frame::Body;
use parties_proto::v2::{self, ChannelKind, StatusCode, event};
use parties_ui::model::{ListField, RoomId, SettingsPage, ShareKind, StreamSource, View};
use parties_ui::{Command, Shell, ShellModel, theme};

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
        // As the window gives it to the views; and as still as a window
        // can be, so that what a pass lays out is where it stays.
        theme::motion::install(&mut tree);
        app.theme().set_reduced_motion(Some(true));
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

    fn has_class(&mut self, id: &str, class: &str) -> bool {
        self.tree
            .get_element_by_id(id)
            .unwrap_or_else(|| panic!("no element with id {id}"))
            .has_class(class)
    }

    /// What the element with `id` is made of: its kind, and how many
    /// parts it has.
    fn made_of(&mut self, id: &str) -> (String, usize) {
        let element = self
            .tree
            .get_element_by_id(id)
            .unwrap_or_else(|| panic!("no element with id {id}"));
        (element.tag_name().to_owned(), element.children().len())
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
    assert!(window.exists("home-join"));
    assert!(!window.exists("home-add-by-address"));
    assert!(!window.exists("join-continue"));
    window.click("home-join");
    assert!(window.exists("join-continue"));
    // The one field of the dialog is a text input over this signal.
    live.model
        .join_code_dialog_signal()
        .set(server.link(None).to_code().to_string());
    // The dialog grows by the lines that say what the code holds, and its
    // button moves down with it: a press aimed at where the button was
    // would miss it, as nobody presses what they have not seen.
    live.until("what the code holds", |state| {
        state
            .join
            .as_ref()
            .is_some_and(|dialog| dialog.holds.is_party())
    })
    .await;
    window.pass();
    window.click("join-continue");

    // The session signs in; the driver applies the party's state from its
    // own thread, and the tree draws it on its next pass.
    live.until("the party", |state| {
        matches!(state.switcher.view, View::Party(_)) && !state.party.name.is_empty()
    })
    .await;
    let mut peer = server.peer().await;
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

/// The notice of a microphone that does not open.
const NO_INPUT: &str = "The microphone cannot be used.";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_client_without_a_microphone_says_so_on_the_voice_page() {
    // Speakers and no microphone, as `--audio speakers` gives the client
    // and as a machine without a microphone is: the list of input devices
    // is empty, and none opens.
    let devices = VirtualBackend::null();
    devices.set_devices(
        Direction::Capture,
        DeviceList {
            devices: Vec::new(),
            default: None,
        },
    );
    let server = RoomServer::start(1, "Night Shift");
    let live = Live::with(Setup {
        audio: Some(devices.clone()),
        ..Setup::default()
    })
    .await;
    live.join_link(&server.link()).await;

    // It joins a room like any other, and says once that the microphone
    // cannot be used.
    live.dispatch(Command::JoinRoom(RoomId(LOBBY)));
    let state = live
        .until("the room and the notice", |state| {
            state.me.room.is_some() && !state.toasts.is_empty()
        })
        .await;
    let said: Vec<_> = state.toasts.iter().map(|toast| &*toast.text).collect();
    assert_eq!(said, [NO_INPUT]);
    assert_eq!(devices.opened(Direction::Capture), 0);

    // The Voice and audio page names no device that is not there.
    live.dispatch(Command::ShowView(View::Settings));
    let state = live
        .until("that there is no microphone", |state| {
            state.voice.no_microphone
        })
        .await;
    assert_eq!(state.settings_page, SettingsPage::VoiceAndAudio);
    assert_eq!(state.voice.input_device, "No microphone");
    assert_eq!(state.voice.output_device, "System default");
    assert_eq!(state.voice.input_level, 0.0);
    // The page coming into view did not say it a second time.
    live.settled().await;
    let again = live
        .state()
        .toasts
        .iter()
        .filter(|toast| toast.text == NO_INPUT)
        .count();
    assert!(again <= 1, "{again} notices of the microphone");

    let mut window = Window::on(&live.model);
    assert_eq!(window.text("voice-input-device-value"), "No microphone");
    assert!(window.has_class("voice-input-device", "no-device"));
    // Neither a press on the field nor the command opens a list: there is
    // nothing to choose from.
    window.click("voice-input-device");
    assert_eq!(live.state().open_list, None);
    live.dispatch(Command::OpenList(ListField::InputDevice));
    assert_eq!(live.state().open_list, None);
    // What needs a microphone is shown as not available.
    for part in ["voice-test-microphone", "voice-level", "voice-gate"] {
        assert!(window.has_class(part, "inert"), "{part}");
    }
    let sensitivity = live.state().voice.sensitivity_db;
    window.click("voice-sensitivity");
    assert_eq!(live.state().voice.sensitivity_db, sensitivity);

    // The speakers are there: their field is a list, and it opens.
    assert!(!window.has_class("voice-output-device", "no-device"));
    assert!(!window.has_class("voice-test-output", "inert"));
    window.click("voice-output-device");
    let list = live.state().open_list.expect("the list of the speakers");
    assert_eq!(list.field, ListField::OutputDevice);
    live.dispatch(Command::CloseMenus);

    // A microphone is plugged in while the page is on show: the engine
    // finds it, and the page is the page of a client with a microphone.
    devices.set_devices(
        Direction::Capture,
        DeviceList {
            devices: vec![DeviceInfo::new("mic-desk", "Desk microphone")],
            default: Some(DeviceId::new("mic-desk")),
        },
    );
    let state = live
        .until("the microphone", |state| !state.voice.no_microphone)
        .await;
    assert_eq!(state.voice.input_device, "System default");
    window.pass();
    assert!(!window.exists("voice-input-device-value"));
    assert!(!window.has_class("voice-input-device", "no-device"));
    for part in ["voice-test-microphone", "voice-level", "voice-gate"] {
        assert!(!window.has_class(part, "inert"), "{part}");
    }
    window.click("voice-input-device");
    let list = live.state().open_list.expect("the list of the microphones");
    assert_eq!(list.field, ListField::InputDevice);

    live.core.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_live_share_dialog_says_whose_sound_goes_out_as_a_line_of_text() {
    let server = RoomServer::start(2, "Night Shift");
    let live = Live::start().await;
    live.join_link(&server.link()).await;
    live.dispatch(Command::JoinRoom(RoomId(LOBBY)));
    live.until("the room", |state| state.me.room.is_some())
        .await;

    // "Share your screen", on the screens of the engine's test patterns.
    live.dispatch(Command::ChooseShare(StreamSource::Screen));
    let state = live
        .until("what can be shared", |state| {
            state
                .share
                .as_ref()
                .is_some_and(|dialog| dialog.chosen().is_some())
        })
        .await;
    let dialog = state.share.expect("the share dialog");
    assert_eq!(dialog.tab, ShareKind::Screen);
    assert!(dialog.share_audio && dialog.audio_scope_fixed);

    // The engine has one scope for a screen: the dialog says which, in a
    // line of text beside the switch. No frame, no caret, and a press
    // opens nothing.
    let mut window = Window::on(&live.model);
    assert_eq!(
        window.text("share-audio-scope"),
        "Everything on this computer"
    );
    assert_eq!(window.made_of("share-audio-scope"), ("Text".to_owned(), 0));
    assert!(window.has_class("share-audio-scope", "fixed"));
    assert!(!window.has_class("share-audio-scope", "inert"));
    window.click("share-audio-scope");
    assert_eq!(live.state().open_list, None);
    // The fields beside it are lists as before.
    assert_eq!(window.made_of("share-codec").0, "Button");
    window.click("share-codec");
    assert_eq!(
        live.state().open_list.map(|list| list.field),
        Some(ListField::PickerCodec)
    );
    live.dispatch(Command::CloseMenus);

    // A window carries the sound of its application.
    live.dispatch(Command::SetShareKind(ShareKind::Window));
    window.pass();
    assert_eq!(window.text("share-audio-scope"), "This window only");
    assert_eq!(window.made_of("share-audio-scope").0, "Text");

    // Without the sound the line is dimmed.
    window.click("share-audio");
    assert!(live.state().share.is_some_and(|dialog| !dialog.share_audio));
    assert!(window.has_class("share-audio-scope", "inert"));
    assert_eq!(window.text("share-audio-scope"), "This window only");

    live.core.stop().await;
}

/// "Leave" works before the first room has let the user in: the join waits,
/// for the server the user is in no room, and there is still one to give up.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn leave_gives_up_the_first_join_while_it_waits() {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let live = Live::start().await;
    live.join(&server).await;
    let mut peer = server.peer().await;
    let mut window = Window::on(&live.model);
    window.pass();
    // Nothing to leave yet.
    window.click("leave-button");

    live.dispatch(Command::JoinRoom(RoomId(LOBBY)));
    let asked = peer.request().await;
    assert!(matches!(asked.body, Some(Body::JoinVoice(_))), "{asked:?}");
    let put_off = v2::Status {
        code: StatusCode::RateLimited as i32,
        retry_after_ms: 400,
        ..v2::Status::default()
    };
    peer.status(asked.request_id, put_off).await;
    let state = live
        .until("the way into the room", |state| state.me.can_leave())
        .await;
    assert_eq!(state.me.room, None);
    window.pass();
    window.click("leave-button");
    let state = live
        .until("nothing to leave", |state| !state.me.can_leave())
        .await;
    assert!(state.toasts.is_empty(), "{:?}", state.toasts);
    // Neither the join nor a leave comes when the wait is over.
    let next = tokio::time::timeout(core::time::Duration::from_millis(700), peer.request()).await;
    assert!(next.is_err(), "{next:?}");
}
