//! What counts as read, and where the "new messages" rule lies.

use super::*;

/// The messages the chat shows, by number, with a 0 for the "new messages"
/// rule.
fn kinds(sources: &Sources, view: &ViewState) -> Vec<u64> {
    shown(sources, view)
        .items
        .iter()
        .filter_map(|item| match item {
            ChatItem::Message(message) => Some(message.id.0),
            ChatItem::NewMessages => Some(0),
            _ => None,
        })
        .collect()
}

/// What the panel says when its end comes into view, or leaves it.
fn end_in_view(view: &mut ViewState, sources: &Sources, in_view: bool) -> Vec<Effect> {
    let channel = ChannelId(GENERAL);
    let effects = go(view, sources, Command::ChatEndInView { channel, in_view });
    assert!(effects.is_empty(), "it is only told: {effects:?}");
    chat_upkeep(view, sources)
}

pub(super) fn read_marker(sources: &mut Sources, read: u64, newest: u64) {
    data(sources).read_states = table(
        vec![v2::ReadState {
            channel_id: GENERAL,
            last_read_id: read,
            last_message_id: newest,
            mention_count: 0,
        }],
        |marker| marker.channel_id,
    );
}

/// The messages 1 to `newest` of somebody else in #general, `read` of them
/// read.
fn came(sources: &mut Sources, newest: u64, read: u64) {
    let rows = (1..=newest).map(|id| message(id, JONAS, "hello")).collect();
    let chats = &mut data(sources).chats;
    chats.insert(GENERAL, chat(GENERAL, rows));
    read_marker(sources, read, newest);
}

/// The unread marker of #general in the channel list.
fn unread(sources: &Sources, view: &ViewState) -> bool {
    let channels = project(sources, view, NOW).text_channels;
    let general = channels.iter().find(|row| row.id == ChannelId(GENERAL));
    general.expect("#general").unread
}

#[test]
fn what_comes_while_one_reads_further_up_is_read_when_the_end_comes_into_view() {
    let mut sources = one_party();
    came(&mut sources, 3, 3);
    let mut view = on_party();
    assert!(chat_upkeep(&mut view, &sources).is_empty());
    assert!(end_in_view(&mut view, &sources, false).is_empty());
    assert!(!shown(&sources, &view).end.in_view);

    came(&mut sources, 5, 3);
    assert!(chat_upkeep(&mut view, &sources).is_empty(), "not read");
    assert!(unread(&sources, &view), "the channel keeps its marker");
    // The rule is there for them on the way down, and stays where it is as
    // more comes.
    assert_eq!(kinds(&sources, &view), [1, 2, 3, 0, 4, 5]);
    came(&mut sources, 6, 3);
    assert!(chat_upkeep(&mut view, &sources).is_empty());
    assert_eq!(kinds(&sources, &view), [1, 2, 3, 0, 4, 5, 6]);

    // Another window in front, and back: still further up, still unread.
    view.attended = false;
    chat_upkeep(&mut view, &sources);
    view.attended = true;
    assert!(chat_upkeep(&mut view, &sources).is_empty());

    assert_eq!(
        the_call(&end_in_view(&mut view, &sources, true)),
        &ChatCall::MarkRead(6)
    );
    came(&mut sources, 6, 6);
    assert!(chat_upkeep(&mut view, &sources).is_empty());
    assert!(!unread(&sources, &view));
    assert_eq!(
        kinds(&sources, &view),
        [1, 2, 3, 0, 4, 5, 6],
        "under their eyes the rule stays"
    );

    // Up and down again with nothing new in between moves nothing.
    end_in_view(&mut view, &sources, false);
    assert!(end_in_view(&mut view, &sources, true).is_empty());
    assert_eq!(kinds(&sources, &view), [1, 2, 3, 0, 4, 5, 6]);
}

