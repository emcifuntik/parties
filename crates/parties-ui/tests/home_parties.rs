//! Headless tests of "Your parties" with many parties: the list scrolls
//! inside its card, the card ends inside the window, a list that was not
//! scrolled shows whole rows only, and the cards beside it stay where they
//! are, at the size the design is drawn at and at the smallest window.
//!
//! No window opens and nothing is rendered: the tree is built and laid
//! out, and what it would paint is read ([`lurq::app::Tree::painted_quads`]).

mod common;

use common::Harness;
use lurq::app::events::ScrollPhase;
use lurq::layout::quad::QuadContent;
use parties_ui::Command;
use parties_ui::fixtures::{self, Pictures};
use parties_ui::model::{PartyId, View};
use parties_ui::theme::metrics::{PANEL_GAP, WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH};

/// A box: x, y, width, height.
type Bounds = (f32, f32, f32, f32);

/// The two window sizes that matter: the one the design is drawn at, and
/// the smallest the window can be made.
const SIZES: [(u32, u32); 2] = [
    (common::WIDTH, common::HEIGHT),
    (WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT),
];

/// Home with `count` parties in a window of `size`.
fn home(count: usize, size: (u32, u32)) -> Harness {
    let mut shell = Harness::with(fixtures::glass_home_with(&Pictures::none(), count));
    shell.tree.resize(size.0, size.1);
    shell.pass();
    shell
}

fn ids(shell: &Harness) -> Vec<PartyId> {
    shell
        .model
        .snapshot()
        .home
        .parties
        .iter()
        .map(|party| party.id)
        .collect()
}

fn bottom(bounds: Bounds) -> f32 {
    bounds.1 + bounds.3
}

/// How much of a row shows in the part of the card the rows show in:
/// all of it, none of it, or a part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shown {
    Whole,
    Hidden,
    Cut,
}

fn shown(row: Bounds, list: Bounds) -> Shown {
    let (top, end) = (row.1, bottom(row));
    let (list_top, list_end) = (list.1, bottom(list));
    if top >= list_top - 0.01 && end <= list_end + 0.01 {
        Shown::Whole
    } else if end <= list_top + 0.01 || top >= list_end - 0.01 {
        Shown::Hidden
    } else {
        Shown::Cut
    }
}

/// How every row shows, in the order of the list.
fn rows(shell: &mut Harness) -> Vec<Shown> {
    let list = shell.bounds("home-parties-list");
    ids(shell)
        .into_iter()
        .map(|id| shown(shell.bounds(&format!("party-{}", id.0)), list))
        .collect()
}

/// The names of the parties the tree paints, top to bottom. A row that is
/// scrolled out paints nothing; one that is cut paints a text whose box
/// reaches past what it is clipped to.
fn painted_names(shell: &Harness) -> Vec<(String, bool)> {
    let names: Vec<String> = shell
        .model
        .snapshot()
        .home
        .parties
        .iter()
        .map(|party| party.name.clone())
        .collect();
    let mut found: Vec<(f32, String, bool)> = shell
        .tree
        .painted_quads()
        .into_iter()
        .filter_map(|quad| {
            let QuadContent::Text { text, .. } = &quad.content else {
                return None;
            };
            if !names.contains(text) {
                return None;
            }
            let clip = &quad.clip;
            let whole = !clip.active
                || (quad.y >= clip.y - 0.01 && quad.y + quad.height <= clip.y + clip.height + 0.01);
            Some((quad.y, text.clone(), whole))
        })
        // The switcher of the title bar names parties too.
        .filter(|(y, _, _)| *y > 100.0)
        .collect();
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    found
        .into_iter()
        .map(|(_, name, whole)| (name, whole))
        .collect()
}

#[test]
fn the_design_s_four_parties_sit_where_they_sat() {
    let mut shell = home(4, SIZES[0]);
    // The four rows and the two cards beside them end on one line.
    assert_eq!(shell.bounds("home-parties"), (152.0, 222.0, 744.0, 380.0));
    assert_eq!(shell.bounds("home-identity"), (908.0, 222.0, 380.0, 206.0));
    assert_eq!(shell.bounds("home-add"), (908.0, 440.0, 380.0, 162.0));
    assert_eq!(shell.bounds("party-1"), (160.0, 230.0, 728.0, 136.0));
    assert_eq!(shell.bounds("party-4"), (160.0, 522.0, 728.0, 72.0));
    assert_eq!(rows(&mut shell), [Shown::Whole; 4]);
}

