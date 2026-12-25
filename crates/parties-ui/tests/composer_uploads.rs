//! Headless tests of the chips of the attached files: how they stand above
//! the field when there are many, in the smallest window too, and that the
//! keyboard reaches the cross of every one.

mod common;

use common::{HEIGHT, Harness, WIDTH};
use lurq::app::events::ScrollPhase;
use parties_ui::{
    Command,
    model::{Pasted, Upload},
    theme::metrics::{WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH},
};

const CHIPS: &str = "composer-uploads-scroll";

const SMALLEST: (u32, u32) = (WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT);

/// A window of `size` with the files of `names` and nothing else on the
/// message being written.
fn window(size: (u32, u32), names: impl Iterator<Item = String>) -> Harness {
    let mut shell = Harness::new();
    shell.tree.resize(size.0, size.1);
    for upload in uploads(&shell) {
        shell.model.dispatch(Command::RemoveUpload(upload.id));
    }
    shell.pass();
    let files = names.map(Into::into).collect();
    shell
        .model
        .dispatch(Command::AttachPasted(Pasted::Files(files)));
    shell.pass();
    shell.pass();
    shell
}

fn report(number: usize) -> String {
    format!("The report of match {number}.pdf")
}

fn uploads(shell: &Harness) -> Vec<Upload> {
    shell.model.snapshot().chat.uploads
}

/// Whether the element with `id` is whole inside the part of the chips that
/// is on show.
fn on_show(shell: &mut Harness, id: &str) -> bool {
    let (_, top, _, height) = shell.bounds(CHIPS);
    let (_, chip_top, _, chip_height) = shell.bounds(id);
    chip_top >= top - 0.5 && chip_top + chip_height <= top + height + 0.5
}

#[test]
fn a_few_files_take_only_the_rows_they_need() {
    let height = |size, count| window(size, (1..=count).map(report)).bounds(CHIPS).3;
    let usual = (WIDTH, HEIGHT);
    assert_eq!(height(usual, 2), 32.0, "beside each other");
    assert_eq!(height(usual, 4), 72.0, "two rows and the space between");
    assert_eq!(height(SMALLEST, 2), 72.0, "a narrow chat has one in a row");
}

#[test]
fn the_file_that_came_last_is_on_show() {
    for size in [SMALLEST, (1280, 720), (WIDTH, HEIGHT)] {
        let mut shell = window(size, (1..=9).map(report));
        let one_more = Pasted::Files(vec![report(10).into()]);
        shell.model.dispatch(Command::AttachPasted(one_more));
        shell.pass();
        shell.pass();
        let last = uploads(&shell)[9].id;
        assert!(on_show(&mut shell, &format!("upload-{last}")), "{size:?}");
        let mut shell = window(size, (1..=10).map(report));
        let last = uploads(&shell)[9].id;
        assert!(on_show(&mut shell, &format!("upload-{last}")), "{size:?}");
    }
}

#[test]
fn ten_files_scroll_inside_the_composer_and_leave_room_for_the_chat() {
    let mut shell = window(SMALLEST, (1..=10).map(report));
    let (left, top, width, height) = shell.bounds(CHIPS);
    assert_eq!(height, 112.0, "three rows");
    let (_, field, _, field_height) = shell.bounds("composer");
    assert!(top + height <= field, "the chips stand above the field");
    assert!(field + field_height <= WINDOW_MIN_HEIGHT as f32);
    assert!(shell.bounds("messages").3 > 200.0, "the messages have room");
    // Nothing is cut at the side: every chip is within the width.
    let files = uploads(&shell);
    for file in &files {
        let (chip, _, chip_width, _) = shell.bounds(&format!("upload-{}", file.id));
        assert!(chip >= left - 0.5 && chip + chip_width <= left + width + 0.5);
    }
    // The file that came last is on show, and the wheel leads to the first.
    let (first, last) = (files[0].id, files[9].id);
    assert!(on_show(&mut shell, &format!("upload-{last}")));
    assert!(!on_show(&mut shell, &format!("upload-{first}")));
    shell.tree.wheel(
        left + width / 2.0,
        top + height / 2.0,
        0.0,
        500.0,
        ScrollPhase::Scroll,
    );
    shell.pass();
    shell.pass();
    assert!(on_show(&mut shell, &format!("upload-{first}")));
    shell.click(&format!("upload-{first}-remove"));
    assert_eq!(uploads(&shell).len(), 9);
}

#[test]
fn the_keyboard_reaches_the_cross_of_every_file() {
    let mut shell = window(SMALLEST, (1..=10).map(report));
    let crosses: Vec<String> = uploads(&shell)
        .iter()
        .map(|file| format!("upload-{}-remove", file.id))
        .collect();
    // One stop of Tab before the field; the arrows go on from there.
    shell.keys("Tab", true);
    while shell.focused().as_deref() != Some("composer-attach") {
        shell.keys("Tab", true);
    }
    shell.keys("Tab", true);
    assert!(
        shell.focused().is_some_and(|id| crosses.contains(&id)),
        "{:?}",
        shell.focused()
    );
    shell.key("Home");
    for cross in &crosses {
        shell.pass();
        assert_eq!(shell.focused().as_ref(), Some(cross));
        assert!(on_show(&mut shell, cross), "{cross} is scrolled into view");
        shell.key("ArrowRight");
    }
    shell.key("Enter");
    shell.pass();
    let left = uploads(&shell);
    assert_eq!(left.len(), 9);
    assert!(left.iter().all(|file| file.name != report(10)));
    // And the user goes on typing.
    assert_eq!(shell.focused().as_deref(), Some("composer-input"));
}
