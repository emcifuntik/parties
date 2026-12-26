//! A voice room in which nobody hears the user, although they did not choose
//! that: where the phone says so, and when it does not.

mod common;

use common::{
    close,
    looks::{SIZES, has_glass_border, has_icon, ink, is_surface, look, texts},
    phone::{Phone, SIZE},
    phone_chat::keyboard,
    room::{IVAN, SARA, acts, fill, is_apart, lose, parts, quiet, shared, tap, watched},
    voice::{NOTICE, at, lists, lists_at},
};
use parties_ui::{
    Command,
    components::icon::Icon,
    fixtures,
    model::{RoomActivity, SelfState, ShellState},
    theme::{Surface, Tokens, tokens::RADIUS_CONTROL},
};

const CHIP: &str = "phone-stream-unheard";
const SAID: &str = "Nobody hears you yet";

/// What the user chose, or a moderator did: then they know why.
const REASONS: [fn(&mut SelfState); 4] = [
    |me| me.muted = true,
    |me| me.deafened = true,
    |me| me.server_muted = true,
    |me| me.server_deafened = true,
];

fn tokens(phone: &Phone) -> Tokens {
    Tokens::for_light(phone.window.model.light())
}

fn hears(state: &mut ShellState) {
    state.me.room.as_mut().unwrap().unheard = false;
}

#[test]
fn the_strip_says_it_and_its_microphone_stays_as_it_is() {
    let mut phone = lists(fixtures::unheard(shared()));
    let tokens = tokens(&phone);
    let place = "phone-strip-place";
    assert_eq!(phone.window.text(place), SAID);
    assert_eq!(ink(&mut phone, place), [tokens.idle]);
    let mic = "phone-strip-mic";
    assert!(has_icon(&mut phone, mic, Icon::Mic, tokens.text));
    phone.press(mic);
    assert_eq!(phone.sent(), [Command::ToggleMute]);
    assert_eq!(phone.window.text(place), "In General");
    phone.press(mic);
    lose(&mut phone);
    let lost = "Connection lost, trying again";
    assert_eq!(phone.window.text(place), lost);
}

#[test]
fn who_chose_it_or_is_held_does_not_read_it() {
    for (index, reason) in REASONS.iter().enumerate() {
        let mut state = fixtures::unheard(shared());
        reason(&mut state.me);
        let mut phone = lists(state.clone());
        assert_eq!(phone.window.text("phone-strip-place"), "In General");
        let mut phone = at(state, SIZE);
        assert!(!phone.exists(NOTICE), "{index}");
        // The line of a moderator stands there instead.
        assert_eq!(phone.exists("phone-held"), index > 1, "{index}");

        let mut state = fixtures::unheard(watched());
        reason(&mut state.me);
        let mut phone = fill(state, SIZE);
        assert!(!phone.exists(CHIP), "{index}");

        let mut state = fixtures::unheard(common::phone_chat::kinds());
        reason(&mut state.me);
        let mut phone = common::phone_chat::open(state);
        phone.safe_area(keyboard(SIZE));
        assert_eq!(phone.window.text("phone-line"), "In voice: General");
    }
}

#[test]
fn it_is_said_over_the_controls_without_a_wait() {
    let mut phone = at(shared(), SIZE);
    assert!(!phone.exists(NOTICE));
    phone.begin(|state| *state = fixtures::unheard(shared()));
    assert_eq!(texts(&phone, NOTICE), [SAID]);
    phone.settle();
    let tokens = tokens(&phone);
    let (_, y, _, height) = phone.bounds(NOTICE);
    assert_eq!(height, 44.0);
    assert!(close(y + height + 8.0, phone.bounds("phone-controls").1));
    let border = tokens.idle_line;
    assert!(has_glass_border(&mut phone, NOTICE, border, RADIUS_CONTROL));
    assert!(has_icon(&mut phone, NOTICE, Icon::Warning, tokens.idle));
    assert_eq!(ink(&mut phone, NOTICE), [tokens.text]);
    // The page is as it was.
    assert!(phone.exists("phone-tile-1") && phone.exists("phone-stream-watch"));
    phone.change(hears);
    assert!(!phone.exists(NOTICE));
}

#[test]
fn the_microphone_is_lit_only_while_the_user_is_heard() {
    let mut phone = at(fixtures::unheard(quiet()), SIZE);
    let tokens = tokens(&phone);
    let looks = |phone: &mut Phone, surface: Surface, color| {
        let surface = Surface {
            radius: RADIUS_CONTROL,
            ..surface
        };
        is_surface(phone, "phone-mic", surface, RADIUS_CONTROL)
            && has_icon(phone, "phone-mic", Icon::Mic, color)
    };
    assert!(looks(&mut phone, tokens.control, tokens.text));
    phone.change(hears);
    assert!(looks(&mut phone, tokens.control_lit, tokens.accent));
    // It is a switch that is on all the same.
    phone.change(|state| *state = fixtures::unheard(quiet()));
    phone.press("phone-mic");
    assert_eq!(phone.sent(), [Command::ToggleMute]);
    assert!(phone.window.model.me().muted);
}

