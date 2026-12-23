//! Persistence (`docs/architecture/06-server-design.md` sections 5.2, 7 and
//! 11): the world reloaded from storage equals the world before, the chat
//! included; a database file survives closing; a failed write changes
//! nothing; profile pictures by hash, with their bytes.

mod common;

use std::path::PathBuf;

use common::{
    Client, Harness, Login, SECOND, code, comparable, config, kdf_params, picture_bytes,
    public_key, sha512,
};
use parties_identity::handshake::PasswordKey;
use parties_perm::{Permissions, Timestamp};
use parties_proto::bytes::Bytes;
use parties_proto::ids::TimeSortableId;
use parties_proto::v2::{self, StatusCode, client_frame::Body, response::Payload};
use parties_server::Storage;
use parties_server::audit::AuditAction;
use parties_server::model::{PictureHash, PictureType};
use parties_server::storage::AuditQuery;
use parties_server::storage::SCHEMA_VERSION;
use parties_server::world::{BanRequest, HostError};

/// A path for a database file of one test, removed when the value drops.
struct TempDatabase(PathBuf);

impl TempDatabase {
    fn new(test: &str) -> Self {
        let name = format!("parties-server-test-{}-{test}.db", std::process::id());
        let path = std::env::temp_dir().join(name);
        let database = Self(path);
        database.remove();
        database
    }

    fn remove(&self) {
        for suffix in ["", "-wal", "-shm"] {
            let mut path = self.0.clone().into_os_string();
            path.push(suffix);
            let _ = std::fs::remove_file(path);
        }
    }

    fn open(&self) -> Storage {
        let mut storage = Storage::open(&self.0).expect("the file opens");
        storage.migrate().expect("the schema is brought up to date");
        storage
    }
}

impl Drop for TempDatabase {
    fn drop(&mut self) {
        self.remove();
    }
}

