//! The harness of the phone: [`PhoneShell`] on the state of the fixtures,
//! in a window of any size with any safe area, and a list of the commands
//! it sent.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use lurq::app::{
    App,
    events::{NavigationCommand, ScrollPhase, TouchPhase},
    theme::TypographyStyle,
    window::{SafeAreaInsets, SystemSettings},
};
use parties_ui::{
    Command, PhoneShell, ShellModel,
    model::{ShellState, View},
    theme::{self, TextRole},
    view_model::Abilities,
};

use super::{Harness, tree_for};

/// The window most of the tests look at.
pub const SIZE: (u32, u32) = (390, 844);
/// What the device covers of it.
pub const SAFE: SafeAreaInsets = SafeAreaInsets {
    top: 47.0,
    right: 0.0,
    bottom: 34.0,
    left: 0.0,
    keyboard: 0.0,
};
/// The same with the keyboard up.
pub const KEYBOARD: SafeAreaInsets = SafeAreaInsets {
    bottom: 336.0,
    keyboard: 302.0,
    ..SAFE
};

pub struct Phone {
    pub window: Harness,
    sent: Arc<Mutex<Vec<Command>>>,
    /// The core of the fixtures, which answers.
    core: ShellModel,
    /// What it did not answer yet, while it is slow.
    waiting: Arc<Mutex<Option<VecDeque<Command>>>>,
    clock: Instant,
}

/// Has `core` do `command` to the state of `model`.
fn answer(core: &ShellModel, model: &ShellModel, command: Command) {
    core.apply(model.snapshot());
    core.dispatch(command.clone());
    let mut state = core.snapshot();
    // The real core brings a connected party to the front with its view; the
    // one of the fixtures only shows the view.
    if let Command::ShowView(View::Party(id)) = command {
        state.switcher.connected = Some(id);
    }
    model.apply(state);
}

impl Phone {
    pub fn new(state: ShellState) -> Self {
        Self::sized(state, SIZE, SAFE)
    }

    pub fn sized(state: ShellState, size: (u32, u32), safe: SafeAreaInsets) -> Self {
        let sent = Arc::new(Mutex::new(Vec::new()));
        // The core of the fixtures answers, behind a list of what it was
        // asked.
        let core = ShellModel::new(state.clone());
        let waiting: Arc<Mutex<Option<VecDeque<Command>>>> = Arc::default();
        let (answers, asked, later) = (core.clone(), Arc::clone(&sent), Arc::clone(&waiting));
        let model = ShellModel::with_handler(
            state,
            Arc::new(move |model: &ShellModel, command: Command| {
                asked.lock().unwrap().push(command.clone());
                if let Some(waiting) = later.lock().unwrap().as_mut() {
                    waiting.push_back(command);
                    return;
                }
                answer(&answers, model, command);
            }),
        );
        model.set_abilities(Abilities::ALL);
        let mut app = App::new();
        theme::install_for_phone(&mut app);
        let mut tree = tree_for(&app, false);
        let clock = Instant::now();
        tree.set_animation_clock(Some(clock));
        tree.set_timer_clock(Some(clock));
        tree.set_press_clock(Some(clock));
        tree.resize(size.0, size.1);
        tree.window().set_safe_area(safe);
        tree.mount_root::<PhoneShell>(&mut app, model.clone());
        let mut phone = Self {
            window: Harness {
                app,
                tree,
                model,
                clock: None,
            },
            sent,
            core,
            waiting,
            clock,
        };
        phone.settle();
        phone.sent();
        phone
    }

    /// From now on the core answers only when it is told to ([`Self::answer`]).
    pub fn slow_core(&mut self) {
        *self.waiting.lock().unwrap() = Some(VecDeque::new());
    }

    /// The slow core answers the first command that waits, and the window is
    /// drawn.
    pub fn answer(&mut self) {
        assert_eq!(self.answer_at_once(1), 1, "one waits");
    }

