//! A room, and an iOS that says what a test has it say.

use parties_phone::call::Button;

use super::*;

mod ended_in_ios;

const FIRST: CallId = CallId(1);
const SECOND: CallId = CallId(2);

fn room(name: &str) -> Room {
    Room {
        name: name.to_owned(),
        muted: false,
        may_unmute: true,
    }
}

fn muted(name: &str) -> Room {
    Room {
        muted: true,
        ..room(name)
    }
}

fn muted_by_a_moderator(name: &str) -> Room {
    Room {
        may_unmute: false,
        ..muted(name)
    }
}

/// The call with the orders it gave, and whether they are heeded.
struct Client {
    call: VoiceCall,
    orders: Vec<Order>,
    is_deaf: bool,
}

impl Client {
    fn new() -> Self {
        Self {
            call: VoiceCall::new(true),
            orders: Vec::new(),
            is_deaf: false,
        }
    }

    /// In the room "Lounge", with a call that has its sound.
    fn in_a_call() -> Self {
        let mut client = Self::new();
        client.call.expect(true);
        client.call.show(Some(room("Lounge")));
        client.call.expect(false);
        assert!(client.performs_ours(FIRST, Action::Start).0);
        assert_eq!(client.call.activated(), [Step::Say(Word::Active)]);
        client
    }

    fn performs(&mut self, call: Option<CallId>, action: Action, ours: bool) -> (bool, Vec<Step>) {
        let performed = Performed { call, action, ours };
        let (orders, is_deaf) = (&mut self.orders, self.is_deaf);
        self.call.perform(performed, |order| {
            orders.push(order);
            !is_deaf
        })
    }

    /// The user presses something in iOS, or a telephone call does.
    fn is_told(&mut self, action: Action) -> (bool, Vec<Step>) {
        let call = self.call.call.as_ref().map(|call| call.id);
        self.performs(call, action, false)
    }

    /// iOS carries out what the client asked for.
    fn performs_ours(&mut self, call: CallId, action: Action) -> (bool, Vec<Step>) {
        self.performs(Some(call), action, true)
    }

    fn ordered(&mut self) -> Vec<Order> {
        core::mem::take(&mut self.orders)
    }
}

fn start(call: CallId, name: &str) -> Step {
    Step::Start {
        call,
        name: name.to_owned(),
    }
}

fn describe(call: CallId, name: &str) -> Step {
    Step::Describe {
        call,
        name: name.to_owned(),
    }
}

const NOTHING: [Step; 0] = [];
const OVER: Step = Step::Say(Word::Over);
const OF_THE_SYSTEM: Step = Step::Say(Word::OfTheSystem);
const NOT_ACTIVE: Step = Step::Say(Word::NotActive);

#[test]
fn entering_a_room_starts_a_call_and_the_sound_hears_of_it_first() {
    let mut client = Client::new();
    let on_the_way = client.call.expect(true);
    assert_eq!(on_the_way, [Step::Say(Word::OfTheSystem)]);
    let there = client.call.show(Some(room("Lounge, Night Owls")));
    assert_eq!(there, [start(FIRST, "Lounge, Night Owls")]);
    assert_eq!(client.call.expect(false), NOTHING);
    // A name is told once the call is there.
    let (fulfilled, steps) = client.performs_ours(FIRST, Action::Start);
    assert!(fulfilled);
    let described = describe(FIRST, "Lounge, Night Owls");
    assert_eq!(steps, [Step::Connected(FIRST), described]);
    assert_eq!(client.call.activated(), [Step::Say(Word::Active)]);
    assert_eq!(client.ordered(), []);
}

#[test]
fn a_room_that_is_not_entered_leaves_the_sound_to_the_client() {
    let mut client = Client::new();
    client.call.expect(true);
    assert_eq!(client.call.expect(false), [Step::Say(Word::OfTheClient)]);
}

#[test]
fn leaving_in_the_window_ends_the_call_and_orders_nothing() {
    let mut client = Client::in_a_call();
    let left = client.call.show(None);
    assert_eq!(left, [Step::Say(Word::OfTheClient), Step::End(FIRST)]);
    assert_eq!(client.call.show(None), NOTHING, "asked for once");
    let done = client.performs_ours(FIRST, Action::End);
    assert_eq!(done, (true, vec![]));
    assert_eq!(client.ordered(), []);
    // iOS takes the sound after that.
    assert_eq!(client.call.deactivated(), [Step::Say(Word::NotActive)]);
}

