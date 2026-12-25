//! Who a line is about: members by the name they have now, people who are
//! gone by the last name the party knew them by.

use parties_core::ChatMessage;
use parties_proto::v2::{self, FormerMember, system_notice};

use super::super::super::source::{PartyData, Sources};
use super::super::super::testing::{
    GENERAL, JONAS, ME, NOW, chat, data, member, message, one_party, table,
};
use super::{on_party, with_roles};
use crate::live::project::project;
use crate::live::view::Drawer;
use crate::model::{
    AuditActor, AuditCategory, AuditPart, Chat, ChatDrawer, ChatItem, Message, SystemPart,
};

/// Somebody who was a member and is gone.
const ADA: u64 = 55;

/// Gone too, from before the party kept names.
const UNNAMED: u64 = 56;

/// A party that told the window of Ada, who is gone.
fn told_of_ada() -> Sources {
    let mut sources = one_party();
    learn(data(&mut sources), ADA, "Ada");
    sources
}

fn learn(party: &mut PartyData, user_id: u64, name: &str) {
    let name = name.to_owned();
    assert!(party.former.learn(&FormerMember { user_id, name }));
}

/// The chat of #general with these rows.
fn shown(sources: &mut Sources, rows: Vec<ChatMessage>) -> Chat {
    data(sources).chats.insert(GENERAL, chat(GENERAL, rows));
    project(sources, &on_party(), NOW).chat
}

fn written(chat: &Chat) -> Vec<&Message> {
    chat.items
        .iter()
        .filter_map(|item| match item {
            ChatItem::Message(message) => Some(&**message),
            _ => None,
        })
        .collect()
}

#[test]
fn a_message_names_the_people_who_are_gone() {
    let mut sources = told_of_ada();
    let mut answer = message(3, JONAS, "ask <@55>, not <@56>");
    answer.mentions.user_ids = vec![ADA];
    answer.reply_to = Some(v2::ReplyReference {
        message_id: 1,
        author_id: ADA,
        excerpt: "I am <@55>".to_owned(),
        ..v2::ReplyReference::default()
    });
    let mut joined = message(4, 0, "");
    joined.system = Some(v2::SystemNotice {
        kind: Some(system_notice::Kind::MemberJoined(v2::MemberJoinedNotice {
            user_id: UNNAMED,
            join_code_creator_id: ADA,
        })),
    });
    let rows = vec![
        message(1, ADA, "I was here"),
        message(2, UNNAMED, "and I"),
        answer,
        joined,
    ];
    let chat = shown(&mut sources, rows);

    let rows = written(&chat);
    assert_eq!(rows[0].author, "Ada");
    assert_eq!(rows[1].author, "Former member", "no name is known");
    assert_eq!(rows[2].text, "ask @Ada, not <@56>");
    let above = rows[2].reply_to.as_ref().expect("an answer");
    assert_eq!(
        (above.author.as_str(), above.excerpt.as_str()),
        ("Ada", "I am @Ada")
    );
    let Some(ChatItem::System(line)) = chat.items.last() else {
        panic!("the line of the party: {:?}", chat.items.last());
    };
    let names: Vec<&str> = line
        .parts
        .iter()
        .filter_map(|part| match part {
            SystemPart::Name(name) => Some(name.as_str()),
            SystemPart::Text(_) => None,
        })
        .collect();
    assert_eq!(names, ["Former member", "Ada"]);
}

#[test]
fn search_and_pins_name_the_people_who_are_gone() {
    let mut sources = told_of_ada();
    data(&mut sources)
        .chats
        .insert(GENERAL, chat(GENERAL, Vec::new()));
    let mut view = on_party();
    view.chat_found = Some(vec![message(1, ADA, "I was here")]);
    view.chat_pins = Some(vec![message(2, ADA, "keep this")]);
    view.chat_drawer = Some(Drawer::Search);
    let Some(ChatDrawer::Search(search)) = project(&sources, &view, NOW).chat.drawer else {
        panic!("the search is open");
    };
    assert_eq!(search.results.expect("results")[0].author, "Ada");
    view.chat_drawer = Some(Drawer::Pinned);
    let Some(ChatDrawer::Pinned(pins)) = project(&sources, &view, NOW).chat.drawer else {
        panic!("the pins are open");
    };
    assert_eq!(pins[0].author, "Ada");
}

