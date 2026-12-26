//! What the mouse can do the keyboard can: every screen and dialog of the
//! fixtures is clicked all over, then gone through with Tab and the arrows,
//! and whatever a click asked for a key has to have asked for as well. A
//! control that is drawn, answers a click and cannot be reached fails here.

mod common;

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use common::{
    Harness,
    audit::{Node, is_in, is_inert, name, nodes, takes_a_value},
    screens::{Screen, on_top, screens, state_of},
    tree_for,
};
use lurq::{
    app::{App, events::MouseButton},
    core::NodeId,
};
use parties_ui::{
    Command, ShellModel, ShellState,
    components::{
        pop_out::{PopOut, PopOutProps},
        stream_fullscreen::FULLSCREEN_BAR_LINGER,
    },
    fixtures::{self, MESSAGE_SARA, Pictures},
    model::{HotkeyAction, InputMode, KeyChord, KeyName},
    theme::{self, metrics::TITLE_BAR_HEIGHT},
};

/// Windows as tall as the longest page, so that all of it is in reach of
/// the pointer: as wide as the design, and the narrowest one, which lays
/// some views out another way.
const WINDOWS: [(u32, u32); 2] = [(1440, 1700), (960, 1950)];

/// The keys that go from one control to another.
const MOVES: [&str; 5] = ["Tab", "ArrowDown", "ArrowRight", "ArrowUp", "ArrowLeft"];

/// Where the keyboard was, and the key that led on from there.
type Way = Option<(NodeId, &'static str)>;

/// A window that writes down what it is asked for and does none of it. What
/// it does by itself is what opens and closes a menu.
struct Listener<'a> {
    screen: &'a Screen,
    size: (u32, u32),
    window: Harness,
    asked: Arc<Mutex<Vec<Command>>>,
    /// The way to each element the keyboard was found to go to.
    ways: HashMap<NodeId, Way>,
    /// What was on top as the window opened.
    layer: Option<&'static str>,
}

impl<'a> Listener<'a> {
    fn new(screen: &'a Screen, size: (u32, u32)) -> Self {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        let mut state = state_of(screen);
        // A shortcut that is being recorded takes every key.
        state.hotkeys.capturing = None;
        let model = ShellModel::with_handler(
            state,
            Arc::new(move |_, command| log.lock().unwrap().push(command)),
        );
        let mut window = Harness::on_model(model, false);
        window.tree.resize(size.0, size.1);
        window.pass();
        window.pass();
        let layer = on_top(&nodes(&window.tree));
        let listener = Self {
            screen,
            size,
            window,
            asked,
            ways: HashMap::new(),
            layer,
        };
        listener.asked();
        listener
    }

    /// Whether the last press opened a menu or closed the one on show. The
    /// window is then opened anew.
    fn opened_anew(&mut self) -> bool {
        let changed = on_top(&nodes(&self.window.tree)) != self.layer;
        if changed {
            *self = Self::new(self.screen, self.size);
        }
        changed
    }

    /// What was asked for since the last call.
    fn asked(&self) -> Vec<String> {
        let mut asked = self.asked.lock().unwrap();
        asked
            .drain(..)
            .map(|command| format!("{command:?}"))
            .collect()
    }

    fn focus(&self) -> Option<NodeId> {
        self.window.tree.focused_element().map(|it| it.node_id())
    }

    /// Clicks everything there is, what shows only under the pointer too:
    /// what each click asked for, and the name of what was clicked. While a
    /// layer is open that is the layer, under which only the title bar
    /// takes a press.
    fn clicked(&mut self) -> BTreeMap<String, String> {
        let (right, bottom) = (self.size.0 as f32, self.size.1 as f32);
        let top = self.layer.map_or(0.0, |_| TITLE_BAR_HEIGHT);
        let mut found = BTreeMap::new();
        let mut clicked = HashSet::new();
        loop {
            let seen = nodes(&self.window.tree);
            let next = seen.iter().enumerate().find_map(|(index, node)| {
                let (x, y) = node.middle();
                let inside = x > 0.0 && y > top && x < right && y < bottom;
                // What takes a value from where it is pressed is a stop by
                // itself, which the test asks of it.
                (inside
                    && !node.dropped
                    && !takes_a_value(&seen, index)
                    && !clicked.contains(&(x.to_bits(), y.to_bits()))
                    && self.layer.is_none_or(|layer| is_in(&seen, index, layer)))
                .then(|| ((x, y), name(&seen, index)))
            });
            let Some(((x, y), name)) = next else {
                return found;
            };
            clicked.insert((x.to_bits(), y.to_bits()));
            self.window.press_at((x, y), MouseButton::Left);
            for command in self.asked() {
                found.entry(command).or_insert_with(|| name.clone());
            }
            self.opened_anew();
        }
    }