#[test]
fn ending_it_in_ios_leaves_the_room_and_asks_ios_for_nothing() {
    let mut client = Client::in_a_call();
    assert_eq!(client.is_told(Action::End), (true, vec![OVER]));
    assert_eq!(client.ordered(), [Order::Leave]);
    // The room is still there for a moment, and no new call begins for it.
    assert_eq!(client.call.show(Some(muted("Lounge"))), NOTHING);
    let taken = client.call.deactivated();
    assert_eq!(taken, [Step::Say(Word::NotActive)], "and not begun anew");
    assert_eq!(client.call.show(None), [Step::Say(Word::OfTheClient)]);
    // The next one is one like any other.
    let next = client.call.show(Some(room("Den")));
    assert_eq!(next, [Step::Say(Word::OfTheSystem), start(SECOND, "Den")]);
}

#[test]
fn an_order_that_is_not_heeded_fails_the_action() {
    let mut client = Client::in_a_call();
    client.is_deaf = true;
    for action in [Action::End, Action::Mute(true)] {
        assert_eq!(client.is_told(action), (false, vec![]));
    }
    // The call is as it was, and hears the next try.
    client.is_deaf = false;
    client.ordered();
    assert!(client.is_told(Action::Mute(true)).0);
    assert!(client.is_told(Action::End).0);
    assert_eq!(client.ordered(), [Order::Mute, Order::Leave]);
}

#[test]
fn a_mute_in_the_window_is_told_and_does_not_come_back() {
    let mut client = Client::in_a_call();
    for is_muted in [true, false] {
        let room = if is_muted { muted } else { room };
        let told = client.call.show(Some(room("Lounge")));
        assert_eq!(told, [Step::Mute(FIRST, is_muted)]);
        let done = client.performs_ours(FIRST, Action::Mute(is_muted));
        assert_eq!(done, (true, vec![]));
    }
    assert_eq!(client.ordered(), []);
}

#[test]
fn a_mute_the_window_took_back_meanwhile_is_no_order_either() {
    let mut client = Client::in_a_call();
    client.call.show(Some(muted("Lounge")));
    client.call.show(Some(room("Lounge")));
    // iOS performs both late, the first when it is not true any more.
    for is_muted in [true, false] {
        assert!(client.performs_ours(FIRST, Action::Mute(is_muted)).0);
    }
    assert_eq!(client.ordered(), []);
}

#[test]
fn a_mute_in_ios_is_an_order_and_is_not_sent_back() {
    let mut client = Client::in_a_call();
    for (is_muted, order) in [(true, Order::Mute), (false, Order::Unmute)] {
        assert_eq!(client.is_told(Action::Mute(is_muted)), (true, vec![]));
        assert_eq!(client.ordered(), [order]);
        // Something else changes before the room says it.
        let late = if is_muted { room } else { muted };
        let renamed = client.call.show(Some(late("Den")));
        assert!(
            !renamed.contains(&Step::Mute(FIRST, !is_muted)),
            "{renamed:?}"
        );
        let followed = if is_muted { muted } else { room };
        assert_eq!(client.call.show(Some(followed("Den"))), NOTHING);
    }
    // iOS asks for what is already so.
    assert_eq!(client.is_told(Action::Mute(false)), (true, vec![]));
    assert_eq!(client.ordered(), []);
}

#[test]
fn a_moderators_mute_is_shown_and_cannot_be_lifted_in_ios() {
    let mut client = Client::in_a_call();
    let told = client.call.show(Some(muted_by_a_moderator("Lounge")));
    assert_eq!(told, [Step::Mute(FIRST, true)]);
    client.performs_ours(FIRST, Action::Mute(true));
    assert_eq!(client.is_told(Action::Mute(false)), (false, vec![]));
    assert_eq!(client.ordered(), []);
    // The moderator lifts it.
    let told = client.call.show(Some(room("Lounge")));
    assert_eq!(told, [Step::Mute(FIRST, false)]);
}

#[test]
fn who_enters_muted_has_a_muted_call() {
    let mut client = Client::new();
    client.call.show(Some(muted("Lounge")));
    let (_, steps) = client.performs_ours(FIRST, Action::Start);
    let described = describe(FIRST, "Lounge");
    let is_muted = Step::Mute(FIRST, true);
    assert_eq!(steps, [Step::Connected(FIRST), described, is_muted]);
}

#[test]
fn another_room_is_the_same_call_under_another_name() {
    let mut client = Client::in_a_call();
    assert_eq!(client.call.expect(true), NOTHING);
    let moved = client.call.show(Some(room("Den")));
    assert_eq!(moved, [describe(FIRST, "Den")]);
    assert_eq!(client.call.expect(false), NOTHING);
}

