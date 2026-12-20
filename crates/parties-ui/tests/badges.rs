//! Headless tests of the small round marks that hang over a picture: the
//! camera badge of the picture on the first page of the first run, and the
//! presence dot of a member's picture.
//!
//! Such a mark reaches a pixel or two past the picture it sits on. The
//! toolkit clips what a container holds to the container, so a row that is
//! exactly as high as the picture cuts the mark's lower edge off, which is
//! what the first run and the voice block did. Nothing here opens a
//! window: the tests read the boxes the toolkit would paint
//! ([`lurq::app::Tree::painted_quads`]) and what each is clipped to.

mod common;

use common::Harness;
use lurq::layout::quad::{Quad, QuadContent};
use parties_ui::fixtures::{self, Pictures, sample_picture};
use parties_ui::model::{Onboarding, PartySettingsPage, SettingsPage, ShellState};
use parties_ui::theme::metrics::{WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH};

/// A box: x, y, width, height.
type Bounds = (f32, f32, f32, f32);

fn box_of(quad: &Quad) -> Bounds {
    (quad.x, quad.y, quad.width, quad.height)
}

/// Whether all of a painted box shows: nothing of it lies outside what it
/// is clipped to.
fn whole(quad: &Quad) -> bool {
    let clip = &quad.clip;
    !clip.active
        || (quad.x >= clip.x - 0.01
            && quad.y >= clip.y - 0.01
            && quad.x + quad.width <= clip.x + clip.width + 0.01
            && quad.y + quad.height <= clip.y + clip.height + 0.01)
}

/// Whether `inner` lies inside `outer`.
fn inside(inner: Bounds, outer: Bounds) -> bool {
    inner.0 >= outer.0 - 0.01
        && inner.1 >= outer.1 - 0.01
        && inner.0 + inner.2 <= outer.0 + outer.2 + 0.01
        && inner.1 + inner.3 <= outer.1 + outer.3 + 0.01
}

/// The small round marks a view paints: a filled circle of at most 26
/// pixels, which is a badge, a presence dot, a radio mark or the knob of
/// a switch. Whatever it is, none of it is meant to be cut.
fn round_marks(shell: &Harness) -> Vec<Quad> {
    shell
        .tree
        .painted_quads()
        .into_iter()
        .filter(|quad| {
            matches!(quad.content, QuadContent::Rect { .. })
                && quad.border_radius.is_some()
                && (8.0..=26.0).contains(&quad.width)
                && (quad.width - quad.height).abs() < 0.1
        })
        .collect()
}

/// Asserts that every small round mark of a view shows whole.
fn assert_marks_whole(shell: &Harness, what: &str) -> usize {
    let marks = round_marks(shell);
    for mark in &marks {
        let clip = &mark.clip;
        assert!(
            whole(mark),
            "{what}: the mark at {:?} is cut to {:?}",
            box_of(mark),
            (clip.x, clip.y, clip.width, clip.height)
        );
    }
    marks.len()
}

fn welcome(with_picture: bool) -> ShellState {
    let mut state = fixtures::glass_welcome(&Pictures::none());
    if with_picture {
        let Some(Onboarding::Create(create)) = &mut state.onboarding else {
            panic!("the first page of the first run");
        };
        create.picture = Some(sample_picture());
    }
    state
}

#[test]
fn the_camera_badge_of_the_first_run_shows_whole() {
    for with_picture in [false, true] {
        for size in [
            (common::WIDTH, common::HEIGHT),
            (WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT),
        ] {
            let mut shell = Harness::with(welcome(with_picture));
            shell.tree.resize(size.0, size.1);
            shell.pass();
            let what = format!("picture: {with_picture}, window: {size:?}");

            // The badge is 24 pixels round, at the lower right of the
            // picture, and hangs two pixels over it on both sides.
            let picture = shell.bounds("create-picture");
            let badge = shell.bounds("create-picture-badge");
            assert_eq!((picture.2, picture.3), (64.0, 64.0), "{what}");
            assert_eq!(
                badge,
                (picture.0 + 42.0, picture.1 + 42.0, 24.0, 24.0),
                "{what}"
            );
            assert!(!inside(badge, picture), "{what}: it hangs over the picture");

            // Everything that is painted of it, the disc and the camera
            // on it, is painted whole.
            let painted: Vec<Quad> = shell
                .tree
                .painted_quads()
                .into_iter()
                .filter(|quad| inside(box_of(quad), badge))
                .collect();
            assert!(
                painted.iter().any(|quad| box_of(quad) == badge
                    && matches!(quad.content, QuadContent::Rect { .. })),
                "{what}: the disc of the badge is painted"
            );
            assert!(painted.len() >= 2, "{what}: the disc and its sign");
            for quad in &painted {
                let clip = &quad.clip;
                assert!(
                    whole(quad),
                    "{what}: {:?} of the badge is cut to {:?}",
                    box_of(quad),
                    (clip.x, clip.y, clip.width, clip.height)
                );
            }
        }
    }
}