    /// It answers up to `most` of those that wait before the window is drawn
    /// again. How many it did.
    pub fn answer_at_once(&mut self, most: usize) -> usize {
        let mut waiting = self.waiting.lock().unwrap();
        let commands: Vec<Command> = waiting.as_mut().map_or(Vec::new(), |waiting| {
            let count = waiting.len().min(most);
            waiting.drain(..count).collect()
        });
        drop(waiting);
        let count = commands.len();
        for command in commands {
            answer(&self.core, &self.window.model, command);
        }
        self.window.pass();
        count
    }

    /// The slow core never answers what waits.
    pub fn forget(&mut self) {
        let mut waiting = self.waiting.lock().unwrap();
        waiting.iter_mut().for_each(VecDeque::clear);
    }

    /// Lets what was started come to its end: the timers of the toolkit
    /// fire, and what they change is drawn.
    pub fn settle(&mut self) {
        self.window.pass();
        for _ in 0..3 {
            self.advance(2000);
        }
    }

    /// The time the window is drawn at.
    pub fn now(&self) -> Instant {
        self.clock
    }

    /// Sets the window's time back to that of the wall, which it is far ahead
    /// of once it is built: for a window in which nothing moves.
    pub fn as_late_as_the_wall(&mut self) {
        self.clock = Instant::now();
        self.advance(0);
    }

    /// Draws the window as it is `millis` later.
    pub fn advance(&mut self, millis: u64) {
        self.clock += Duration::from_millis(millis);
        let tree = &mut self.window.tree;
        tree.set_animation_clock(Some(self.clock));
        tree.set_timer_clock(Some(self.clock));
        tree.set_press_clock(Some(self.clock));
        tree.tick_timers_at(self.clock);
        self.window.pass();
    }

    /// Every text a tenth wider, as another language or a longer value
    /// would make it.
    pub fn wider_texts(&mut self) {
        let theme = self.window.app.theme().clone();
        for role in TextRole::ALL {
            let name = TypographyStyle::extra(role.name());
            let mut style = theme.typography_style(name);
            // A letter is about half as wide as the text is high.
            style.letter_spacing += style.font_size * 0.05;
            theme.set_typography_style(name, style);
        }
        self.settle();
    }

    /// The person asks the whole system for less motion, and not only this
    /// application.
    pub fn still_system(&mut self) {
        self.window.app.theme().set_reduced_motion(None);
        let window = self.window.tree.window();
        window.set_system_settings(SystemSettings {
            reduce_motion: true,
            ..SystemSettings::default()
        });
        self.settle();
    }

    /// The commands since the last call.
    pub fn sent(&mut self) -> Vec<Command> {
        std::mem::take(&mut *self.sent.lock().unwrap())
    }

    /// Presses the middle of `id` and waits for what follows.
    pub fn press(&mut self, id: &str) {
        self.window.click(id);
        self.settle();
    }

    /// The core changes the state on its own.
    pub fn change(&mut self, change: impl FnOnce(&mut ShellState)) {
        self.begin(change);
        self.settle();
    }

    /// [`Self::change`], drawn up to its first frame.
    pub fn begin(&mut self, change: impl FnOnce(&mut ShellState)) {
        let mut state = self.window.model.snapshot();
        change(&mut state);
        self.window.model.apply(state);
        self.window.pass();
    }

    pub fn safe_area(&mut self, safe: SafeAreaInsets) {
        self.window.tree.window().set_safe_area(safe);
        self.settle();
    }

    /// The "back" of the system. Whether the application took it.
    pub fn back(&mut self) -> bool {
        let taken = self.window.tree.run_navigation(NavigationCommand::Back);
        self.settle();
        taken
    }