#[test]
fn a_reconnect_is_nothing_ios_hears_of() {
    let notice = |text: &str| CallNotice {
        title: "Lounge".to_owned(),
        text: text.to_owned(),
        party: "Night Owls".to_owned(),
        hidden: "In a voice room".to_owned(),
        microphone: Some(button(Order::Mute)),
        leave: button(Order::Leave),
        channel: String::new(),
    };
    let mut client = Client::new();
    client.call.show(Some(Room::of(&notice("Night Owls"))));
    let (_, steps) = client.performs_ours(FIRST, Action::Start);
    assert!(steps.contains(&describe(FIRST, "Lounge, Night Owls")));
    for text in ["Reconnecting…", "Night Owls"] {
        let told = client.call.show(Some(Room::of(&notice(text))));
        assert_eq!(told, NOTHING);
    }
}

fn button(order: Order) -> Button {
    Button {
        order,
        label: String::new(),
    }
}

#[test]
fn a_room_is_what_its_notice_says() {
    let notice = |title: &str, party: &str, microphone| {
        let microphone: Option<Order> = microphone;
        Room::of(&CallNotice {
            title: title.to_owned(),
            text: String::new(),
            party: party.to_owned(),
            hidden: "In a voice room".to_owned(),
            microphone: microphone.map(button),
            leave: button(Order::Leave),
            channel: String::new(),
        })
    };
    // A room without a name yet, and nothing with a name.
    let names = [("Lounge", ""), ("", "Night Owls"), (" ", "")];
    let shown = names.map(|(title, party)| notice(title, party, None).name);
    assert_eq!(shown, ["Lounge", "Night Owls", "In a voice room"]);
    let mute = |microphone| {
        let room = notice("Lounge", "", microphone);
        (room.muted, room.may_unmute)
    };
    assert_eq!(mute(Some(Order::Mute)), (false, true));
    assert_eq!(mute(Some(Order::Unmute)), (true, true));
    assert_eq!(mute(None), (true, false));
}

#[test]
fn a_call_ios_refuses_leaves_the_user_in_the_room_with_the_sound_of_the_client() {
    let mut client = Client::new();
    client.call.show(Some(room("Lounge")));
    let refused = client.call.refused(FIRST, Action::Start);
    assert_eq!(refused, [Step::Say(Word::OfTheClient)]);
    assert_eq!(client.ordered(), []);
    // This room is not tried again, whatever changes in it.
    assert_eq!(client.call.show(Some(muted("Lounge"))), NOTHING);
    assert_eq!(client.call.activated(), NOTHING);
    // The next one is.
    assert_eq!(client.call.show(None), NOTHING);
    let next = client.call.show(Some(room("Den")));
    assert_eq!(next.last(), Some(&start(SECOND, "Den")));
}

#[test]
fn a_call_that_did_not_start_in_time_is_over_and_the_room_is_not() {
    let mut client = Client::new();
    client.call.show(Some(room("Lounge")));
    let performed = Performed {
        call: Some(FIRST),
        action: Action::Start,
        ours: true,
    };
    let over = client.call.timed_out(performed);
    assert_eq!(over, [Step::Over(FIRST), Step::Say(Word::OfTheClient)]);
    assert_eq!(client.ordered(), []);
}

#[test]
fn an_end_ios_refuses_is_told_and_does_not_block_the_next_call() {
    let mut client = Client::in_a_call();
    client.call.show(None);
    let over = client.call.refused(FIRST, Action::End);
    assert_eq!(over, [Step::Over(FIRST)]);
    let next = client.call.show(Some(room("Den")));
    assert_eq!(next.last(), Some(&start(SECOND, "Den")));
}

#[test]
fn a_reset_leaves_the_room() {
    let mut client = Client::in_a_call();
    let mut ordered = None;
    let steps = client.call.reset(|order| {
        ordered = Some(order);
        true
    });
    assert_eq!((ordered, steps), (Some(Order::Leave), vec![OVER]));
    // What is performed for the forgotten call fails.
    assert!(!client.performs_ours(FIRST, Action::Mute(true)).0);
    assert_eq!(client.call.show(None), [Step::Say(Word::OfTheClient)]);
    // In no room there is nothing to leave.
    let nothing = client.call.reset(|_| panic!("nobody is anywhere"));
    assert_eq!(nothing, NOTHING);
}

