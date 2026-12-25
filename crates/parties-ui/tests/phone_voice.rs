//! "Voice and audio": how loud the user has to be, what the microphone hears
//! now, and that nothing listens to it once the page is left, by any way.

mod common;

use common::{
    entrance,
    looks::{SIZES, cut, fills, has_icon, ids, ink, look, restless, texts},
    own::{go_to, me, page, page_at},
    phone::Phone,
    room,
};
use lurq::node::color::Color;
use parties_ui::{
    Command,
    components::icon::Icon,
    fixtures::{self, NIGHT_SHIFT, Pictures},
    model::{SettingsPage, ShellState, View, VoiceSettings},
    theme::Tokens,
};

const LISTENS: Command = Command::ShowSettingsPage(SettingsPage::VoiceAndAudio);
const NOISE: &str = "phone-noise";
const PARTS: [&str; 3] = ["phone-level-quiet", "phone-level-heard", "phone-level-rest"];

fn tokens(phone: &Phone) -> Tokens {
    Tokens::for_light(phone.window.model.light())
}

/// Whether the state says that the microphone is to be listened to, as the
/// live core reads it.
fn listens(phone: &Phone) -> bool {
    let model = &phone.window.model;
    model.switcher().view == View::Settings
        && model.settings_page() == SettingsPage::VoiceAndAudio
        && !model.onboarding_shown()
}

fn slide(phone: &mut Phone, id: &str, by: f32) {
    let (x, y, width, height) = phone.bounds(id);
    let (from, y) = (x + width / 2.0, y + height / 2.0);
    phone.swipe((from, y), (from + by, y));
}

#[test]
fn both_sliders_set_what_they_say() {
    let mut phone = page(me(), "voice");
    assert_eq!(phone.title(), "Voice and audio");
    let model = phone.window.model.clone();
    let before = (model.voice().sensitivity_db, model.voice().output_volume);
    let value = |phone: &mut Phone, id: &str| phone.window.text(&format!("{id}-value"));
    let decibels = |db: i32| format!("{db} dB");
    assert_eq!(value(&mut phone, "phone-sensitivity"), decibels(before.0));
    assert_eq!(
        value(&mut phone, "phone-output-volume"),
        format!("{}%", before.1)
    );
    slide(&mut phone, "phone-sensitivity", 60.0);
    slide(&mut phone, "phone-output-volume", -60.0);
    let after = (
        model.sensitivity_signal().get(),
        model.output_volume_signal().get(),
    );
    assert!(
        after.0 > before.0 + 5 && after.1 < before.1 - 5,
        "{after:?}"
    );
    assert_eq!(value(&mut phone, "phone-sensitivity"), decibels(after.0));
    assert_eq!(
        value(&mut phone, "phone-output-volume"),
        format!("{}%", after.1)
    );
    assert_eq!(phone.title(), "Voice and audio");
}

/// The parts of the bar of the level: which, how wide, in what colour.
fn level(phone: &mut Phone) -> Vec<(&'static str, f32, Color)> {
    let there: Vec<_> = PARTS.into_iter().filter(|id| phone.exists(id)).collect();
    let part = |id| {
        let bounds = phone.bounds(id);
        let color = common::looks::fills(phone, id, (bounds.2, bounds.3));
        (id, bounds.2, color[0])
    };
    there.into_iter().map(part).collect()
}

#[test]
fn the_level_is_lit_from_where_the_user_is_heard() {
    let mut state = me();
    state.voice.sensitivity_db = VoiceSettings::METER_FLOOR_DB / 2;
    state.voice.input_level = 0.25;
    let mut phone = page(state, "voice");
    let tokens = tokens(&phone);
    let (x, _, width, height) = phone.bounds("phone-sensitivity");
    assert_eq!(height, 44.0);
    // The scale is that of the knob, whose middle never reaches the edge.
    let scale = width - 22.0;
    let quiet = level(&mut phone);
    assert_eq!(quiet.len(), 2);
    assert_eq!((quiet[0].0, quiet[0].2), (PARTS[0], tokens.text_muted));
    assert!((quiet[0].1 - scale / 4.0).abs() < 1.0);
    assert_eq!(phone.bounds(PARTS[0]).0, x + 11.0);
    assert_eq!(phone.bounds(PARTS[0]).3, 4.0);

    phone.change(|state| state.voice.input_level = 0.75);
    let loud = level(&mut phone);
    let [quiet, heard, _] = loud.as_slice() else {
        panic!("{loud:?}");
    };
    assert!((quiet.1 - scale / 2.0).abs() < 1.0, "{loud:?}");
    assert!((heard.1 - scale / 4.0).abs() < 1.0, "{loud:?}");
    assert_eq!((quiet.2, heard.2), (tokens.text_muted, tokens.accent));
    phone.change(|state| state.voice.input_level = 0.0);
    assert_eq!(level(&mut phone).len(), 1);

    // A level that stays draws nothing anew.
    for level in [0.0, 0.4] {
        phone.change(|state| state.voice.input_level = level);
        phone.begin(|state| state.voice.input_level = level);
        assert_eq!(restless(&mut phone), 0, "at {level}");
    }
}

