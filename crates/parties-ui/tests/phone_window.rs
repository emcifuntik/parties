//! The main window in the form of a phone, as `window::run_with` opens it:
//! what is mounted, and who hears of a way back. No window opens.

#![cfg(feature = "window")]

mod common;

use std::{
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

use common::phone::{KEYBOARD, SAFE, SIZE};
use lurq::app::{App, Tree, events::TouchPhase, theme::TypographyStyle, window::SafeAreaInsets};
use parties_ui::{
    ShellModel,
    fixtures::{self, Pictures},
    model::ShellState,
    theme::{TextRole, TypeScale},
    window::{self, Form, StartOptions},
};

/// The main window, complete and not opened.
struct Window {
    app: App,
    tree: Tree,
    model: ShellModel,
    /// How often the host was told that the user went back.
    told: Arc<AtomicU32>,
    clock: Instant,
}

impl Window {
    fn new(form: Form, state: ShellState) -> Self {
        let told = Arc::new(AtomicU32::new(0));
        let hears = Arc::clone(&told);
        let options = StartOptions {
            form,
            on_back: Some(Arc::new(move || {
                hears.fetch_add(1, Ordering::Relaxed);
            })),
            ..StartOptions::default()
        };
        Self::with(state, &options, told)
    }

    fn with(state: ShellState, options: &StartOptions, told: Arc<AtomicU32>) -> Self {
        let model = ShellModel::new(state);
        let (app, tree, _host) = window::mounted(&model, options);
        app.theme().set_reduced_motion(Some(true));
        let mut window = Self {
            app,
            tree,
            model,
            told,
            clock: Instant::now(),
        };
        window.safe_area(SAFE);
        window
    }

    fn phone(state: ShellState) -> Self {
        Self::new(Form::Phone, state)
    }

    /// Draws the window, and again when what was started has ended.
    fn settle(&mut self) {
        self.tree.pass_headless(&mut self.app);
        for _ in 0..2 {
            self.clock += Duration::from_secs(2);
            self.tree.set_animation_clock(Some(self.clock));
            self.tree.set_timer_clock(Some(self.clock));
            self.tree.tick_timers_at(self.clock);
            self.tree.pass_headless(&mut self.app);
        }
    }

    fn safe_area(&mut self, safe: SafeAreaInsets) {
        self.tree.window().set_safe_area(safe);
        self.settle();
    }

    fn exists(&mut self, id: &str) -> bool {
        self.tree.get_element_by_id(id).is_some()
    }

    /// The key a phone's system goes back with, down and up, under the name
    /// the window gets it by.
    fn back(&mut self) {
        let (key, code) = ("BrowserBack".to_owned(), String::new());
        self.tree
            .key_down(key.clone(), code.clone(), false, false, false);
        self.tree.key_up(key, code, false, false, false);
        self.settle();
    }

    fn told(&self) -> u32 {
        self.told.load(Ordering::Relaxed)
    }

    fn font_size(&self, role: TextRole) -> f32 {
        let style = TypographyStyle::extra(role.name());
        self.app.theme().typography_style(style).font_size
    }
}

fn parties() -> ShellState {
    fixtures::glass_home(&Pictures::none())
}

/// The page of a party, over the one of all parties.
fn party() -> ShellState {
    fixtures::glass_shell(&Pictures::none())
}

#[test]
fn the_window_has_the_application_of_the_form_that_was_asked_for() {
    let mut phone = Window::phone(party());
    assert!(phone.exists("phone-shell") && !phone.exists("left-panel"));
    let shell = phone.tree.get_element_by_id_mut("phone-shell");
    let bounds = shell.and_then(|shell| shell.bounds()).expect("laid out");
    let size = (SIZE.0 as f32, SIZE.1 as f32);
    assert_eq!((bounds.width, bounds.height), size);
    let label = TextRole::Label;
    let sizes = [TypeScale::Phone, TypeScale::Desktop].map(|scale| label.style_in(scale).font_size);
    assert_ne!(sizes[0], sizes[1]);
    assert_eq!(phone.font_size(label), sizes[0]);

    let mut desktop = Window::with(party(), &StartOptions::default(), Arc::default());
    assert!(desktop.exists("left-panel") && !desktop.exists("phone-shell"));
    assert_eq!(desktop.font_size(label), sizes[1]);
}

#[test]
fn only_a_desktop_opens_a_window_for_a_stream() {
    // The root notes where that window opens as it asks for it.
    let place = |form| {
        let window = Window::new(form, fixtures::glass_pop_out(&Pictures::none()));
        assert!(window.model.stream_popped_out());
        window.model.pop_out_place()
    };
    assert!(place(Form::Desktop).is_some());
    assert_eq!(place(Form::Phone), None);
}

#[test]
fn back_reaches_the_host_from_the_first_page_alone() {
    let mut phone = Window::phone(party());
    assert!(phone.exists("phone-party"));
    phone.back();
    assert!(phone.exists("phone-parties") && !phone.exists("phone-party"));
    assert_eq!(phone.told(), 0, "there was a page to go back to");
    phone.back();
    assert_eq!(phone.told(), 1);
    assert!(phone.exists("phone-parties"));
    phone.back();
    assert_eq!(phone.told(), 2, "once for each time");
}

#[test]
fn back_reaches_the_host_from_the_first_run() {
    let mut phone = Window::phone(fixtures::glass_welcome(&Pictures::none()));
    assert!(phone.exists("phone-first-start"));
    phone.back();
    assert_eq!(phone.told(), 1);
}

#[test]
fn a_back_that_sends_the_keyboard_away_does_not_reach_the_host() {
    let mut phone = Window::phone(parties());
    phone.safe_area(KEYBOARD);
    phone.back();
    assert_eq!(phone.told(), 0);
    phone.safe_area(SAFE);
    phone.back();
    assert_eq!(phone.told(), 1);
}

#[test]
fn a_finger_from_the_edge_of_the_first_page_does_not_reach_the_host() {
    let mut phone = Window::phone(parties());
    let mut finger = |phase, x| phone.tree.finger(1, phase, x, 400.0, None);
    finger(TouchPhase::Start, 2.0);
    for step in 1..=10 {
        finger(TouchPhase::Move, 2.0 + 30.0 * step as f32);
    }
    finger(TouchPhase::End, 302.0);
    phone.settle();
    assert_eq!(phone.told(), 0);
}