    /// Whether a press in the middle of the field reaches it, which puts
    /// the keyboard on it.
    fn takes_a_press(&mut self, field: &Node) -> bool {
        self.window.press_at(field.middle(), MouseButton::Left);
        self.focus() == Some(field.node)
    }

    /// Goes wherever Tab and the arrows lead: every element the keyboard
    /// can be on.
    fn stops(&mut self) -> Vec<NodeId> {
        let mut next = 0;
        self.window.key("Tab");
        let mut stops: Vec<NodeId> = self.focus().into_iter().collect();
        self.ways.extend(self.focus().map(|first| (first, None)));
        while let Some(&from) = stops.get(next) {
            next += 1;
            for key in MOVES {
                if self.focus() != Some(from) {
                    self.put(from);
                }
                self.window.key(key);
                if let Some(to) = self.focus()
                    && !self.ways.contains_key(&to)
                {
                    self.ways.insert(to, Some((from, key)));
                    stops.push(to);
                }
            }
        }
        self.asked();
        stops
    }

    /// Puts the keyboard on `node` again: at once where it has an id, else
    /// the way it was found.
    fn put(&mut self, node: NodeId) {
        let tree = &mut self.window.tree;
        let id = nodes(tree)
            .into_iter()
            .find(|element| element.node == node)
            .and_then(|element| element.id);
        if let Some(mut element) = id.and_then(|id| tree.get_element_by_id_mut(&id)) {
            element.focus();
            self.window.pass();
        } else if let Some(Some((from, key))) = self.ways.get(&node).copied() {
            self.put(from);
            self.window.key(key);
        }
    }

    /// What the keys that press ask for on each stop, and Escape.
    fn pressed(&mut self, mut stops: Vec<NodeId>) -> BTreeSet<String> {
        let mut found: BTreeSet<String> = BTreeSet::new();
        for index in 0..stops.len() {
            for key in ["Enter", "ContextMenu"] {
                self.put(stops[index]);
                self.window.key(key);
                found.extend(self.asked());
                if self.opened_anew() {
                    stops = self.stops();
                }
            }
        }
        self.window.key("Escape");
        found.extend(self.asked());
        found
    }
}

/// Runs `check` on every screen in every window, on as many threads as
/// there are, and gives what they found wrong.
fn on_every_screen(check: impl Fn(&Screen, (u32, u32)) -> Vec<String> + Sync) -> Vec<String> {
    let count = screens().len();
    let threads = std::thread::available_parallelism().map_or(4, |count| count.get().min(12));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let wrong = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                let screens = screens();
                loop {
                    let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if at >= count * WINDOWS.len() {
                        return;
                    }
                    let (screen, size) =
                        (&screens[at / WINDOWS.len()], WINDOWS[at % WINDOWS.len()]);
                    let found = check(screen, size);
                    wrong.lock().unwrap().extend(
                        found
                            .into_iter()
                            .map(|line| format!("{} at {}: {line}", screen.name, size.0)),
                    );
                }
            });
        }
    });
    let mut wrong = wrong.into_inner().unwrap();
    wrong.sort();
    wrong
}