#[test]
fn a_test_says_what_is_heard_and_how_to_stop_it() {
    let mut phone = page(me(), "voice");
    let tokens = tokens(&phone);
    let row = "phone-test-microphone";
    phone.sent();
    assert_eq!(texts(&phone, row), ["Test microphone"]);
    phone.press(row);
    assert_eq!(phone.sent(), [Command::TestMicrophone]);
    let running = ["Stop test", "You hear your microphone. Use headphones."];
    assert_eq!(texts(&phone, row), running);
    assert_eq!(ink(&mut phone, row)[0], tokens.accent);
    assert!(common::looks::has_icon(
        &mut phone,
        row,
        Icon::Mic,
        tokens.accent
    ));
    phone.press(row);
    assert_eq!(phone.sent(), [Command::TestMicrophone]);
    assert_eq!(texts(&phone, row), ["Test microphone"]);
}

#[test]
fn noise_suppression_is_a_switch_over_the_test() {
    let mut phone = page(me(), "voice");
    let tokens = tokens(&phone);
    let hint = "Removes keyboard and background noise. May cut whispers and music.";
    assert_eq!(texts(&phone, NOISE), ["Noise suppression", hint]);
    assert_eq!(ink(&mut phone, NOISE), [tokens.text, tokens.text_muted]);
    assert!(has_icon(
        &mut phone,
        NOISE,
        Icon::Noise,
        tokens.text_secondary
    ));
    // In one panel with the test, and a line of one between them.
    let (row, test) = (phone.bounds(NOISE), phone.bounds("phone-test-microphone"));
    assert_eq!((row.0, row.2), (test.0, test.2));
    assert_eq!(test.1, row.1 + row.3 + 1.0);

    let was_on = phone.window.model.voice().noise_suppression;
    phone.sent();
    for on in [!was_on, was_on] {
        // The whole row is the target.
        phone.tap((row.0 + 20.0, row.1 + 6.0));
        assert_eq!(phone.sent(), [Command::SetNoiseSuppression(on)]);
        let track = if on {
            tokens.accent
        } else {
            tokens.switch_track
        };
        assert_eq!(fills(&mut phone, NOISE, (52.0, 32.0)), [track]);
    }
}

/// So the user hears what it does.
#[test]
fn noise_suppression_is_switched_during_a_test_and_without_a_microphone() {
    let mut phone = page(me(), "voice");
    let was_on = phone.window.model.voice().noise_suppression;
    phone.press("phone-test-microphone");
    phone.sent();
    phone.press(NOISE);
    assert_eq!(phone.sent(), [Command::SetNoiseSuppression(!was_on)]);
    let voice = phone.window.model.voice();
    assert!(voice.microphone_test, "the test goes on");
    assert_eq!(voice.noise_suppression, !was_on);

    let mut state = me();
    state.voice.no_microphone = true;
    let mut phone = page(state, "voice");
    assert!(!phone.window.has_class(NOISE, "dim"));
    phone.sent();
    phone.press(NOISE);
    assert_eq!(phone.sent(), [Command::SetNoiseSuppression(!was_on)]);
}

#[test]
fn keys_go_through_the_page_from_the_top_down() {
    let mut phone = page(me(), "voice");
    while phone.window.focused().as_deref() != Some("phone-back") {
        phone.window.key("Tab");
    }
    let mut order = Vec::new();
    for _ in 0..4 {
        phone.window.key("Tab");
        order.extend(phone.window.focused());
    }
    let expected = [
        "phone-sensitivity",
        "phone-output-volume",
        NOISE,
        "phone-test-microphone",
    ];
    assert_eq!(order, expected);
}

#[test]
fn the_page_fits_every_window_during_a_test() {
    for size in SIZES {
        for wide in [false, true] {
            let mut phone = page_at(me(), "voice", size);
            if wide {
                phone.wider_texts();
            }
            phone.change(|state| state.voice.microphone_test = true);
            look(&mut phone, "voice and audio", false);
            assert_eq!(cut(&phone), [] as [String; 0], "{size:?}");
            let (x, _, width, _) = phone.bounds(NOISE);
            assert!(x + width <= size.0 as f32, "{size:?}");
        }
    }
}

