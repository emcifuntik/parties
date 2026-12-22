//! The chat, its files, pictures and the ownership claim: the projection
//! and the routing together, on sources made by hand.

use core::time::Duration;
use std::collections::BTreeMap;
use std::sync::Arc;

use parties_core::{
    ChatError, ChatMessage, ChatReaction, Delivery as Sent, PictureHash, RequestError,
    TransferError, TransferKind, TransferStatus,
};
use parties_perm::Permissions;
use parties_proto::v2::{self, ChannelKind, system_notice};

use super::super::effect::{ChatAsk, ChatCall, ChatDone, ChatKey, Connected, Draft, Outcome};
use super::super::limits::{
    MAX_PICKED_MENTIONS, MAX_PREVIEW_FILE_BYTES, MAX_REVEALED_IMAGES, MAX_SHOWN_PREVIEWS,
};
use super::super::project::project;
use super::super::source::{OwnPicture, SessionKey};
use super::super::testing::{
    EVERYONE, GENERAL, JONAS, LOBBY, ME, MY_SESSION, NOW, channel, chat, data, member, message,
    one_party, role, table, transfer, voice_state,
};
use super::super::view::{Drawer, MentionAsk, Owned, Picked};
use super::*;
use crate::model::{
    Attachment, Chat, ChatDrawer, ChatItem, Delivery, FileKind, JoinServer, MentionPicker,
    MentionQuery, MentionTarget, Message, MessageId, Picture, PictureCrop, RoleId, SettingsPage,
    SystemPart, ToastKind, Transfer, UserId,
};

const THUMBS_UP: &str = "\u{1f44d}";
const FIRE: &str = "\u{1f525}";
const HEART: &str = "\u{2764}\u{fe0f}";

/// The chat of #general in the party of the tests.
const KEY: ChatKey = ChatKey {
    session: SessionKey(1),
    party: 1,
    channel: GENERAL,
};

fn on_party() -> ViewState {
    let mut view = ViewState::new(true, "Mila");
    view.front = Some(1);
    view.view = View::Party(PartyId(1));
    view
}

/// The party of the tests with these messages in #general, and a window
/// that is on that chat.
fn talking(rows: Vec<ChatMessage>) -> (Sources, ViewState) {
    let mut sources = one_party();
    data(&mut sources)
        .chats
        .insert(GENERAL, chat(GENERAL, rows));
    let mut view = on_party();
    chat_upkeep(&mut view, &sources);
    (sources, view)
}

fn go(view: &mut ViewState, sources: &Sources, command: Command) -> Vec<Effect> {
    route(view, sources, command, NOW)
}

/// The one call of the chat an effect list holds.
fn the_call(effects: &[Effect]) -> &ChatCall {
    match effects {
        [Effect::Chat(ask)] => {
            assert_eq!(ask.chat, KEY);
            &ask.call
        }
        other => panic!("one call of the chat was expected, not {other:?}"),
    }
}

fn done(view: &mut ViewState, sources: &Sources, done: ChatDone) -> Vec<Effect> {
    settle(view, sources, Outcome::Chat { chat: KEY, done }, NOW)
}

fn shown(sources: &Sources, view: &ViewState) -> Chat {
    project(sources, view, NOW).chat
}

fn messages(chat: &Chat) -> Vec<&Message> {
    chat.items
        .iter()
        .filter_map(|item| match item {
            ChatItem::Message(message) => Some(&**message),
            _ => None,
        })
        .collect()
}

fn texts(view: &ViewState) -> Vec<(&str, ToastKind)> {
    view.toasts
        .iter()
        .map(|entry| (entry.toast.text.as_str(), entry.toast.kind.clone()))
        .collect()
}

fn reaction(emoji: &str, count: u32, me: bool) -> ChatReaction {
    ChatReaction {
        emoji: emoji.to_owned(),
        count,
        me,
        users: Vec::new(),
    }
}