#[test]
fn the_card_of_the_parties_never_grows_past_the_window() {
    for size in SIZES {
        let window_end = size.1 as f32 - PANEL_GAP;
        let (identity, add) = {
            let mut four = home(4, size);
            (four.bounds("home-identity"), four.bounds("home-add"))
        };
        for count in [1, 4, 7, 12, 40, 200] {
            let mut shell = home(count, size);
            let card = shell.bounds("home-parties");
            let list = shell.bounds("home-parties-list");
            let what = format!("{count} parties in {size:?}");
            // The card ends inside the window, and the rows show inside
            // the card, away from its edge by the card's padding.
            assert!(bottom(card) <= window_end + 0.01, "{what}: {card:?}");
            assert!(list.1 >= card.1 + 8.0 - 0.01, "{what}: {list:?}");
            assert!(bottom(list) <= bottom(card) - 8.0 + 0.01, "{what}");
            // The cards beside it are where they are with four parties.
            assert_eq!(shell.bounds("home-identity"), identity, "{what}");
            assert_eq!(shell.bounds("home-add"), add, "{what}");
            // The card starts under the title, as with four.
            assert_eq!((card.0, card.1), (identity.0 - 12.0 - card.2, 222.0));
            // The page is no higher than with four: it is the list that
            // scrolls.
            let page = shell.bounds("home");
            assert!(bottom(page) <= bottom(add).max(bottom(card)) + 0.01);
        }
    }
}

#[test]
fn somebody_without_parties_is_told_how_to_get_into_one() {
    for size in SIZES {
        let mut shell = home(0, size);
        // The card stands where the list would, with one way in: the card
        // beside it would say the same again, and nobody can be online.
        for id in ["home-parties", "home-add", "home-online"] {
            assert!(!shell.exists(id), "{id} in {size:?}");
        }
        let card = shell.bounds("home-no-parties");
        let identity = shell.bounds("home-identity");
        assert_eq!((card.1, identity.1), (222.0, 222.0));
        assert_eq!(card.0 + card.2 + PANEL_GAP, identity.0);
        assert!(bottom(card) <= size.1 as f32 - PANEL_GAP + 0.01, "{size:?}");
        // The button is inside the card, in its middle.
        let button = shell.bounds("home-join");
        assert!(bottom(button) <= bottom(card) - 8.0, "{button:?} {card:?}");
        assert!((button.0 + button.2 / 2.0 - card.0 - card.2 / 2.0).abs() < 1.0);
        shell.click("home-join");
        assert!(shell.exists("join-code"), "the dialog opened");
    }
    // The first party brings the list back.
    let mut shell = home(1, SIZES[0]);
    assert!(!shell.exists("home-no-parties"));
    assert!(shell.exists("home-parties") && shell.exists("home-add"));
}

#[test]
fn a_list_that_was_not_scrolled_shows_whole_rows_only() {
    for size in SIZES {
        for count in [1, 4, 7, 12, 40] {
            let mut shell = home(count, size);
            let what = format!("{count} parties in {size:?}");
            let rows = rows(&mut shell);
            assert!(!rows.contains(&Shown::Cut), "{what}: {rows:?}");
            // From the first row on, whole rows without a gap, then
            // nothing.
            let whole = rows.iter().take_while(|row| **row == Shown::Whole).count();
            assert!(whole >= 1, "{what}");
            assert!(
                rows[whole..].iter().all(|row| *row == Shown::Hidden),
                "{what}: {rows:?}"
            );
            // And what is painted says the same: the names of exactly
            // those rows, none of them cut.
            let painted = painted_names(&shell);
            let names: Vec<String> = shell
                .model
                .snapshot()
                .home
                .parties
                .iter()
                .take(whole)
                .map(|party| party.name.clone())
                .collect();
            assert_eq!(
                painted,
                names
                    .into_iter()
                    .map(|name| (name, true))
                    .collect::<Vec<_>>(),
                "{what}"
            );
        }
    }
}