/// A server on which a bit of everything has happened.
fn busy_server(mut h: Harness, owner: Client) -> Harness {
    let moderator = h.role("Moderator");
    let staff = h.create_role(owner, "Staff", Permissions::MANAGE_MESSAGES);
    let base_revision = h.durable().roles[&staff].revision;
    h.ok(
        owner,
        Body::UpdateRole(v2::UpdateRole {
            role_id: staff.0,
            base_revision,
            color: Some(0x00AA_BBCC),
            limits: Some(v2::RoleLimits {
                max_video_height: 2160,
                max_upload_size: 200,
                ..Default::default()
            }),
            hoisted: Some(true),
            mentionable: Some(true),
            ..Default::default()
        }),
    );
    let ada = h.join(2, "Ada");
    let bob = h.join(3, "Bob");
    h.assign(owner, ada, moderator);
    h.assign(owner, ada, staff);

    let category = h.create_channel(owner, v2::ChannelKind::Category, "Area", None);
    let inside = h.create_channel(owner, v2::ChannelKind::Voice, "inside", Some(category));
    let everyone = h.everyone();
    h.overwrite_role(
        owner,
        category,
        everyone,
        Permissions::EMPTY,
        Permissions::SEND_MESSAGES,
    );
    h.overwrite_role(
        owner,
        inside,
        staff,
        Permissions::PRIORITY_SPEAKER,
        Permissions::EMPTY,
    );
    let base_revision = h.revision(inside);
    h.ok(
        owner,
        Body::SetOverwrite(v2::SetOverwrite {
            channel_id: inside.0,
            base_revision,
            overwrite: Some(v2::Overwrite {
                allow: 0,
                deny: Permissions::STREAM_CAMERA.bits(),
                target: Some(v2::overwrite::Target::UserId(bob.user.0)),
            }),
        }),
    );
    let base_revision = h.revision(inside);
    h.ok(
        owner,
        Body::UpdateChannel(v2::UpdateChannel {
            channel_id: inside.0,
            base_revision,
            topic: Some("a topic of one line".to_owned()),
            user_limit: Some(12),
            limit_caps: Some(v2::LimitCaps {
                max_video_bitrate: Some(4000),
                ..Default::default()
            }),
            ..Default::default()
        }),
    );

    // Settings, with a join password.
    let params = kdf_params();
    let key = PasswordKey::derive("a password", &params).expect("derives");
    let base_revision = h.durable().settings.revision;
    h.ok(
        owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            name: Some("Friday Night".to_owned()),
            description: Some("Games and talk".to_owned()),
            default_channel_id: Some(h.channel("general").0),
            join_password: Some(v2::JoinPassword {
                kdf: Some(v2::PasswordKdf {
                    algorithm: v2::KdfAlgorithm::Argon2id as i32,
                    salt: Bytes::copy_from_slice(params.salt()),
                    memory_kib: params.memory_kib(),
                    iterations: params.iterations(),
                    parallelism: params.parallelism(),
                }),
                key: Bytes::copy_from_slice(key.expose()),
            }),
            min_identity_level: Some(0),
            new_members: Some(v2::NewMemberPolicy {
                period_ms: 600_000,
                require_role: true,
                restricted: Permissions::SPEAK.bits(),
            }),
            max_members: Some(500),
            query_visibility: Some(v2::QueryVisibility::Full as i32),
            limit_caps: Some(v2::LimitCaps {
                max_video_fps: Some(30),
                ..Default::default()
            }),
            show_last_seen: Some(true),
            max_message_chars: Some(2000),
            default_slow_mode_seconds: Some(5),
            message_retention_days: Some(400),
            file_retention_days: Some(90),
            file_storage_quota: Some(2048),
            audit_retention_days: Some(365),
            ..Default::default()
        }),
    );

    // Join codes: one redeemed, one revoked, one open.
    let (_, text) = h.create_code(
        ada,
        v2::CreateJoinCode {
            label: "for Cy".to_owned(),
            role_ids: vec![staff.0],
            ..Default::default()
        },
    );
    let cy = h
        .login(4, &Login::named("Cy").with_code(&text))
        .expect("admitted");
    let (revoked, _) = h.create_code(owner, v2::CreateJoinCode::default());
    h.ok(
        owner,
        Body::RevokeJoinCode(v2::RevokeJoinCode {
            join_code_id: revoked.id,
        }),
    );
    h.create_code(
        owner,
        v2::CreateJoinCode {
            max_uses: 5,
            lifetime_seconds: 3600,
            ..Default::default()
        },
    );

    // The chat: messages with a reply, mentions, an attachment, reactions
    // and a pin; a marker; an upload that no message names yet.
    let general = h.channel("general");
    let first = h.send(owner, general, "welcome to the server");
    let file = h.upload(ada, general, "notes.txt", 1234);
    let second = h.send_with(
        ada,
        v2::SendMessage {
            channel_id: general.0,
            text: "thanks, here are my notes".to_owned(),
            reply_to_id: first.id,
            attachment_ids: vec![file.id],
            mentions: Some(v2::Mentions {
                user_ids: vec![owner.user.0],
                role_ids: vec![staff.0],
                everyone: false,
            }),
        },
    );
    h.ok(
        owner,
        Body::AddReaction(v2::AddReaction {
            message_id: second.id,
            emoji: "\u{1F44D}".to_owned(),
        }),
    );
    h.ok(
        owner,
        Body::PinMessage(v2::PinMessage {
            message_id: second.id,
        }),
    );
    h.ok(
        owner,
        Body::EditMessage(v2::EditMessage {
            message_id: first.id,
            text: "welcome to Friday Night".to_owned(),
            mentions: None,
        }),
    );
    h.ok(
        ada,
        Body::AckRead(v2::AckRead {
            channel_id: general.0,
            message_id: first.id,
        }),
    );
    h.ok(
        bob,
        Body::BeginUpload(v2::BeginUpload {
            channel_id: general.0,
            name: "never sent.bin".to_owned(),
            size: 10,
            sha512: Bytes::from(vec![1; 64]),
            ..Default::default()
        }),
    );
    h.upload(ada, general, "finished and unsent.txt", 99);

    // Moderation state: a ban with an end, and one without.
    for request in [
        BanRequest {
            user: bob.user,
            expires_at: Some(Timestamp(h.now.0 + 3600 * SECOND)),
            reason: "a reason".to_owned(),
        },
        BanRequest {
            user: cy.user,
            expires_at: None,
            reason: String::new(),
        },
    ] {
        let (result, outcome) = h.world.ban(request, h.now);
        result.expect("banned");
        h.absorb(outcome);
    }
    let until = Timestamp(h.now.0 + 120 * SECOND);
    let (result, outcome) = h.world.set_timeout(ada.user, Some(until), "", h.now);
    result.expect("timed out");
    h.absorb(outcome);
    let (result, outcome) = h.world.set_server_mute(ada.user, true, "", h.now);
    result.expect("muted");
    h.absorb(outcome);
    h.disconnect(ada);
    h.check();
    h
}

