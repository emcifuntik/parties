//! No number of glyphs and no error of the graphics card ends the client.
//!
//! The client ended as somebody turned the pages of the emoji picker: lurq
//! keeps every glyph it ever drew, and asked the card for a texture of
//! 16384 rows. Here a window that nobody sees draws the interface, first
//! for a card that is played, then for the real one.

#![cfg(windows)]

mod common;

use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use common::Harness;
use lurq::{
    app::{render_engine::RenderEngine, wgpu_render::WgpuRenderEngine},
    layout::render_list::{GlyphAtlas, RenderList},
    raw_window_handle::{DisplayHandle, WindowHandle},
};
use parties_ui::{
    Command,
    fixtures::{self, Pictures},
    model::EmojiGroup,
    window::{FailedFrames, MAX_ATLAS_HEIGHT, MAX_FAILED_FRAMES, MAX_SHEET_HEIGHT, Renderer},
};
use winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, EventLoop},
    platform::windows::EventLoopBuilderExtWindows,
    window::{Window, WindowId},
};

/// The side of the largest texture lurq asks a card for.
const CARD_LIMIT: u32 = 8192;
/// How long a frame lasts.
const FRAME: Duration = Duration::from_millis(16);
/// Longer than the picker takes to open.
const OPENING: usize = 30;

/// What was drawn last.
#[derive(Clone, Copy, Debug, Default)]
struct Drawn {
    /// The height of lurq's own atlas.
    atlas: u32,
    /// The height of the texture the card that is played was given.
    texture: u32,
    /// The glyphs of the frame, and whether a frame could not be drawn.
    glyphs: usize,
    lost: bool,
}

type Seen = Arc<Mutex<Drawn>>;

/// A card that is played: it refuses what a card refuses, the way lurq says
/// so.
struct Card(Seen);

impl RenderEngine for Card {
    fn resize(&mut self, _width: u32, _height: u32) {}

    fn render(&mut self, list: &RenderList, _: WindowHandle<'_>, _: DisplayHandle<'_>) -> bool {
        let GlyphAtlas { width, height, .. } = list.atlas;
        assert!(
            width <= CARD_LIMIT && height <= CARD_LIMIT,
            "wgpu error: a texture of {width} x {height}"
        );
        for glyph in &list.glyphs {
            let [right, bottom] = glyph.atlas_max;
            assert!(right <= width as f32 && bottom <= height as f32);
        }
        self.0.lock().expect("whole").texture = height;
        true
    }
}

/// Notes what lurq gives the renderer of the window. It stays on this
/// thread: a frame is drawn when the pass is over.
struct Watched(Renderer, Seen);

impl RenderEngine for Watched {
    fn resize(&mut self, width: u32, height: u32) {
        self.0.resize(width, height);
    }

    fn set_scale_factor(&mut self, scale_factor: f32) {
        self.0.set_scale_factor(scale_factor);
    }

    fn render(
        &mut self,
        list: &RenderList,
        window: WindowHandle<'_>,
        display: DisplayHandle<'_>,
    ) -> bool {
        let drawn = self.0.render(list, window, display);
        let mut seen = self.1.lock().expect("whole");
        seen.atlas = list.atlas.height;
        seen.glyphs = list.glyphs.len();
        seen.lost |= self.0.lost();
        drawn
    }

    fn lost(&self) -> bool {
        self.0.lost()
    }
}

/// The interface in a window, and the time in it.
struct Shown<'a> {
    window: &'a Window,
    shell: Harness,
    clock: Instant,
    seen: Seen,
}