#[test]
fn how_many_rows_show_at_each_size() {
    // At the size of the design the card has room for the lit row of the
    // connected party and six more.
    for (count, whole, card_height) in
        [(4, 4, 380.0), (7, 7, 608.0), (12, 7, 608.0), (40, 7, 608.0)]
    {
        let mut shell = home(count, SIZES[0]);
        let rows = rows(&mut shell);
        let what = format!("{count} parties");
        assert_eq!(
            rows.iter().filter(|row| **row == Shown::Whole).count(),
            whole,
            "{what}"
        );
        assert_eq!(shell.bounds("home-parties").3, card_height, "{what}");
    }
    // In the smallest window, four; the card ends under the fourth row,
    // with the cards beside it, inside the margin at the bottom of the
    // window.
    for count in [4, 7, 12, 40] {
        let mut shell = home(count, SIZES[1]);
        let rows = rows(&mut shell);
        assert_eq!(
            rows.iter().filter(|row| **row == Shown::Whole).count(),
            4,
            "{count} parties"
        );
        let card = shell.bounds("home-parties");
        assert_eq!(bottom(card), bottom(shell.bounds("home-add")));
        assert!(bottom(card) <= WINDOW_MIN_HEIGHT as f32 - PANEL_GAP);
    }
}

/// A box moved down by `dy`.
fn moved(bounds: Bounds, dy: f32) -> Bounds {
    (bounds.0, bounds.1 + dy, bounds.2, bounds.3)
}

fn same(a: Bounds, b: Bounds) -> bool {
    [a.0 - b.0, a.1 - b.1, a.2 - b.2, a.3 - b.3]
        .iter()
        .all(|difference| difference.abs() < 0.01)
}

#[test]
fn the_list_scrolls_inside_its_card_and_the_cards_beside_it_stay() {
    for size in SIZES {
        let mut shell = home(40, size);
        let what = format!("{size:?}");
        let card = shell.bounds("home-parties");
        let list = shell.bounds("home-parties-list");
        let (identity, add) = (shell.bounds("home-identity"), shell.bounds("home-add"));
        let title = shell.bounds("home-title");
        let last = *ids(&shell).last().expect("a party");
        let last_row = format!("party-{}", last.0);
        assert_eq!(shown(shell.bounds(&last_row), list), Shown::Hidden);
        // How far the page itself can scroll: by what the two cards
        // beside the list are higher than the window has room for. They
        // fit the smallest window too, so that is nothing.
        let page_room = (bottom(add) + PANEL_GAP - size.1 as f32).max(0.0);
        assert_eq!(page_room, 0.0, "{what}");

        // The wheel turns over the list, one notch at a time, until the
        // last row is in view.
        let (x, y) = (list.0 + list.2 / 2.0, list.1 + list.3 / 2.0);
        let mut notches = 0;
        loop {
            shell.tree.scroll(x, y, 0.0, -120.0, ScrollPhase::Scroll);
            shell.pass();
            notches += 1;
            // The first notches move the rows and nothing else, in a
            // window of either size.
            if notches <= 3 {
                assert_eq!(shell.bounds("home-parties"), card, "{what}");
                assert_eq!(shell.bounds("home-identity"), identity, "{what}");
                assert_eq!(shell.bounds("home-add"), add, "{what}");
                let first = shell.bounds("party-1");
                assert!((first.1 - (230.0 - 120.0 * notches as f32)).abs() < 0.01);
            }
            let now = shell.bounds("home-parties-list");
            if bottom(shell.bounds(&last_row)) <= bottom(now) + 0.01 {
                break;
            }
            assert!(notches < 100, "{what}: the last row never came into view");
        }
        // 40 rows are some 3000 pixels: that took a while.
        assert!(notches > 20, "{what}: {notches} notches");

        // The page moved by no more than it can, and only once the list
        // was at its end: in the window of the design not at all.
        let dy = shell.bounds("home-parties").1 - card.1;
        assert!(dy <= 0.01 && -dy <= page_room + 0.01, "{what}: {dy}");
        // The card, the cards beside it and the title are where they
        // were on the page: the rows moved inside the card, nothing else.
        assert!(
            same(shell.bounds("home-parties"), moved(card, dy)),
            "{what}"
        );
        let list = moved(list, dy);
        assert!(same(shell.bounds("home-parties-list"), list), "{what}");
        assert!(same(shell.bounds("home-identity"), moved(identity, dy)));
        assert!(same(shell.bounds("home-add"), moved(add, dy)), "{what}");
        assert!(same(shell.bounds("home-title"), moved(title, dy)), "{what}");
        // The last row shows whole, at the end of the list, and the first
        // one is out of sight.
        let last_bounds = shell.bounds(&last_row);
        assert_eq!(shown(last_bounds, list), Shown::Whole, "{what}");
        assert!((bottom(last_bounds) - bottom(list)).abs() < 0.01, "{what}");
        assert_eq!(shown(shell.bounds("party-1"), list), Shown::Hidden);
        // Whatever is painted of the rows is painted inside the list.
        let mut addresses = 0;
        for quad in shell.tree.painted_quads() {
            let QuadContent::Text { text, .. } = &quad.content else {
                continue;
            };
            if text.starts_with("party-") && text.ends_with(".example.org:7800") {
                addresses += 1;
                let clip = &quad.clip;
                assert!(clip.active, "{what}: an address is clipped to the list");
                assert!(
                    clip.y >= list.1 - 0.01 && clip.y + clip.height <= bottom(list) + 0.01,
                    "{what}"
                );
            }
        }
        assert!(addresses >= 3, "{what}: {addresses} rows are painted");

        // A row that was scrolled to can be pressed: it opens its party,
        // when the party answers.
        let online = shell
            .model
            .snapshot()
            .home
            .parties
            .iter()
            .rev()
            .find(|party| {
                party.link.is_online()
                    && shown(shell_bounds(&mut shell, party.id), list) == Shown::Whole
            })
            .map(|party| party.id)
            .expect("a party that answers is in view");
        shell.click(&format!("party-{}", online.0));
        assert_eq!(shell.model.snapshot().switcher.view, View::Party(online));
        shell.model.dispatch(Command::ShowView(View::Home));
        shell.pass();
        assert!(shell.exists("home-parties"));
    }
}