#[test]
fn the_world_reloaded_from_storage_equals_the_world_before() {
    let (h, owner) = Harness::open();
    let h = busy_server(h, owner);
    let before = h.durable().clone();
    let audit_before = h.world.storage().audit_log(1000).expect("audit log");
    assert!(audit_before.len() > 20);
    assert_eq!(
        before.uploads.len(),
        1,
        "the banned member's upload went with them; one upload is left"
    );

    let mut h = h.restart();
    assert_eq!(
        h.durable(),
        &before,
        "nothing was lost and nothing was invented"
    );
    assert_eq!(
        h.world.storage().audit_log(1000).expect("audit log"),
        audit_before,
        "the audit log is as it was"
    );
    // What lives only as long as the process is gone.
    assert_eq!(h.world.session_count(), 0);
    assert!(h.world.routing().is_empty());
    assert!(h.world.storage().is_consistent().expect("checks run"));

    // Members sign in with their key; the banned one is still banned and
    // the join code still works.
    let owner = h.join(common::OWNER_SEED, "Owner");
    assert_eq!(h.durable().owner, Some(owner.user));
    assert!(matches!(
        h.login(3, &Login::named("Bob")),
        Err(parties_transport::Refusal::Banned { .. })
    ));
    let ada = h.join(2, "Ada");
    assert!(h.mirror(ada).members[&ada.user.0].server_muted);
    h.check();

    // Time went on while the server was down: what became due is carried
    // out by the first call.
    let mut h = h.restart();
    h.advance(4000 * SECOND);
    let d = h.durable();
    assert!(
        d.members
            .values()
            .all(|member| member.timeout_until.is_none())
    );
    assert_eq!(d.bans.len(), 1, "the ban with an end has ended");
    let actions: Vec<AuditAction> = h
        .world
        .storage()
        .audit_log(5)
        .expect("audit log")
        .iter()
        .map(|entry| entry.action)
        .collect();
    assert!(actions.contains(&AuditAction::MemberTimeoutEnded));
    assert!(actions.contains(&AuditAction::MemberUnbanned));
    assert!(
        h.durable().uploads.is_empty(),
        "an upload nobody sent ran out of time while the server was down"
    );
    h.check();
}

#[test]
fn the_chat_reloaded_from_storage_reads_as_it_did_before() {
    let (h, owner) = Harness::open();
    let mut h = busy_server(h, owner);
    let general = h.channel("general");

    // What two members read before the restart.
    let read = |h: &mut Harness, client: Client| {
        let history: Vec<v2::Message> = h.history(client, general);
        let Payload::FetchPins(pins) = h.page(
            client,
            Body::FetchPins(v2::FetchPins {
                channel_id: general.0,
            }),
        ) else {
            panic!("a page of pins");
        };
        let Payload::SearchMessages(found) = h.page(
            client,
            Body::SearchMessages(v2::SearchMessages {
                query: "NOTES".to_owned(),
                ..Default::default()
            }),
        ) else {
            panic!("a search page");
        };
        let markers = h
            .world
            .snapshot(client.session)
            .expect("a snapshot")
            .read_states;
        (history, pins.messages, found.messages, markers)
    };
    let owner_before = read(&mut h, owner);
    let ada = h.join(2, "Ada");
    let ada_before = read(&mut h, ada);

    // The history has what happened, in order.
    let (history, pins, found, markers) = &ada_before;
    let texts: Vec<&str> = history
        .iter()
        .map(|message| message.text.as_str())
        .collect();
    assert_eq!(
        texts,
        [
            "",
            "",
            "",
            "",
            "welcome to Friday Night",
            "thanks, here are my notes"
        ],
        "four members joined, then two messages were written"
    );
    assert!(history[..4].iter().all(|notice| notice.system.is_some()));
    assert_ne!(history[4].edited_at_ms, 0);
    let reply = &history[5];
    assert_eq!(reply.attachments.len(), 1);
    assert_eq!(reply.attachments[0].name, "notes.txt");
    assert_eq!(reply.attachments[0].size, 1234);
    assert!(reply.pinned);
    assert_eq!(reply.reactions.len(), 1);
    assert!(!reply.reactions[0].me, "Ada did not react; the owner did");
    assert_eq!(
        reply.reply_to.as_ref().expect("a reply").excerpt,
        "welcome to Friday Night"
    );
    assert_eq!(pins.len(), 1);
    assert_eq!(
        found.len(),
        1,
        "the search finds the word whatever its case"
    );
    assert!(owner_before.0[5].reactions[0].me);
    // Ada acknowledged the first message: the reply after it is unread,
    // and it mentions a role she has.
    let marker = markers
        .iter()
        .find(|state| state.channel_id == general.0)
        .expect("a marker for the channel");
    assert_eq!(marker.last_read_id, history[4].id);
    assert_eq!(marker.last_message_id, history[5].id);
    assert_eq!(marker.mention_count, 1);
    // The owner never acknowledged anything and is mentioned once.
    let marker = owner_before
        .3
        .iter()
        .find(|state| state.channel_id == general.0)
        .expect("a marker for the channel");
    assert_eq!((marker.last_read_id, marker.mention_count), (0, 1));

    let mut h = h.restart();
    h.world
        .storage()
        .check_search_index()
        .expect("the search index agrees with the messages");
    let owner = h.join(common::OWNER_SEED, "Owner");
    let ada = h.join(2, "Ada");
    assert_eq!(read(&mut h, owner), owner_before);
    assert_eq!(read(&mut h, ada), ada_before);

    // The attachment can still be read, and the upload that was finished
    // and not sent can still be attached.
    let attachment = parties_proto::ids::AttachmentId(ada_before.0[5].attachments[0].id);
    let (ticket, outcome) = h.world.download_ticket(ada.session, attachment, h.now);
    h.absorb(outcome);
    assert_eq!(ticket.expect("readable").size, 1234);
    let unsent = *h.durable().uploads.keys().next().expect("an upload");
    // Ada is timed out for two minutes; then she can write again.
    h.advance(121 * SECOND);
    let sent = h.send_with(
        ada,
        v2::SendMessage {
            channel_id: general.0,
            attachment_ids: vec![unsent.0],
            ..Default::default()
        },
    );
    assert_eq!(sent.attachments[0].name, "finished and unsent.txt");
    assert_eq!(
        comparable(h.history(owner, general).pop().expect("the newest")),
        comparable(sent)
    );
    h.check();
    h.check_chat();
}

