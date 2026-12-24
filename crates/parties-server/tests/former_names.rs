//! The names of people whose membership ended
//! (`docs/architecture/03-protocol-v2.md` section 5.6, "Former members"):
//! kept when somebody is kicked, is banned or leaves, sent beside what
//! names them, and only there.

mod common;

use common::temp::TempDatabase;
use common::{Client, Harness, Login, config};
use parties_perm::{ChannelId, Permissions};
use parties_proto::names::{MAX_FORMER_MEMBERS_PER_EVENT, MAX_FORMER_MEMBERS_PER_PAGE};
use parties_proto::v2::{self, client_frame::Body, event, response::Payload};
use parties_server::Storage;
use parties_server::storage::{MIGRATIONS, SCHEMA_VERSION};

/// The names a page or an event carries, as pairs of id and name.
fn names(former: &[v2::FormerMember]) -> Vec<(u64, &str)> {
    former
        .iter()
        .map(|former| (former.user_id, former.name.as_str()))
        .collect()
}

fn kick(member: Client) -> Body {
    Body::KickMember(v2::KickMember {
        user_id: member.user.0,
    })
}

fn ban(member: Client) -> Body {
    Body::BanMember(v2::BanMember {
        user_id: member.user.0,
        duration_seconds: 0,
    })
}

fn nickname(member: Client, name: &str) -> Body {
    Body::SetNickname(v2::SetNickname {
        user_id: member.user.0,
        nickname: name.to_owned(),
    })
}

fn history(h: &mut Harness, client: Client, channel: ChannelId) -> v2::HistoryPage {
    let request = Body::FetchHistory(v2::FetchHistory {
        channel_id: channel.0,
        limit: 100,
        ..Default::default()
    });
    match h.page(client, request) {
        Payload::FetchHistory(page) => page,
        other => panic!("not a page of history: {other:?}"),
    }
}

fn search(h: &mut Harness, client: Client, words: &str) -> v2::SearchPage {
    let request = Body::SearchMessages(v2::SearchMessages {
        query: words.to_owned(),
        ..Default::default()
    });
    match h.page(client, request) {
        Payload::SearchMessages(page) => page,
        other => panic!("not a page of results: {other:?}"),
    }
}

/// The newest event of a client.
fn newest(h: &Harness, client: Client) -> event::Body {
    let event = h.mirror(client).events.last().expect("an event");
    event.body.clone().expect("a body")
}

fn mentioning(user: Client) -> Option<v2::Mentions> {
    Some(v2::Mentions {
        user_ids: vec![user.user.0],
        ..Default::default()
    })
}

#[test]
fn a_kick_a_ban_and_leaving_keep_the_name_the_party_last_saw() {
    let (mut h, owner) = Harness::open();
    let general = h.channel("general");
    let kicked = h.join(2, "Ada");
    let banned = h.join(3, "Bob");
    let gone = h.join(4, "Cleo");
    let stays = h.join(5, "Dan");
    h.ok(owner, nickname(kicked, "Countess"));
    for client in [kicked, banned, gone, stays] {
        h.send(client, general, "I was here");
    }
    h.ok(owner, kick(kicked));
    h.ok(owner, ban(banned));
    h.ok(gone, Body::LeaveServer(v2::LeaveServer {}));

    let expected = [
        (kicked.user.0, "Countess"),
        (banned.user.0, "Bob"),
        (gone.user.0, "Cleo"),
    ];
    let page = history(&mut h, owner, general);
    assert_eq!(names(&page.former_members), expected);

    // The names are in the database, and an account that comes back is
    // another one: what the old one wrote keeps the old name.
    let mut h = h.restart();
    let again = h.join(4, "Cleopatra");
    assert_ne!(again.user, gone.user);
    let page = history(&mut h, again, general);
    assert_eq!(names(&page.former_members), expected);
}