#[test]
fn a_reset_changes_nothing_for_a_room_without_a_call() {
    // iOS refused its call, and the client has the sound.
    let mut client = Client::new();
    client.call.show(Some(room("Lounge")));
    client.call.refused(FIRST, Action::Start);
    let nothing = client.call.reset(|_| panic!("the room goes on"));
    assert_eq!(nothing, NOTHING);
    assert_eq!(client.call.show(Some(muted("Lounge"))), NOTHING);
    // The call was ended in iOS, and the next room is on its way.
    let mut client = Client::in_a_call();
    client.is_told(Action::End);
    client.call.expect(true);
    let nothing = client
        .call
        .reset(|_| panic!("the next room is not to be left"));
    assert_eq!(nothing, NOTHING);
    let next = client.call.show(Some(room("Den")));
    assert_eq!(next, [start(SECOND, "Den")]);
}

#[test]
fn a_telephone_call_stops_the_sound_and_not_the_room() {
    let mut client = Client::in_a_call();
    let held = client.is_told(Action::Hold(true));
    assert_eq!(held, (true, vec![Step::Say(Word::NotActive)]));
    assert_eq!(client.call.deactivated(), [Step::Say(Word::NotActive)]);
    // The window still changes it, and the sound stays away.
    let told = client.call.show(Some(muted("Lounge")));
    assert_eq!(told, [Step::Mute(FIRST, true)]);

    let back = client.is_told(Action::Hold(false));
    assert_eq!(back, (true, vec![Step::Say(Word::OfTheSystem)]));
    assert_eq!(client.call.activated(), [Step::Say(Word::Active)]);
    assert_eq!(client.ordered(), [], "the server hears nothing of it");
}

#[test]
fn a_call_that_stays_on_hold_after_the_other_ended_is_taken_back() {
    let mut client = Client::in_a_call();
    assert_eq!(client.call.others_ended(), NOTHING);
    client.is_told(Action::Hold(true));
    assert_eq!(client.call.others_ended(), [Step::TakeBack(FIRST)]);
    let back = client.performs_ours(FIRST, Action::Hold(false));
    assert_eq!(back, (true, vec![Step::Say(Word::OfTheSystem)]));
    assert_eq!(client.call.others_ended(), NOTHING);
}

/// On hold after a telephone call, and iOS refused to take it back.
fn left_on_hold() -> Client {
    let mut client = Client::in_a_call();
    client.call.others_go_on();
    client.is_told(Action::Hold(true));
    assert_eq!(client.call.others_ended(), [Step::TakeBack(FIRST)]);
    assert_eq!(client.call.refused(FIRST, Action::Hold(false)), NOTHING);
    client
}

#[test]
fn a_call_ios_leaves_on_hold_is_asked_for_again_when_the_user_does_something() {
    let occasions: [fn(&mut Client) -> Vec<Step>; 3] = [
        |client| client.call.came_to_the_front(),
        |client| client.call.expect(true),
        |client| client.call.show(Some(room("Den"))),
    ];
    for occasion in occasions {
        let mut client = left_on_hold();
        // Nothing the user did about where they are.
        let told = client.call.show(Some(muted("Lounge")));
        assert_eq!(told, [Step::Mute(FIRST, true)]);
        assert_eq!(occasion(&mut client).last(), Some(&Step::TakeBack(FIRST)));
        // Once for each refusal.
        assert_eq!(client.call.came_to_the_front(), NOTHING);
        client.call.refused(FIRST, Action::Hold(false));
        assert_eq!(client.call.came_to_the_front(), [Step::TakeBack(FIRST)]);
        let back = client.performs_ours(FIRST, Action::Hold(false));
        assert_eq!(back, (true, vec![OF_THE_SYSTEM]));
        assert_eq!(client.call.came_to_the_front(), NOTHING);
    }
}

#[test]
fn a_call_on_hold_is_not_asked_for_while_another_call_goes_on() {
    let mut client = left_on_hold();
    client.call.others_go_on();
    assert_eq!(client.call.came_to_the_front(), NOTHING);
    assert_eq!(client.call.others_ended(), [Step::TakeBack(FIRST)]);
    // Nor when the refusal comes after the other call began.
    client.call.others_go_on();
    client.call.refused(FIRST, Action::Hold(false));
    assert_eq!(client.call.came_to_the_front(), NOTHING);
    // A call that is left is not taken back.
    let mut client = left_on_hold();
    let left = client.call.show(None);
    assert_eq!(left, [Step::Say(Word::OfTheClient), Step::End(FIRST)]);
}