#[test]
fn the_audit_log_is_read_in_pages_and_by_filter_after_a_restart() {
    let (h, owner) = Harness::open();
    let h = busy_server(h, owner).restart();
    let storage = h.world.storage();
    let all = storage.audit_log(1000).expect("audit log");
    assert!(
        all.windows(2).all(|pair| pair[0].id > pair[1].id),
        "newest first"
    );
    // Pages of seven, newest first, end to end.
    let mut paged = Vec::new();
    let mut before = None;
    loop {
        let (page, reached_end) = storage
            .audit_page(&AuditQuery {
                before,
                limit: 7,
                ..Default::default()
            })
            .expect("a page");
        assert!(page.len() <= 7);
        before = page.last().map(|entry| entry.id);
        paged.extend(page);
        if reached_end {
            break;
        }
    }
    assert_eq!(paged, all);
    // By action, and from the oldest on.
    let (bans, _) = storage
        .audit_page(&AuditQuery {
            action: Some(AuditAction::MemberBanned),
            limit: 100,
            ..Default::default()
        })
        .expect("a page");
    assert_eq!(bans.len(), 2);
    let oldest = all.last().expect("an entry");
    let (forward, _) = storage
        .audit_page(&AuditQuery {
            after: Some(oldest.id),
            limit: 3,
            ..Default::default()
        })
        .expect("a page");
    assert_eq!(
        forward.iter().map(|entry| entry.id).collect::<Vec<_>>(),
        all.iter()
            .rev()
            .skip(1)
            .take(3)
            .map(|entry| entry.id)
            .collect::<Vec<_>>(),
        "after an entry the listing runs oldest first"
    );
}

#[test]
fn identifiers_keep_increasing_across_a_restart_even_when_the_clock_went_back() {
    let (mut h, owner) = Harness::open();
    h.advance(3600 * SECOND);
    let late = h.create_role(owner, "Late", Permissions::EMPTY);
    assert_eq!(
        TimeSortableId::from_raw(late.0).expect("an id").unix_ms(),
        h.now.0,
        "an identifier says when it was assigned"
    );

    // The clock of the host is set back by an hour between two runs.
    let largest = h.world.storage().max_assigned_id().expect("ids");
    let mut h = h.restart_at(common::T0);
    let owner = h.join(common::OWNER_SEED, "Owner");
    let early = h.create_role(owner, "Early", Permissions::EMPTY);
    assert!(early.0 > largest, "no identifier is assigned twice");
    assert!(owner.session.0 > largest);
    h.check();
}

#[test]
fn a_database_file_survives_closing_and_is_migrated_once() {
    let file = TempDatabase::new("survives");
    {
        // A world does not open over a schema that was not brought up to
        // date, and says so.
        let storage = Storage::open(&file.0).expect("a new file");
        assert!(matches!(
            parties_server::World::open(storage, config(), common::T0),
            Err(parties_server::WorldError::Storage(
                parties_server::StorageError::NotMigrated { found: 0, .. }
            ))
        ));

        let mut storage = Storage::open(&file.0).expect("the file again");
        assert_eq!(storage.schema_version().expect("version"), 0);
        // The executable backs the file up before this when it is not new.
        assert!(!storage.pending_migrations().expect("pending").is_empty());
        assert_eq!(storage.migrate().expect("migrates"), SCHEMA_VERSION);
        let mut h = Harness::over(storage, config());
        let owner = h.join(common::OWNER_SEED, "Owner");
        let base_revision = h.durable().settings.revision;
        h.ok(
            owner,
            Body::UpdateServerSettings(v2::UpdateServerSettings {
                base_revision,
                join_policy: Some(v2::JoinPolicy::Open as i32),
                ..Default::default()
            }),
        );
        let h = busy_server(h, owner);
        let before = h.durable().clone();
        drop(h);

        let storage = Storage::open(&file.0).expect("the file opens again");
        assert_eq!(storage.schema_version().expect("version"), SCHEMA_VERSION);
        assert!(storage.pending_migrations().expect("pending").is_empty());
        assert!(storage.is_consistent().expect("checks run"));
        assert_eq!(storage.load().expect("loads").as_ref(), Some(&before));
        let h = Harness::over(storage, config());
        assert_eq!(h.durable(), &before);
    }
}

