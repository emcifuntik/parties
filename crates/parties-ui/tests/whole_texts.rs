//! The window in English: which texts it draws whole.
//!
//! `translated.rs` holds that a longer language has room, but not in the
//! places that have none to give (`TIGHT` there). In English they have to
//! have it all the same, in the window of the design and in the smallest.

mod common;

use std::collections::BTreeSet;

use common::{
    audit::{cut_short, nodes, owner},
    screens::{Screen, drawn, screens},
};

/// The window of the design, and the smallest there is.
const SIZES: [(u32, u32); 2] = [(1440, 900), (1020, 640)];

/// Lines that end in an ellipsis when what they say is long, by the start
/// of the id they are under.
const MAY_END: &[&str] = &[
    // The start of the fingerprint: the button beside it copies all of it.
    "profile-card",
    // The topic of a room gives way to the name and the buttons.
    "room-header",
    // The strip under a large picture: a name in a fixed width.
    "strip-person-",
    // The longest version there can be, of a feature.
    "update-chip",
];

/// The texts of `screen` that lost their end at `size`, with their places.
fn cut(screen: &Screen, size: (u32, u32)) -> Vec<String> {
    let (_, tree) = drawn(screen, size);
    let nodes = nodes(&tree);
    cut_short(&tree, &nodes)
        .into_iter()
        .map(|index| (owner(&nodes, index), nodes[index].text.as_deref()))
        .filter(|(place, _)| {
            let id = place.split_once('#').map_or("", |(_, id)| id);
            !MAY_END.iter().any(|start| id.starts_with(start))
        })
        .map(|(place, text)| {
            format!(
                "{:?}{place} at {}x{}",
                text.unwrap_or_default(),
                size.0,
                size.1
            )
        })
        .collect()
}

#[test]
fn no_text_is_cut_in_english() {
    let found: BTreeSet<String> = std::thread::scope(|scope| {
        let sizes = SIZES.map(|size| {
            scope.spawn(move || {
                // Names of the greatest length are cut on purpose.
                let screens = screens().into_iter().filter(|screen| !screen.long);
                screens
                    .flat_map(|screen| cut(&screen, size))
                    .collect::<Vec<_>>()
            })
        });
        sizes
            .into_iter()
            .flat_map(|size| size.join().expect("a size was looked at"))
            .collect()
    });
    assert!(found.is_empty(), "cut: {found:#?}");
}
