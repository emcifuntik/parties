//! What every animation of the interface has to keep to.

use super::*;

const ENTERS: [Enter; 16] = [
    Enter::Fade,
    Enter::Layer,
    Enter::Dialog,
    Enter::MenuBelow,
    Enter::MenuAbove,
    Enter::View,
    Enter::Page,
    Enter::Row,
    Enter::Tile,
    Enter::SidePanel,
    Enter::Notice(NoticeLines::One),
    Enter::Notice(NoticeLines::Two),
    Enter::Notice(NoticeLines::Three),
    Enter::Notice(NoticeLines::Banner),
    Enter::Sheet,
    Enter::StackedPage,
];
const EXITS: [Exit; 15] = [
    Exit::Fade,
    Exit::Linger,
    Exit::Layer,
    Exit::Dialog,
    Exit::MenuBelow,
    Exit::MenuAbove,
    Exit::SidePanel,
    Exit::Notice(NoticeLines::One),
    Exit::Notice(NoticeLines::Two),
    Exit::Notice(NoticeLines::Three),
    Exit::Notice(NoticeLines::Banner),
    Exit::Row(ListRow::RoomMember),
    Exit::Row(ListRow::RoomMemberApart),
    Exit::Row(ListRow::Member),
    Exit::Sheet,
];

#[test]
fn every_keyframe_id_is_its_own() {
    let mut ids: Vec<u16> = all_keyframes()
        .iter()
        .map(|keyframes| keyframes.id.get())
        .collect();
    let count = ids.len();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), count);
}

#[test]
fn every_animation_names_keyframes_the_tree_is_given() {
    let known: Vec<KeyframesId> = all_keyframes()
        .iter()
        .map(|keyframes| keyframes.id)
        .collect();
    for motion in [Motion::Full, Motion::Reduced] {
        for enter in ENTERS {
            if let Some(animation) = motion.enter(enter) {
                assert!(known.contains(&animation.keyframes), "{enter:?}");
            }
        }
        for exit in EXITS {
            if let Some(animation) = motion.exit(exit) {
                assert!(known.contains(&animation.keyframes), "{exit:?}");
            }
        }
    }
}

#[test]
fn nothing_takes_longer_than_the_slowest_step() {
    for motion in [Motion::Full, Motion::Reduced] {
        let enters = ENTERS.into_iter().filter_map(|enter| motion.enter(enter));
        let exits = EXITS.into_iter().filter_map(|exit| motion.exit(exit));
        for animation in enters.chain(exits) {
            let millis = animation.duration.as_millis();
            assert!((100..=u128::from(duration::SLOWER)).contains(&millis));
        }
    }
}

#[test]
fn reduced_motion_only_fades() {
    let fades = [Frames::FadeIn.id(), Frames::FadeOut.id()];
    for enter in ENTERS {
        if let Some(animation) = Motion::Reduced.enter(enter) {
            assert!(fades.contains(&animation.keyframes), "{enter:?}");
            assert_eq!(animation.duration.as_millis(), u128::from(duration::FAST));
        }
    }
    for exit in EXITS {
        if let Some(animation) = Motion::Reduced.exit(exit) {
            assert!(fades.contains(&animation.keyframes), "{exit:?}");
        }
    }
    // What is part of the layout is there, or gone, at once.
    assert!(Motion::Reduced.enter(Enter::SidePanel).is_none());
    assert!(Motion::Reduced.exit(Exit::SidePanel).is_none());
    assert!(
        Motion::Reduced
            .exit(Exit::Notice(NoticeLines::One))
            .is_none()
    );
    assert!(Motion::Reduced.slide().duration.is_zero());
    assert!(!Motion::Full.slide().duration.is_zero());
}

#[test]
fn a_sheet_and_a_stacked_page_are_carried_by_the_toolkit_or_fade_in_place() {
    let slow = Duration::from_millis(duration::SLOW);
    let fast = Duration::from_millis(duration::FAST);
    for enter in [Enter::Sheet, Enter::StackedPage] {
        // Two movements of one element would be added up.
        assert!(Motion::Full.enter(enter).is_none(), "{enter:?}");
        assert!(Motion::Reduced.enter(enter).is_some(), "{enter:?}");
    }
    assert!(Motion::Full.exit(Exit::Sheet).is_none());
    let exit = Motion::Reduced.exit(Exit::Sheet).expect("a fade");
    assert_eq!(exit.duration, fast);
    assert_eq!(Motion::Full.carried(), slow);
    assert!(Motion::Reduced.carried().is_zero());

    // Where the toolkit fades a page by itself it is given the time of a
    // fade, and that of the movement otherwise.
    assert_eq!(Motion::Reduced.stacked(true), fast);
    assert!(Motion::Reduced.stacked(false).is_zero());
    assert_eq!(Motion::Full.stacked(false), slow);
}

/// The largest share of its way a movement covers in one frame of
/// `frame` milliseconds, the first frame included.
fn largest_step(easing: &lurq::animation::Easing, duration: f64, frame: f64) -> f64 {
    let at = |millis: f64| easing.evaluate((millis / duration).min(1.0));
    let frames = (duration / frame).ceil() as u32;
    (0..frames)
        .map(|index| at(f64::from(index + 1) * frame) - at(f64::from(index) * frame))
        .fold(0.0, f64::max)
}

#[test]
fn no_frame_carries_a_movement() {
    // A movement is seen as one when no frame of it holds most of the
    // way: at sixty frames a second none more than a fifth, and a
    // first frame that took fifty milliseconds (the frame after a
    // press renders and lays out anew) no more than two fifths.
    const SIXTY: f64 = 1000.0 / 60.0;
    const SLOW_FIRST: f64 = 50.0;
    let enters = ENTERS
        .into_iter()
        .filter_map(|enter| Motion::Full.enter(enter));
    let exits = EXITS.into_iter().filter_map(|exit| Motion::Full.exit(exit));
    let slide = Motion::Full.slide();
    let all = enters
        .chain(exits)
        .map(|animation| (animation.easing, animation.duration))
        .chain([(slide.easing, slide.duration)]);
    for (easing, duration) in all {
        let millis = duration.as_secs_f64() * 1000.0;
        let step = largest_step(&easing, millis, SIXTY);
        assert!(step <= 0.2, "{easing:?} in {millis} ms: {step}");
        let first = easing.evaluate((SLOW_FIRST / millis).min(1.0));
        assert!(first <= 0.4, "{easing:?} in {millis} ms: {first}");
    }
}