#[test]
fn a_failed_write_changes_nothing_and_is_reported() {
    let file = TempDatabase::new("failed-write");
    {
        let mut h = Harness::over(file.open(), config());
        let owner = h.join(common::OWNER_SEED, "Owner");
        let before = h.durable().clone();

        // Another connection holds the write lock: every write of the
        // world fails at once.
        let blocker = rusqlite::Connection::open(&file.0).expect("a second connection");
        blocker
            .execute_batch("BEGIN IMMEDIATE")
            .expect("the write lock");

        let handled = h.world.handle(
            owner.session,
            v2::ClientFrame {
                request_id: 1,
                reason: String::new(),
                body: Some(Body::CreateRole(v2::CreateRole {
                    name: "Lost".to_owned(),
                    ..Default::default()
                })),
            },
            h.now,
        );
        assert_eq!(code(&handled.response), StatusCode::Internal);
        assert!(
            handled.outcome.storage_error.is_some(),
            "the error is handed out for the log"
        );
        assert!(
            handled.outcome.events.is_empty(),
            "nobody was told anything"
        );
        assert_eq!(h.durable(), &before, "memory was not touched");

        // A host call fails the same way, and so does a login of a new
        // identity; neither leaves a trace.
        let (result, outcome) = h.world.set_server_mute(owner.user, true, "", h.now);
        assert_eq!(
            result,
            Err(HostError::OwnerIsTarget),
            "refused before any write"
        );
        assert!(outcome.storage_error.is_none());
        let request = parties_transport::handshake::server::AdmissionRequest {
            remote_address: common::address(9),
            user_key: public_key(9),
            exporter: common::exporter(9),
            hello: v2::Hello::default(),
            authenticate: v2::Authenticate::default(),
            attempt: 1,
        };
        // Make the policy open in memory terms: the owner's key is the
        // only one admitted under the default policy, so use it from a
        // second connection.
        let mut owner_again = request.clone();
        owner_again.user_key = public_key(common::OWNER_SEED);
        let refused = h
            .world
            .admit(&owner_again, h.now)
            .expect_err("the write fails");
        assert_eq!(refused.refusal, parties_transport::Refusal::ServerFull);
        assert!(refused.outcome.storage_error.is_some());
        assert_eq!(h.world.session_count(), 1);
        assert_eq!(h.durable(), &before);

        // The lock is released: the same request goes through, and the
        // database and the world agree.
        blocker.execute_batch("ROLLBACK").expect("released");
        drop(blocker);
        h.create_role(owner, "Kept", Permissions::EMPTY);
        h.check();
    }
}

// ----------------------------------------------------------------------
// Profile pictures by hash
// ----------------------------------------------------------------------

/// The hash of the picture with a number.
fn hash(which: u8) -> PictureHash {
    PictureHash::from_slice(&sha512(&picture_bytes(which))).expect("a SHA-512")
}

fn with_picture(name: &str, picture: PictureHash) -> Login {
    Login {
        picture: picture.as_bytes().to_vec(),
        ..Login::named(name)
    }
}

/// Fetches pictures by hash and puts each back together, as a client does.
fn fetch_pictures(h: &mut Harness, client: Client, hashes: &[PictureHash]) -> Vec<Option<Vec<u8>>> {
    let request = v2::FetchPicture {
        sha512: hashes
            .iter()
            .map(|hash| Bytes::copy_from_slice(hash.as_bytes()))
            .collect(),
    };
    let Payload::FetchPicture(page) = h.page(client, Body::FetchPicture(request.clone())) else {
        panic!("a page of pictures");
    };
    parties_proto::bulk::pictures(&request, page)
        .expect("the parts are whole pictures in the order asked")
        .into_iter()
        .map(|picture| picture.map(|picture| picture.data.to_vec()))
        .collect()
}