#[test]
fn everything_that_shows_a_message_names_its_former_members() {
    let (mut h, owner) = Harness::open();
    let general = h.channel("general");
    let ada = h.join(2, "Ada");
    let bob = h.join(3, "Bob");
    let first = h.send(ada, general, "gooseberry");
    let mention = h.send_with(
        bob,
        v2::SendMessage {
            channel_id: general.0,
            text: format!("raspberry <@{}>", ada.user.0),
            mentions: mentioning(ada),
            ..Default::default()
        },
    );
    h.ok(
        owner,
        Body::PinMessage(v2::PinMessage {
            message_id: first.id,
        }),
    );
    h.ok(owner, kick(ada));
    let ada_only = [(ada.user.0, "Ada")];

    // Someone who was there, and someone who never saw her.
    let late = h.join(4, "Dan");
    for client in [bob, late] {
        let page = history(&mut h, client, general);
        assert_eq!(names(&page.former_members), ada_only);
        let message = page.messages.iter().find(|message| message.id == first.id);
        assert_eq!(message.expect("her message").author_id, ada.user.0);

        let page = search(&mut h, client, "gooseberry");
        assert_eq!(page.messages.len(), 1);
        assert_eq!(names(&page.former_members), ada_only);
        let page = search(&mut h, client, "raspberry");
        assert_eq!(page.messages.len(), 1, "it mentions her and is not hers");
        assert_eq!(names(&page.former_members), ada_only);

        let request = Body::FetchPins(v2::FetchPins {
            channel_id: general.0,
        });
        let Payload::FetchPins(page) = h.page(client, request) else {
            panic!("FetchPins answers with the pins");
        };
        assert_eq!(names(&page.former_members), ada_only);
    }

    // A reply to what she wrote: the answer and the event name her.
    let reply = Body::SendMessage(v2::SendMessage {
        channel_id: general.0,
        text: "she did".to_owned(),
        reply_to_id: first.id,
        ..Default::default()
    });
    let Some(Payload::SendMessage(result)) = h.ok(bob, reply) else {
        panic!("SendMessage answers with the message");
    };
    let quoted = result.message.expect("the message").reply_to;
    assert_eq!(quoted.expect("the original").author_id, ada.user.0);
    assert_eq!(names(&result.former_members), ada_only);
    let event::Body::MessageCreated(created) = newest(&h, late) else {
        panic!("everyone is told of the message");
    };
    assert_eq!(names(&created.former_members), ada_only);

    // An answer to somebody who mentioned her quotes the mention. Its page
    // does not say whom the quoted message mentions; the name comes anyway.
    let request = v2::SendMessage {
        channel_id: general.0,
        text: "blackberry".to_owned(),
        reply_to_id: mention.id,
        ..Default::default()
    };
    h.send_with(late, request);
    let page = search(&mut h, late, "blackberry");
    let quoted = page.messages[0].reply_to.clone().expect("the original");
    assert_eq!(quoted.excerpt, format!("raspberry <@{}>", ada.user.0));
    assert_eq!(names(&page.former_members), ada_only);

    // An edit keeps the mention of her, and cannot add one that was not
    // there.
    let edit = |message: u64, text: &str| {
        Body::EditMessage(v2::EditMessage {
            message_id: message,
            text: text.to_owned(),
            mentions: mentioning(ada),
        })
    };
    h.ok(bob, edit(mention.id, "raspberries"));
    let event::Body::MessageUpdated(updated) = newest(&h, late) else {
        panic!("everyone is told of the edit");
    };
    let edited = updated.edit.expect("the edit");
    assert_eq!(edited.mentions, mentioning(ada));
    assert_eq!(names(&edited.former_members), ada_only);
    let other = h.send(bob, general, "cherry");
    h.ok(bob, edit(other.id, "cherries"));
    let event::Body::MessageUpdated(updated) = newest(&h, late) else {
        panic!("everyone is told of the edit");
    };
    let edited = updated.edit.expect("the edit");
    assert_eq!(edited.mentions, Some(v2::Mentions::default()));
    assert!(edited.former_members.is_empty());
    h.check();
}