#[test]
fn the_presence_dot_of_the_voice_block_shows_whole() {
    let mut shell = Harness::new();
    // The picture of the user in the voice block is 34 pixels, and its
    // dot hangs a pixel over it: the line the picture stands in is as high
    // as the picture.
    let line = shell.bounds("profile-line");
    assert_eq!(line.3, 34.0);
    let dot = (line.0 + 22.0, line.1 + 22.0, 13.0, 13.0);
    assert!(!inside(dot, line));
    let painted: Vec<Quad> = round_marks(&shell)
        .into_iter()
        .filter(|quad| box_of(quad) == dot)
        .collect();
    assert_eq!(painted.len(), 1, "the dot is painted once");
    assert!(whole(&painted[0]), "the dot is cut to {:?}", {
        let clip = &painted[0].clip;
        (clip.x, clip.y, clip.width, clip.height)
    });

    // A long name still ends where the line ends, in an ellipsis: letting
    // the dot out did not let the name out.
    let mut state = fixtures::glass_shell(&Pictures::none());
    state.me.name = "A very long display name that does not fit".to_owned();
    let mut shell = Harness::with(state);
    let line = shell.bounds("profile-line");
    let name = shell
        .tree
        .painted_quads()
        .into_iter()
        .find(|quad| {
            matches!(&quad.content, QuadContent::Text { text, .. } if text.starts_with("A very long"))
                && quad.y > line.1 - 1.0
                && quad.y < line.1 + line.3
        })
        .expect("the name in the voice block");
    assert!(name.clip.active);
    assert!(
        name.x + name.width <= line.0 + line.2 + 0.01,
        "the name gives way inside its line"
    );
    assert!(name.clip.x + name.clip.width <= line.0 + line.2 + 0.01);
}

#[test]
fn no_small_round_mark_is_cut_anywhere_in_the_window() {
    let none = Pictures::none();
    let mut seen = 0;
    let views: Vec<(String, ShellState)> = [
        ("the first run", welcome(false)),
        ("the first run, with a picture", welcome(true)),
        ("bringing an identity back", fixtures::glass_restore(&none)),
        ("the recovery phrase", fixtures::glass_backup(&none)),
        ("a party", fixtures::glass_shell(&none)),
        ("Home", fixtures::glass_home(&none)),
        ("the voice room", fixtures::glass_room(&none)),
        ("a watched stream", fixtures::glass_stream(&none)),
        ("the join dialog", fixtures::glass_join(&none)),
        ("adjusting a picture", fixtures::glass_crop(&none)),
    ]
    .into_iter()
    .map(|(name, state)| (name.to_owned(), state))
    .chain(SettingsPage::ALL.into_iter().map(|page| {
        (
            format!("Settings, {}", page.label()),
            fixtures::glass_settings(&none, page),
        )
    }))
    // Of the settings of a party, the pages without a list that scrolls
    // inside the page: what such a list scrolls out is cut by its edge,
    // which is what scrolling is.
    .chain(
        [
            PartySettingsPage::Overview,
            PartySettingsPage::Channels,
            PartySettingsPage::JoinCodes,
        ]
        .into_iter()
        .map(|page| {
            (
                format!("the settings of the party, {page:?}"),
                fixtures::glass_party_settings(&none, page),
            )
        }),
    )
    .collect();
    for (name, state) in views {
        for size in [
            (common::WIDTH, common::HEIGHT),
            (WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT),
        ] {
            let mut shell = Harness::with(state.clone());
            shell.tree.resize(size.0, size.1);
            shell.pass();
            // In the smallest window a page may scroll, and what is
            // scrolled out is cut by the edge it leaves through: that is
            // what scrolling is. Only the size of the design is held to
            // "nothing is cut".
            if size == (common::WIDTH, common::HEIGHT) {
                seen += assert_marks_whole(&shell, &name);
            }
        }
    }
    // The views do paint such marks: the test looks at something.
    assert!(seen > 40, "{seen} marks");
}