#[test]
fn the_chat_on_show_is_the_one_in_the_middle_of_the_window() {
    let mut sources = one_party();
    came(&mut sources, 3, 3);
    let mut view = on_party();
    chat_upkeep(&mut view, &sources);
    assert_eq!(chat_on_show(&view, &sources), Some(KEY));
    // Wherever it is scrolled to, and whichever program is in front: that
    // is not for the window to say.
    end_in_view(&mut view, &sources, false);
    view.attended = false;
    assert_eq!(chat_on_show(&view, &sources), Some(KEY));

    // Another page, and back.
    for page in [View::Settings, View::Home] {
        go(&mut view, &sources, Command::ShowView(page));
        assert_eq!(chat_on_show(&view, &sources), None, "{page:?}");
        go(
            &mut view,
            &sources,
            Command::ShowView(View::Party(PartyId(1))),
        );
        assert_eq!(chat_on_show(&view, &sources), Some(KEY));
    }

    // The room the user is in, and its chat again.
    data(&mut sources).voice_states = table(vec![voice_state(MY_SESSION, ME, LOBBY)], |voice| {
        voice.session_id
    });
    go(&mut view, &sources, Command::ShowRoom);
    assert_eq!(chat_on_show(&view, &sources), None);
    go(&mut view, &sources, Command::ShowChat);
    assert_eq!(chat_on_show(&view, &sources), Some(KEY));
}

#[test]
fn sending_and_pressing_the_channel_again_lead_to_the_end() {
    let mut sources = one_party();
    came(&mut sources, 3, 3);
    let mut view = on_party();
    chat_upkeep(&mut view, &sources);
    let returns = |view: &ViewState| shown(&sources, view).end.returns;
    let at_first = returns(&view);

    end_in_view(&mut view, &sources, false);
    view.draft = "four".to_owned();
    go(&mut view, &sources, Command::SendDraft);
    assert_eq!(returns(&view), at_first + 1);
    assert!(shown(&sources, &view).end.in_view);

    end_in_view(&mut view, &sources, false);
    let channel = ChannelId(GENERAL);
    go(&mut view, &sources, Command::SelectChannel(channel));
    assert_eq!(returns(&view), at_first + 2);
    assert!(shown(&sources, &view).end.in_view);

    // An empty composer sends nothing and leads nowhere.
    end_in_view(&mut view, &sources, false);
    go(&mut view, &sources, Command::SendDraft);
    assert_eq!(returns(&view), at_first + 2);
}

#[test]
fn a_chat_one_comes_back_to_is_at_its_end() {
    let mut sources = one_party();
    came(&mut sources, 3, 3);
    let mut view = on_party();
    chat_upkeep(&mut view, &sources);
    end_in_view(&mut view, &sources, false);
    // The panel goes with its place in the list, and is made anew.
    view.view = View::Home;
    chat_upkeep(&mut view, &sources);
    came(&mut sources, 4, 3);
    view.view = View::Party(PartyId(1));
    assert_eq!(
        the_call(&chat_upkeep(&mut view, &sources)),
        &ChatCall::MarkRead(4)
    );
}

#[test]
fn what_a_panel_says_of_another_channel_changes_nothing() {
    let mut sources = one_party();
    came(&mut sources, 3, 3);
    let mut view = on_party();
    chat_upkeep(&mut view, &sources);
    let late = Command::ChatEndInView {
        channel: ChannelId(GENERAL + 1),
        in_view: false,
    };
    go(&mut view, &sources, late);
    assert!(shown(&sources, &view).end.in_view);
}