#[test]
fn a_call_ios_never_ends_does_not_silence_the_next_room() {
    for held in [false, true] {
        let mut client = Client::in_a_call();
        if held {
            client.is_told(Action::Hold(true));
        }
        client.call.show(None);
        // iOS agreed, and never has us perform it. The sound is told to wait
        // for the system, which has an end, and not that nobody has it.
        assert_eq!(client.call.expect(true), [OF_THE_SYSTEM]);
        assert_eq!(client.call.show(Some(room("Den"))), NOTHING);
        assert_eq!(client.call.expect(false), NOTHING);
        assert_eq!(client.call.deactivated(), [NOT_ACTIVE, OF_THE_SYSTEM]);
        let held_late = client.is_told(Action::Hold(true));
        assert_eq!(held_late, (true, vec![NOT_ACTIVE, OF_THE_SYSTEM]));
    }
}

#[test]
fn a_call_that_is_left_on_hold_does_not_silence_the_next() {
    let mut client = Client::in_a_call();
    client.is_told(Action::Hold(true));
    // From the window, on the way to a room of another party.
    client.call.show(None);
    client.performs_ours(FIRST, Action::End);
    let next = client.call.expect(true);
    assert_eq!(next, [Step::Say(Word::OfTheSystem)]);
    // And when the end came from iOS, and the next room was pressed before.
    let mut client = Client::in_a_call();
    client.is_told(Action::Hold(true));
    client.call.expect(true);
    client.is_told(Action::End);
    let next = client.call.show(None);
    assert_eq!(next, [Step::Say(Word::OfTheSystem)]);
}

#[test]
fn a_sound_that_ios_takes_without_a_word_is_waited_for_again() {
    let mut client = Client::in_a_call();
    let words = [Word::NotActive, Word::OfTheSystem].map(Step::Say);
    assert_eq!(client.call.deactivated(), words);
}

#[test]
fn a_room_that_is_entered_while_the_last_call_ends_waits_for_the_end() {
    let mut client = Client::in_a_call();
    client.call.show(None);
    let next = client.call.show(Some(muted("Den")));
    assert_eq!(next, [Step::Say(Word::OfTheSystem)], "not a second call");
    // The sound of the first call ends, and that is not the end of the wait.
    let words = [Word::NotActive, Word::OfTheSystem].map(Step::Say);
    assert_eq!(client.call.deactivated(), words);
    let ended = client.performs_ours(FIRST, Action::End);
    assert_eq!(ended, (true, vec![start(SECOND, "Den")]));
    let (started, steps) = client.performs_ours(SECOND, Action::Start);
    assert!(started);
    assert_eq!(steps.last(), Some(&Step::Mute(SECOND, true)));
    // What is late about the first call is about no call.
    assert!(!client.performs_ours(FIRST, Action::Mute(false)).0);
}

#[test]
fn a_room_that_is_left_before_its_call_began_ends_that() {
    let mut client = Client::new();
    client.call.show(Some(room("Lounge")));
    let left = client.call.show(None);
    assert_eq!(left, [Step::Say(Word::OfTheClient), Step::End(FIRST)]);
    // Both are performed in their order.
    assert_eq!(client.performs_ours(FIRST, Action::Start), (true, vec![]));
    assert_eq!(client.performs_ours(FIRST, Action::End), (true, vec![]));
    // Or iOS refuses the first, and the next room is not refused with it.
    client.call.show(Some(room("Lounge")));
    client.call.show(None);
    client.call.show(Some(room("Den")));
    let next = client.call.refused(SECOND, Action::Start);
    assert_eq!(next, [start(CallId(3), "Den")]);
    assert_eq!(client.call.refused(SECOND, Action::End), NOTHING);
}

#[test]
fn after_the_end_of_the_client_everything_fails() {
    let mut client = Client::in_a_call();
    assert_eq!(client.call.stop(), [Step::Over(FIRST)]);
    for action in [Action::End, Action::Mute(true), Action::Hold(true)] {
        let answer = client.performs(Some(FIRST), action, false);
        assert_eq!(answer, (false, vec![]));
    }
    assert_eq!(client.ordered(), []);
    assert_eq!(client.call.activated(), NOTHING);
    let later = client.call.show(Some(room("Den")));
    assert!(!later.iter().any(|step| matches!(step, Step::Start { .. })));
    assert_eq!(client.call.stop(), NOTHING);
}

#[test]
fn where_ios_is_not_told_of_calls_nothing_is_ever_done() {
    let mut call = VoiceCall::new(false);
    assert_eq!(call.expect(true), NOTHING);
    assert_eq!(call.show(Some(room("Lounge"))), NOTHING);
    assert_eq!(call.show(Some(muted("Den"))), NOTHING);
    assert_eq!(call.show(None), NOTHING);
    assert_eq!(call.stop(), NOTHING);
}