    /// A finger that lands at `from` and goes to `to` in 200 ms.
    pub fn swipe(&mut self, from: (f32, f32), to: (f32, f32)) {
        const STEPS: u32 = 10;
        let mut finger = |clock: Instant, phase, (x, y): (f32, f32)| {
            self.window.tree.set_press_clock(Some(clock));
            self.window.tree.finger(1, phase, x, y, None);
        };
        finger(self.clock, TouchPhase::Start, from);
        for step in 1..=STEPS {
            self.clock += Duration::from_millis(20);
            let part = step as f32 / STEPS as f32;
            let at = (
                from.0 + (to.0 - from.0) * part,
                from.1 + (to.1 - from.1) * part,
            );
            finger(self.clock, TouchPhase::Move, at);
        }
        finger(self.clock, TouchPhase::End, to);
        self.settle();
    }

    /// Scrolls what is at `at` down by `by`, and waits.
    pub fn scroll(&mut self, at: (f32, f32), by: f32) {
        let tree = &mut self.window.tree;
        tree.scroll(at.0, at.1, 0.0, -by, ScrollPhase::Scroll);
        self.settle();
    }

    pub fn exists(&mut self, id: &str) -> bool {
        self.window.exists(id)
    }

    pub fn bounds(&mut self, id: &str) -> (f32, f32, f32, f32) {
        self.window.bounds(id)
    }

    /// Where an element of the open sheet is painted: the toolkit lays a
    /// sheet out at the upper edge and moves it down to its place.
    pub fn in_sheet(&mut self, id: &str) -> (f32, f32, f32, f32) {
        let sheet = self.bounds("sheet");
        let ground = self
            .window
            .tree
            .painted_quads()
            .into_iter()
            .find(|quad| (quad.x, quad.width, quad.height) == (sheet.0, sheet.2, sheet.3))
            .expect("the sheet is painted");
        let (x, y, width, height) = self.bounds(id);
        (x, y + ground.y - sheet.1, width, height)
    }

    /// Whether all of the element is drawn: nothing it is in cuts it off.
    pub fn is_whole(&mut self, id: &str) -> bool {
        let bounds = self.bounds(id);
        let quad = self
            .window
            .tree
            .painted_quads()
            .into_iter()
            .find(|quad| (quad.x, quad.y, quad.width, quad.height) == bounds)
            .unwrap_or_else(|| panic!("{id} is not painted"));
        let (x, y, width, height) = bounds;
        let clip = quad.clip;
        // A row shared by three has no whole pixels.
        let end = (clip.x + clip.width + 0.01, clip.y + clip.height + 0.01);
        !clip.active
            || clip.x <= x + 0.01 && clip.y <= y + 0.01 && end.0 >= x + width && end.1 >= y + height
    }

    /// Taps the middle of an element of the open sheet and waits.
    pub fn tap_in_sheet(&mut self, id: &str) {
        let (x, y, width, height) = self.in_sheet(id);
        self.tap((x + width / 2.0, y + height / 2.0));
    }

    /// A finger that lands and lifts, and what follows.
    pub fn tap(&mut self, at: (f32, f32)) {
        self.touch(at);
        self.settle();
    }

    /// The finger of [`Self::tap`] alone.
    pub fn touch(&mut self, at: (f32, f32)) {
        let tree = &mut self.window.tree;
        tree.finger(1, TouchPhase::Start, at.0, at.1, None);
        tree.finger(1, TouchPhase::End, at.0, at.1, None);
    }

    /// A finger that rests on the middle of `id` and lifts.
    pub fn long_press(&mut self, id: &str) {
        let (x, y, width, height) = self.bounds(id);
        let at = (x + width / 2.0, y + height / 2.0);
        self.window
            .tree
            .finger(1, TouchPhase::Start, at.0, at.1, None);
        for _ in 0..4 {
            self.advance(200);
            self.window.tree.finger_tick(self.clock);
        }
        self.window
            .tree
            .finger(1, TouchPhase::End, at.0, at.1, None);
        self.settle();
    }

    /// Lets everything move all its way: tests see it with less motion.
    pub fn with_motion(&mut self) {
        self.window.app.theme().set_reduced_motion(Some(false));
        self.settle();
    }

    /// The title of the page in front.
    pub fn title(&mut self) -> String {
        self.window.text("phone-title")
    }
}