impl<'a> Shown<'a> {
    /// The chat at `scale`, drawn by the card that `made` gives.
    fn at<E: RenderEngine + Send + 'static>(
        window: &'a Window,
        scale: f32,
        made: impl Fn(Seen) -> E + Send + 'static,
    ) -> Self {
        let mut shell = Harness::moving(fixtures::glass_shell(&Pictures::none()));
        let seen = Seen::default();
        let watched = Arc::clone(&seen);
        shell.tree.set_render_engine_factory(move || {
            let renderer = Renderer::new(made(Arc::clone(&watched)), FailedFrames::default());
            Box::new(Watched(renderer, Arc::clone(&watched)))
        });
        let mut shown = Self {
            window,
            shell,
            // After what the harness let pass.
            clock: Instant::now() + Duration::from_secs(10),
            seen,
        };
        shown.scale(scale);
        shown
    }

    fn scale(&mut self, scale: f32) {
        let (width, height) = (common::WIDTH as f32, common::HEIGHT as f32);
        self.shell.tree.set_scale_factor(scale);
        self.shell
            .tree
            .resize((width * scale) as u32, (height * scale) as u32);
    }

    fn frame(&mut self) -> Drawn {
        self.clock += FRAME;
        self.shell.tree.set_animation_clock(Some(self.clock));
        self.shell.tree.request_redraw();
        self.shell.tree.pass(&mut self.shell.app, self.window);
        let drawn = *self.seen.lock().expect("whole");
        assert!(!drawn.lost, "every frame can be drawn");
        drawn
    }

    fn frames(&mut self, count: usize) -> Drawn {
        for _ in 1..count {
            self.frame();
        }
        self.frame()
    }

    /// Opens the picker and turns to each of its pages, as fast as a person
    /// does and with every step of the movements drawn.
    fn every_page(&mut self) -> Drawn {
        self.shell.model.toggle_emoji_picker();
        self.frames(OPENING);
        for group in EmojiGroup::ALL {
            self.shell.model.set_emoji_group(group);
            self.frames(OPENING);
            assert!(self.shell.has_class("emoji-picker", group.slug()));
        }
        self.frame()
    }

    /// Reads on in a chat, in one script after another and at one scale
    /// after another, until lurq's atlas is higher than the card takes.
    fn hours_of_chat(&mut self) -> Drawn {
        /// Chinese, Korean, and what each line begins with.
        const LETTERS: [(u32, u32); 2] = [(0x4e00, 0x9fa5), (0xac00, 0xd7a3)];
        const LINE: usize = 120;
        const LINES: usize = 1500;
        let mut letters = LETTERS
            .iter()
            .flat_map(|(first, last)| *first..=*last)
            .filter_map(char::from_u32)
            .cycle();
        let mut emoji = emojis::iter().cycle();
        for line in 0..LINES {
            self.scale([1.0, 1.25, 1.5, 1.75, 2.0, 2.25][line / 10 % 6]);
            let mut text: String = letters.by_ref().take(LINE).collect();
            text.extend(emoji.by_ref().take(LINE / 4).map(|emoji| emoji.as_str()));
            self.shell.model.draft_signal().set(text);
            self.shell.model.dispatch(Command::SendDraft);
            let drawn = self.frame();
            assert!(drawn.glyphs > LINE, "the chat is drawn: {drawn:?}");
            if drawn.atlas > CARD_LIMIT {
                return drawn;
            }
        }
        panic!("the atlas never got higher than the card takes");
    }
}

/// Turning the pages once was enough to end the client at a scale of 2.
fn every_page_of_the_picker_is_drawn(window: &Window) {
    for scale in [1.0, 1.5, 2.0] {
        let drawn = Shown::at(window, scale, Card).every_page();
        // Turning a page draws its emoji at rest, the ones on show once: it
        // does not open the picker anew, with all of a page at twice its size.
        assert!(drawn.atlas <= MAX_ATLAS_HEIGHT, "at {scale}: {drawn:?}");
    }
}

fn a_long_chat_is_drawn(window: &Window) {
    let drawn = Shown::at(window, 1.0, Card).hours_of_chat();
    assert!(drawn.texture <= MAX_SHEET_HEIGHT, "{drawn:?}");
}

/// A card that fails at the frames `fails` says, counted from 0.
struct Failing {
    frames: Arc<AtomicU32>,
    fails: fn(u32) -> bool,
}

impl RenderEngine for Failing {
    fn resize(&mut self, _width: u32, _height: u32) {}

    fn render(&mut self, _: &RenderList, _: WindowHandle<'_>, _: DisplayHandle<'_>) -> bool {
        let frame = self.frames.fetch_add(1, Ordering::Relaxed);
        assert!(!(self.fails)(frame), "wgpu error: made up");
        true
    }
}

