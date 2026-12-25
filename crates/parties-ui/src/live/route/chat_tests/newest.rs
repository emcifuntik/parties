//! The way down to the newest message: what the user has not seen of the
//! chat, and how they get there.

use super::reading::read_marker;
use super::*;
use crate::model::Unseen;

/// The messages 1 to `newest` in #general: number 4 is a notice of the
/// party, 5 the user's own, the others somebody else's.
fn rows(newest: u64) -> Vec<ChatMessage> {
    let mut rows: Vec<ChatMessage> = (1..=newest)
        .map(|id| message(id, if id == 5 { ME } else { JONAS }, "hello"))
        .collect();
    if let Some(notice) = rows.get_mut(3) {
        notice.system = Some(v2::SystemNotice {
            kind: Some(system_notice::Kind::MemberJoined(v2::MemberJoinedNotice {
                user_id: JONAS,
                ..Default::default()
            })),
        });
    }
    rows
}

fn came(sources: &mut Sources, rows: Vec<ChatMessage>, newest: u64) {
    data(sources).chats.insert(GENERAL, chat(GENERAL, rows));
    read_marker(sources, 3, newest);
}

/// The user is at the third message, further up than the end.
fn further_up() -> (Sources, ViewState) {
    let (mut sources, mut view) = talking(rows(3));
    read_marker(&mut sources, 3, 3);
    end_in_view(&mut view, &sources, false);
    assert_eq!(shown(&sources, &view).unseen, Unseen::Nothing);
    (sources, view)
}

fn end_in_view(view: &mut ViewState, sources: &Sources, in_view: bool) {
    let channel = ChannelId(GENERAL);
    go(view, sources, Command::ChatEndInView { channel, in_view });
    chat_upkeep(view, sources);
}

/// The window of the chat is moved back in time, or reaches the end again.
fn far_back(sources: &mut Sources, far: bool) {
    let window = data(sources).chats.get_mut(&GENERAL).unwrap();
    window.has_newer = far;
}

/// A press on the button, and what the turn it causes asks of the engine.
fn presses(view: &mut ViewState, sources: &Sources) -> Vec<Effect> {
    let mut effects = go(view, sources, Command::ShowNewestMessages);
    effects.extend(chat_upkeep(view, sources));
    effects
}

#[test]
fn what_others_wrote_since_the_end_was_in_view_is_counted() {
    let (mut sources, mut view) = further_up();
    let mut count = |sources: &mut Sources, rows: Vec<ChatMessage>, newest: u64| {
        came(sources, rows, newest);
        chat_upkeep(&mut view, sources);
        shown(sources, &view).unseen
    };
    // Neither a notice of the party nor the user's own from elsewhere.
    assert_eq!(count(&mut sources, rows(4), 4), Unseen::Nothing);
    assert_eq!(count(&mut sources, rows(5), 5), Unseen::Nothing);
    assert_eq!(count(&mut sources, rows(6), 6), Unseen::Count(1));
    assert_eq!(
        count(&mut sources, rows(8).split_off(1), 8),
        Unseen::Count(3)
    );
    // An older one is loaded above.
    assert_eq!(count(&mut sources, rows(8), 8), Unseen::Count(3));
    // One is deleted, another edited.
    let mut changed = rows(8);
    changed.remove(6);
    changed[5].text = "changed".to_owned();
    changed[5].edited_at_ms = 5;
    assert_eq!(count(&mut sources, changed, 8), Unseen::Count(2));

    // The end comes into view: they are seen, and what comes at the end is
    // seen as it comes.
    end_in_view(&mut view, &sources, true);
    assert_eq!(shown(&sources, &view).unseen, Unseen::Nothing);
    came(&mut sources, rows(9), 9);
    chat_upkeep(&mut view, &sources);
    end_in_view(&mut view, &sources, false);
    assert_eq!(shown(&sources, &view).unseen, Unseen::Nothing);
}

#[test]
fn a_window_that_ends_before_the_newest_message_knows_only_that_some_came() {
    let (mut sources, mut view) = further_up();
    far_back(&mut sources, true);
    chat_upkeep(&mut view, &sources);
    let chat = shown(&sources, &view);
    assert!(chat.has_newer);
    assert_eq!(chat.unseen, Unseen::Nothing);
    read_marker(&mut sources, 3, 40);
    chat_upkeep(&mut view, &sources);
    assert_eq!(shown(&sources, &view).unseen, Unseen::Unknown);
    // The user wrote the newest one on another device: they have read it,
    // and all before it.
    read_marker(&mut sources, 41, 41);
    chat_upkeep(&mut view, &sources);
    assert_eq!(shown(&sources, &view).unseen, Unseen::Nothing);
    read_marker(&mut sources, 41, 42);
    chat_upkeep(&mut view, &sources);
    assert_eq!(shown(&sources, &view).unseen, Unseen::Unknown);
    // The end of such a window is not the end of the chat.
    end_in_view(&mut view, &sources, true);
    assert_eq!(shown(&sources, &view).unseen, Unseen::Unknown);
}