fn shell_bounds(shell: &mut Harness, id: PartyId) -> Bounds {
    shell.bounds(&format!("party-{}", id.0))
}

#[test]
fn a_window_that_is_made_higher_shows_more_rows() {
    let mut shell = home(40, SIZES[1]);
    let mut before = 0;
    for height in [640, 700, 800, 900, 1080, 1440] {
        shell.tree.resize(1440, height);
        shell.pass();
        let rows = rows(&mut shell);
        assert!(!rows.contains(&Shown::Cut), "{height}: {rows:?}");
        let whole = rows.iter().filter(|row| **row == Shown::Whole).count();
        assert!(whole >= before, "{height}: {whole} after {before}");
        before = whole;
        let card = shell.bounds("home-parties");
        assert!(bottom(card) <= height as f32 - PANEL_GAP + 0.01, "{height}");
        // No more than one row's worth of room is left unused under the
        // card, unless every row shows.
        assert!(
            height as f32 - PANEL_GAP - bottom(card) < 76.0 || whole == 40,
            "{height}: {card:?}"
        );
    }
    assert!(before > 7);
}

#[test]
fn every_card_has_a_menu_that_removes_the_party_from_this_device_only() {
    let mut shell = home(3, SIZES[0]);
    let parties = ids(&shell);
    let snapshot = shell.model.snapshot();
    let first = &snapshot.home.parties[0];
    let (first_id, first_name) = (first.id, first.name.clone());
    // Connected or not: every row has the button.
    assert!(
        snapshot
            .home
            .parties
            .iter()
            .any(|party| !party.link.is_connected()),
        "the fixture has a party that is not connected"
    );
    for party in &parties {
        assert!(
            shell.exists(&format!("party-menu-{}", party.0)),
            "{party:?}"
        );
    }

    // The button opens the menu and not the party.
    let view = shell.model.snapshot().switcher.view;
    shell.click(&format!("party-menu-{}", first_id.0));
    assert_eq!(shell.model.home_menu(), Some(first_id));
    assert_eq!(shell.model.snapshot().switcher.view, view);
    assert!(shell.exists("party-menu-forget"));

    shell.click("party-menu-forget");
    assert_eq!(shell.model.home_menu(), None);
    assert_eq!(
        shell.text("prompt-body"),
        format!(
            "You stay a member of {first_name}: only this device forgets it. A join code \
             brings it back."
        )
    );
    shell.click("prompt-accept");
    assert!(!ids(&shell).contains(&first_id));
    assert_eq!(ids(&shell).len(), parties.len() - 1);
    // The view did not change.
    assert_eq!(shell.model.snapshot().switcher.view, View::Home);
}