/// The quote of a reply is history, and so is the name of who wrote what it
/// quotes: the event of one message differs between its receivers.
#[test]
fn a_quoted_name_goes_only_to_who_may_read_history() {
    let (mut h, owner) = Harness::open();
    let general = h.channel("general");
    let ada = h.join(2, "Ada");
    let reads = h.join(3, "Bob");
    let does_not = h.join(4, "Cleo");
    let old = h.send(ada, general, "gooseberry");
    h.ok(owner, kick(ada));
    let overwrite = v2::Overwrite {
        allow: 0,
        deny: Permissions::READ_MESSAGE_HISTORY.bits(),
        target: Some(v2::overwrite::Target::UserId(does_not.user.0)),
    };
    h.ok(
        owner,
        Body::SetOverwrite(v2::SetOverwrite {
            channel_id: general.0,
            base_revision: h.revision(general),
            overwrite: Some(overwrite),
        }),
    );

    let reply = v2::SendMessage {
        channel_id: general.0,
        text: "she did".to_owned(),
        reply_to_id: old.id,
        ..Default::default()
    };
    h.send_with(owner, reply);
    let told = |client| {
        let event::Body::MessageCreated(created) = newest(&h, client) else {
            panic!("both are told of the message");
        };
        let quote = created.message.expect("the message").reply_to;
        (quote.map(|quote| quote.author_id), created.former_members)
    };
    let (quoted, former) = told(reads);
    assert_eq!(quoted, Some(ada.user.0));
    assert_eq!(names(&former), [(ada.user.0, "Ada")]);
    let (quoted, former) = told(does_not);
    assert_eq!(quoted, None);
    assert_eq!(names(&former), []);
}

#[test]
fn a_page_names_only_former_members_it_refers_to() {
    let (mut h, owner) = Harness::open();
    let general = h.channel("general");
    let other = h.create_channel(owner, v2::ChannelKind::Text, "other", None);
    let ada = h.join(2, "Ada");
    let bob = h.join(3, "Bob");
    let quiet = h.join(4, "Cleo");
    h.send(ada, other, "here");
    h.send(ada, other, "and here");
    h.send(owner, other, "a member's own");
    h.send(bob, general, "elsewhere");
    for gone in [ada, bob, quiet] {
        h.ok(owner, kick(gone));
    }
    let page = history(&mut h, owner, other);
    assert_eq!(page.messages.len(), 3);
    assert_eq!(
        names(&page.former_members),
        [(ada.user.0, "Ada")],
        "once, without the owner, and without those the page does not name"
    );
}

#[test]
fn a_notice_a_join_code_the_audit_log_and_a_ban_name_their_former_members() {
    let (mut h, owner) = Harness::open();
    let general = h.channel("general");
    let staff = h.create_role(
        owner,
        "Staff",
        Permissions::BAN_MEMBERS | Permissions::CREATE_JOIN_CODES,
    );
    let mia = h.join(2, "Mia");
    h.assign(owner, mia, staff);
    let request = v2::CreateJoinCode {
        label: "for a friend".to_owned(),
        max_uses: 1,
        ..Default::default()
    };
    let (_, code) = h.create_code(mia, request);
    let ada = h
        .login(3, &Login::named("Ada").with_code(&code))
        .expect("admitted");
    h.ok(mia, ban(ada));
    h.ok(owner, kick(mia));

    // The notice says who joined, and by whose code.
    let page = history(&mut h, owner, general);
    let mut told = names(&page.former_members);
    told.sort_unstable();
    let mut both = [(ada.user.0, "Ada"), (mia.user.0, "Mia")];
    both.sort_unstable();
    assert_eq!(told, both);

    let request = Body::ListJoinCodes(v2::ListJoinCodes {
        include_inactive: true,
        ..Default::default()
    });
    let Payload::ListJoinCodes(page) = h.page(owner, request) else {
        panic!("ListJoinCodes answers with the codes");
    };
    assert_eq!(page.join_codes[0].redeemed_by, [ada.user.0]);
    let expected = [(mia.user.0, "Mia"), (ada.user.0, "Ada")];
    assert_eq!(names(&page.former_members), expected);

    let Payload::ListBans(page) = h.page(owner, Body::ListBans(v2::ListBans::default())) else {
        panic!("ListBans answers with the bans");
    };
    assert_eq!(names(&page.former_members), expected);

    let request = Body::FetchAuditLog(v2::FetchAuditLog {
        action: v2::AuditAction::MemberBanned as i32,
        ..Default::default()
    });
    let Payload::FetchAuditLog(page) = h.page(owner, request) else {
        panic!("FetchAuditLog answers with the log");
    };
    assert_eq!(page.entries.len(), 1);
    assert_eq!(names(&page.former_members), expected, "actor and target");
}

