//! Which stills the engine is asked to fetch.

use super::super::super::limits::MAX_SHOWN_STILLS;
use super::*;

#[test]
fn stills_are_wanted_for_the_tiles_of_others_and_only_while_they_are_drawn() {
    // The user shares a screen (7); Jonas shares a screen (5) and a camera
    // (6), and somebody else a camera (8).
    let sources = room(
        vec![(VideoKind::Screen, 7)],
        vec![
            stream(5, JONAS, VideoKind::Screen),
            stream(6, JONAS, VideoKind::Camera),
            stream(8, 11, VideoKind::Camera),
        ],
    );
    let mut view = on_party();
    // The chat is in the middle: no tile is drawn, and nothing is fetched.
    assert!(wanted_stills(&view, &sources).is_empty());

    // The tiles of the room: every stream of somebody else, in the order
    // of the tiles. The user's own tile shows what is captured.
    view.center = CenterView::Room;
    assert_eq!(wanted_stills(&view, &sources), [key(5), key(6), key(8)]);

    // A stream that is watched has a live picture wherever it is drawn:
    // its still is not fetched.
    let mut watched = sources.clone();
    let mut jonas = stream(5, JONAS, VideoKind::Screen);
    jonas.watch = WatchState::Watching;
    in_lobby(
        data(&mut watched),
        vec![(VideoKind::Screen, 7)],
        vec![
            jonas,
            stream(6, JONAS, VideoKind::Camera),
            stream(8, 11, VideoKind::Camera),
        ],
    );
    assert_eq!(wanted_stills(&view, &watched), [key(6), key(8)]);

    // Out of view: the settings of the party, another view, a window that
    // is not on the screen, a room the user left.
    let mut settings = view.clone();
    settings.party_settings = Some(PartySettingsPage::Overview);
    assert!(wanted_stills(&settings, &sources).is_empty());
    let mut home = view.clone();
    home.view = View::Home;
    assert!(wanted_stills(&home, &sources).is_empty());
    let mut hidden = view.clone();
    hidden.shown = false;
    assert!(wanted_stills(&hidden, &sources).is_empty());
    assert!(wanted_stills(&view, &one_party()).is_empty());
}

#[test]
fn no_more_stills_are_wanted_than_the_window_shows() {
    // More streams than the tiles show stills of: the first by owner and
    // kind have one, the rest a tile without a picture.
    let many = u32::try_from(MAX_SHOWN_STILLS).expect("a small bound") + 5;
    let others = (0..many)
        .map(|index| stream(100 + index, 500 + u64::from(index), VideoKind::Camera))
        .collect();
    let sources = room(Vec::new(), others);
    let mut view = on_party();
    view.center = CenterView::Room;
    let wanted = wanted_stills(&view, &sources);
    assert_eq!(wanted.len(), MAX_SHOWN_STILLS);
    let listed: Vec<u32> = sources.sessions[0]
        .data
        .room_streams()
        .iter()
        .take(MAX_SHOWN_STILLS)
        .map(|stream| stream.track_id)
        .collect();
    assert_eq!(
        wanted.iter().map(|stream| stream.track).collect::<Vec<_>>(),
        listed
    );

    // Two sessions of one member that share the same kind have one tile:
    // the still of the first is fetched, the other has nowhere to be drawn.
    let sources = room(
        Vec::new(),
        vec![
            stream(5, JONAS, VideoKind::Screen),
            stream(9, JONAS, VideoKind::Screen),
        ],
    );
    assert_eq!(wanted_stills(&view, &sources), [key(5)]);
}

/// Under a stream on show the strip has every stream of the room, so that
/// the user can switch: the stills of all of others, the watched one too.
#[test]
fn with_a_stream_on_show_the_stills_of_the_strip_are_wanted() {
    let mut jonas = stream(5, JONAS, VideoKind::Screen);
    jonas.watch = WatchState::Watching;
    let sources = room(
        vec![(VideoKind::Screen, 7)],
        vec![jonas.clone(), stream(8, 11, VideoKind::Camera)],
    );
    let mut view = on_party();
    view.center = CenterView::Room;
    go(&mut view, &sources, watch(JONAS));
    assert!(view.stream.is_some());
    assert_eq!(wanted_stills(&view, &sources), [key(5), key(8)]);
    // It is drawn under the place of a stream that is in its own window
    // too, and not under one that fills the screen.
    let set = |change: fn(&mut StreamOnShow)| {
        let mut view = view.clone();
        change(view.stream.as_mut().expect("on show"));
        view
    };
    let popped_out = set(|shown| shown.popped_out = true);
    assert_eq!(wanted_stills(&popped_out, &sources), [key(5), key(8)]);
    let full = set(|shown| shown.fullscreen = true);
    assert!(wanted_stills(&full, &sources).is_empty());

    // For the strip nothing more is watched, and no more live pictures are
    // drawn than the one above it.
    let wish = wanted_stream(&view, &sources).expect("the stream on show");
    assert_eq!(wish, key(5));
    let drawn: Vec<u32> = shown_streams(&view, &sources)
        .iter()
        .map(|shown| shown.stream.track)
        .collect();
    assert_eq!(drawn, [5]);

    // The user's own share is enough to have something to switch to.
    let own_beside = room(vec![(VideoKind::Screen, 7)], vec![jonas.clone()]);
    assert_eq!(wanted_stills(&view, &own_beside), [key(5)]);
    // Alone in the room, the strip has only people.
    let alone = room(Vec::new(), vec![jonas]);
    assert!(wanted_stills(&view, &alone).is_empty());

    // Nobody sees it: another view, a window that is not on the screen.
    let mut hidden = view.clone();
    hidden.shown = false;
    assert!(wanted_stills(&hidden, &sources).is_empty());
    let mut chat = view.clone();
    go(&mut chat, &sources, Command::ShowChat);
    assert!(wanted_stills(&chat, &sources).is_empty());
    // Closed again, the tiles of the room are back.
    go(&mut view, &sources, Command::CloseStream);
    assert_eq!(wanted_stills(&view, &sources), [key(8)]);
}