#[test]
fn a_picture_is_uploaded_once_and_dropped_when_nobody_refers_to_it() {
    let (mut h, owner) = Harness::open();

    // The hash is sent on every connect; the bytes only when the server
    // does not hold them.
    let ada = h.login(2, &with_picture("Ada", hash(1))).expect("admitted");
    assert_eq!(h.world.picture_wanted(ada.session), Some(hash(1)));
    assert_eq!(
        h.durable().members[&ada.user].picture,
        None,
        "not before the bytes arrived"
    );
    assert!(
        h.mirror(owner).members[&ada.user.0]
            .picture_sha512
            .is_empty()
    );
    assert_eq!(fetch_pictures(&mut h, owner, &[hash(1)]), [None]);

    // The network part received the bytes; the world checks them against
    // the hash.
    let mark = h.mark(owner);
    let (result, _) = h.world.picture_stored(
        ada.session,
        hash(1),
        PictureType::Jpeg,
        &picture_bytes(7),
        h.now,
    );
    assert_eq!(
        result,
        Err(HostError::Invalid),
        "bytes that do not have the hash"
    );
    h.store_picture(ada, &picture_bytes(1));
    assert_eq!(h.mirror(owner).kinds_since(mark), ["MemberUpdated"]);
    assert_eq!(
        h.mirror(owner).members[&ada.user.0].picture_sha512.as_ref(),
        hash(1).as_bytes()
    );
    assert_eq!(h.world.picture_wanted(ada.session), None);
    h.check();

    // A picture nobody asked for, or a second time, is not taken.
    let (result, _) = h.world.picture_stored(
        ada.session,
        hash(1),
        PictureType::Jpeg,
        &picture_bytes(1),
        h.now,
    );
    assert_eq!(result, Err(HostError::FailedPrecondition));
    let (result, _) = h.world.picture_stored(
        owner.session,
        hash(9),
        PictureType::Png,
        &picture_bytes(9),
        h.now,
    );
    assert_eq!(result, Err(HostError::FailedPrecondition));

    // The same picture on a second member: no upload.
    let bob = h.login(3, &with_picture("Bob", hash(1))).expect("admitted");
    assert_eq!(h.world.picture_wanted(bob.session), None);
    assert_eq!(h.durable().members[&bob.user].picture, Some(hash(1)));
    assert_eq!(
        h.durable().pictures.len(),
        1,
        "stored once, however many use it"
    );

    // Reconnecting with the same hash: nothing happens.
    h.disconnect(ada);
    let mark = h.mark(owner);
    let ada = h.login(2, &with_picture("Ada", hash(1))).expect("admitted");
    assert_eq!(h.world.picture_wanted(ada.session), None);
    assert!(h.mirror(owner).kinds_since(mark).is_empty());

    // Changing the picture while connected: the new one is wanted, the old
    // one stays until the new one has arrived.
    match h.ok(
        ada,
        Body::UpdateProfile(v2::UpdateProfile {
            display_name: None,
            picture_sha512: Some(Bytes::copy_from_slice(hash(2).as_bytes())),
        }),
    ) {
        Some(Payload::UpdateProfile(result)) => assert!(result.picture_wanted),
        other => panic!("not a profile result: {other:?}"),
    }
    assert_eq!(h.durable().members[&ada.user].picture, Some(hash(1)));
    h.store_picture(ada, &picture_bytes(2));
    assert_eq!(h.durable().pictures.len(), 2, "Bob still uses the old one");

    // Every member fetches pictures by hash: the bytes the server holds,
    // in the order asked, and nothing for a hash it does not hold.
    assert_eq!(
        fetch_pictures(&mut h, bob, &[hash(2), hash(5), hash(1)]),
        [Some(picture_bytes(2)), None, Some(picture_bytes(1))]
    );
    h.bulk_refused(
        bob,
        Body::FetchPicture(v2::FetchPicture { sha512: Vec::new() }),
        StatusCode::Invalid,
    );

    // Bob removes his picture: the old one has no user left and is gone
    // from the database.
    h.ok(
        bob,
        Body::UpdateProfile(v2::UpdateProfile {
            display_name: None,
            picture_sha512: Some(Bytes::new()),
        }),
    );
    assert_eq!(
        h.durable().pictures.keys().copied().collect::<Vec<_>>(),
        [hash(2)]
    );
    assert_eq!(fetch_pictures(&mut h, bob, &[hash(1)]), [None]);
    h.check();

    // Across a restart the server still holds what it held, bytes and all.
    let before = h.durable().clone();
    let mut h = h.restart();
    assert_eq!(h.durable(), &before);
    let ada = h.login(2, &with_picture("Ada", hash(2))).expect("admitted");
    assert_eq!(h.world.picture_wanted(ada.session), None);
    assert_eq!(
        fetch_pictures(&mut h, ada, &[hash(2)]),
        [Some(picture_bytes(2))]
    );
    h.check();
}

#[test]
fn a_large_picture_travels_in_parts_and_arrives_whole() {
    let (mut h, owner) = Harness::open();
    // 100 KiB: four parts of 32 KiB, the last one short.
    let data: Vec<u8> = (0..100 * 1024_u32)
        .map(|index| u8::try_from(index % 251).expect("below 251"))
        .collect();
    let large = PictureHash::from_slice(&sha512(&data)).expect("a SHA-512");
    let ada = h.login(2, &with_picture("Ada", large)).expect("admitted");
    h.store_picture(ada, &data);
    let request = v2::FetchPicture {
        sha512: vec![Bytes::copy_from_slice(large.as_bytes())],
    };
    let Payload::FetchPicture(page) = h.page(owner, Body::FetchPicture(request)) else {
        panic!("a page of pictures");
    };
    assert_eq!(page.parts.len(), 4);
    assert!(
        page.parts[..3]
            .iter()
            .all(|part| part.data.len() == 32 * 1024)
    );
    assert_eq!(page.parts[0].size, 100 * 1024);
    assert_eq!(fetch_pictures(&mut h, owner, &[large]), [Some(data)]);
}

