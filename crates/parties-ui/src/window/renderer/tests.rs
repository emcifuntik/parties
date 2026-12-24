use std::panic::{AssertUnwindSafe, catch_unwind};

use lurq::{
    app::render_engine::CapturedFrame, layout::render_list::GlyphAtlas, node::color::Color,
};

use super::*;

/// An engine that is never asked itself: a test says what each frame does.
struct Engine;

impl RenderEngine for Engine {
    fn resize(&mut self, _width: u32, _height: u32) {}

    fn render(&mut self, _: &RenderList, _: WindowHandle<'_>, _: DisplayHandle<'_>) -> bool {
        unreachable!("the tests have no window")
    }
}

fn empty_frame() -> RenderList {
    RenderList {
        clear_color: Color::new(0, 0, 0, 255),
        rects: Vec::new(),
        glyphs: Vec::new(),
        images: Vec::new(),
        layers: Vec::new(),
        backdrops: Vec::new(),
        glasses: Vec::new(),
        atlas: GlyphAtlas {
            data: vec![0; 4].into(),
            width: 1,
            height: 1,
            version: 0,
            dirty_from_version: 0,
            dirty_rects: Vec::new().into(),
        },
    }
}

/// A window whose renderer is made again when it is lost, as lurq does it.
struct Window {
    renderer: Renderer,
    failed: FailedFrames,
}

impl Window {
    fn new(failed: &FailedFrames) -> Self {
        Self {
            renderer: Renderer::new(Engine, failed.clone()),
            failed: failed.clone(),
        }
    }

    /// Draws a frame, which the card refuses if `fails`; whether the window
    /// goes on.
    fn frame(&mut self, fails: bool) -> bool {
        if self.renderer.lost() {
            self.renderer = Renderer::new(Engine, self.failed.clone());
        }
        let drawn = catch_unwind(AssertUnwindSafe(|| {
            self.renderer.drawn(
                &empty_frame(),
                |_, _| {
                    assert!(!fails, "wgpu error: made up");
                    true
                },
                || (),
            )
        }));
        if let Ok(drawn) = drawn {
            assert_eq!(drawn, !fails);
        }
        drawn.is_ok()
    }
}

/// How many times `frame` goes on before the card is given up.
fn goes_on(mut frame: impl FnMut() -> bool) -> u32 {
    /// Far more than it may take.
    const LONG: u32 = 100;
    (0..LONG).take_while(|_| frame()).count() as u32
}

#[test]
fn a_window_that_never_draws_is_given_up_beside_one_that_does() {
    let failed = FailedFrames::default();
    let (mut main, mut pop_out) = (Window::new(&failed), Window::new(&failed));
    let went_on = goes_on(|| {
        assert!(main.frame(false), "the main window draws");
        pop_out.frame(true)
    });
    assert_eq!(went_on, MAX_FAILED_FRAMES - 1);
}

#[test]
fn a_window_that_fails_at_every_second_frame_is_given_up() {
    let mut window = Window::new(&FailedFrames::default());
    let went_on = goes_on(|| {
        assert!(window.frame(false), "every other frame is drawn");
        window.frame(true)
    });
    assert_eq!(went_on, MAX_FAILED_FRAMES - 1);
}

#[test]
fn a_failure_long_past_is_forgotten() {
    let failed = FailedFrames::default();
    let start = Instant::now();
    assert_eq!(failed.add(start), 1);
    // Counted from the last failure, not from the first.
    let shortly = FAILURE_FORGOTTEN - Duration::from_millis(1);
    assert_eq!(failed.add(start + shortly), 2);
    assert_eq!(failed.add(start + shortly * 2), 3);
    assert_eq!(failed.add(start + shortly * 2 + FAILURE_FORGOTTEN), 1);
}

type Answers = Arc<Mutex<Vec<Result<(), String>>>>;

/// A picture somebody waits for, and what they are told.
fn capture() -> (RenderFrameCapture, Answers) {
    let answers = Answers::default();
    let told = Arc::clone(&answers);
    let target = RenderCaptureTarget::Bytes(Arc::new(move |picture| {
        told.lock().expect("whole").push(picture.map(|_| ()));
    }));
    let capture = RenderFrameCapture {
        x: 0,
        y: 0,
        width: 1,
        height: 1,
        target,
        window_clip: None,
    };
    (capture, answers)
}

/// The engine answers with a picture.
fn answer(capture: Option<RenderFrameCapture>) {
    let Some(RenderCaptureTarget::Bytes(answer)) = capture.map(|capture| capture.target) else {
        panic!("the engine is given the capture");
    };
    answer(Ok(CapturedFrame {
        width: 1,
        height: 1,
        rgba: vec![0; 4],
    }));
}

fn told(answers: &Answers) -> Vec<bool> {
    let answers = answers.lock().expect("whole");
    answers.iter().map(Result::is_ok).collect()
}

#[test]
fn a_picture_of_a_frame_that_is_drawn_arrives() {
    let mut renderer = Renderer::new(Engine, FailedFrames::default());
    let (capture, answers) = capture();
    let drawn = renderer.captured(&empty_frame(), Some(capture), |_, _, capture| {
        answer(capture);
        true
    });
    assert!(drawn);
    assert_eq!(told(&answers), [true]);
}

#[test]
fn whoever_waits_for_a_picture_hears_that_the_frame_failed() {
    let mut renderer = Renderer::new(Engine, FailedFrames::default());
    let (first, answers) = capture();
    let fails = |_: &mut dyn RenderEngine, _: &RenderList, _: Option<RenderFrameCapture>| -> bool {
        panic!("wgpu error: made up")
    };
    assert!(!renderer.captured(&empty_frame(), Some(first), fails));
    assert_eq!(told(&answers), [false]);

    // Until lurq makes another renderer, this one has no engine.
    let (second, answers) = capture();
    let drawn = renderer.captured(&empty_frame(), Some(second), |_, _, _| {
        unreachable!("there is no engine")
    });
    assert!(!drawn);
    assert_eq!(told(&answers), [false]);
}

#[test]
fn whoever_waits_for_a_picture_hears_that_the_card_is_given_up() {
    let failed = FailedFrames::default();
    for _ in 1..MAX_FAILED_FRAMES {
        failed.add(Instant::now());
    }
    let mut renderer = Renderer::new(Engine, failed);
    let (capture, answers) = capture();
    let given_up = catch_unwind(AssertUnwindSafe(|| {
        renderer.captured(&empty_frame(), Some(capture), |_, _, _| {
            panic!("wgpu error: made up")
        })
    }));
    // What the card said, and not a word about the report of it.
    let panic = given_up.expect_err("nothing is drawn any more");
    let said = panic.downcast_ref::<&str>();
    assert_eq!(said, Some(&"wgpu error: made up"));
    assert_eq!(told(&answers), [false]);
}

#[test]
fn a_picture_is_answered_once() {
    let mut renderer = Renderer::new(Engine, FailedFrames::default());
    let (capture, answers) = capture();
    let drawn = renderer.captured(&empty_frame(), Some(capture), |_, _, capture| {
        answer(capture);
        panic!("wgpu error: made up")
    });
    assert!(!drawn);
    assert_eq!(told(&answers), [true]);
}