fn read_marker(sources: &mut Sources, read: u64, newest: u64) {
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

/// What the composer held when it wrote `text` and mentioned nobody.
fn written_as(text: &str) -> Draft {
    Draft {
        text: text.to_owned(),
        picked: Vec::new(),
    }
}

fn file(id: u64, name: &str, size: u64) -> v2::Attachment {
    v2::Attachment {
        id,
        name: name.to_owned(),
        size,
        ..v2::Attachment::default()
    }
}

// --- The panel ---

#[test]
fn the_window_of_a_chat_is_the_rows_of_the_panel() {
    let mut old = message(1, JONAS, "first");
    old.sent_at_ms = u64::try_from(NOW - 26 * 3_600_000).unwrap();
    old.pinned = true;
    old.edited_at_ms = 5;
    let mut hello = message(2, JONAS, "hi <@7>, <@&100> and <@99> <@x>");
    hello.reactions = vec![
        reaction(THUMBS_UP, 2, true),
        reaction(HEART, 1, false),
        reaction(FIRE, 1, false),
    ];
    let mut answer = message(3, ME, "mine");
    answer.reply_to = Some(v2::ReplyReference {
        message_id: 2,
        author_id: JONAS,
        excerpt: "hi <@7>".to_owned(),
        ..v2::ReplyReference::default()
    });
    let mut orphan = message(4, 0, "");
    orphan.reply_to = Some(v2::ReplyReference {
        deleted: true,
        ..v2::ReplyReference::default()
    });
    orphan.attachments = vec![file(900, "notes.txt", 4300)];
    let mut joined = message(5, 0, "");
    joined.system = Some(v2::SystemNotice {
        kind: Some(system_notice::Kind::MemberJoined(v2::MemberJoinedNotice {
            user_id: JONAS,
            join_code_creator_id: ME,
        })),
    });
    // A notice of a kind this version does not know: nothing is shown.
    let mut unknown = message(6, 0, "");
    unknown.system = Some(v2::SystemNotice { kind: None });
    let mut sending = message(7, ME, "on its way");
    sending.delivery = Sent::Sending;
    let mut failed = message(8, ME, "lost");
    failed.delivery = Sent::Failed(ChatError::Request(RequestError::TimedOut));

    let (mut sources, view) = talking(vec![
        failed, sending, unknown, joined, orphan, answer, hello, old,
    ]);
    {
        let window = data(&mut sources).chats.get_mut(&GENERAL).unwrap();
        window.has_older = true;
        window.typing = Arc::from([JONAS, 99]);
    }
    let chat = shown(&sources, &view);
    assert_eq!((chat.channel.0, chat.name.as_str()), (GENERAL, "general"));
    assert!(chat.has_older);
    // Somebody the session does not mirror has no name to type under.
    assert_eq!(chat.typing, ["Jonas"]);
    assert!(!chat.can_moderate);

    // A rule with the name of the day above the first message of each day,
    // in the order the messages were sent, whatever order they came in.
    let kinds: Vec<String> = chat
        .items
        .iter()
        .map(|item| match item {
            ChatItem::DayDivider(day) => format!("day {day}"),
            ChatItem::Message(message) => format!("message {}", message.id.0),
            ChatItem::System(_) => "system".to_owned(),
            ChatItem::NewMessages => "new".to_owned(),
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "day Yesterday",
            "message 1",
            "day Today",
            "message 2",
            "message 3",
            "message 4",
            "system",
            "message 7",
            "message 8"
        ]
    );
    let rows = messages(&chat);
    let (first, hello, answer, orphan, sending, failed) =
        (rows[0], rows[1], rows[2], rows[3], rows[4], rows[5]);
    assert!(first.pinned && first.edited && !first.mine);
    assert_eq!(
        (first.author.as_str(), first.time.as_str()),
        ("Jonas", "10:00")
    );

    // A mention reads as the name the member or the role has now; what
    // only looks like one stays as written.
    assert_eq!(hello.text, "hi @Mila, @everyone and <@99> <@x>");
    assert_eq!(hello.time, "11:02");
    // Every reaction is drawn, whatever its emoji.
    let reactions: Vec<_> = hello
        .reactions
        .iter()
        .map(|reaction| (reaction.emoji.as_str(), reaction.count, reaction.mine))
        .collect();
    assert_eq!(
        reactions,
        [(THUMBS_UP, 2, true), (HEART, 1, false), (FIRE, 1, false)]
    );

    assert!(answer.mine);
    let above = answer.reply_to.as_ref().expect("an answer");
    assert_eq!(
        (above.author.as_str(), above.excerpt.as_str()),
        ("Jonas", "hi @Mila")
    );

    assert_eq!(orphan.author, "Former member");
    assert_eq!(
        orphan.reply_to.as_ref().map(|reply| reply.excerpt.as_str()),
        Some("The message was deleted")
    );
    // Every file is a file card: no picture of an image is there to show.
    assert_eq!(
        orphan.attachments,
        [Attachment::File {
            id: 900,
            name: "notes.txt".to_owned(),
            size: "4.1 KB".to_owned(),
            download: Transfer::Idle,
            kind: FileKind::Text,
            can_show: false,
        }]
    );

    let ChatItem::System(line) = &chat.items[6] else {
        panic!("the line of the party");
    };
    assert_eq!(
        line.parts,
        [
            SystemPart::Name("Jonas".to_owned()),
            SystemPart::Text(" joined with a join code from ".to_owned()),
            SystemPart::Name("Mila".to_owned())
        ]
    );
    assert_eq!(line.time, "11:05");

    assert_eq!(
        (sending.delivery, failed.delivery),
        (Delivery::Sending, Delivery::Failed)
    );
}

#[test]
fn who_may_delete_the_messages_of_others_moderates_the_chat() {
    let (mut sources, view) = talking(vec![message(1, JONAS, "hello")]);
    // The server's value for the channel wins.
    data(&mut sources).channel_permissions = Arc::new(BTreeMap::from([(
        GENERAL,
        Permissions::VIEW_CHANNEL | Permissions::MANAGE_MESSAGES,
    )]));
    assert!(shown(&sources, &view).can_moderate);
    // A channel the server sent nothing for is resolved here: an
    // administrator may everything.
    let mut sources = one_party();
    data(&mut sources)
        .chats
        .insert(GENERAL, chat(GENERAL, Vec::new()));
    assert!(!shown(&sources, &view).can_moderate);
    data(&mut sources).owner_id = ME;
    assert!(shown(&sources, &view).can_moderate);
}

#[test]
fn a_party_without_a_chat_window_shows_the_channel_and_no_rows() {
    let sources = one_party();
    let mut view = on_party();
    assert_eq!(wanted_chat(&view, &sources), Some(KEY));
    assert!(chat_upkeep(&mut view, &sources).is_empty());
    let chat = shown(&sources, &view);
    assert_eq!(chat.name, "general");
    assert!(chat.items.is_empty() && chat.uploads.is_empty());

    // Nothing of a message can be done before the engine has opened the
    // chat, and nothing is said about it.
    view.draft = "kept".to_owned();
    let before = view.clone();
    for command in [
        Command::SendDraft,
        Command::OpenMessageMenu(MessageId(1)),
        Command::ReplyTo(MessageId(1)),
        Command::EditMessage(MessageId(1)),
        Command::React {
            message: MessageId(1),
            emoji: FIRE.to_owned(),
        },
        Command::ToggleReaction {
            message: MessageId(1),
            index: 0,
        },
        Command::TogglePin(MessageId(1)),
        Command::CopyMessage(MessageId(1)),
        Command::AskDeleteMessage(MessageId(1)),
        Command::RetryMessage(MessageId(1)),
        Command::LoadOlderMessages,
        Command::AttachFile,
        Command::RemoveUpload(1),
        Command::DownloadAttachment(1),
        Command::CancelDownload(1),
    ] {
        assert!(
            go(&mut view, &sources, command.clone()).is_empty(),
            "{command:?}"
        );
        assert_eq!(view, before, "{command:?}");
    }

    // Without a party in front there is no chat at all.
    view.front = None;
    assert_eq!(wanted_chat(&view, &sources), None);
    assert!(go(&mut view, &sources, Command::TogglePinned).is_empty());
    assert_eq!(view.chat_drawer, None);
}

// --- Which chat is open, and how far it is read ---

#[test]
fn the_chat_on_show_is_the_selected_channel_of_the_party_in_front() {
    let mut sources = one_party();
    data(&mut sources).channels = table(
        vec![
            channel(LOBBY, ChannelKind::Voice, "Lobby"),
            channel(GENERAL, ChannelKind::Text, "general"),
            channel(52, ChannelKind::Text, "clips"),
        ],
        |channel| channel.id,
    );
    data(&mut sources)
        .chats
        .insert(GENERAL, chat(GENERAL, vec![message(1, JONAS, "one")]));
    let mut view = on_party();
    chat_upkeep(&mut view, &sources);
    assert_eq!(view.chat_seen.map(|seen| seen.chat), Some(KEY));

    // What belongs to a chat stays with it.
    view.draft = "half a thought".to_owned();
    go(&mut view, &sources, Command::ReplyTo(MessageId(1)));
    go(&mut view, &sources, Command::TogglePinned);
    assert!(view.replying.is_some());
    go(&mut view, &sources, Command::SelectChannel(ChannelId(52)));
    let clips = ChatKey { channel: 52, ..KEY };
    assert_eq!(wanted_chat(&view, &sources), Some(clips));
    chat_upkeep(&mut view, &sources);
    assert_eq!(view.chat_seen.map(|seen| seen.chat), Some(clips));
    assert_eq!(
        (view.draft.as_str(), &view.replying, view.chat_drawer),
        ("", &None, None)
    );

    // Back in general, the composer holds what it held; the list that
    // hung from the header is not kept.
    view.draft = "a word for clips".to_owned();
    go(
        &mut view,
        &sources,
        Command::SelectChannel(ChannelId(GENERAL)),
    );
    chat_upkeep(&mut view, &sources);
    assert_eq!(view.draft, "half a thought");
    assert!(
        view.replying
            .as_ref()
            .is_some_and(|reply| reply.message == MessageId(1))
    );
    assert_eq!(view.chat_drawer, None);
    assert_eq!(view.kept_drafts.len(), 1, "the one of clips");

    // The window turns away from the party: nothing is on show, and the
    // draft waits for the party to come back.
    view.leave_party_view();
    view.front = None;
    chat_upkeep(&mut view, &sources);
    assert_eq!((wanted_chat(&view, &sources), view.chat_seen), (None, None));
    assert_eq!(view.draft, "");
    view.front = Some(1);
    chat_upkeep(&mut view, &sources);
    assert_eq!(view.draft, "half a thought");
    assert!(view.replying.is_some());

    // A message being edited is no draft: nothing of it is kept.
    go(&mut view, &sources, Command::SelectChannel(ChannelId(52)));
    chat_upkeep(&mut view, &sources);
    assert_eq!(view.draft, "a word for clips");
    view.editing = Some(1);
    view.draft = "one, edited".to_owned();
    go(
        &mut view,
        &sources,
        Command::SelectChannel(ChannelId(GENERAL)),
    );
    chat_upkeep(&mut view, &sources);
    go(&mut view, &sources, Command::SelectChannel(ChannelId(52)));
    chat_upkeep(&mut view, &sources);
    assert_eq!((view.draft.as_str(), view.editing), ("", None));
}

#[test]
fn the_drafts_kept_are_bounded() {
    let mut view = on_party();
    for channel in 0..=crate::live::limits::MAX_KEPT_DRAFTS as u64 {
        view.chat_seen = Some(crate::live::view::ChatSeen {
            chat: ChatKey { channel, ..KEY },
            arrived: false,
            read_line: None,
            marked: 0,
        });
        view.draft = format!("draft {channel}");
        view.leave_chat();
    }
    assert_eq!(view.kept_drafts.len(), crate::live::limits::MAX_KEPT_DRAFTS);
    // The one left longest ago went.
    view.enter_chat(ChatKey { channel: 0, ..KEY });
    assert_eq!(view.draft, "");
    view.enter_chat(ChatKey { channel: 1, ..KEY });
    assert_eq!(view.draft, "draft 1");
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
    let kinds = |sources: &Sources, view: &ViewState| -> Vec<u64> {
        shown(sources, view)
            .items
            .iter()
            .filter_map(|item| match item {
                ChatItem::Message(message) => Some(message.id.0),
                ChatItem::NewMessages => Some(0),
                _ => None,
            })
            .collect()
    };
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

// --- Writing ---

#[test]
fn the_draft_goes_out_as_a_message_an_answer_or_an_edit() {
    let mut mentioned = message(3, ME, "ping <@8> and <@&100>");
    mentioned.mentions = v2::Mentions {
        user_ids: vec![JONAS, 99],
        role_ids: vec![100],
        everyone: false,
    };
    let (mut sources, mut view) = talking(vec![
        message(1, JONAS, "one"),
        message(2, ME, "two"),
        mentioned,
    ]);

    // Nothing to send.
    view.draft = "   ".to_owned();
    assert!(go(&mut view, &sources, Command::SendDraft).is_empty());

    // A new message: trimmed, and the composer is empty at once.
    view.draft = "  hello there ".to_owned();
    view.highlighted = Some(1);
    assert_eq!(
        the_call(&go(&mut view, &sources, Command::SendDraft)),
        &ChatCall::Send {
            text: "hello there".to_owned(),
            mentions: v2::Mentions::default(),
            draft: Draft {
                text: "hello there".to_owned(),
                picked: Vec::new(),
            },
            reply_to: None,
            uploads: Vec::new(),
            latest_first: false,
        }
    );
    assert_eq!((view.draft.as_str(), view.highlighted), ("", None));

    // An answer: the bar above the composer says to whom, and the message
    // refers to it.
    go(&mut view, &sources, Command::ReplyTo(MessageId(1)));
    let bar = shown(&sources, &view).replying.expect("an answer");
    assert_eq!(
        (bar.message, bar.author.as_str(), bar.excerpt.as_str()),
        (MessageId(1), "Jonas", "one")
    );
    view.draft = "yes".to_owned();
    assert!(matches!(
        the_call(&go(&mut view, &sources, Command::SendDraft)),
        ChatCall::Send { reply_to: Some(1), text, .. } if text == "yes"
    ));
    assert_eq!(view.replying, None);
    // Giving up an answer keeps what was typed.
    go(&mut view, &sources, Command::ReplyTo(MessageId(1)));
    view.draft = "kept".to_owned();
    go(&mut view, &sources, Command::CancelReply);
    assert_eq!(
        (view.replying.as_ref(), view.draft.as_str()),
        (None, "kept")
    );
    view.draft.clear();

    // Only the user's own message is edited; the draft is its text as the
    // chat shows it, with names in the places of its mentions.
    go(&mut view, &sources, Command::EditMessage(MessageId(1)));
    assert_eq!(view.editing, None);
    go(&mut view, &sources, Command::EditMessage(MessageId(3)));
    assert_eq!(
        (view.editing, view.draft.as_str()),
        (Some(3), "ping @Jonas and @everyone")
    );
    assert_eq!(shown(&sources, &view).editing, Some(MessageId(3)));
    // An edit into nothing does not go out, and one that changes nothing
    // is no request: what goes back is the text that was written.
    view.draft = " ".to_owned();
    assert!(go(&mut view, &sources, Command::SendDraft).is_empty());
    assert_eq!(view.editing, Some(3));
    view.draft = "ping @Jonas and @everyone".to_owned();
    assert!(go(&mut view, &sources, Command::SendDraft).is_empty());
    assert_eq!((view.editing, view.draft.as_str()), (None, ""));
    assert!(view.picked.is_empty());
    // The mention whose place the user took out no longer notifies; the
    // one that stayed does, and none is invented.
    go(&mut view, &sources, Command::EditMessage(MessageId(3)));
    view.draft = "ping @Jonas".to_owned();
    match the_call(&go(&mut view, &sources, Command::SendDraft)) {
        ChatCall::Edit {
            message: 3,
            text,
            mentions,
            draft,
        } => {
            assert_eq!(text, "ping <@8>");
            assert_eq!(
                mentions,
                &v2::Mentions {
                    user_ids: vec![JONAS],
                    role_ids: Vec::new(),
                    everyone: false,
                }
            );
            // What the composer held comes back if the party refuses.
            assert_eq!(draft.text, "ping @Jonas");
        }
        other => panic!("an edit was expected, not {other:?}"),
    }
    // Leaving an edit drops its text; answering ends an edit.
    go(&mut view, &sources, Command::EditMessage(MessageId(2)));
    go(&mut view, &sources, Command::CancelEdit);
    assert_eq!((view.editing, view.draft.as_str()), (None, ""));
    go(&mut view, &sources, Command::EditMessage(MessageId(2)));
    go(&mut view, &sources, Command::ReplyTo(MessageId(1)));
    assert_eq!((view.editing, view.draft.as_str()), (None, ""));
    assert!(view.replying.is_some());
    view.replying = None;

    // A window that was moved back in time goes to the newest messages
    // before the user's message is added to it.
    data(&mut sources)
        .chats
        .get_mut(&GENERAL)
        .unwrap()
        .has_newer = true;
    view.draft = "late".to_owned();
    assert!(matches!(
        the_call(&go(&mut view, &sources, Command::SendDraft)),
        ChatCall::Send {
            latest_first: true,
            ..
        }
    ));
    // Two messages sent one after the other arrive in that order: sends
    // run in their turn; what waits for the party runs beside them.
    assert!(ChatCall::Retry(1).in_order() && ChatCall::MarkRead(1).in_order());
    assert!(!ChatCall::LoadOlder.in_order() && !ChatCall::Attach { room: 1 }.in_order());
    let send = Effect::Chat(Box::new(ChatAsk {
        chat: KEY,
        call: ChatCall::Discard(1),
    }));
    assert!(send.in_order() && !send.sets_audio());
}

#[test]
fn a_message_that_was_not_taken_goes_back_to_the_composer_and_is_said_once() {
    let (mut sources, mut view) = talking(vec![message(1, JONAS, "one")]);
    let fast = sources.clone();
    // The channel is in slow mode.
    data(&mut sources).channels = table(
        vec![
            channel(LOBBY, ChannelKind::Voice, "Lobby"),
            v2::Channel {
                slow_mode_seconds: 30,
                ..channel(GENERAL, ChannelKind::Text, "general")
            },
        ],
        |channel| channel.id,
    );
    go(&mut view, &sources, Command::ReplyTo(MessageId(1)));
    view.draft = "too fast".to_owned();
    go(&mut view, &sources, Command::SendDraft);
    assert_eq!(view.draft, "");

    // The same wait in a channel without slow mode is the party's own
    // limit on how fast a member writes, and is called that.
    {
        let mut view = view.clone();
        done(
            &mut view,
            &fast,
            ChatDone::NotSent {
                draft: written_as("too fast"),
                reply_to: Some(1),
                error: ChatError::SlowMode {
                    retry_after: Duration::from_secs(12),
                },
            },
        );
        assert_eq!(
            texts(&view),
            [(
                "Your message was not sent. You are writing too fast. You can write again in 12 s.",
                ToastKind::Failed
            )]
        );
    }

    // Slow mode: the notice says how long the wait is.
    done(
        &mut view,
        &sources,
        ChatDone::NotSent {
            draft: written_as("too fast"),
            reply_to: Some(1),
            error: ChatError::SlowMode {
                retry_after: Duration::from_secs(12),
            },
        },
    );
    assert_eq!(
        texts(&view),
        [(
            "Your message was not sent. This channel is in slow mode. You can write again in \
             12 s.",
            ToastKind::Failed
        )]
    );
    assert_eq!(view.draft, "too fast");
    assert_eq!(
        view.replying.as_ref().map(|reply| reply.message),
        Some(MessageId(1))
    );

    // What the user typed meanwhile is not written over.
    view.draft = "something else".to_owned();
    done(
        &mut view,
        &sources,
        ChatDone::NotSent {
            draft: written_as("older"),
            reply_to: None,
            error: ChatError::TooManyUnsent,
        },
    );
    assert_eq!(view.draft, "something else");

    // An edit that was refused is being edited again.
    view.draft.clear();
    view.replying = None;
    done(
        &mut view,
        &sources,
        ChatDone::NotEdited {
            message: 1,
            draft: written_as("new text"),
            error: ChatError::Request(RequestError::TimedOut),
        },
    );
    assert_eq!((view.editing, view.draft.as_str()), (Some(1), "new text"));
    assert_eq!(
        view.toasts.last().map(|entry| entry.toast.text.as_str()),
        Some("Could not change the message. The party did not answer in time.")
    );
}

#[test]
fn a_row_that_failed_is_said_when_it_fails_and_not_again() {
    let mut lost = message(9, ME, "lost");
    lost.delivery = Sent::Sending;
    let (before, mut view) = talking(vec![message(1, JONAS, "one"), lost.clone()]);
    let mut after = before.clone();
    lost.delivery = Sent::Failed(ChatError::Request(RequestError::PermissionDenied {
        missing: Permissions::SEND_MESSAGES,
        rule: None,
        message: "TEXT OF A SERVER".to_owned(),
    }));
    data(&mut after)
        .chats
        .insert(GENERAL, chat(GENERAL, vec![message(1, JONAS, "one"), lost]));

    chat_changed(&mut view, &before.sessions, &after, NOW);
    assert_eq!(
        texts(&view),
        [(
            "Your message was not sent. You need the permission \"Send messages\" for that.",
            ToastKind::Failed
        )]
    );
    // The row stays failed: every later change of the session finds it
    // failed before, and says nothing.
    chat_changed(&mut view, &after.sessions, &after, NOW);
    chat_changed(&mut view, &after.sessions, &after, NOW);
    assert_eq!(view.toasts.len(), 1);
    // The row is drawn as failed and can be sent again or dropped.
    assert_eq!(
        messages(&shown(&after, &view))
            .last()
            .map(|row| row.delivery),
        Some(Delivery::Failed)
    );
    assert_eq!(
        the_call(&go(&mut view, &after, Command::RetryMessage(MessageId(9)))),
        &ChatCall::Retry(9)
    );
    // A message that was delivered is not sent again.
    assert!(go(&mut view, &after, Command::RetryMessage(MessageId(1))).is_empty());
}

// --- Acting on a message ---

#[test]
fn a_message_is_reacted_to_pinned_copied_and_deleted() {
    let mut liked = message(1, JONAS, "hi <@7>");
    liked.reactions = vec![
        reaction(HEART, 3, true),
        reaction(FIRE, 1, true),
        reaction(THUMBS_UP, 2, false),
    ];
    let mut pinned = message(2, ME, "rules");
    pinned.pinned = true;
    let (mut sources, mut view) = talking(vec![liked, pinned]);

    // The menu of a message: one menu at a time, and it closes with what
    // it led to.
    view.party_menu_open = true;
    go(&mut view, &sources, Command::OpenMessageMenu(MessageId(1)));
    assert_eq!((view.message_menu, view.party_menu_open), (Some(1), false));
    assert_eq!(shown(&sources, &view).menu, Some(MessageId(1)));
    go(&mut view, &sources, Command::OpenMessageMenu(MessageId(77)));
    assert_eq!(view.message_menu, Some(1), "no such message");
    // The popup closes by itself when the user presses elsewhere.
    let mut seen = Owned::of(&project(&sources, &view, NOW));
    let mut now = seen.clone();
    now.message_menu_open = false;
    view.absorb(&mut seen, now);
    assert_eq!(view.message_menu, None);

    // A reaction the user has is taken back, one they do not have is
    // added; the emoji is the one of the protocol.
    view.message_menu = Some(1);
    assert_eq!(
        the_call(&go(
            &mut view,
            &sources,
            Command::React {
                message: MessageId(1),
                emoji: FIRE.to_owned()
            }
        )),
        &ChatCall::React {
            message: 1,
            emoji: FIRE.to_owned(),
            add: false
        }
    );
    assert_eq!(view.message_menu, None);
    assert_eq!(
        the_call(&go(
            &mut view,
            &sources,
            Command::React {
                message: MessageId(2),
                emoji: THUMBS_UP.to_owned()
            }
        )),
        &ChatCall::React {
            message: 2,
            emoji: THUMBS_UP.to_owned(),
            add: true
        }
    );
    // A chip is known by its place among the reactions: place 0 is the
    // heart, which the user has, and place 2 the thumb, which they have
    // not.
    assert_eq!(
        the_call(&go(
            &mut view,
            &sources,
            Command::ToggleReaction {
                message: MessageId(1),
                index: 0
            }
        )),
        &ChatCall::React {
            message: 1,
            emoji: HEART.to_owned(),
            add: false
        }
    );
    assert_eq!(
        the_call(&go(
            &mut view,
            &sources,
            Command::ToggleReaction {
                message: MessageId(1),
                index: 2
            }
        )),
        &ChatCall::React {
            message: 1,
            emoji: THUMBS_UP.to_owned(),
            add: true
        }
    );
    // Any emoji is a reaction, and a word is none: a party would refuse
    // it, so it is not asked.
    assert_eq!(
        the_call(&go(
            &mut view,
            &sources,
            Command::React {
                message: MessageId(2),
                emoji: "\u{1f389}".to_owned()
            }
        )),
        &ChatCall::React {
            message: 2,
            emoji: "\u{1f389}".to_owned(),
            add: true
        }
    );
    assert!(
        go(
            &mut view,
            &sources,
            Command::React {
                message: MessageId(2),
                emoji: "nice".to_owned()
            }
        )
        .is_empty()
    );
    assert!(
        go(
            &mut view,
            &sources,
            Command::ToggleReaction {
                message: MessageId(1),
                index: 3
            }
        )
        .is_empty()
    );

    // The text goes to the clipboard as it is shown.
    assert_eq!(
        go(&mut view, &sources, Command::CopyMessage(MessageId(1))),
        [Effect::Copy {
            text: "hi @Mila".to_owned(),
            said: "Message copied".to_owned()
        }]
    );

    // Pinning needs its permission; deleting somebody else's message needs
    // another.
    assert!(go(&mut view, &sources, Command::TogglePin(MessageId(1))).is_empty());
    go(&mut view, &sources, Command::AskDeleteMessage(MessageId(1)));
    assert_eq!(view.prompt, None);
    data(&mut sources).channel_permissions = Arc::new(BTreeMap::from([(
        GENERAL,
        Permissions::PIN_MESSAGES | Permissions::MANAGE_MESSAGES,
    )]));
    assert_eq!(
        the_call(&go(&mut view, &sources, Command::TogglePin(MessageId(1)))),
        &ChatCall::Pin {
            message: 1,
            pinned: true
        }
    );
    assert_eq!(
        the_call(&go(&mut view, &sources, Command::TogglePin(MessageId(2)))),
        &ChatCall::Pin {
            message: 2,
            pinned: false
        }
    );
    // The party says when it is done; an open list of the pins is fetched
    // again.
    assert!(done(&mut view, &sources, ChatDone::PinSet { pinned: true }).is_empty());
    assert_eq!(texts(&view), [("Message pinned", ToastKind::Done)]);
    go(&mut view, &sources, Command::TogglePinned);
    assert_eq!(
        the_call(&done(
            &mut view,
            &sources,
            ChatDone::PinSet { pinned: false }
        )),
        &ChatCall::Pinned
    );

    // Deleting asks first, then deletes for everyone.
    view.replying = None;
    go(&mut view, &sources, Command::ReplyTo(MessageId(1)));
    go(&mut view, &sources, Command::AskDeleteMessage(MessageId(1)));
    assert!(matches!(
        &view.prompt,
        Some(Prompt::Confirm(confirm))
            if confirm.action == ConfirmAction::DeleteMessage(MessageId(1))
                && confirm.title == "Delete this message?"
    ));
    assert_eq!(
        the_call(&go(&mut view, &sources, Command::AcceptPrompt)),
        &ChatCall::Delete(1)
    );
    // The composer no longer answers a message that is gone.
    assert_eq!((view.prompt.as_ref(), view.replying.as_ref()), (None, None));
    // The user's own message needs no permission.
    data(&mut sources).channel_permissions = Arc::new(BTreeMap::new());
    go(&mut view, &sources, Command::AskDeleteMessage(MessageId(2)));
    assert!(view.prompt.is_some());
}

// --- The lists of the header ---

#[test]
fn the_pins_and_the_search_come_from_the_party() {
    let mut rules = message(2, JONAS, "the rules");
    rules.pinned = true;
    let (sources, mut view) = talking(vec![
        message(1, JONAS, "one"),
        rules,
        message(3, ME, "three"),
    ]);

    // The list opens with the pins the window holds, and asks the party
    // for all of them.
    assert_eq!(
        the_call(&go(&mut view, &sources, Command::TogglePinned)),
        &ChatCall::Pinned
    );
    let listed = |sources: &Sources, view: &ViewState| match shown(sources, view).drawer {
        Some(ChatDrawer::Pinned(pins)) => pins
            .into_iter()
            .map(|pin| (pin.message.0, pin.excerpt))
            .collect::<Vec<_>>(),
        other => panic!("the list of the pins was expected, not {other:?}"),
    };
    assert_eq!(listed(&sources, &view), [(2, "the rules".to_owned())]);
    // The party knows one more, from long ago; newest first.
    let mut ancient = message(1_000_000, 0, "welcome");
    ancient.sent_at_ms = 1_000;
    ancient.pinned = true;
    let mut rules = message(2, JONAS, "the rules");
    rules.pinned = true;
    done(
        &mut view,
        &sources,
        ChatDone::Pins(Ok(vec![rules, ancient])),
    );
    assert_eq!(
        listed(&sources, &view),
        [
            (2, "the rules".to_owned()),
            (1_000_000, "welcome".to_owned())
        ]
    );
    let Some(ChatDrawer::Pinned(pins)) = shown(&sources, &view).drawer else {
        unreachable!()
    };
    // Today's message says its time, an old one its date.
    assert_eq!(
        (pins[0].time.as_str(), pins[1].time.as_str()),
        ("11:02", "1 Jan 1970")
    );

    // A message of the list that is on show is lit; one that is not is
    // fetched first.
    assert!(go(&mut view, &sources, Command::JumpToMessage(MessageId(2))).is_empty());
    assert_eq!((view.chat_drawer, view.highlighted), (None, Some(2)));
    assert_eq!(shown(&sources, &view).highlighted, Some(MessageId(2)));
    go(&mut view, &sources, Command::TogglePinned);
    assert_eq!(
        the_call(&go(
            &mut view,
            &sources,
            Command::JumpToMessage(MessageId(1_000_000))
        )),
        &ChatCall::JumpTo(1_000_000)
    );
    done(
        &mut view,
        &sources,
        ChatDone::Jumped {
            message: 1_000_000,
            result: Ok(()),
        },
    );
    assert_eq!(view.highlighted, Some(1_000_000));
    // It is lit once the window holds it.
    assert_eq!(shown(&sources, &view).highlighted, None);
    done(
        &mut view,
        &sources,
        ChatDone::Jumped {
            message: 5,
            result: Err(ChatError::Request(RequestError::NotFound {
                message: String::new(),
            })),
        },
    );
    assert_eq!(
        texts(&view),
        [(
            "Could not go to the message. It is not there any more.",
            ToastKind::Failed
        )]
    );

    // The search: the field is the toolkit's, the party finds.
    view.toasts.clear();
    go(&mut view, &sources, Command::ToggleSearch);
    assert!(
        go(&mut view, &sources, Command::RunSearch).is_empty(),
        "an empty field"
    );
    let mut seen = Owned::of(&project(&sources, &view, NOW));
    let mut now = seen.clone();
    now.chat_search = Some("  rules ".to_owned());
    view.absorb(&mut seen, now);
    assert_eq!(
        the_call(&go(&mut view, &sources, Command::RunSearch)),
        &ChatCall::Search("rules".to_owned())
    );
    let results = |sources: &Sources, view: &ViewState| match shown(sources, view).drawer {
        Some(ChatDrawer::Search(search)) => search.results.map(|found| {
            found
                .into_iter()
                .map(|row| row.message.0)
                .collect::<Vec<_>>()
        }),
        other => panic!("the search was expected, not {other:?}"),
    };
    assert_eq!(results(&sources, &view), None, "nothing asked yet");
    done(
        &mut view,
        &sources,
        ChatDone::Found {
            query: "rules".to_owned(),
            result: Ok(vec![message(2, JONAS, "the rules")]),
        },
    );
    assert_eq!(results(&sources, &view), Some(vec![2]));
    assert!(view.toasts.is_empty());
    // Nothing found: the party matches whole words, and the window says
    // so instead of leaving "No messages found" to be misread.
    done(
        &mut view,
        &sources,
        ChatDone::Found {
            query: "rules".to_owned(),
            result: Ok(Vec::new()),
        },
    );
    assert_eq!(results(&sources, &view), Some(Vec::new()));
    assert_eq!(
        texts(&view),
        [(
            "Nothing found. The search looks for whole words.",
            ToastKind::Done
        )]
    );
    // An answer for a text that is no longer in the field is dropped.
    done(
        &mut view,
        &sources,
        ChatDone::Found {
            query: "older".to_owned(),
            result: Ok(vec![message(1, JONAS, "one")]),
        },
    );
    assert_eq!(results(&sources, &view), Some(Vec::new()));
    // An empty field forgets what was found.
    view.chat_search = "  ".to_owned();
    go(&mut view, &sources, Command::RunSearch);
    assert_eq!(results(&sources, &view), None);
    go(&mut view, &sources, Command::CloseChatDrawer);
    assert_eq!(view.chat_drawer, None);
    // An answer that arrives after the list closed changes nothing.
    done(
        &mut view,
        &sources,
        ChatDone::Pins(Ok(vec![message(2, JONAS, "the rules")])),
    );
    assert_eq!(view.chat_pins, None);
    assert_eq!(
        view.chat_drawer.map(|drawer| drawer == Drawer::Pinned),
        None
    );
}

#[test]
fn older_messages_are_paged_in_and_the_selected_channel_goes_back_to_the_newest() {
    let (mut sources, mut view) = talking(vec![message(5, JONAS, "five")]);
    assert!(go(&mut view, &sources, Command::LoadOlderMessages).is_empty());
    data(&mut sources)
        .chats
        .get_mut(&GENERAL)
        .unwrap()
        .has_older = true;
    assert_eq!(
        the_call(&go(&mut view, &sources, Command::LoadOlderMessages)),
        &ChatCall::LoadOlder
    );
    // One page at a time.
    data(&mut sources).chats.get_mut(&GENERAL).unwrap().loading = true;
    assert!(go(&mut view, &sources, Command::LoadOlderMessages).is_empty());
    done(
        &mut view,
        &sources,
        ChatDone::Refused {
            failed: "Could not load older messages.".to_owned(),
            error: ChatError::Busy,
        },
    );
    assert_eq!(
        view.toasts[0].toast.text,
        "Could not load older messages. The chat is still loading. Try again in a moment."
    );

    // Pressing the channel that is selected already brings a window that
    // was moved back in time to the newest messages.
    let window = data(&mut sources).chats.get_mut(&GENERAL).unwrap();
    window.loading = false;
    view.selected_channel.insert(1, GENERAL);
    view.highlighted = Some(5);
    assert!(
        go(
            &mut view,
            &sources,
            Command::SelectChannel(ChannelId(GENERAL))
        )
        .is_empty()
    );
    assert_eq!(view.highlighted, None);
    data(&mut sources)
        .chats
        .get_mut(&GENERAL)
        .unwrap()
        .has_newer = true;
    assert_eq!(
        the_call(&go(
            &mut view,
            &sources,
            Command::SelectChannel(ChannelId(GENERAL))
        )),
        &ChatCall::JumpToLatest
    );

    // A chat whose first page did not come says so, while it is on show.
    done(
        &mut view,
        &sources,
        ChatDone::Opened(Err(ChatError::Request(RequestError::TimedOut))),
    );
    assert_eq!(
        view.toasts.last().map(|entry| entry.toast.text.as_str()),
        Some("Could not load the messages. The party did not answer in time.")
    );
    let before = view.toasts.len();
    done(&mut view, &sources, ChatDone::Opened(Ok(())));
    // A lost connection has its own banner, and the page comes by itself
    // when the party is back.
    for lost in [
        RequestError::Disconnected,
        RequestError::NotConnected,
        RequestError::NoSuchSession,
    ] {
        done(
            &mut view,
            &sources,
            ChatDone::Opened(Err(ChatError::Request(lost))),
        );
    }
    let gone = ChatKey { channel: 52, ..KEY };
    settle(
        &mut view,
        &sources,
        Outcome::Chat {
            chat: gone,
            done: ChatDone::Opened(Err(ChatError::NoSuchChannel)),
        },
        NOW,
    );
    assert_eq!(
        view.toasts.len(),
        before,
        "a chat the window has left says nothing"
    );
}

// --- Files ---

#[test]
fn files_are_attached_removed_and_saved_through_the_engine() {
    let upload = |id, status| {
        transfer(
            id,
            TransferKind::Upload {
                channel_id: GENERAL,
            },
            status,
        )
    };
    let mut with_file = message(1, JONAS, "the notes");
    with_file.attachments = vec![
        file(900, "notes.txt", 4300),
        file(901, "clip.mp4", 50_000_000),
    ];
    let (mut sources, mut view) = talking(vec![with_file]);

    // The shell is asked for files: as many as the message still takes.
    assert_eq!(
        the_call(&go(&mut view, &sources, Command::AttachFile)),
        &ChatCall::Attach { room: 10 }
    );
    let party = data(&mut sources);
    party.transfers.insert(1, upload(1, TransferStatus::Done));
    party.transfers.insert(2, upload(2, TransferStatus::Active));
    party
        .transfers
        .insert(3, upload(3, TransferStatus::Preparing));
    party.transfers.get_mut(&3).unwrap().size = 0;
    party.chats.get_mut(&GENERAL).unwrap().uploads = vec![1, 2, 3];
    assert_eq!(
        the_call(&go(&mut view, &sources, Command::AttachFile)),
        &ChatCall::Attach { room: 7 }
    );
    let chat = shown(&sources, &view);
    let states: Vec<_> = chat
        .uploads
        .iter()
        .map(|upload| (upload.id, upload.size.as_str(), upload.state))
        .collect();
    assert_eq!(
        states,
        [
            (1, "2.0 KB", Transfer::Done),
            (2, "2.0 KB", Transfer::Running(25)),
            // Not read yet: no size to say.
            (3, "", Transfer::Running(0))
        ]
    );
    assert!(!chat.uploads_ready());

    // A file still on its way holds the message back; files alone are a
    // message once they are there.
    view.draft = "with files".to_owned();
    assert!(go(&mut view, &sources, Command::SendDraft).is_empty());
    assert_eq!(view.draft, "with files");
    assert_eq!(
        the_call(&go(&mut view, &sources, Command::RemoveUpload(2))),
        &ChatCall::CancelTransfer(2)
    );
    assert!(go(&mut view, &sources, Command::RemoveUpload(77)).is_empty());
    let party = data(&mut sources);
    party.chats.get_mut(&GENERAL).unwrap().uploads = vec![1, 3];
    party.transfers.get_mut(&3).unwrap().status = TransferStatus::Done;
    view.draft.clear();
    assert_eq!(
        the_call(&go(&mut view, &sources, Command::SendDraft)),
        &ChatCall::Send {
            text: String::new(),
            mentions: v2::Mentions::default(),
            draft: written_as(""),
            reply_to: None,
            uploads: vec![1, 3],
            latest_first: false,
        }
    );
    // Ten files and no more.
    let party = data(&mut sources);
    party.chats.get_mut(&GENERAL).unwrap().uploads = (10..20).collect();
    assert!(go(&mut view, &sources, Command::AttachFile).is_empty());
    assert_eq!(
        texts(&view),
        [("A message takes ten files at most.", ToastKind::Failed)]
    );
    view.toasts.clear();

    // A file of a message is saved where the shell says; the card follows
    // the transfer.
    let ChatCall::Download { attachment, again } =
        the_call(&go(&mut view, &sources, Command::DownloadAttachment(900))).clone()
    else {
        panic!("a download was expected");
    };
    assert_eq!(
        (attachment.id, attachment.name.as_str(), again),
        (900, "notes.txt", None)
    );
    assert!(go(&mut view, &sources, Command::DownloadAttachment(5)).is_empty());
    let download = |id, status| transfer(id, TransferKind::Download { attachment_id: 900 }, status);
    data(&mut sources)
        .transfers
        .insert(30, download(30, TransferStatus::Active));
    let card = |sources: &Sources, view: &ViewState| match &messages(&shown(sources, view))[0]
        .attachments[0]
    {
        Attachment::File { download, .. } => *download,
        Attachment::Image { .. } => panic!("a file card"),
    };
    assert_eq!(card(&sources, &view), Transfer::Running(25));
    // One that is under way is not asked for twice, and can be stopped.
    assert!(go(&mut view, &sources, Command::DownloadAttachment(900)).is_empty());
    assert_eq!(
        the_call(&go(&mut view, &sources, Command::CancelDownload(900))),
        &ChatCall::CancelTransfer(30)
    );
    assert!(go(&mut view, &sources, Command::CancelDownload(901)).is_empty());

    // It breaks off: said once, shown on the card, and asked for again
    // with the row of the attempt going first.
    let before = sources.clone();
    data(&mut sources).transfers.insert(
        30,
        download(30, TransferStatus::Failed(TransferError::HashMismatch)),
    );
    chat_changed(&mut view, &before.sessions, &sources, NOW);
    chat_changed(&mut view, &sources.sessions, &sources, NOW);
    assert_eq!(
        texts(&view),
        [(
            "A file was not saved. What the party sent is not the file. Nothing was kept.",
            ToastKind::Failed
        )]
    );
    assert_eq!(card(&sources, &view), Transfer::Failed);
    assert!(matches!(
        the_call(&go(&mut view, &sources, Command::DownloadAttachment(900))),
        ChatCall::Download {
            again: Some(30),
            ..
        }
    ));
    // The second attempt arrives.
    view.toasts.clear();
    let before = sources.clone();
    data(&mut sources)
        .transfers
        .insert(31, download(31, TransferStatus::Done));
    chat_changed(&mut view, &before.sessions, &sources, NOW);
    assert_eq!(texts(&view), [("File saved", ToastKind::Done)]);
    assert_eq!(card(&sources, &view), Transfer::Done);
    // There is nothing to stop any more.
    assert!(go(&mut view, &sources, Command::CancelDownload(900)).is_empty());

    // An upload that fails is said; one that is done is not news.
    view.toasts.clear();
    let before = sources.clone();
    let party = data(&mut sources);
    party.transfers.insert(
        1,
        upload(
            1,
            TransferStatus::Failed(TransferError::TooLarge {
                size: 50 * 1024 * 1024,
                max: 8 * 1024 * 1024,
            }),
        ),
    );
    chat_changed(&mut view, &before.sessions, &sources, NOW);
    assert_eq!(
        texts(&view),
        [(
            "A file was not uploaded. The file has 50.0 MB; you may upload 8.0 MB at most here.",
            ToastKind::Failed
        )]
    );
    // A transfer that never started.
    done(
        &mut view,
        &sources,
        ChatDone::FileRefused {
            upload: true,
            error: TransferError::TooMany,
        },
    );
    assert_eq!(
        view.toasts.last().map(|entry| entry.toast.text.as_str()),
        Some("The file was not attached. Too many files are on their way already.")
    );
}

// --- Pictures ---

#[test]
fn a_member_is_drawn_with_the_picture_the_engine_handed_out() {
    let (mut sources, view) = talking(vec![message(1, JONAS, "hello")]);
    let bytes = vec![7_u8; 64];
    let hash = PictureHash::of(&bytes);
    let mut jonas = super::super::testing::member(JONAS, "Jonas");
    jonas.picture_sha512 = hash.as_bytes().to_vec().into();
    let mut mila = super::super::testing::member(ME, "Mila");
    mila.picture_sha512 = PictureHash::of(b"another picture")
        .as_bytes()
        .to_vec()
        .into();
    data(&mut sources).members = table(vec![jonas, mila], |member| member.user_id);

    // The record names a picture the engine has not handed out yet:
    // initials, and nobody waits.
    let state = project(&sources, &view, NOW);
    assert_eq!(messages(&state.chat)[0].avatar.picture, None);
    assert_eq!(messages(&state.chat)[0].avatar.initials, "J");

    // It arrives: every place that draws Jonas has it.
    let picture = Picture::from_bytes(bytes);
    data(&mut sources).pictures = Arc::new(BTreeMap::from([(hash, picture.clone())]));
    let state = project(&sources, &view, NOW);
    assert_eq!(
        messages(&state.chat)[0].avatar.picture,
        Some(picture.clone())
    );
    let jonas = state
        .members
        .groups
        .iter()
        .flat_map(|group| &group.members)
        .find(|member| member.user == UserId(JONAS))
        .expect("Jonas is listed");
    assert_eq!(jonas.avatar.picture, Some(picture));
    // The user's own, until the engine has the one the party holds, is the
    // one this device keeps.
    assert_eq!(state.me.avatar.picture, None);
    let own = Picture::from_bytes(vec![1, 2, 3]);
    sources.client.picture = Some(OwnPicture {
        picture: own.clone(),
        detail: "JPEG, 41.0 KB".to_owned(),
    });
    let state = project(&sources, &view, NOW);
    assert_eq!(state.me.avatar.picture, Some(own));
    assert_eq!(
        state.profile.picture.as_deref(),
        Some("256 \u{d7} 256, JPEG, 41.0 KB")
    );
}

#[test]
fn the_users_picture_is_chosen_adjusted_stored_and_removed() {
    let mut sources = one_party();
    let mut view = ViewState::new(true, "Mila");
    assert_eq!(
        go(&mut view, &sources, Command::ChangePicture),
        [Effect::ChoosePicture]
    );
    // The user closed the dialog of the shell without a file.
    settle(&mut view, &sources, Outcome::PictureChosen(Ok(None)), NOW);
    assert_eq!(view.crop, None);
    // A file that is no picture.
    settle(
        &mut view,
        &sources,
        Outcome::PictureChosen(Err(
            "That file is not a picture this client can read.".to_owned()
        )),
        NOW,
    );
    assert_eq!(
        texts(&view),
        [(
            "That file is not a picture this client can read.",
            ToastKind::Failed
        )]
    );
    view.toasts.clear();
    // A picture: the dialog opens on it, whole.
    let picture = Picture::from_bytes(vec![9; 32]);
    settle(
        &mut view,
        &sources,
        Outcome::PictureChosen(Ok(Some((picture.clone(), (600, 400))))),
        NOW,
    );
    let crop = view.crop.clone().expect("the dialog");
    assert_eq!(crop, PictureCrop::new(picture, (600, 400)));
    assert_eq!(project(&sources, &view, NOW).crop, Some(crop.clone()));
    // Another file takes its place.
    assert_eq!(
        go(&mut view, &sources, Command::ChooseAnotherPicture),
        [Effect::ChoosePicture]
    );
    let other = Picture::from_bytes(vec![8; 32]);
    settle(
        &mut view,
        &sources,
        Outcome::PictureChosen(Ok(Some((other.clone(), (100, 100))))),
        NOW,
    );
    assert_eq!(view.crop.as_ref().map(|crop| &crop.source), Some(&other));

    // Saved: every party took it, or some did not yet.
    for (saved, said, kind) in [
        (Ok(0), "Picture saved", ToastKind::Done),
        (
            Ok(1),
            "Picture saved. One party did not take it; it gets it when you next connect.",
            ToastKind::Failed,
        ),
        (
            Ok(3),
            "Picture saved. 3 parties did not take it; they get it when you next connect.",
            ToastKind::Failed,
        ),
        (
            Err("The picture is too large to be kept.".to_owned()),
            "The picture was not saved. The picture is too large to be kept.",
            ToastKind::Failed,
        ),
    ] {
        view.toasts.clear();
        settle(&mut view, &sources, Outcome::PictureSaved(saved), NOW);
        assert_eq!(texts(&view), [(said, kind)]);
    }

    // There is a picture to remove once the device keeps one.
    assert!(go(&mut view, &sources, Command::RemovePicture).is_empty());
    sources.client.picture = Some(OwnPicture {
        picture: other,
        detail: "PNG, 3.2 KB".to_owned(),
    });
    assert_eq!(
        go(&mut view, &sources, Command::RemovePicture),
        [Effect::RemovePicture]
    );
    view.toasts.clear();
    settle(&mut view, &sources, Outcome::PictureRemoved(Ok(())), NOW);
    assert_eq!(texts(&view), [("Picture removed", ToastKind::Done)]);
}

// --- The first join code of a new party ---

/// The join code a new server prints at its first start is a join code:
/// it goes into the one field of the dialog like any other, with nothing
/// beside it, and whoever joins with it owns the party. What was a claim
/// token once (64 hexadecimal digits) is no join code.
#[test]
fn the_first_join_code_of_a_new_party_is_a_join_code_like_any_other() {
    let first = super::super::testing::join_code(Some("7KQ2M-9X01T"));
    let sources = super::super::testing::sources(vec![]);
    let mut view = ViewState::new(true, "Mila");
    go(&mut view, &sources, Command::JoinWithCode);
    view.join.as_mut().unwrap().code = first.to_code().as_str().to_owned();
    let effects = go(&mut view, &sources, Command::ContinueJoin);
    let [Effect::Join(target)] = &effects[..] else {
        panic!("a connect was expected: {effects:?}");
    };
    assert_eq!(target.code, first.to_code().as_str());
    // The secret of the code is in no debug output of what is on its way.
    let printed = format!("{effects:?}");
    assert!(!printed.contains("7KQ2M") && !printed.contains(&first.to_code()[..11]));

    // A code that was wrong, or used already, is one refusal.
    settle(
        &mut view,
        &sources,
        Outcome::Join {
            result: Connected::JoinRequired {
                server_key: super::super::testing::key(1),
                name: "New Party".to_owned(),
            },
        },
        NOW,
    );
    let dialog = view.join.as_ref().expect("the dialog is back");
    assert_eq!(
        dialog.error.as_deref(),
        Some("This code was already used or has expired.")
    );
    assert!(matches!(dialog.server, JoinServer::Found { .. }));

    // The token of before is told as what it is: not a join code.
    let token = "0123456789abcdef0123456789ABCDEF0123456789abcdef0123456789abcdef";
    view.join.as_mut().unwrap().code = token.to_owned();
    assert!(go(&mut view, &sources, Command::ContinueJoin).is_empty());
    assert!(matches!(
        view.join.as_ref().unwrap().holds,
        crate::model::JoinHolds::Unfinished | crate::model::JoinHolds::Invalid { .. }
    ));
    assert!(!view.joining);
}

// --- Mentions ---

/// The rows of the mention list, as the projection has it: who, the name,
/// and the line beside it.
fn offered(sources: &Sources, view: &ViewState) -> Vec<(MentionTarget, String, String)> {
    project(sources, view, NOW)
        .mention
        .map(|picker| picker.rows)
        .unwrap_or_default()
        .into_iter()
        .map(|row| (row.target, row.name, row.detail))
        .collect()
}

/// The names of the rows of the mention list.
fn offered_names(sources: &Sources, view: &ViewState) -> Vec<String> {
    offered(sources, view)
        .into_iter()
        .map(|row| row.1)
        .collect()
}

/// The composer writes `text` and has its caret at the end of it.
fn typing(view: &mut ViewState, sources: &Sources, text: &str) {
    text.clone_into(&mut view.draft);
    let query = MentionQuery::at(text, text.len());
    go(view, sources, Command::SetMentionQuery(query));
}

/// A party with more people in it: Sara, who goes by "Zaza" here; Sam,
/// who cannot see #general; a role anybody may mention, and two only
/// those who may mention everyone can.
fn crowd() -> (Sources, ViewState) {
    let (mut sources, view) = talking(vec![message(1, JONAS, "one")]);
    let party = data(&mut sources);
    let mut sara = member(9, "Sara Lund");
    sara.nickname = "Zaza".to_owned();
    let mut sam = member(10, "Sam");
    sam.role_ids = vec![300];
    party.members = table(
        vec![member(ME, "Mila"), member(JONAS, "Jonas"), sara, sam],
        |member| member.user_id,
    );
    let mut helpers = role(200, "Helpers", 2, Permissions::EMPTY);
    helpers.mentionable = true;
    let staff = role(201, "Staff", 3, Permissions::EMPTY);
    let sandbox = role(300, "Sandbox", 1, Permissions::EMPTY);
    let everyone = role(
        EVERYONE,
        "everyone",
        0,
        Permissions::VIEW_CHANNEL | Permissions::SEND_MESSAGES,
    );
    party.roles = table(vec![everyone, helpers, staff, sandbox], |role| role.id);
    // The role of Sam does not see #general.
    let mut general = channel(GENERAL, ChannelKind::Text, "general");
    general.overwrites = vec![v2::Overwrite {
        allow: 0,
        deny: Permissions::VIEW_CHANNEL.bits(),
        target: Some(v2::overwrite::Target::RoleId(300)),
    }];
    party.channels = table(
        vec![channel(LOBBY, ChannelKind::Voice, "Lobby"), general],
        |channel| channel.id,
    );
    (sources, view)
}

#[test]
fn the_mention_list_offers_who_can_read_the_channel() {
    let (mut sources, mut view) = crowd();
    assert_eq!(project(&sources, &view, NOW).mention, None);

    // An `@` alone: everybody who can read the channel, by name, the user
    // aside; then the role anybody may mention. Sam cannot see the
    // channel, a role that is not for everybody is not offered, and
    // neither is "everyone".
    typing(&mut view, &sources, "@");
    let member_of = |id: u64| MentionTarget::Member(UserId(id));
    assert_eq!(
        offered(&sources, &view),
        [
            (member_of(JONAS), "Jonas".to_owned(), String::new()),
            // The name she goes by here, and the one she gave herself.
            (member_of(9), "Zaza".to_owned(), "Sara Lund".to_owned()),
            (
                MentionTarget::Role(RoleId(200)),
                "Helpers".to_owned(),
                "Role".to_owned()
            ),
        ]
    );
    let picker = project(&sources, &view, NOW).mention.expect("the list");
    assert_eq!((picker.query.start, picker.selected), (0, 0));
    assert!(picker.rows[0].avatar.is_some() && picker.rows[2].avatar.is_none());

    // What is typed narrows it, whatever its case, by either name.
    typing(&mut view, &sources, "hi @ZA");
    assert_eq!(offered_names(&sources, &view), ["Zaza"]);
    typing(&mut view, &sources, "hi @lund");
    assert_eq!(offered(&sources, &view)[0].0, member_of(9));
    // A name that starts with the text comes before one that holds it.
    typing(&mut view, &sources, "@a");
    assert_eq!(offered_names(&sources, &view), ["Jonas", "Zaza"]);
    typing(&mut view, &sources, "@z");
    assert_eq!(offered_names(&sources, &view), ["Zaza"]);
    // Nobody: the list has no rows, and the state still says what was
    // asked, so that the composer does not ask again.
    typing(&mut view, &sources, "@nobody");
    let picker = project(&sources, &view, NOW).mention.expect("the query");
    assert!(picker.rows.is_empty());
    assert_eq!(picker.query.text, "nobody");
    // The text is no mention any more.
    typing(&mut view, &sources, "plain");
    assert_eq!(project(&sources, &view, NOW).mention, None);

    // Who may mention everyone is offered every role and everyone.
    {
        let party = data(&mut sources);
        let mut roles: Vec<v2::Role> = party.roles.values().map(|role| (**role).clone()).collect();
        for role in &mut roles {
            if role.id == EVERYONE {
                role.permissions |= Permissions::MENTION_EVERYONE.bits();
            }
        }
        party.roles = table(roles, |role| role.id);
    }
    typing(&mut view, &sources, "@");
    assert_eq!(
        offered_names(&sources, &view),
        ["Jonas", "Zaza", "Helpers", "Sandbox", "Staff", "everyone"]
    );
    assert_eq!(
        offered(&sources, &view)
            .last()
            .map(|row| (row.0, row.2.clone())),
        Some((
            MentionTarget::Everyone,
            "Everyone in this channel".to_owned()
        ))
    );
    // What the party computed for the channel wins over what the window
    // resolves itself.
    data(&mut sources).channel_permissions = Arc::new(BTreeMap::from([(
        GENERAL,
        Permissions::VIEW_CHANNEL | Permissions::SEND_MESSAGES,
    )]));
    typing(&mut view, &sources, "@e");
    assert_eq!(offered_names(&sources, &view), ["Helpers"]);
}

#[test]
fn the_list_shows_no_more_rows_than_it_has_room_for() {
    let (mut sources, mut view) = crowd();
    let party = data(&mut sources);
    let mut members = vec![member(ME, "Mila")];
    members.extend((0..40).map(|n| member(1000 + n, &format!("Guest {n:02}"))));
    party.members = table(members, |member| member.user_id);
    typing(&mut view, &sources, "@g");
    let rows = offered_names(&sources, &view);
    assert_eq!(rows.len(), MentionPicker::MAX_ROWS);
    assert_eq!(
        (rows[0].as_str(), rows[7].as_str()),
        ("Guest 00", "Guest 07")
    );
    // A text that is longer than a name is not kept as a mention.
    let long = "x".repeat(MentionQuery::MAX_CHARS + 1);
    go(
        &mut view,
        &sources,
        Command::SetMentionQuery(Some(MentionQuery {
            start: 0,
            text: long,
        })),
    );
    assert_eq!(view.mention, None);
}

#[test]
fn a_row_of_the_list_is_moved_to_taken_and_closed() {
    let (sources, mut view) = crowd();
    typing(&mut view, &sources, "hello @");
    // Down and up go round.
    let selected = |sources: &Sources, view: &ViewState| {
        project(sources, view, NOW)
            .mention
            .expect("the list")
            .selected
    };
    go(&mut view, &sources, Command::MoveMention(1));
    assert_eq!(selected(&sources, &view), 1);
    go(&mut view, &sources, Command::MoveMention(1));
    go(&mut view, &sources, Command::MoveMention(1));
    assert_eq!(selected(&sources, &view), 0);
    go(&mut view, &sources, Command::MoveMention(-1));
    assert_eq!(selected(&sources, &view), 2);
    go(&mut view, &sources, Command::MoveMention(-1));
    assert_eq!(selected(&sources, &view), 1);

    // Enter takes the chosen row: its name stands where the `@` stood,
    // and the list is gone.
    go(&mut view, &sources, Command::PickMention(None));
    assert_eq!(view.draft, "hello @Zaza ");
    // What is held is the mention as it is written, closed: the composer
    // asks nothing while the user types on behind the name.
    assert_eq!(
        view.mention,
        Some(MentionAsk {
            query: MentionQuery::at("hello @Zaza ", 12).expect("the name"),
            selected: 0,
            closed: true,
        })
    );
    assert!(offered(&sources, &view).is_empty());
    assert_eq!(
        view.picked,
        [Picked {
            text: "@Zaza".to_owned(),
            target: MentionTarget::Member(UserId(9)),
            notify: true,
        }]
    );

    // A press takes the row that was pressed, in the middle of a text.
    "hello @Zaza and @jo too".clone_into(&mut view.draft);
    go(
        &mut view,
        &sources,
        Command::SetMentionQuery(MentionQuery::at("hello @Zaza and @jo too", 19)),
    );
    go(&mut view, &sources, Command::PickMention(Some(0)));
    assert_eq!(view.draft, "hello @Zaza and @Jonas too");
    assert_eq!(view.picked.len(), 2);
    // A place that is not in the list takes nothing and closes it.
    typing(&mut view, &sources, "@");
    go(&mut view, &sources, Command::PickMention(Some(40)));
    assert_eq!((view.draft.as_str(), &view.mention), ("@", &None));

    // Escape closes the list for the mention it was open for; the text
    // stays, and the keys are the composer's again.
    typing(&mut view, &sources, "@z");
    assert_eq!(offered(&sources, &view).len(), 1);
    go(&mut view, &sources, Command::CloseMentions);
    assert!(offered(&sources, &view).is_empty());
    assert_eq!(view.draft, "@z");
    go(&mut view, &sources, Command::MoveMention(1));
    go(&mut view, &sources, Command::PickMention(None));
    assert_eq!(view.draft, "@z");
    // Another text opens it again.
    typing(&mut view, &sources, "@za");
    assert_eq!(offered(&sources, &view).len(), 1);

    // The list belongs to its chat: leaving the channel closes it and
    // forgets who was named.
    view.leave_chat();
    assert_eq!((&view.mention, view.picked.len()), (&None, 0));
}

#[test]
fn what_goes_out_names_members_where_the_composer_shows_names() {
    let pick = |text: &str, target| Picked {
        text: text.to_owned(),
        target,
        notify: true,
    };
    let jonas = pick("@Jonas", MentionTarget::Member(UserId(JONAS)));
    let helpers = pick("@Helpers", MentionTarget::Role(RoleId(200)));
    let everyone = pick("@everyone", MentionTarget::Everyone);
    let mentions = |users: &[u64], roles: &[u64], everyone| v2::Mentions {
        user_ids: users.to_vec(),
        role_ids: roles.to_vec(),
        everyone,
    };

    // Nothing was taken from the list: the text is the text.
    assert_eq!(
        written("hi @Jonas", &[]),
        ("hi @Jonas".to_owned(), mentions(&[], &[], false))
    );
    let picked = [jonas.clone(), helpers, everyone];
    assert_eq!(
        written("@Jonas and @Helpers: look, @everyone!", &picked),
        (
            "<@8> and <@&200>: look, @everyone!".to_owned(),
            mentions(&[JONAS], &[200], true)
        )
    );
    // A name the user took out again notifies nobody; one that stands
    // twice is listed once.
    assert_eq!(
        written("@Jonas, @Jonas?", &picked),
        ("<@8>, <@8>?".to_owned(), mentions(&[JONAS], &[], false))
    );
    // A name is a whole word: "@Jonasson" is somebody else, or nobody.
    assert_eq!(
        written("@Jonasson and me@Jonas.", core::slice::from_ref(&jonas)),
        (
            "@Jonasson and me<@8>.".to_owned(),
            mentions(&[JONAS], &[], false)
        )
    );
    // Of two names that stand at a place, the longer one does.
    let long = pick("@Jonas K", MentionTarget::Member(UserId(77)));
    assert_eq!(
        written("@Jonas K and @Jonas", &[jonas.clone(), long]),
        (
            "<@77> and <@8>".to_owned(),
            mentions(&[77, JONAS], &[], false)
        )
    );
    // Two members who go by the same name each have their place, in the
    // order they were taken.
    let other = pick("@Jonas", MentionTarget::Member(UserId(78)));
    assert_eq!(
        written("@Jonas @Jonas @Jonas", &[jonas.clone(), other]),
        (
            "<@8> <@78> <@78>".to_owned(),
            mentions(&[JONAS, 78], &[], false)
        )
    );
    // A place that notified nobody in the message being changed still
    // notifies nobody.
    let quiet = Picked {
        notify: false,
        ..jonas
    };
    assert_eq!(
        written("see @Jonas", &[quiet]),
        ("see <@8>".to_owned(), mentions(&[], &[], false))
    );
    // Text of any script, and a sign at the very end.
    assert_eq!(
        written("привет @ и @", &[]),
        ("привет @ и @".to_owned(), mentions(&[], &[], false))
    );
}

#[test]
fn a_message_with_a_mention_is_sent_edited_and_given_back() {
    let (sources, mut view) = crowd();
    typing(&mut view, &sources, "ping @jo");
    go(&mut view, &sources, Command::PickMention(None));
    view.draft.push_str("and @Zaza by hand");
    let effects = go(&mut view, &sources, Command::SendDraft);
    let ChatCall::Send {
        text,
        mentions,
        draft,
        ..
    } = the_call(&effects)
    else {
        panic!("a message was expected");
    };
    // Jonas was taken from the list; "Zaza" was typed, and is text.
    assert_eq!(text, "ping <@8> and @Zaza by hand");
    assert_eq!(mentions.user_ids, [JONAS]);
    assert_eq!(draft.text, "ping @Jonas and @Zaza by hand");
    assert_eq!((view.draft.as_str(), view.picked.len()), ("", 0));

    // The party does not take it: the composer holds it again, with who
    // was named, so that the second attempt names them too.
    done(
        &mut view,
        &sources,
        ChatDone::NotSent {
            draft: draft.clone(),
            reply_to: None,
            error: ChatError::TooManyUnsent,
        },
    );
    assert_eq!(view.draft, "ping @Jonas and @Zaza by hand");
    let again = go(&mut view, &sources, Command::SendDraft);
    assert!(matches!(
        the_call(&again),
        ChatCall::Send { mentions, .. } if mentions.user_ids == [JONAS]
    ));

    // The user's own message with a mention, a place that names somebody
    // the message did not list, and everyone.
    let mut mine = message(5, ME, "<@8>, <@9> and @everyone: lunch?");
    mine.mentions = v2::Mentions {
        user_ids: vec![JONAS],
        role_ids: Vec::new(),
        everyone: true,
    };
    let mut sources = sources;
    data(&mut sources)
        .chats
        .insert(GENERAL, chat(GENERAL, vec![mine]));
    go(&mut view, &sources, Command::EditMessage(MessageId(5)));
    assert_eq!(view.draft, "@Jonas, @Zaza and @everyone: lunch?");
    // A new name from the list is added to those it had; the place that
    // notified nobody stays one.
    let text = "@Jonas, @Zaza and @everyone: lunch? @".to_owned();
    typing(&mut view, &sources, &text);
    go(&mut view, &sources, Command::PickMention(Some(2)));
    assert_eq!(view.draft, "@Jonas, @Zaza and @everyone: lunch? @Helpers ");
    let effects = go(&mut view, &sources, Command::SendDraft);
    let ChatCall::Edit {
        message: 5,
        text,
        mentions,
        ..
    } = the_call(&effects)
    else {
        panic!("an edit was expected");
    };
    assert_eq!(text, "<@8>, <@9> and @everyone: lunch? <@&200>");
    assert_eq!(
        mentions,
        &v2::Mentions {
            user_ids: vec![JONAS],
            role_ids: vec![200],
            everyone: true,
        }
    );
    // Taking "everyone" out of the text takes it out of the mentions.
    go(&mut view, &sources, Command::EditMessage(MessageId(5)));
    view.draft = "@Jonas: lunch?".to_owned();
    let effects = go(&mut view, &sources, Command::SendDraft);
    assert!(matches!(
        the_call(&effects),
        ChatCall::Edit { text, mentions, .. }
            if text == "<@8>: lunch?" && !mentions.everyone && mentions.user_ids == [JONAS]
    ));
}

#[test]
fn a_message_names_fifty_members_and_roles_at_most() {
    let (mut sources, mut view) = crowd();
    let party = data(&mut sources);
    let mut members = vec![member(ME, "Mila")];
    members.extend((0..60).map(|n| member(1000 + n, &format!("G{n:02}"))));
    party.members = table(members, |member| member.user_id);
    for n in 0..MAX_PICKED_MENTIONS {
        let text = format!("{}@G{n:02}", view.draft);
        typing(&mut view, &sources, &text);
        go(&mut view, &sources, Command::PickMention(Some(0)));
    }
    assert_eq!(view.picked.len(), MAX_PICKED_MENTIONS);
    assert!(view.toasts.is_empty());
    let before = view.draft.clone();
    let text = format!("{before}@G55");
    typing(&mut view, &sources, &text);
    go(&mut view, &sources, Command::PickMention(Some(0)));
    // One more is not put into the text, and the notice says why.
    assert_eq!(view.draft, text);
    assert_eq!(
        texts(&view),
        [(
            "A message mentions fifty members and roles at most.",
            ToastKind::Failed
        )]
    );
    // A name that was taken out of the text makes room again.
    let shorter = before.replacen("@G00 ", "", 1);
    let text = format!("{shorter}@G55");
    typing(&mut view, &sources, &text);
    go(&mut view, &sources, Command::PickMention(Some(0)));
    assert_eq!(view.draft, format!("{shorter}@G55 "));
    assert_eq!(view.picked.len(), MAX_PICKED_MENTIONS);
}

#[test]
fn a_channel_counts_its_unread_mentions_and_a_message_says_that_it_names_the_user() {
    let mut named = message(2, JONAS, "hey <@7>");
    named.mentions_me = true;
    let (mut sources, view) = talking(vec![message(1, JONAS, "one"), named]);
    data(&mut sources).read_states = table(
        vec![v2::ReadState {
            channel_id: GENERAL,
            last_read_id: 1,
            last_message_id: 2,
            mention_count: 3,
        }],
        |marker| marker.channel_id,
    );
    let state = project(&sources, &view, NOW);
    let general = &state.text_channels[0];
    assert_eq!(
        (general.unread, general.mentions, general.mention_badge()),
        (true, 3, Some("3".to_owned()))
    );
    assert_eq!(
        messages(&state.chat)
            .iter()
            .map(|row| (row.text.as_str(), row.mentions_me))
            .collect::<Vec<_>>(),
        [("one", false), ("hey @Mila", true)]
    );
    // A count beyond what a row shows is "99+"; none is no badge.
    let mut channel = general.clone();
    channel.mentions = 100;
    assert_eq!(channel.mention_badge().as_deref(), Some("99+"));
    channel.mentions = 99;
    assert_eq!(channel.mention_badge().as_deref(), Some("99"));
    channel.mentions = 0;
    assert_eq!(channel.mention_badge(), None);
}

// --- The pictures of images ---

/// The record of a file that says it is a picture of `kind`, `size` bytes
/// long, with a hash of its own.
fn image(id: u64, kind: &str, size: u64) -> v2::Attachment {
    v2::Attachment {
        id,
        name: format!("picture-{id}"),
        size,
        media_type: kind.to_owned(),
        sha512: vec![u8::try_from(id % 251).unwrap(); 64].into(),
        width: 0,
        height: 0,
    }
}

fn hash_of(attachment: &v2::Attachment) -> PictureHash {
    PictureHash::from_slice(&attachment.sha512).expect("a hash")
}

/// What the attachments of the message `id` are drawn as.
fn drawn_as(sources: &Sources, view: &ViewState, id: u64) -> Vec<Attachment> {
    shown(sources, view)
        .message(MessageId(id))
        .expect("the message")
        .attachments
        .clone()
}

#[test]
fn an_image_is_a_picture_once_its_copy_is_there_and_a_file_card_otherwise() {
    let png = image(1, "image/png", 300_000);
    let mut with_picture = message(1, JONAS, "look");
    with_picture.attachments = vec![png.clone(), file(900, "notes.txt", 4300)];
    let (mut sources, view) = talking(vec![with_picture]);

    // Not there yet: the frame of a picture, empty, and the file beside
    // it is a file card as before.
    let drawn = drawn_as(&sources, &view, 1);
    assert!(matches!(
        &drawn[0],
        Attachment::Image {
            id: 1,
            picture: None,
            download: Transfer::Idle,
            ..
        }
    ));
    assert!(matches!(&drawn[1], Attachment::File { id: 900, .. }));

    // The driver made the copy: the picture is drawn, and it is the copy.
    let copy = Picture::from_bytes(vec![1, 2, 3]);
    data(&mut sources).previews = Arc::new(BTreeMap::from([(hash_of(&png), Some(copy.clone()))]));
    let drawn = drawn_as(&sources, &view, 1);
    let Attachment::Image {
        name,
        size,
        picture,
        ..
    } = &drawn[0]
    else {
        panic!("a picture");
    };
    assert_eq!(
        (name.as_str(), size.as_str(), picture),
        ("picture-1", "292.9 KB", &Some(copy))
    );
    // Saving it is the download of any file: the frame says how far.
    data(&mut sources).transfers.insert(
        30,
        transfer(
            30,
            TransferKind::Download { attachment_id: 1 },
            TransferStatus::Active,
        ),
    );
    assert!(matches!(
        &drawn_as(&sources, &view, 1)[0],
        Attachment::Image {
            download: Transfer::Running(25),
            ..
        }
    ));

    // The file turned out to be no picture: a file card.
    data(&mut sources).previews = Arc::new(BTreeMap::from([(hash_of(&png), None)]));
    assert!(matches!(
        &drawn_as(&sources, &view, 1)[0],
        Attachment::File { id: 1, .. }
    ));
}

#[test]
fn only_a_short_file_that_says_it_is_an_image_is_fetched_by_itself() {
    let wanted = |attachment: v2::Attachment| {
        let mut row = message(1, JONAS, "");
        row.attachments = vec![attachment];
        let (sources, view) = talking(vec![row]);
        wanted_previews(&view, &sources)
            .into_iter()
            .map(|item| (item.session, item.attachment.id))
            .collect::<Vec<_>>()
    };
    for kind in ["image/png", "image/jpeg", "image/gif", "image/webp"] {
        assert_eq!(wanted(image(1, kind, 1000)), [(SessionKey(1), 1)], "{kind}");
    }
    // Other files, and images the window does not decode.
    for kind in [
        "",
        "text/plain",
        "application/octet-stream",
        "image/svg+xml",
        "image/bmp",
        "IMAGE/PNG",
        "image/png; charset=x",
    ] {
        assert!(wanted(image(1, kind, 1000)).is_empty(), "{kind}");
    }
    // The longest file that is fetched, and one byte more.
    assert_eq!(
        wanted(image(1, "image/png", MAX_PREVIEW_FILE_BYTES)).len(),
        1
    );
    assert!(wanted(image(1, "image/png", MAX_PREVIEW_FILE_BYTES + 1)).is_empty());
    assert!(wanted(image(1, "image/png", 0)).is_empty());
    // A record that names no file.
    assert!(wanted(image(0, "image/png", 1000)).is_empty());
    let mut hashless = image(1, "image/png", 1000);
    hashless.sha512 = vec![1; 20].into();
    assert!(wanted(hashless.clone()).is_empty());
    // Such a file is a file card, whatever the driver has.
    let mut row = message(1, JONAS, "");
    row.attachments = vec![image(1, "image/png", MAX_PREVIEW_FILE_BYTES + 1), hashless];
    let (sources, view) = talking(vec![row]);
    assert!(
        drawn_as(&sources, &view, 1)
            .iter()
            .all(|drawn| matches!(drawn, Attachment::File { .. }))
    );
}

#[test]
fn pictures_are_wanted_for_the_newest_images_of_the_chat_on_show_and_for_no_other() {
    // More images than the window draws, two of them the same file.
    let shown_most = u64::try_from(MAX_SHOWN_PREVIEWS).unwrap();
    let count = shown_most + 5;
    let mut rows: Vec<ChatMessage> = (1..=count)
        .map(|id| {
            let mut row = message(id, JONAS, "");
            row.attachments = vec![image(id, "image/png", 1000)];
            row
        })
        .collect();
    let mut twin = image(9000, "image/png", 1000);
    twin.sha512 = image(count, "image/png", 1000).sha512;
    rows.last_mut().unwrap().attachments.push(twin);
    let (mut sources, mut view) = talking(rows);

    let wanted = wanted_previews(&view, &sources);
    assert_eq!(wanted.len(), MAX_SHOWN_PREVIEWS);
    // Newest first, each file once.
    assert_eq!(wanted[0].attachment.id, count);
    assert_eq!(wanted[1].attachment.id, count - 1);
    assert_eq!(
        wanted.last().map(|item| item.attachment.id),
        Some(count - shown_most + 1)
    );
    // An image beyond the newest is a file card: nothing is on its way.
    assert!(matches!(
        &drawn_as(&sources, &view, 1)[0],
        Attachment::File { .. }
    ));
    assert!(matches!(
        &drawn_as(&sources, &view, count)[0],
        Attachment::Image { picture: None, .. }
    ));

    // Nothing is wanted while the chat is not what the window draws: the
    // window is in the tray, on Home, in Settings, in the settings of the
    // party, or in a room.
    view.shown = false;
    assert!(wanted_previews(&view, &sources).is_empty());
    view.shown = true;
    // Nobody looking at a window that is on the screen changes nothing:
    // the pictures are there when they look again.
    view.attended = false;
    assert_eq!(wanted_previews(&view, &sources).len(), MAX_SHOWN_PREVIEWS);
    view.attended = true;
    view.view = View::Home;
    assert!(wanted_previews(&view, &sources).is_empty());
    view.view = View::Settings;
    assert!(wanted_previews(&view, &sources).is_empty());
    view.view = View::Party(PartyId(1));
    view.party_settings = Some(crate::model::PartySettingsPage::Overview);
    assert!(wanted_previews(&view, &sources).is_empty());
    view.party_settings = None;
    data(&mut sources).voice_states = table(vec![voice_state(MY_SESSION, ME, LOBBY)], |state| {
        state.session_id
    });
    view.center = CenterView::Room;
    assert!(wanted_previews(&view, &sources).is_empty());
    view.center = CenterView::Chat;
    assert_eq!(wanted_previews(&view, &sources).len(), MAX_SHOWN_PREVIEWS);
    // A chat the engine has not opened has nothing to want.
    data(&mut sources).chats.clear();
    assert!(wanted_previews(&view, &sources).is_empty());
}

// --- "Show images in chat" ---

/// Switches "Show images in chat" as its row of Settings does, and lets
/// the rows of the client database follow at once, as a turn does.
fn show_images(view: &mut ViewState, sources: &mut Sources, on: bool) {
    let effects = go(view, sources, Command::SetShowChatImages(on));
    assert!(
        matches!(effects.as_slice(), [Effect::SaveSettings(_)]),
        "the switch is a row of the database: {effects:?}"
    );
    write_through(sources, &effects);
    assert_eq!(sources.client.settings.appearance.show_chat_images, on);
    assert_eq!(project(sources, view, NOW).show_chat_images, on);
}

/// The attachments the window wants pictures of.
fn wanted_ids(view: &ViewState, sources: &Sources) -> Vec<u64> {
    wanted_previews(view, sources)
        .into_iter()
        .map(|item| item.attachment.id)
        .collect()
}

#[test]
fn with_images_off_an_image_is_a_file_card_until_the_user_asks_for_it() {
    let png = image(1, "image/png", 300_000);
    let jpeg = image(2, "image/jpeg", 1000);
    let mut first = message(1, JONAS, "look");
    first.attachments = vec![png.clone(), file(900, "notes.txt", 4300)];
    let mut second = message(2, JONAS, "");
    second.attachments = vec![jpeg.clone()];
    let (mut sources, mut view) = talking(vec![first, second]);
    // On, as a new client has it: both images are wanted, newest first.
    assert!(sources.client.settings.appearance.show_chat_images);
    assert_eq!(wanted_ids(&view, &sources), [2, 1]);

    // Off: nothing is wanted, so nothing is fetched, with the chat in
    // full view.
    show_images(&mut view, &mut sources, false);
    assert!(wanted_ids(&view, &sources).is_empty());
    // Each image is a file card that offers to show it, even one the
    // driver holds a copy of from before; another file offers nothing.
    let copy = Picture::from_bytes(vec![1, 2, 3]);
    data(&mut sources).previews = Arc::new(BTreeMap::from([(hash_of(&png), Some(copy.clone()))]));
    let drawn = drawn_as(&sources, &view, 1);
    assert_eq!(
        drawn[0],
        Attachment::File {
            id: 1,
            name: "picture-1".to_owned(),
            size: "292.9 KB".to_owned(),
            download: Transfer::Idle,
            kind: FileKind::Image,
            can_show: true,
        }
    );
    assert!(matches!(
        &drawn[1],
        Attachment::File {
            id: 900,
            kind: FileKind::Text,
            can_show: false,
            ..
        }
    ));
    assert!(matches!(
        &drawn_as(&sources, &view, 2)[0],
        Attachment::File { can_show: true, .. }
    ));

    // The user asks for the first one: that file is wanted, no other, and
    // nothing is asked of the engine by the command itself.
    assert!(go(&mut view, &sources, Command::ShowImage(1)).is_empty());
    assert_eq!(wanted_ids(&view, &sources), [1]);
    assert!(matches!(
        &drawn_as(&sources, &view, 1)[0],
        Attachment::Image { id: 1, picture: Some(shown), .. } if *shown == copy
    ));
    assert!(matches!(
        &drawn_as(&sources, &view, 2)[0],
        Attachment::File { can_show: true, .. }
    ));
    // Asked for again, for a file that is no image, for one that is not
    // there: nothing more is remembered or wanted.
    for attachment in [1, 900, 77] {
        assert!(go(&mut view, &sources, Command::ShowImage(attachment)).is_empty());
    }
    assert_eq!(view.revealed, [(1, hash_of(&png))]);
    assert_eq!(wanted_ids(&view, &sources), [1]);

    // Its copy is not there yet: the frame of a picture, empty.
    data(&mut sources).previews = Arc::default();
    assert!(matches!(
        &drawn_as(&sources, &view, 1)[0],
        Attachment::Image { picture: None, .. }
    ));
    // It turned out to be no picture: a file card that offers nothing
    // again.
    data(&mut sources).previews = Arc::new(BTreeMap::from([(hash_of(&png), None)]));
    assert!(matches!(
        &drawn_as(&sources, &view, 1)[0],
        Attachment::File {
            id: 1,
            can_show: false,
            ..
        }
    ));

    // Nothing is wanted while the chat is not what the window draws,
    // asked for or not.
    view.shown = false;
    assert!(wanted_ids(&view, &sources).is_empty());
    view.shown = true;
    // What was asked for in one party is not wanted in another.
    view.revealed = vec![(2, hash_of(&jpeg))];
    assert!(wanted_ids(&view, &sources).is_empty());
    assert!(matches!(
        &drawn_as(&sources, &view, 2)[0],
        Attachment::File { can_show: true, .. }
    ));

    // On again: every image of the chat on show is wanted at once, and
    // has its frame.
    show_images(&mut view, &mut sources, true);
    assert_eq!(wanted_ids(&view, &sources), [2, 1]);
    assert!(matches!(
        &drawn_as(&sources, &view, 2)[0],
        Attachment::Image { picture: None, .. }
    ));
    // And off: at once a file card again.
    show_images(&mut view, &mut sources, false);
    assert!(wanted_ids(&view, &sources).is_empty());
    assert!(matches!(
        &drawn_as(&sources, &view, 2)[0],
        Attachment::File { can_show: true, .. }
    ));
}

#[test]
fn the_images_the_user_asked_for_are_remembered_up_to_a_bound() {
    let count = u64::try_from(MAX_REVEALED_IMAGES).unwrap() + 3;
    let rows: Vec<ChatMessage> = (1..=count)
        .map(|id| {
            let mut row = message(id, JONAS, "");
            row.attachments = vec![image(id, "image/png", 1000)];
            row
        })
        .collect();
    let (mut sources, mut view) = talking(rows);
    show_images(&mut view, &mut sources, false);
    for id in 1..=count {
        go(&mut view, &sources, Command::ShowImage(id));
    }
    assert_eq!(view.revealed.len(), MAX_REVEALED_IMAGES);
    assert_eq!(wanted_previews(&view, &sources).len(), MAX_REVEALED_IMAGES);
    // The ones asked for longest ago gave way: they offer to be shown
    // again.
    for id in 1..=3 {
        assert!(
            matches!(
                &drawn_as(&sources, &view, id)[0],
                Attachment::File { can_show: true, .. }
            ),
            "{id}"
        );
    }
    for id in [4, count] {
        assert!(
            matches!(&drawn_as(&sources, &view, id)[0], Attachment::Image { .. }),
            "{id}"
        );
    }
}

#[test]
fn the_chip_of_an_upload_says_what_the_file_is_and_shows_an_image() {
    let (mut sources, view) = talking(Vec::new());
    let party = data(&mut sources);
    for (id, name) in [
        (1, "shot.png"),
        (2, "main.rs"),
        (3, "pack.zip"),
        (4, "file-4.bin"),
    ] {
        let mut row = transfer(
            id,
            TransferKind::Upload {
                channel_id: GENERAL,
            },
            TransferStatus::Active,
        );
        row.name = name.to_owned();
        party.transfers.insert(id, row);
    }
    party.chats.get_mut(&GENERAL).unwrap().uploads = vec![1, 2, 3, 4];
    let chips = |sources: &Sources| -> Vec<(FileKind, Option<Picture>)> {
        shown(sources, &view)
            .uploads
            .into_iter()
            .map(|upload| (upload.kind, upload.picture))
            .collect()
    };
    // By the name, while nobody has looked into the file.
    assert_eq!(
        chips(&sources),
        [
            (FileKind::Image, None),
            (FileKind::Code, None),
            (FileKind::Archive, None),
            (FileKind::Other, None)
        ]
    );

    // The driver made the copy of the image: its chip shows it.
    let copy = Picture::from_bytes(vec![4, 5, 6]);
    data(&mut sources).upload_pictures.insert(1, copy.clone());
    assert_eq!(chips(&sources)[0], (FileKind::Image, Some(copy)));

    // The party has the files and says what it found in them: text in the
    // one that is called a picture, a picture in the one that says
    // nothing.
    let party = data(&mut sources);
    party.upload_pictures.clear();
    party.transfers.get_mut(&1).unwrap().media_type = "text/plain".to_owned();
    party.transfers.get_mut(&4).unwrap().media_type = "image/jpeg".to_owned();
    assert_eq!(
        chips(&sources),
        [
            (FileKind::Text, None),
            (FileKind::Code, None),
            (FileKind::Archive, None),
            (FileKind::Image, None)
        ]
    );
}