/// Draws the window with a card that fails, for as long as five renderers
/// take, on the thread lurq draws on. Gives how many frames the card was
/// asked for, or what ended the window.
fn with_failing(window: &Window, fails: fn(u32) -> bool) -> (u32, thread::Result<()>) {
    let frames = Arc::new(AtomicU32::new(0));
    let failed = FailedFrames::default();
    let mut shell = Harness::new();
    let counted = Arc::clone(&frames);
    shell.tree.set_render_engine_factory(move || {
        let card = Failing {
            frames: Arc::clone(&counted),
            fails,
        };
        Box::new(Renderer::new(card, failed.clone()))
    });
    let start = Instant::now();
    let result = catch_unwind(AssertUnwindSafe(|| {
        // lurq makes one renderer a second at most.
        while start.elapsed() < Duration::from_secs(u64::from(MAX_FAILED_FRAMES) + 2) {
            shell.tree.request_redraw();
            shell.tree.pass(&mut shell.app, window);
            thread::sleep(FRAME);
        }
    }));
    (frames.load(Ordering::Relaxed), result)
}

fn a_frame_that_fails_ends_no_window(window: &Window) {
    let (frames, result) = with_failing(window, |frame| frame == 2);
    assert!(result.is_ok(), "the window goes on");
    assert!(frames > 20, "and draws: {frames}");
}

fn a_card_that_never_draws_is_given_up(window: &Window) {
    let (frames, result) = with_failing(window, |_| true);
    assert!(result.is_err(), "nothing would ever be drawn");
    assert_eq!(frames, MAX_FAILED_FRAMES);
}

/// lurq's renderer, given an atlas the card refuses in its first frame.
struct TooHigh(WgpuRenderEngine, Arc<AtomicU32>);

impl RenderEngine for TooHigh {
    fn resize(&mut self, width: u32, height: u32) {
        self.0.resize(width, height);
    }

    fn render(
        &mut self,
        list: &RenderList,
        window: WindowHandle<'_>,
        display: DisplayHandle<'_>,
    ) -> bool {
        if self.1.fetch_add(1, Ordering::Relaxed) > 0 {
            return self.0.render(list, window, display);
        }
        let mut list = list.clone();
        let height = CARD_LIMIT * 2;
        list.atlas = GlyphAtlas {
            data: vec![0; list.atlas.width as usize * height as usize * 4].into(),
            height,
            ..list.atlas
        };
        self.0.render(&list, window, display)
    }
}

fn the_real_card_draws_on(window: &Window) {
    let drawn = Shown::at(window, 2.0, |_| WgpuRenderEngine::new()).every_page();
    assert!(drawn.atlas > 0);
    let drawn = Shown::at(window, 2.0, |_| WgpuRenderEngine::new()).hours_of_chat();
    assert!(drawn.atlas > CARD_LIMIT);

    let frames = Arc::new(AtomicU32::new(0));
    let failed = FailedFrames::default();
    let mut shell = Harness::new();
    let counted = Arc::clone(&frames);
    shell.tree.set_render_engine_factory(move || {
        let card = TooHigh(WgpuRenderEngine::new(), Arc::clone(&counted));
        Box::new(Renderer::new(card, failed.clone()))
    });
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) && frames.load(Ordering::Relaxed) < 10 {
        shell.tree.request_redraw();
        shell.tree.pass(&mut shell.app, window);
        thread::sleep(FRAME);
    }
    assert!(frames.load(Ordering::Relaxed) >= 10, "it draws again");
}

/// Whether this machine has a card. The software one of Windows, which a
/// runner has in its place, would take minutes for the frames of this test.
fn has_a_card() -> bool {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = instance.request_adapter(&wgpu::RequestAdapterOptions::default());
    pollster::block_on(adapter)
        .is_ok_and(|adapter| adapter.get_info().device_type != wgpu::DeviceType::Cpu)
}

struct Trial;

impl ApplicationHandler for Trial {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let unseen = Window::default_attributes()
            .with_visible(false)
            .with_active(false);
        let window = event_loop.create_window(unseen).expect("a window");
        every_page_of_the_picker_is_drawn(&window);
        a_long_chat_is_drawn(&window);
        a_frame_that_fails_ends_no_window(&window);
        a_card_that_never_draws_is_given_up(&window);
        if has_a_card() {
            the_real_card_draws_on(&window);
        } else {
            println!("no graphics card: the real one was not tried");
        }
        event_loop.exit();
    }

    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
}

/// One test: a process has one event loop.
#[test]
fn nothing_the_card_refuses_ends_the_window() {
    let event_loop = EventLoop::builder().with_any_thread(true).build();
    let event_loop = event_loop.expect("an event loop");
    event_loop.run_app(&mut Trial).expect("it ran");
}
