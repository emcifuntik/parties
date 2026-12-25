//! A window that writes down what it is asked for, and a pointer that takes a
//! member and lets go of them.

use std::sync::{Arc, Mutex};

use lurq::app::events::MouseButton;
use parties_ui::{
    Command, ShellModel,
    commands::AdminCommand,
    fixtures::{self, FixtureCore, Pictures},
    model::{InputMode, MoveRefusal, RoomId, ShellState, UserId, View, VoiceRoom},
};

use crate::common::Harness;

/// A member of the user's room, and their rows in the two panels.
pub const ICE_TROLL: UserId = UserId(2);
pub const ON_THE_LEFT: &str = "room-1-member-2";
pub const ON_THE_RIGHT: &str = "member-2";
pub const ROWS: [&str; 2] = [ON_THE_LEFT, ON_THE_RIGHT];
/// The rows of the user themself, and their id.
pub const OWN_ROWS: [&str; 2] = ["own-room-row", "member-1"];
/// A member who is in no voice room.
pub const NADIA: &str = "member-8";

/// The window with everything it asks for in a list besides.
pub struct Window {
    pub shell: Harness,
    asked: Arc<Mutex<Vec<Command>>>,
}

impl Window {
    pub fn new() -> Self {
        Self::with(fixtures::glass_shell(&Pictures::none()))
    }

    pub fn with(state: ShellState) -> Self {
        let asked: Arc<Mutex<Vec<Command>>> = Arc::default();
        let core = Mutex::new(FixtureCore::new());
        let log = asked.clone();
        let handler = move |model: &ShellModel, command: Command| {
            log.lock().unwrap().push(command.clone());
            let mut state = model.snapshot();
            core.lock().unwrap().handle(&mut state, command);
            model.apply(state);
        };
        let model = ShellModel::with_handler(state, Arc::new(handler));
        Self {
            shell: Harness::on_model(model, false),
            asked,
        }
    }

    /// The window that came to the party from Home, so that there is a way
    /// back, and in the voice mode in which the side button is no shortcut.
    pub fn come_from_home() -> Self {
        let mut state = fixtures::glass_shell(&Pictures::none());
        let party = state.switcher.view;
        state.voice.input_mode = InputMode::VoiceActivity;
        state.switcher.view = View::Home;
        let mut window = Self::with(state);
        window.shows(party);
        window.asked();
        window
    }

    pub fn shows(&mut self, view: View) {
        self.shell.model.dispatch(Command::ShowView(view));
        self.shell.pass();
    }

    /// What was asked for since the last time.
    pub fn asked(&self) -> Vec<Command> {
        std::mem::take(&mut *self.asked.lock().unwrap())
    }

    /// How many elements have the class.
    pub fn classed(&mut self, class: &str) -> usize {
        self.shell.tree.get_elements_by_class_name(class).len()
    }

    /// The middle of an element.
    pub fn middle(&mut self, id: &str) -> (f32, f32) {
        let (x, y, width, height) = self.shell.bounds(id);
        (x + width / 2.0, y + height / 2.0)
    }

    pub fn goes_to(&mut self, (x, y): (f32, f32)) {
        self.shell.tree.mouse_move(x, y);
        self.shell.pass();
    }

    pub fn goes_over(&mut self, id: &str) {
        let at = self.middle(id);
        self.goes_to(at);
    }

    /// The left button goes down on the row and the pointer goes off with
    /// it, a little further than a click has.
    pub fn takes(&mut self, row: &str) {
        let (x, y) = self.middle(row);
        self.shell.tree.mouse_move(x, y);
        self.shell.tree.mouse_down(x, y, MouseButton::Left);
        self.goes_to((x, y + 5.0));
    }

    /// The left button goes up where the pointer is now.
    pub fn lets_go_over(&mut self, id: &str) {
        let (x, y) = self.middle(id);
        self.goes_to((x, y));
        self.shell.tree.mouse_up(x, y, MouseButton::Left);
        self.shell.pass();
    }

    pub fn holds(&mut self) -> bool {
        self.shell.exists("held-member")
    }

    pub fn room_of(&self, user: UserId) -> Option<RoomId> {
        let state = self.shell.model.snapshot();
        let rooms = state.voice_rooms.iter();
        rooms
            .filter(|room| room.members.iter().any(|member| member.user == user))
            .map(|room| room.id)
            .next()
    }

    pub fn card(&self) -> Option<UserId> {
        let card = self.shell.model.snapshot().profile_card;
        card.map(|card| card.user)
    }

    /// The state changes by itself, as when the party says so.
    pub fn changes(&mut self, change: impl FnOnce(&mut ShellState)) {
        let mut state = self.shell.model.snapshot();
        change(&mut state);
        self.shell.model.apply(state);
        self.shell.pass();
    }
}

pub fn moves(user: UserId, room: RoomId) -> [Command; 1] {
    [Command::Admin(AdminCommand::MoveMember { user, room })]
}

/// The fixture where a room refuses IceTroll and the user.
pub fn refusing(room: RoomId, refusal: MoveRefusal) -> ShellState {
    let mut state = fixtures::glass_shell(&Pictures::none());
    for movable in &mut state.moves.movable {
        movable.refused.push((room, refusal));
    }
    state
}

/// The fixture with so many rooms that the list scrolls.
pub fn many_rooms() -> ShellState {
    let mut state = fixtures::glass_shell(&Pictures::none());
    state.voice_rooms.extend((10..50).map(|id| VoiceRoom {
        id: RoomId(id),
        name: format!("Room {id}"),
        topic: String::new(),
        streams: Vec::new(),
        members: Vec::new(),
    }));
    state
}