#[test]
fn a_press_goes_to_the_end_of_what_is_there() {
    let (mut sources, mut view) = further_up();
    came(&mut sources, rows(8), 8);
    chat_upkeep(&mut view, &sources);
    view.highlighted = Some(2);
    let returns = shown(&sources, &view).end.returns;
    // Nothing is fetched; what was not seen is read.
    let effects = presses(&mut view, &sources);
    assert_eq!(the_call(&effects), &ChatCall::MarkRead(8));
    let chat = shown(&sources, &view);
    assert!(chat.end.in_view);
    assert_eq!(chat.end.returns, returns + 1);
    assert_eq!((chat.unseen, chat.highlighted), (Unseen::Nothing, None));
}

#[test]
fn newest_messages_that_are_not_there_are_fetched_before_the_list_moves() {
    let (mut sources, mut view) = further_up();
    far_back(&mut sources, true);
    read_marker(&mut sources, 3, 8);
    chat_upkeep(&mut view, &sources);
    let returns = shown(&sources, &view).end.returns;
    let effects = presses(&mut view, &sources);
    assert_eq!(the_call(&effects), &ChatCall::JumpToLatest);
    // The button stays, and a second press does nothing.
    assert!(presses(&mut view, &sources).is_empty());
    let chat = shown(&sources, &view);
    assert!(chat.has_newer && !chat.end.in_view);
    assert_eq!((chat.unseen, chat.end.returns), (Unseen::Unknown, returns));

    // They are there: the list goes to its end.
    came(&mut sources, rows(8), 8);
    let effects = chat_upkeep(&mut view, &sources);
    assert_eq!(the_call(&effects), &ChatCall::MarkRead(8));
    let chat = shown(&sources, &view);
    assert!(chat.end.in_view && !chat.has_newer);
    assert_eq!(
        (chat.unseen, chat.end.returns),
        (Unseen::Nothing, returns + 1)
    );
    // Once.
    chat_upkeep(&mut view, &sources);
    assert_eq!(shown(&sources, &view).end.returns, returns + 1);
}

#[test]
fn a_page_on_its_way_is_waited_for() {
    let (mut sources, mut view) = further_up();
    far_back(&mut sources, true);
    let loading = |sources: &mut Sources, loading: bool| {
        data(sources).chats.get_mut(&GENERAL).unwrap().loading = loading;
    };
    loading(&mut sources, true);
    assert!(presses(&mut view, &sources).is_empty());
    loading(&mut sources, false);
    let effects = chat_upkeep(&mut view, &sources);
    assert_eq!(the_call(&effects), &ChatCall::JumpToLatest);
    assert!(chat_upkeep(&mut view, &sources).is_empty());
}

#[test]
fn newest_messages_that_do_not_come_are_told_and_can_be_asked_for_again() {
    let (mut sources, mut view) = further_up();
    far_back(&mut sources, true);
    presses(&mut view, &sources);
    let failed = ChatDone::NotAtNewest(ChatError::Request(RequestError::TimedOut));
    done(&mut view, &sources, failed);
    let [(said, ToastKind::Failed)] = texts(&view)[..] else {
        panic!("one notice of a failure: {:?}", texts(&view));
    };
    assert!(said.contains(msg::failed_go_newest()), "{said}");
    let chat = shown(&sources, &view);
    assert!(chat.has_newer && !chat.end.in_view, "the button stays");
    let effects = presses(&mut view, &sources);
    assert_eq!(the_call(&effects), &ChatCall::JumpToLatest);
}

/// Who goes to another message meanwhile stays there when the newest ones
/// are in the window.
#[test]
fn a_jump_to_another_message_ends_the_way_down() {
    let (mut sources, mut view) = further_up();
    far_back(&mut sources, true);
    presses(&mut view, &sources);
    go(&mut view, &sources, Command::JumpToMessage(MessageId(2)));
    far_back(&mut sources, false);
    chat_upkeep(&mut view, &sources);
    assert!(!shown(&sources, &view).end.in_view);
}