#[test]
fn a_stream_that_fills_the_phone_says_it_all_the_time() {
    let mut state = fixtures::unheard(watched());
    acts(&mut state, SARA, RoomActivity::Speaking);
    let mut phone = fill(state, SIZE);
    let tokens = tokens(&phone);
    // In the place of who speaks.
    assert!(!phone.exists("phone-stream-speaker"));
    let (x, y, _, height) = phone.bounds(CHIP);
    assert_eq!((x, y, height), (12.0, 844.0 - 42.0 - 44.0, 44.0));
    assert_eq!(texts(&phone, CHIP), [SAID]);
    assert_eq!(ink(&mut phone, CHIP), [tokens.text]);
    assert!(has_icon(&mut phone, CHIP, Icon::Warning, tokens.idle));
    let surface = Surface {
        border: tokens.idle_line,
        ..tokens.overlay_chip
    };
    assert!(is_surface(&mut phone, CHIP, surface, RADIUS_CONTROL));
    let mic = "phone-stream-mic";
    assert!(has_icon(&mut phone, mic, Icon::Mic, tokens.text));
    phone.settle();
    assert_eq!(parts(&mut phone), [""; 0]);
    assert!(phone.exists(CHIP), "it stays when the parts go");
    // A tap on it is one on the picture.
    tap(&mut phone, (x + 20.0, y + 20.0));
    assert_eq!(parts(&mut phone).len(), 4);
    assert_eq!(phone.sent(), []);

    phone.begin(hears);
    phone.advance(500);
    assert!(!phone.exists(CHIP) && phone.exists("phone-stream-speaker"));
    assert!(has_icon(&mut phone, mic, Icon::Mic, tokens.accent));
}

#[test]
fn who_writes_reads_it_in_the_head() {
    let mut phone = common::phone_chat::open(fixtures::unheard(common::phone_chat::kinds()));
    phone.safe_area(keyboard(SIZE));
    let tokens = tokens(&phone);
    assert_eq!(phone.window.text("phone-line"), SAID);
    assert_eq!(ink(&mut phone, "phone-line"), [tokens.idle]);
    assert!(phone.exists("phone-head-mic") && !phone.exists("phone-open-members"));
}

#[test]
fn it_fits_every_window() {
    for size in SIZES {
        for (name, state) in [
            ("nobody shares", quiet()),
            ("streams", shared()),
            ("a stream is watched", watched()),
        ] {
            let what = format!("{name} at {size:?}");
            let state = fixtures::unheard(state);
            let mut phone = lists_at(state.clone(), size);
            look(&mut phone, &format!("{what}, the strip"), false);
            let mut phone = at(state, size);
            look(&mut phone, &what, false);
            let line = phone.bounds(NOTICE);
            assert_eq!(line.3, if size.0 > size.1 { 32.0 } else { 44.0 }, "{what}");
            let content = phone.bounds("phone-content");
            assert!(content.1 + content.3 <= line.1 + 0.01, "{what}");
            for id in ["phone-controls", "phone-tabs"] {
                assert!(is_apart(line, phone.bounds(id)), "{what}: {id}");
            }
        }
        let what = format!("filled at {size:?}");
        let mut state = fixtures::unheard(watched());
        acts(&mut state, IVAN, RoomActivity::Speaking);
        let mut phone = fill(state, size);
        look(&mut phone, &what, false);
        let chip = phone.bounds(CHIP);
        for id in ["phone-stream-mic", "phone-stream-sound"] {
            assert!(is_apart(chip, phone.bounds(id)), "{what}: {id}");
        }
        assert!(chip.1 + chip.3 <= size.1 as f32, "{what}");
    }
}

/// lurq keeps the names only for the tools of a test build.
#[cfg(feature = "mcp")]
#[test]
fn it_is_said_to_who_does_not_see_it() {
    let mut phones = [
        (at(fixtures::unheard(shared()), SIZE), NOTICE),
        (fill(fixtures::unheard(watched()), SIZE), CHIP),
    ];
    for (phone, id) in &mut phones {
        let element = phone.window.tree.get_element_by_id_mut(id).expect(id);
        let said = |what: &str| element.description(what).unwrap_or_default();
        assert_eq!(
            (said("a11y_role"), said("a11y_name")),
            ("status".into(), SAID.into())
        );
    }
}