#[test]
fn pictures_can_be_switched_off_and_have_a_size_bound() {
    let (mut h, owner) = Harness::open();
    // Larger than a picture may be: 128 KiB.
    let too_large = vec![3; 128 * 1024 + 1];
    let large_hash = PictureHash::from_slice(&sha512(&too_large)).expect("a SHA-512");
    let ada = h
        .login(2, &with_picture("Ada", large_hash))
        .expect("admitted");
    let (result, _) = h.world.picture_stored(
        ada.session,
        large_hash,
        PictureType::Jpeg,
        &too_large,
        h.now,
    );
    assert_eq!(result, Err(HostError::Invalid));
    let (result, _) =
        h.world
            .picture_stored(ada.session, large_hash, PictureType::Jpeg, &[], h.now);
    assert_eq!(result, Err(HostError::Invalid), "an empty picture");

    let base_revision = h.durable().settings.revision;
    h.ok(
        owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            pictures_enabled: Some(false),
            ..Default::default()
        }),
    );
    let (result, _) = h.world.picture_stored(
        ada.session,
        large_hash,
        PictureType::Jpeg,
        &picture_bytes(1),
        h.now,
    );
    assert_eq!(result, Err(HostError::FailedPrecondition));
    h.refused(
        ada,
        Body::UpdateProfile(v2::UpdateProfile {
            display_name: None,
            picture_sha512: Some(Bytes::copy_from_slice(hash(2).as_bytes())),
        }),
        StatusCode::FailedPrecondition,
    );
    let bob = h.login(3, &with_picture("Bob", hash(3))).expect("admitted");
    assert_eq!(h.world.picture_wanted(bob.session), None);
    h.check();
}

/// Names a picture for the server, as the Overview page of its settings
/// does. The answer says whether the server asks for the bytes.
fn name_server_picture(h: &mut Harness, by: Client, picture: Option<PictureHash>) -> bool {
    let base_revision = h.durable().settings.revision;
    let payload = h.ok(
        by,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            picture_sha512: Some(
                picture.map_or_else(Bytes::new, |hash| Bytes::copy_from_slice(hash.as_bytes())),
            ),
            ..Default::default()
        }),
    );
    let Some(Payload::UpdateServerSettings(result)) = payload else {
        panic!("the settings as they are now");
    };
    result.picture_wanted
}