#[test]
fn a_chat_is_read_when_it_is_looked_at_and_the_rule_stays_where_reading_began() {
    let rows = || {
        vec![
            message(1, JONAS, "one"),
            message(2, JONAS, "two"),
            message(3, ME, "three"),
            message(4, JONAS, "four"),
        ]
    };
    let mut sources = one_party();
    data(&mut sources)
        .chats
        .insert(GENERAL, chat(GENERAL, rows()));
    read_marker(&mut sources, 2, 4);
    let mut view = on_party();
    // The chat comes into view: the engine is told how far the user read.
    assert_eq!(
        the_call(&chat_upkeep(&mut view, &sources)),
        &ChatCall::MarkRead(4)
    );
    // The rule lies above the first message of somebody else that is new:
    // the user's own was never unread.
    assert_eq!(kinds(&sources, &view), [1, 2, 3, 0, 4]);
    // Told once: the marker of the engine follows, and nothing is asked
    // again. The rule does not jump away from under the eyes.
    assert!(chat_upkeep(&mut view, &sources).is_empty());
    read_marker(&mut sources, 4, 4);
    assert!(chat_upkeep(&mut view, &sources).is_empty());
    assert_eq!(kinds(&sources, &view), [1, 2, 3, 0, 4]);

    // A message arrives while the chat is looked at: read at once.
    let mut more = rows();
    more.push(message(5, JONAS, "five"));
    data(&mut sources)
        .chats
        .insert(GENERAL, chat(GENERAL, more.clone()));
    read_marker(&mut sources, 4, 5);
    assert_eq!(
        the_call(&chat_upkeep(&mut view, &sources)),
        &ChatCall::MarkRead(5)
    );
    read_marker(&mut sources, 5, 5);

    // Who writes has read: the rule goes.
    view.draft = "six".to_owned();
    go(&mut view, &sources, Command::SendDraft);
    assert_eq!(kinds(&sources, &view), [1, 2, 3, 4, 5]);

    // Nobody looks: what arrives stays unread, wherever the window is.
    more.push(message(7, JONAS, "seven"));
    data(&mut sources)
        .chats
        .insert(GENERAL, chat(GENERAL, more));
    read_marker(&mut sources, 5, 7);
    for away in [
        |view: &mut ViewState| view.view = View::Home,
        |view: &mut ViewState| view.attended = false,
        |view: &mut ViewState| {
            view.party_settings = Some(crate::model::PartySettingsPage::Overview);
        },
        |view: &mut ViewState| {
            view.view = View::Settings;
            view.settings_page = SettingsPage::Keys;
        },
    ] {
        let mut elsewhere = view.clone();
        away(&mut elsewhere);
        assert!(chat_upkeep(&mut elsewhere, &sources).is_empty());
    }
    // The room in the middle hides the chat, while the user is in a room.
    let mut in_room = view.clone();
    in_room.center = crate::model::CenterView::Room;
    assert!(
        !chat_upkeep(&mut in_room, &sources).is_empty(),
        "no room, so the chat"
    );
    let mut with_room = sources.clone();
    data(&mut with_room).voice_states = table(vec![voice_state(MY_SESSION, ME, LOBBY)], |state| {
        state.session_id
    });
    let mut in_room = view.clone();
    in_room.center = crate::model::CenterView::Room;
    assert!(chat_upkeep(&mut in_room, &with_room).is_empty());

    // Coming back, the rule lies where the user left off.
    let mut back = view.clone();
    back.view = View::Home;
    chat_upkeep(&mut back, &sources);
    back.view = View::Party(PartyId(1));
    assert_eq!(
        the_call(&chat_upkeep(&mut back, &sources)),
        &ChatCall::MarkRead(7)
    );
    assert_eq!(kinds(&sources, &back), [1, 2, 3, 4, 5, 0, 7]);

    // A window that does not reach the newest message reads nothing.
    let mut old = sources.clone();
    data(&mut old).chats.get_mut(&GENERAL).unwrap().has_newer = true;
    assert!(chat_upkeep(&mut view.clone(), &old).is_empty());
    // Neither does one whose first page is not there.
    data(&mut old).chats.get_mut(&GENERAL).unwrap().has_newer = false;
    data(&mut old).chats.get_mut(&GENERAL).unwrap().loaded = false;
    let mut fresh = on_party();
    assert!(chat_upkeep(&mut fresh, &old).is_empty());
    assert_eq!(fresh.chat_seen.map(|seen| seen.arrived), Some(false));
}

#[test]
fn a_channel_that_was_never_read_has_no_rule() {
    let mut sources = one_party();
    data(&mut sources)
        .chats
        .insert(GENERAL, chat(GENERAL, vec![message(1, JONAS, "one")]));
    read_marker(&mut sources, 0, 1);
    let mut view = on_party();
    assert_eq!(
        the_call(&chat_upkeep(&mut view, &sources)),
        &ChatCall::MarkRead(1)
    );
    assert!(
        !shown(&sources, &view)
            .items
            .contains(&ChatItem::NewMessages)
    );
}