#[test]
fn without_a_microphone_nothing_is_set_and_nothing_tested() {
    for why in [VoiceSettings::no_microphone(), "Microphone not allowed"] {
        let mut state = me();
        state.voice.no_microphone = true;
        state.voice.input_level = 0.5;
        why.clone_into(&mut state.voice.input_device);
        let mut phone = page(state, "voice");
        let danger = tokens(&phone).danger_label;
        assert_eq!(texts(&phone, "phone-no-microphone"), [why]);
        assert_eq!(ink(&mut phone, "phone-no-microphone"), [danger]);
        let slider = phone.bounds("phone-sensitivity").1;
        assert!(phone.bounds("phone-no-microphone").1 < slider);
        assert_eq!(level(&mut phone).len(), 1, "nothing is heard");
        let model = phone.window.model.clone();
        let before = model.sensitivity_signal().get();
        slide(&mut phone, "phone-sensitivity", 80.0);
        assert_eq!(model.sensitivity_signal().get(), before);
        phone.sent();
        phone.press("phone-test-microphone");
        assert_eq!(phone.sent(), []);
        assert!(phone.window.has_class("phone-test-microphone", "dim"));
        // What is heard of others is not the microphone's.
        let volume = model.output_volume_signal().get();
        slide(&mut phone, "phone-output-volume", 60.0);
        assert!(model.output_volume_signal().get() > volume);
    }
}

/// Leaving the page is told to the state, which ends the level and the test:
/// that it does is a test of `live/route`.
#[test]
fn the_microphone_is_listened_to_only_on_the_page() {
    type Way = (&'static str, fn(&mut Phone));
    let ways: [Way; 5] = [
        ("back", |phone| {
            phone.back();
        }),
        ("the button that leads back", |phone| {
            phone.press("phone-back")
        }),
        ("a finger from the edge", |phone| {
            phone.swipe((2.0, 400.0), (380.0, 400.0));
        }),
        ("the tab again", |phone| phone.press("phone-tab-you")),
        ("another tab", |phone| phone.press("phone-tab-parties")),
    ];
    for (what, leave) in ways {
        let mut phone = Phone::new(me());
        phone.press("phone-tab-you");
        assert!(!listens(&phone), "{what}");
        phone.sent();
        go_to(&mut phone, "voice");
        assert_eq!(phone.sent(), [LISTENS]);
        assert!(listens(&phone));
        phone.press("phone-test-microphone");
        leave(&mut phone);
        assert!(!listens(&phone), "{what}");
    }
}

#[test]
fn another_tab_that_comes_back_to_the_page_listens_again() {
    let mut phone = page(me(), "voice");
    phone.press("phone-tab-parties");
    assert!(!listens(&phone));
    phone.press("phone-tab-you");
    assert_eq!(phone.title(), "Voice and audio");
    assert!(listens(&phone));
}

/// A question about a key, a link that was opened, the first start: each lies
/// over the page, which stays as it is under it.
#[test]
fn a_page_of_the_whole_window_ends_it_and_gives_it_back() {
    for (what, over) in entrance::pages() {
        let mut phone = page(me(), "voice");
        assert!(listens(&phone));
        let back = phone.window.model.snapshot();
        let show = |state: &mut ShellState| {
            state.join.clone_from(&over.join);
            state.trust.clone_from(&over.trust);
            state.crop.clone_from(&over.crop);
            state.onboarding.clone_from(&over.onboarding);
        };
        phone.change(show);
        assert!(phone.exists(what));
        assert!(!listens(&phone), "under {what}");
        phone.change(|state| {
            state.join.clone_from(&back.join);
            state.trust.clone_from(&back.trust);
            state.crop.clone_from(&back.crop);
            state.onboarding.clone_from(&back.onboarding);
        });
        assert_eq!(phone.title(), "Voice and audio", "after {what}");
        assert!(listens(&phone), "after {what}");
    }
}

/// A stream fills the phone from the room, which is a tap on the strip away.
#[test]
fn a_stream_that_fills_the_phone_ends_it() {
    let mut phone = Phone::new(room::watched());
    phone.press("phone-tab-you");
    go_to(&mut phone, "voice");
    phone.press("phone-test-microphone");
    assert!(listens(&phone));
    // While the page is in front the stream stays where it is.
    phone.change(|state| *state = room::filled(state.clone()));
    assert!(!phone.exists("phone-stream-ground"));
    assert!(listens(&phone));
    phone.press("phone-strip-room");
    assert!(phone.exists("phone-stream-ground"));
    assert!(!listens(&phone));
}

#[test]
fn a_party_that_comes_to_the_front_ends_it() {
    let mut phone = page(fixtures::glass_shell(&Pictures::none()), "voice");
    assert!(listens(&phone));
    phone.change(|state| state.switcher.view = View::Party(NIGHT_SHIFT));
    assert_ne!(phone.title(), "Voice and audio");
    assert!(!listens(&phone));
}

#[test]
fn the_page_offers_nothing_a_phone_does_by_itself() {
    let phone = page(me(), "voice");
    let words = texts(&phone, "phone-content");
    for text in ["Input mode", "Echo cancellation", "Input device"] {
        assert!(!words.iter().any(|word| word == text), "{text}");
    }
    assert!(ids(&phone, "voice-").is_empty());
}