#[test]
fn a_member_goes_by_the_name_they_have_now() {
    let mut sources = one_party();
    learn(data(&mut sources), JONAS, "Somebody else");
    let chat = shown(&mut sources, vec![message(1, JONAS, "hi <@7>")]);
    assert_eq!(written(&chat)[0].author, "Jonas");

    // Of a large party the session mirrors a part: who is missing from it
    // need not be gone.
    data(&mut sources).members_partial = true;
    let chat = shown(&mut sources, vec![message(1, UNNAMED, "hi")]);
    assert_eq!(written(&chat)[0].author, "Unknown member");
    data(&mut sources).members = table(vec![member(ME, "Mila")], |member| member.user_id);
    let chat = shown(&mut sources, vec![message(1, JONAS, "hi")]);
    assert_eq!(written(&chat)[0].author, "Somebody else");
}

#[test]
fn the_pages_of_the_settings_name_the_people_who_are_gone() {
    let mut sources = with_roles();
    learn(data(&mut sources), ADA, "Ada");
    let mut view = on_party();
    let pages = view.admin.pages.entry(1).or_default();
    pages.codes = vec![v2::JoinCode {
        id: 12,
        creator_id: ADA,
        state: v2::JoinCodeState::Spent as i32,
        redeemed_by: vec![ADA],
        ..v2::JoinCode::default()
    }];
    pages.bans = vec![v2::Ban {
        id: 13,
        user_id: UNNAMED,
        actor_id: ADA,
        ..v2::Ban::default()
    }];
    pages.audit = vec![v2::AuditEntry {
        id: 900,
        actor_id: ADA,
        action: v2::AuditAction::MemberKicked as i32,
        ..v2::AuditEntry::default()
    }];
    pages.name_rows();

    let admin = project(&sources, &view, NOW).party_admin;
    let code = &admin.join_codes.codes[0];
    assert_eq!(code.creator, "Ada");
    assert!(code.note.contains("Ada"), "{}", code.note);
    assert!(admin.bans[0].by.starts_with("Ada"), "{}", admin.bans[0].by);
    assert_eq!(admin.audit.entries[0].actor.name(), "Ada");
}

#[test]
fn an_audit_entry_reads_as_a_sentence() {
    let sources = with_roles();
    let mut view = on_party();
    let pages = view.admin.pages.entry(1).or_default();
    pages.audit = vec![
        v2::AuditEntry {
            id: 900,
            actor_id: JONAS,
            action: v2::AuditAction::MemberKicked as i32,
            target: Some(v2::AuditTarget {
                kind: v2::AuditTargetKind::Member as i32,
                id: 55,
                name: "Maks".to_owned(),
            }),
            reason: "spam".to_owned(),
            ..v2::AuditEntry::default()
        },
        v2::AuditEntry {
            id: 800,
            actor_id: 0,
            action: v2::AuditAction::MemberTimeoutEnded as i32,
            ..v2::AuditEntry::default()
        },
        v2::AuditEntry {
            id: 700,
            actor_id: 4040,
            action: 9999,
            ..v2::AuditEntry::default()
        },
    ];
    pages.audit_has_older = true;

    let audit = project(&sources, &view, NOW).party_admin.audit;
    assert!(audit.has_older);
    assert_eq!(audit.entries[0].actor.name(), "Jonas");
    assert_eq!(
        audit.entries[0].action,
        [
            AuditPart::Text("kicked Maks".to_owned()),
            AuditPart::Text(": spam".to_owned())
        ]
    );
    assert_eq!(audit.entries[0].category, AuditCategory::Members);
    assert_eq!(audit.entries[1].actor, AuditActor::Server);
    assert_eq!(
        audit.entries[1].action,
        [AuditPart::Text("ended the timeout of a member".to_owned())]
    );
    // An action and an actor this version does not know still read.
    assert_eq!(audit.entries[2].actor.name(), "A former member");
    assert_eq!(
        audit.entries[2].action,
        [AuditPart::Text(
            "did something this version does not know".to_owned()
        )]
    );
}