#[test]
fn the_server_has_a_picture_its_members_fetch_and_it_goes_with_its_last_use() {
    let (mut h, owner) = Harness::open();
    let ada = h.login(2, &Login::named("Ada")).expect("admitted");

    // A hash the server does not hold: nothing changes until the bytes
    // came, and only the session that named it is asked for them.
    let mark = h.mark(ada);
    let revision = h.durable().settings.revision;
    assert!(name_server_picture(&mut h, owner, Some(hash(1))));
    assert_eq!(h.world.server_picture_wanted(owner.session), Some(hash(1)));
    assert_eq!(h.world.picture_wanted(owner.session), None);
    assert_eq!(h.durable().settings.picture, None);
    assert_eq!(h.durable().settings.revision, revision);
    assert!(h.mirror(ada).kinds_since(mark).is_empty());
    let (result, _) = h.world.picture_stored(
        ada.session,
        hash(1),
        PictureType::Png,
        &picture_bytes(1),
        h.now,
    );
    assert_eq!(
        result,
        Err(HostError::FailedPrecondition),
        "nobody asked this session"
    );

    // The bytes arrive: the picture is the server's, every member is told,
    // and anybody fetches it by its hash.
    h.store_picture(owner, &picture_bytes(1));
    assert_eq!(h.durable().settings.picture, Some(hash(1)));
    assert_eq!(h.durable().settings.revision, revision + 1);
    assert_eq!(h.world.server_picture_wanted(owner.session), None);
    assert_eq!(h.mirror(ada).kinds_since(mark), ["ServerUpdated"]);
    assert_eq!(
        h.mirror(ada).settings.picture_sha512.as_ref(),
        hash(1).as_bytes()
    );
    assert_eq!(
        fetch_pictures(&mut h, ada, &[hash(1)]),
        [Some(picture_bytes(1))]
    );
    h.check();

    // A member takes the same picture as their own: it is not sent again,
    // and it stays when the server takes another.
    h.disconnect(ada);
    let ada = h.login(2, &with_picture("Ada", hash(1))).expect("admitted");
    assert_eq!(h.world.picture_wanted(ada.session), None);
    assert!(name_server_picture(&mut h, owner, Some(hash(2))));
    h.store_picture(owner, &picture_bytes(2));
    assert_eq!(h.durable().settings.picture, Some(hash(2)));
    assert_eq!(h.durable().pictures.len(), 2, "Ada still has the first");

    // A picture the server holds is taken at once, without its bytes.
    assert!(!name_server_picture(&mut h, owner, Some(hash(1))));
    assert_eq!(h.durable().settings.picture, Some(hash(1)));
    assert_eq!(h.durable().pictures.len(), 1, "nobody has the second");
    assert_eq!(fetch_pictures(&mut h, ada, &[hash(2)]), [None]);
    h.check();

    // The member drops theirs: the server keeps the picture it uses.
    h.ok(
        ada,
        Body::UpdateProfile(v2::UpdateProfile {
            display_name: None,
            picture_sha512: Some(Bytes::new()),
        }),
    );
    assert_eq!(h.durable().pictures.len(), 1);
    // No picture: the bytes go with the last use.
    let mark = h.mark(ada);
    assert!(!name_server_picture(&mut h, owner, None));
    assert_eq!(h.durable().settings.picture, None);
    assert!(h.durable().pictures.is_empty());
    assert_eq!(h.mirror(ada).kinds_since(mark), ["ServerUpdated"]);
    assert!(h.mirror(ada).settings.picture_sha512.is_empty());
    h.check();

    // Who may not change the server names no picture for it, and a hash
    // of another length is not a hash.
    let base_revision = h.durable().settings.revision;
    h.refused(
        ada,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            picture_sha512: Some(Bytes::copy_from_slice(hash(3).as_bytes())),
            ..Default::default()
        }),
        StatusCode::PermissionDenied,
    );
    assert_eq!(h.world.server_picture_wanted(ada.session), None);
    h.refused(
        owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            picture_sha512: Some(Bytes::from_static(&[1, 2, 3])),
            ..Default::default()
        }),
        StatusCode::Invalid,
    );

    // The pictures of members can be switched off; the server's is not one
    // of them.
    h.ok(
        owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            pictures_enabled: Some(false),
            ..Default::default()
        }),
    );
    assert!(name_server_picture(&mut h, owner, Some(hash(3))));
    h.store_picture(owner, &picture_bytes(3));
    assert_eq!(h.durable().settings.picture, Some(hash(3)));
    h.check();
}

// ----------------------------------------------------------------------
// What a database may hold that this build no longer writes
// (docs/architecture/14-conflicts-review.md)
// ----------------------------------------------------------------------

fn set_policy(h: &mut Harness, owner: Client, policy: v2::JoinPolicy) {
    let base_revision = h.durable().settings.revision;
    h.ok(
        owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            join_policy: Some(policy as i32),
            ..Default::default()
        }),
    );
}

/// Finding C-8: a join code whose creator is no longer a member is no
/// credential, and the answer is the one of a code that is not valid. A
/// kick and a ban revoke the codes of the member they remove, so the
/// state is written here as a build before that rule left it: an active
/// code of an account that is gone.
#[test]
fn a_join_code_whose_creator_is_no_longer_a_member_is_refused() {
    let file = TempDatabase::new("creator-gone");
    let mut h = Harness::over(file.open(), config());
    let owner = h.join(common::OWNER_SEED, "Owner");
    set_policy(&mut h, owner, v2::JoinPolicy::Open);
    let ada = h.join(2, "Ada");
    set_policy(&mut h, owner, v2::JoinPolicy::JoinCode);
    let from_ada = |label: &str| v2::CreateJoinCode {
        label: label.to_owned(),
        ..Default::default()
    };
    let (_, early) = h.create_code(ada, from_ada("early"));
    let (record, text) = h.create_code(ada, from_ada("late"));
    // While Ada is a member her code admits.
    h.login(4, &Login::named("Early").with_code(&early))
        .expect("the code of a member admits");
    drop(h);

    {
        let other = rusqlite::Connection::open(&file.0).expect("a second connection");
        let changed = other
            .execute(
                "UPDATE join_codes SET creator_id = 987654321 WHERE id = ?1",
                [i64::try_from(record.id).expect("an id")],
            )
            .expect("the row is rewritten");
        assert_eq!(changed, 1);
    }

    let mut h = Harness::over(file.open(), config());
    let stored = h
        .durable()
        .join_codes
        .values()
        .find(|code| code.id.0 == record.id)
        .expect("the code is still recorded");
    assert_eq!(
        stored.status(h.now),
        parties_server::model::JoinCodeStatus::Active,
        "nothing revoked it"
    );
    assert_eq!(
        h.login(5, &Login::named("Late").with_code(&text)),
        Err(parties_transport::Refusal::JoinRequired)
    );
    assert_eq!(
        h.login(5, &Login::named("Late").with_code("00000-00000")),
        Err(parties_transport::Refusal::JoinRequired),
        "the same answer as for a code that never was"
    );
}