#[test]
fn whatever_the_mouse_can_do_the_keyboard_can() {
    let wrong = on_every_screen(|screen, size| {
        let by_mouse = Listener::new(screen, size).clicked();
        let mut keys = Listener::new(screen, size);
        let seen = nodes(&keys.window.tree);
        let layer = keys.layer;
        let stops = keys.stops();

        // What takes a value from where it is pressed, and what is typed
        // into: the keyboard can be on each. One that is dimmed, having
        // nothing to act on, is for neither the keyboard nor the mouse.
        let mut presses = Listener::new(screen, size);
        let within = nodes(&presses.window.tree);
        let fields: Vec<String> = seen
            .iter()
            .enumerate()
            .filter(|(index, node)| {
                matches!(node.tag.as_str(), "Slider" | "TextInput")
                    && !node.dropped
                    && !stops.contains(&node.node)
                    && layer.is_none_or(|layer| is_in(&seen, *index, layer))
                    && !(is_inert(&seen, *index) && !presses.takes_a_press(&within[*index]))
            })
            .map(|(index, node)| format!("{}: {}", name(&seen, index), node.tag))
            .collect();

        // What a click asks for, a key asks for.
        let by_key = keys.pressed(stops);
        by_mouse
            .into_iter()
            .filter(|(command, _)| !by_key.contains(command))
            .map(|(command, name)| format!("{name}: {command}"))
            .chain(fields)
            .collect()
    });
    assert!(
        wrong.is_empty(),
        "{} left out:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Whatever the keyboard can be on has a name: a text in it, or one that is
/// said about it ([`lurq`] keeps what is said only for its tools). A field
/// is not called by what is typed into it. A link in a text holds its words
/// itself, and its tools call it by them.
#[cfg(feature = "mcp")]
#[test]
fn every_control_has_a_name() {
    let wrong = on_every_screen(|screen, size| {
        let mut keys = Listener::new(screen, size);
        let stops = keys.stops();
        let tree = &mut keys.window.tree;
        let seen = nodes(tree);
        let mut nameless = Vec::new();
        for (index, node) in seen.iter().enumerate() {
            if !stops.contains(&node.node) {
                continue;
            }
            let says = match node.tag.as_str() {
                "Slider" | "TextInput" => false,
                "Link" => (node.text.as_deref()).is_some_and(|words| !words.trim().is_empty()),
                _ => common::audit::has_text(&seen, index),
            };
            let called = node.id.as_deref().is_some_and(|id| {
                tree.get_element_by_id_mut(id)
                    .and_then(|element| element.description("a11y_name"))
                    .is_some_and(|name| !name.trim().is_empty())
            });
            if !(says || called) {
                nameless.push(format!("{} ({})", name(&seen, index), node.tag));
            }
        }
        nameless
    });
    assert!(
        wrong.is_empty(),
        "{} without a name:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Puts the keyboard on the element with `id`, as Tab would.
fn put(shell: &mut Harness, id: &str) {
    shell
        .tree
        .get_element_by_id_mut(id)
        .unwrap_or_else(|| panic!("no element with id {id}"))
        .focus();
    shell.pass();
    assert_eq!(shell.focused().as_deref(), Some(id));
}

fn is_focused(shell: &Harness, id: &str) -> bool {
    shell.focused().as_deref() == Some(id)
}

/// Whether the keyboard is on something in the element with `id`.
fn focus_is_in(shell: &Harness, id: &str) -> bool {
    let focused = shell.tree.focused_element().map(|it| it.node_id());
    let nodes = nodes(&shell.tree);
    nodes
        .iter()
        .position(|node| Some(node.node) == focused)
        .is_some_and(|index| is_in(&nodes, index, id))
}

#[test]
fn the_ring_shows_for_the_keyboard_and_never_after_a_click() {
    let mut shell = Harness::room();
    shell.click("mic-button");
    assert_eq!(shell.focused(), None, "a click gives no focus");
    assert!(!shell.ringed());
    // A key that is no way to go on lights nothing up either, and presses
    // nothing.
    let muted = shell.model.snapshot().me.muted;
    shell.key(" ");
    assert_eq!(shell.model.snapshot().me.muted, muted);
    assert!(!shell.ringed());

    put(&mut shell, "mic-button");
    shell.key("ArrowRight");
    assert!(shell.ringed());
    shell.keys("Tab", true);
    assert!(shell.ringed());
    shell.click("mic-button");
    assert!(!shell.ringed(), "the mouse puts the ring away");
    assert_eq!(shell.focused(), None);
}

#[test]
fn one_stop_of_tab_a_list_and_the_arrows_inside_it() {
    let mut shell = Harness::new();
    put(&mut shell, "channel-1");
    shell.key("ArrowDown");
    assert!(is_focused(&shell, "channel-2"));
    shell.key("End");
    let last = shell.focused();
    shell.key("ArrowDown");
    assert_eq!(shell.focused(), last, "a list has an end");
    shell.key("Home");
    assert!(focus_is_in(&shell, "channel-list"));
    shell.key("Tab");
    assert!(
        !shell.focused().is_some_and(|id| id.starts_with("channel-")),
        "Tab leaves the list"
    );
}

#[test]
fn a_menu_opened_by_a_key_takes_the_focus_and_gives_it_back() {
    let on = format!("message-{}", MESSAGE_SARA.0);
    for (key, shift) in [("ContextMenu", false), ("F10", true)] {
        let mut shell = Harness::new();
        put(&mut shell, &on);
        shell.keys(key, shift);
        assert!(focus_is_in(&shell, "message-menu"), "{key}");
        // Tab does not leave it, and the arrows go round.
        for _ in 0..12 {
            shell.key("ArrowDown");
            assert!(focus_is_in(&shell, "message-menu"));
        }
        shell.key("Tab");
        assert!(focus_is_in(&shell, "message-menu"));
        shell.key("Escape");
        assert!(!shell.exists("message-menu"));
        assert!(
            is_focused(&shell, &on),
            "the focus is back: {:?}",
            shell.focused()
        );
        assert!(shell.ringed());
    }
}

#[test]
fn a_question_about_what_cannot_be_undone_starts_on_the_way_out() {
    let mut shell = Harness::new();
    let on = format!("message-{}", MESSAGE_SARA.0);
    put(&mut shell, &on);
    shell.key("ContextMenu");
    put(&mut shell, "message-menu-delete");
    shell.key("Enter");
    shell.pass();
    assert!(is_focused(&shell, "prompt-cancel"), "{:?}", shell.focused());
    // Tab stays in the dialog.
    for _ in 0..6 {
        shell.key("Tab");
        assert!(focus_is_in(&shell, "dialog-layer"));
    }
    for _ in 0..6 {
        shell.keys("Tab", true);
        assert!(focus_is_in(&shell, "dialog-layer"));
    }
    shell.key("Escape");
    shell.pass();
    assert!(!shell.exists("dialog-layer"));
    assert!(is_focused(&shell, &on), "{:?}", shell.focused());

    // Opened with the mouse it shows no ring, and the first Tab brings the
    // same button.
    shell.click("composer-input");
    shell
        .model
        .dispatch(Command::AskDeleteMessage(MESSAGE_SARA));
    shell.pass();
    shell.pass();
    assert_eq!(shell.focused(), None);
    shell.key("Tab");
    assert!(is_focused(&shell, "prompt-cancel"), "{:?}", shell.focused());
}

/// A window in a room whose microphone Space holds open.
fn talking_with_space(input_mode: InputMode) -> Listening {
    let mut state = fixtures::glass_room(&Pictures::none());
    state.hotkeys.capturing = None;
    state.hotkeys.set(
        HotkeyAction::PushToTalk,
        Some(KeyChord::new([KeyName::Space])),
    );
    state.voice.input_mode = input_mode;
    listening(state)
}

type Listening = (Harness, Arc<Mutex<Vec<Command>>>);

fn listening(state: ShellState) -> Listening {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = asked.clone();
    let model = ShellModel::with_handler(
        state,
        Arc::new(move |_, command| log.lock().unwrap().push(command)),
    );
    (Harness::on_model(model, false), asked)
}

#[test]
fn a_button_does_not_hear_the_key_that_holds_the_microphone_open() {
    let (mut shell, asked) = talking_with_space(InputMode::PushToTalk);
    put(&mut shell, "mic-button");
    for _ in 0..3 {
        // Held, the key repeats.
        shell.key(" ");
    }
    assert_eq!(*asked.lock().unwrap(), []);
    // Enter still presses.
    shell.key("Enter");
    assert_eq!(asked.lock().unwrap().len(), 1);

    // Where Space does nothing for the microphone it presses as well.
    let (mut shell, asked) = talking_with_space(InputMode::VoiceActivity);
    put(&mut shell, "mic-button");
    shell.key(" ");
    assert_eq!(asked.lock().unwrap().len(), 1);
}

#[test]
fn a_text_field_keeps_every_key_it_types() {
    let mut state = fixtures::glass_shell(&Pictures::none());
    state.hotkeys.capturing = None;
    state.hotkeys.set(
        HotkeyAction::PushToTalk,
        Some(KeyChord::new([KeyName::Space])),
    );
    state.voice.input_mode = InputMode::PushToTalk;
    let mut shell = Harness::with(state);
    shell.click("composer-input");
    let before = shell.model.snapshot().draft;
    for key in ["a", " ", "b"] {
        shell.key(key);
    }
    assert_eq!(shell.model.snapshot().draft, format!("{before}a b"));
}

#[test]
fn what_is_dragged_goes_by_the_arrows_too() {
    // The camera over a stream, from corner to corner.
    let mut shell = Harness::with(fixtures::glass_stream_camera(&Pictures::none()));
    put(&mut shell, "stream-camera");
    let before = shell.bounds("stream-camera");
    shell.key("ArrowLeft");
    shell.key("ArrowUp");
    let after = shell.bounds("stream-camera");
    assert!(
        after.0 < before.0 && after.1 < before.1,
        "{before:?} {after:?}"
    );
    assert!(is_focused(&shell, "stream-camera"));

    // The part of a picture that is kept.
    let mut state = fixtures::glass_crop(&Pictures::none());
    state.hotkeys.capturing = None;
    let mut shell = Harness::with(state);
    put(&mut shell, "crop-zoom");
    for _ in 0..5 {
        shell.key("ArrowRight");
    }
    put(&mut shell, "crop-frame");
    let before = shell.model.snapshot().crop.expect("the crop").center;
    shell.key("ArrowRight");
    shell.key("ArrowDown");
    let after = shell.model.snapshot().crop.expect("the crop").center;
    assert!(after != before, "{before:?} {after:?}");
}

#[test]
fn the_controls_of_a_stream_on_the_whole_screen_come_with_tab() {
    let mut shell = Harness::stream();
    shell.click("stream-fullscreen");
    shell
        .tree
        .tick_timers_at(Instant::now() + FULLSCREEN_BAR_LINGER + Duration::from_millis(50));
    shell.pass();
    assert!(!shell.exists("stream-bar"), "the bar is gone");
    shell.key("Tab");
    shell.pass();
    assert!(focus_is_in(&shell, "stream-bar"), "{:?}", shell.focused());
    assert!(shell.ringed());
    // It stays while the keyboard is on it.
    shell
        .tree
        .tick_timers_at(Instant::now() + 2 * FULLSCREEN_BAR_LINGER);
    shell.pass();
    assert!(shell.exists("stream-bar"));
}

#[test]
fn the_controls_of_a_popped_out_stream_come_with_tab() {
    let mut app = App::new();
    theme::install(&mut app);
    let mut tree = tree_for(&app, false);
    let model = ShellModel::new(fixtures::glass_pop_out(&Pictures::none()));
    tree.resize(480, 270);
    tree.mount_root::<PopOut>(&mut app, PopOutProps::plain(model));
    tree.pass_headless(&mut app);
    let mut press = |key: &str| {
        tree.key_down(key.to_owned(), key.to_owned(), false, false, false);
        tree.pass_headless(&mut app);
        tree.pass_headless(&mut app);
        tree.focused_element()
            .and_then(|element| element.id().map(str::to_owned))
    };
    assert_eq!(press("Tab").as_deref(), Some("pop-out-return"));
    assert_eq!(press("Tab").as_deref(), Some("pop-out-close"));
}