#[test]
fn an_audit_entry_and_a_ban_keep_the_nickname_of_a_member() {
    let (mut h, owner) = Harness::open();
    let ada = h.join(2, "Ada");
    h.ok(owner, nickname(ada, "Countess"));
    h.ok(owner, ban(ada));
    let Payload::ListBans(page) = h.page(owner, Body::ListBans(v2::ListBans::default())) else {
        panic!("ListBans answers with the bans");
    };
    assert_eq!(page.bans[0].display_name, "Countess");
    let Payload::FetchAuditLog(page) =
        h.page(owner, Body::FetchAuditLog(v2::FetchAuditLog::default()))
    else {
        panic!("FetchAuditLog answers with the log");
    };
    let target = page.entries[0].target.clone().expect("a target");
    assert_eq!((target.id, target.name.as_str()), (ada.user.0, "Countess"));
}

#[test]
fn no_more_names_are_sent_than_the_protocol_allows() {
    let (mut h, owner) = Harness::open();
    let uses = MAX_FORMER_MEMBERS_PER_PAGE + 8;
    let request = v2::CreateJoinCode {
        max_uses: u32::try_from(uses + 1).expect("a number of uses"),
        ..Default::default()
    };
    let (record, code) = h.create_code(owner, request);
    // One person, again and again: every time as a new member.
    for _ in 0..uses {
        let guest = h
            .login(2, &Login::named("Ada").with_code(&code))
            .expect("admitted");
        h.ok(guest, Body::LeaveServer(v2::LeaveServer {}));
    }

    let request = Body::ListJoinCodes(v2::ListJoinCodes {
        include_inactive: true,
        ..Default::default()
    });
    let Payload::ListJoinCodes(page) = h.page(owner, request) else {
        panic!("ListJoinCodes answers with the codes");
    };
    assert_eq!(page.join_codes[0].redeemed_by.len(), uses);
    assert_eq!(page.former_members.len(), MAX_FORMER_MEMBERS_PER_PAGE);

    let revoke = v2::RevokeJoinCode {
        join_code_id: record.id,
    };
    h.ok(owner, Body::RevokeJoinCode(revoke));
    let event::Body::JoinCodeChanged(changed) = newest(&h, owner) else {
        panic!("the owner is told of the code");
    };
    assert_eq!(changed.former_members.len(), MAX_FORMER_MEMBERS_PER_EVENT);
}

/// The tables and indexes of a database, as SQL.
fn schema(connection: &rusqlite::Connection) -> Vec<String> {
    connection
        .prepare("SELECT sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY name")
        .and_then(|mut statement| statement.query_map([], |row| row.get(0))?.collect())
        .expect("the schema")
}

#[test]
fn a_database_of_version_one_opens_and_keeps_its_data() {
    let file = TempDatabase::new("version-one");
    let mut h = Harness::over(file.open(), config());
    let owner = h.join(common::OWNER_SEED, "Owner");
    let general = h.channel("general");
    let request = v2::CreateJoinCode {
        max_uses: 1,
        ..Default::default()
    };
    let (_, code) = h.create_code(owner, request);
    let ada = h
        .login(2, &Login::named("Ada").with_code(&code))
        .expect("admitted");
    let message = h.send(ada, general, "I was here");
    h.ok(owner, kick(ada));
    let before = h.durable().clone();
    drop(h);

    // The file as version 1 left it.
    let connection = rusqlite::Connection::open(&file.0).expect("the file");
    connection
        .execute_batch("DROP TABLE former_members; PRAGMA user_version = 1;")
        .expect("version 1");
    let first = rusqlite::Connection::open_in_memory().expect("a database");
    first.execute_batch(MIGRATIONS[0].sql).expect("version 1");
    assert_eq!(schema(&connection), schema(&first));
    drop(connection);

    let mut storage = Storage::open(&file.0).expect("the file opens");
    assert_eq!(storage.pending_migrations().expect("pending").len(), 1);
    assert_eq!(storage.migrate().expect("migrates"), SCHEMA_VERSION);
    assert!(storage.is_consistent().expect("checks run"));
    assert_eq!(storage.load().expect("loads").as_ref(), Some(&before));
    let mut h = Harness::over(storage, config());
    let owner = h
        .login(common::OWNER_SEED, &Login::named("Owner"))
        .expect("a member");
    let page = history(&mut h, owner, general);
    let read = page.messages.last().expect("her message");
    assert_eq!((read.id, read.author_id), (message.id, ada.user.0));
    assert!(
        page.former_members.is_empty(),
        "she was gone before, and nobody is given a name back"
    );
}
