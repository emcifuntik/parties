//! The server as a whole (`docs/architecture/07-server-management.md`): the
//! first owner and the join code that makes one, the address join codes
//! carry, the statistics, and the lists an administrator
//! reads in pages: members, join codes, the audit log.

mod common;

use common::{
    Client, Harness, Login, OWNER_SEED, PUBLIC_HOST, SECOND, config, public_key, whole_code,
};
use parties_identity::Host;
use parties_perm::{Permissions, UserId};
use parties_proto::v2::{self, StatusCode, client_frame::Body, event, response::Payload};
use parties_server::audit::{AuditAction, AuditTarget};
use parties_server::settings::{PublicAddress, WorldConfig};
use parties_server::world::{HostError, NO_PUBLIC_ADDRESS, OWNER_BY_JOIN_CODE};
use parties_transport::Refusal;

const DAY: u64 = 24 * 60 * 60 * SECOND;

/// The configuration of a host that names no owner key: the first owner
/// comes in through the join code the server prints.
fn unowned() -> WorldConfig {
    let mut config = config();
    config.owner_key = None;
    config
}

/// A server with members and no owner: its owner was taken away on the
/// host (`parties-server owner reset`).
fn ownerless() -> (Harness, Client, Client) {
    let mut h = Harness::with(unowned());
    let secret = h.issue_owner_code();
    let first = h
        .login(OWNER_SEED, &Login::named("Owner").with_code(&secret))
        .expect("the owner's join code admits");
    let revision = h.durable().settings.revision;
    h.ok(
        first,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision: revision,
            join_policy: Some(v2::JoinPolicy::Open as i32),
            ..Default::default()
        }),
    );
    let ada = h.join(2, "Ada");
    let bob = h.join(3, "Bob");
    let (previous, outcome) = h.world.reset_owner("lost key", h.now);
    h.absorb(outcome);
    assert_eq!(previous, Ok(Some(first.user)));
    assert_eq!(h.durable().owner, None);
    (h, ada, bob)
}

// ----------------------------------------------------------------------
// Ownership
// ----------------------------------------------------------------------

#[test]
fn whoever_joins_with_the_first_join_code_becomes_the_owner_once() {
    let mut h = Harness::with(unowned());
    assert_eq!(h.durable().owner, None);
    // No code was issued yet: there is nothing to guess, and nobody is
    // admitted.
    assert_eq!(
        h.login(2, &Login::named("Ada").with_code("00000-00000"))
            .err(),
        Some(Refusal::JoinRequired)
    );

    let (secret, outcome) = h.world.issue_owner_code(h.now);
    h.absorb(outcome);
    let secret = secret.expect("a join code for the owner");
    let stored = h.durable().owner_code.expect("the code is recorded");
    let shown = secret.expose_compact();
    assert!(
        !stored
            .secret_hash
            .windows(8)
            .any(|window| shown.as_bytes().windows(8).any(|part| part == window)),
        "the server keeps a hash, not the secret"
    );
    // What the host prints is a whole join code: the configured address,
    // the hash of the server's key and the secret.
    let whole = h
        .world
        .join_link(Some(secret.clone()))
        .expect("the host configured a public address");
    assert_eq!(whole.host().to_string(), PUBLIC_HOST);
    assert_eq!(whole.port(), parties_proto::version::DEFAULT_PORT);
    assert!(whole.key_hash().matches(&public_key(200)));
    assert_eq!(whole.join_code(), Some(&secret));
    assert!(h.world.owner_code_is_open(&secret));
    h.check();

    // Without the code, and with a wrong one: not admitted, and no owner.
    assert_eq!(
        h.login(2, &Login::named("Ada")).err(),
        Some(Refusal::JoinRequired)
    );
    let wrong = if shown.starts_with('0') { "1" } else { "0" }.to_owned() + &shown[1..];
    assert_eq!(
        h.login(2, &Login::named("Ada").with_code(&wrong)).err(),
        Some(Refusal::JoinRequired)
    );
    assert_eq!(h.durable().owner, None);
    assert!(h.durable().members.is_empty());

    // With the code, in the spelling a person holds: admitted whatever the
    // join policy says, and the owner.
    let ada = h
        .login(2, &Login::named("Ada").with_code(&whole.to_code()))
        .expect("the first join code admits");
    assert_eq!(h.durable().owner, Some(ada.user));
    assert_eq!(h.durable().owner_code, None, "the code is spent");
    assert!(!h.world.owner_code_is_open(&secret));
    assert_eq!(h.mirror(ada).owner, ada.user.0);
    assert_eq!(h.mirror(ada).server_permissions, Permissions::ALL.bits());
    // It was no join code of a member: nobody is named as the one who
    // brought the owner in.
    let member = &h.durable().members[&ada.user];
    assert_eq!((member.joined_with_code, member.invited_by), (None, None));

    // The audit log names it: who became the owner, and that the first
    // join code did it.
    let entry = &h.world.storage().audit_log(1).expect("audit log")[0];
    assert_eq!(entry.action, AuditAction::OwnershipClaimed);
    assert_eq!(entry.target, AuditTarget::Server);
    assert_eq!(entry.actor, Some(ada.user));
    let wire = entry.to_wire();
    assert!(
        wire.changes
            .iter()
            .any(|change| change.field == "by" && change.after == OWNER_BY_JOIN_CODE),
        "{:?}",
        wire.changes
    );
    assert!(
        wire.changes
            .iter()
            .any(|change| change.field == "owner_id" && change.after == ada.user.0.to_string())
    );
    assert!(
        !format!("{wire:?}").contains(shown.as_str()),
        "the log does not hold the secret"
    );

    // A used code cannot be used again: it admits nobody and makes nobody
    // the owner, and a server with an owner gets no other.
    assert_eq!(
        h.login(3, &Login::named("Bob").with_code(&shown)).err(),
        Some(Refusal::JoinRequired)
    );
    assert_eq!(h.durable().owner, Some(ada.user));
    let (result, _) = h.world.issue_owner_code(h.now);
    assert_eq!(result, Err(HostError::FailedPrecondition));
    h.check();
}

#[test]
fn the_first_join_code_keeps_until_it_is_used_and_a_new_one_replaces_it() {
    let mut h = Harness::with(unowned());
    let first = h.issue_owner_code();
    // It does not expire: a server without an owner is of no use to
    // anyone, so its code stays good however long the host takes.
    h.advance(400 * DAY);
    let mut h = h.restart();
    let secret = first.parse().expect("a secret");
    assert!(
        h.world.owner_code_is_open(&secret),
        "an unused code survives a restart"
    );

    // Asking again replaces it.
    let second = h.issue_owner_code();
    assert_ne!(first, second);
    assert!(!h.world.owner_code_is_open(&secret));
    assert_eq!(
        h.login(2, &Login::named("Ada").with_code(&first)).err(),
        Some(Refusal::JoinRequired)
    );
    let ada = h
        .login(2, &Login::named("Ada").with_code(&second))
        .expect("the new code admits");
    assert_eq!(h.durable().owner, Some(ada.user));
    h.check();

    // Spent across a restart too.
    let mut h = h.restart();
    assert_eq!(h.durable().owner, Some(ada.user));
    assert_eq!(h.durable().owner_code, None);
    assert_eq!(
        h.login(3, &Login::named("Bob").with_code(&second)).err(),
        Some(Refusal::JoinRequired)
    );
}

#[test]
fn a_member_who_presents_the_first_join_code_becomes_the_owner() {
    let (mut h, ada, bob) = ownerless();
    let secret = h.issue_owner_code();
    let marks = [ada, bob].map(|client| h.mark(client));
    // Ada is a member already: she signs in again, with the code.
    let again = h
        .login(2, &Login::named("Ada").with_code(&secret))
        .expect("a member is admitted");
    assert_eq!(again.user, ada.user);
    assert_eq!(h.durable().owner, Some(ada.user));
    assert_eq!(h.durable().owner_code, None);
    // Everyone who is connected learns who the owner is.
    for (client, mark) in [ada, bob].into_iter().zip(marks) {
        assert!(h.mirror(client).events[mark..].iter().any(|event| {
            event.body
                == Some(event::Body::ServerUpdated(v2::ServerUpdated {
                    settings: None,
                    owner_id: ada.user.0,
                }))
        }));
        assert_eq!(h.mirror(client).owner, ada.user.0);
    }
    assert_ne!(h.mirror(bob).server_permissions, Permissions::ALL.bits());
    h.check();
}

#[test]
fn a_banned_key_is_refused_with_the_first_join_code_too() {
    let (mut h, ada, bob) = ownerless();
    // A local session bans Bob's key: the server has no owner who could.
    let secret = h.issue_owner_code();
    let owner = h
        .login(2, &Login::named("Ada").with_code(&secret))
        .expect("admitted");
    assert_eq!(owner.user, ada.user);
    h.ok(
        owner,
        Body::BanMember(v2::BanMember {
            user_id: bob.user.0,
            ..Default::default()
        }),
    );
    let (previous, outcome) = h.world.reset_owner("handing over", h.now);
    h.absorb(outcome);
    assert_eq!(previous, Ok(Some(ada.user)));
    let secret = h.issue_owner_code();
    assert!(matches!(
        h.login(3, &Login::named("Bob").with_code(&secret)),
        Err(Refusal::Banned { .. })
    ));
    assert_eq!(h.durable().owner, None);
    assert!(
        h.durable().owner_code.is_some(),
        "a refused login spends nothing"
    );
}

#[test]
fn where_the_host_names_the_owner_no_join_code_makes_one() {
    // A code issued while the host named nobody ...
    let mut h = Harness::with(unowned());
    let secret = h.issue_owner_code();
    // ... and the host names an owner key afterwards.
    let mut named_config = config();
    named_config.owner_key = Some(public_key(99));
    let mut h = h.restart_with(named_config);
    assert_eq!(
        h.login(2, &Login::named("Ada").with_code(&secret)).err(),
        Some(Refusal::JoinRequired),
        "the configuration decides, not a code of before"
    );
    assert_eq!(h.durable().owner, None);
    let (result, _) = h.world.issue_owner_code(h.now);
    assert_eq!(result, Err(HostError::FailedPrecondition));

    // The key the host named signs in: that member is the owner.
    let named = h
        .login(99, &Login::named("Named"))
        .expect("the owner's key is admitted");
    assert_eq!(h.durable().owner, Some(named.user));
    assert_eq!(h.durable().owner_code, None);
    assert_eq!(h.mirror(named).owner, named.user.0);
    let entry = &h.world.storage().audit_log(1).expect("audit log")[0];
    assert_eq!(
        (entry.action, entry.actor),
        (AuditAction::OwnershipClaimed, None),
        "the host's configuration did it"
    );
    assert!(
        entry
            .to_wire()
            .changes
            .iter()
            .all(|change| change.field != "by"),
        "no join code did"
    );
    h.check();
}

// ----------------------------------------------------------------------
// Join codes carry the address the host configured
// ----------------------------------------------------------------------

#[test]
fn a_join_code_holds_the_configured_address_the_port_the_key_and_the_secret() {
    // The public port defaults to the port the server listens on ...
    let (mut h, owner) = Harness::open();
    let (_, text) = h.create_code(owner, v2::CreateJoinCode::default());
    let whole = whole_code(&text);
    assert_eq!(whole.host().to_string(), PUBLIC_HOST);
    assert_eq!(whole.port(), parties_proto::version::DEFAULT_PORT);
    assert!(whole.key_hash().matches(&public_key(200)));
    let secret = whole.join_code().expect("a secret").expose_compact();
    assert_eq!(whole.to_code().as_str(), text, "sent in one piece");
    assert!(text.len() <= parties_proto::limits::MAX_JOIN_CODE_TEXT_LEN);
    // The limit of the wire is the longest code of the format.
    assert_eq!(
        parties_proto::limits::MAX_JOIN_CODE_TEXT_LEN,
        parties_identity::join::code::MAX_CODE_LEN
    );
    // ... which the network part tells the world once it listens ...
    h.world.listening_on(40_123);
    let (_, text) = h.create_code(owner, v2::CreateJoinCode::default());
    assert_eq!(whole_code(&text).port(), 40_123);
    // The secret is what admits, and only the secret is sent.
    let ada = h
        .login(2, &Login::named("Ada").with_code(&secret))
        .expect("the secret admits");
    assert!(h.durable().members.contains_key(&ada.user));

    // ... and is the configured one where the host named it: an IPv6
    // address behind a port forward, here.
    for (host, shown) in [
        ("2001:db8::7", "[2001:db8::7]"),
        ("192.0.2.7", "192.0.2.7"),
        ("voice.example.org", "voice.example.org"),
    ] {
        let mut config = config();
        config.public_address = Some(PublicAddress {
            host: host.parse::<core::net::IpAddr>().map_or_else(
                |_| Host::parse(host).expect("a name"),
                |address| Host::from_ip(address).expect("an address"),
            ),
            port: Some(7801),
        });
        let mut h = Harness::with(config);
        let owner = h.join(OWNER_SEED, "Owner");
        h.world.listening_on(40_123);
        let (_, text) = h.create_code(owner, v2::CreateJoinCode::default());
        let whole = whole_code(&text);
        assert_eq!(whole.host().to_string(), shown);
        assert_eq!(
            whole.port(),
            7801,
            "the configured port, not the listening one"
        );
        assert!(whole.key_hash().matches(&public_key(200)));
    }
}

#[test]
fn a_server_without_a_public_address_makes_no_join_codes_and_says_why() {
    let mut config = config();
    config.public_address = None;
    let mut h = Harness::with(config);
    let owner = h.join(OWNER_SEED, "Owner");
    let before = h.durable().join_codes.len();
    let status = h.refused(
        owner,
        Body::CreateJoinCode(v2::CreateJoinCode::default()),
        StatusCode::FailedPrecondition,
    );
    assert_eq!(status.message, NO_PUBLIC_ADDRESS);
    assert!(status.message.contains("public address"));
    assert!(status.message.contains("server.toml"));
    assert_eq!(h.durable().join_codes.len(), before, "nothing was made");
    // The host can make none to print either.
    assert_eq!(h.world.join_link(None), None);
    h.check();
}

// ----------------------------------------------------------------------
// Statistics
// ----------------------------------------------------------------------

#[test]
fn the_statistics_count_what_the_world_knows() {
    let (mut h, owner) = Harness::open();
    let ada = h.join(2, "Ada");
    let bob = h.join(3, "Bob");
    let second = h.join(3, "Bob");
    h.disconnect(second);
    let general = h.channel("general");
    let voice = h.channel("General");
    h.join_voice(ada, voice);
    h.join_voice(bob, voice);
    h.publish(ada, v2::TrackKind::Voice, None);
    let screen = h.publish(ada, v2::TrackKind::Screen, None);
    h.publish(ada, v2::TrackKind::ScreenAudio, Some(screen));
    h.send(ada, general, "one");
    let file = h.upload(bob, general, "a.bin", 1500);
    h.send_with(
        bob,
        v2::SendMessage {
            channel_id: general.0,
            attachment_ids: vec![file.id],
            ..Default::default()
        },
    );
    h.upload(bob, general, "unsent.bin", 99);
    h.advance(90 * SECOND);

    let status = h.refused(
        ada,
        Body::FetchServerStats(v2::FetchServerStats {}),
        StatusCode::PermissionDenied,
    );
    assert_eq!(
        status.missing_permissions,
        Permissions::MANAGE_SERVER.bits()
    );
    let Some(Payload::FetchServerStats(stats)) =
        h.ok(owner, Body::FetchServerStats(v2::FetchServerStats {}))
    else {
        panic!("FetchServerStats answers with the figures");
    };
    assert_eq!(stats.server_version, env!("CARGO_PKG_VERSION"));
    assert_eq!(stats.started_at_ms, common::T0.0);
    assert_eq!(
        (stats.sessions, stats.members, stats.members_online),
        (3, 3, 3)
    );
    assert_eq!(
        (
            stats.active_voice_channels,
            stats.voice_participants,
            stats.audio_tracks,
            stats.video_tracks
        ),
        (1, 2, 2, 1)
    );
    assert_eq!(stats.message_count, 5, "three joins and two messages");
    assert_eq!(
        (stats.attachment_count, stats.attachment_bytes),
        (1, 1500),
        "what messages name; an upload nobody sent is not an attachment yet"
    );
    assert!(stats.database_bytes > 0);
    let host = stats.host.expect("what the host is configured to do");
    assert_eq!(host.max_connections, h.world.config().max_sessions);
    assert_eq!(host.port, u32::from(h.world.config().port));
    // What only the network part knows is left for it to fill in.
    assert_eq!(
        (
            stats.unauthenticated_connections,
            stats.ingress_bps,
            stats.egress_bps
        ),
        (0, 0, 0)
    );
    assert!(parties_server::gate::completed_by_connection(
        parties_server::gate::RequestKind::FetchServerStats
    ));
}

// ----------------------------------------------------------------------
// The member directory
// ----------------------------------------------------------------------

#[test]
fn the_member_directory_is_read_in_pages_filtered_and_by_id() {
    let (mut h, owner) = Harness::open();
    let names = ["Ada", "Bob", "Cy", "Dee", "Eve", "ADAM"];
    let mut clients = vec![owner];
    for (seed, name) in (2u8..).zip(names) {
        clients.push(h.join(seed, name));
    }
    let helper = h.create_role(owner, "Helper", Permissions::EMPTY);
    h.assign(owner, clients[2], helper);
    h.assign(owner, clients[4], helper);
    h.ok(
        clients[5],
        Body::SetNickname(v2::SetNickname {
            user_id: 0,
            nickname: "Madam".to_owned(),
        }),
    );
    h.disconnect(clients[3]);
    h.advance(10 * SECOND);
    let ids: Vec<u64> = clients.iter().map(|client| client.user.0).collect();
    // Any member may ask.
    let asker = clients[1];
    let list = |h: &mut Harness, request: v2::ListMembers| match h
        .page(asker, Body::ListMembers(request))
    {
        Payload::ListMembers(page) => (
            page.members
                .iter()
                .map(|member| member.user_id)
                .collect::<Vec<_>>(),
            page.reached_end,
            page.members,
        ),
        other => panic!("not a page of members: {other:?}"),
    };

    // In ascending order of ids, in pages.
    let (page, reached_end, members) = list(&mut h, v2::ListMembers::default());
    assert_eq!((page, reached_end), (ids.clone(), true));
    assert_eq!(
        members[3].presence,
        v2::Presence::Offline as i32,
        "the directory says who is here"
    );
    assert_eq!(members[1].presence, v2::Presence::Online as i32);
    let (page, reached_end, _) = list(
        &mut h,
        v2::ListMembers {
            limit: 3,
            ..Default::default()
        },
    );
    assert_eq!((page, reached_end), (ids[..3].to_vec(), false));
    let (page, reached_end, _) = list(
        &mut h,
        v2::ListMembers {
            limit: 4,
            after_id: ids[2],
            ..Default::default()
        },
    );
    assert_eq!((page, reached_end), (ids[3..].to_vec(), true));

    // By a part of the display name or of the nickname, whatever its case.
    let (page, _, _) = list(
        &mut h,
        v2::ListMembers {
            query: "ada".to_owned(),
            ..Default::default()
        },
    );
    assert_eq!(
        page,
        [ids[1], ids[5], ids[6]],
        "Ada, Eve called Madam, ADAM"
    );
    // By role.
    let (page, _, _) = list(
        &mut h,
        v2::ListMembers {
            role_id: helper.0,
            ..Default::default()
        },
    );
    assert_eq!(page, [ids[2], ids[4]]);
    // Exactly these members: the ones there are.
    let (page, reached_end, _) = list(
        &mut h,
        v2::ListMembers {
            user_ids: vec![ids[4], 4242, ids[0], ids[4]],
            // Ignored when members are named.
            query: "nobody".to_owned(),
            ..Default::default()
        },
    );
    assert_eq!((page, reached_end), (vec![ids[0], ids[4]], true));
    h.bulk_refused(
        asker,
        Body::ListMembers(v2::ListMembers {
            user_ids: (1..=101).collect(),
            ..Default::default()
        }),
        StatusCode::Invalid,
    );
    h.bulk_refused(
        asker,
        Body::ListMembers(v2::ListMembers {
            query: "a\u{202e}".to_owned(),
            ..Default::default()
        }),
        StatusCode::Invalid,
    );
    let _ = UserId(0);
}

// ----------------------------------------------------------------------
// Join codes
// ----------------------------------------------------------------------

#[test]
fn a_member_lists_their_own_join_codes_and_a_manager_everyones() {
    let (mut h, owner) = Harness::open();
    let ada = h.join(2, "Ada");
    let bob = h.join(3, "Bob");
    let code = |label: &str| v2::CreateJoinCode {
        label: label.to_owned(),
        ..Default::default()
    };
    let (owners, _) = h.create_code(owner, code("the owner's"));
    let (first, text) = h.create_code(ada, code("Ada's first"));
    let (second, _) = h.create_code(ada, code("Ada's second"));
    let (revoked, _) = h.create_code(ada, code("Ada's revoked"));
    h.ok(
        ada,
        Body::RevokeJoinCode(v2::RevokeJoinCode {
            join_code_id: revoked.id,
        }),
    );
    h.login(4, &Login::named("Guest").with_code(&text))
        .expect("admitted");
    let list = |h: &mut Harness, client: Client, request: v2::ListJoinCodes| match h
        .page(client, Body::ListJoinCodes(request))
    {
        Payload::ListJoinCodes(page) => (
            page.join_codes
                .iter()
                .map(|code| code.id)
                .collect::<Vec<_>>(),
            page.reached_end,
        ),
        other => panic!("not a page of join codes: {other:?}"),
    };
    let inactive = || v2::ListJoinCodes {
        include_inactive: true,
        ..Default::default()
    };

    // One's own, newest first; the ones that can still be redeemed unless
    // the request asks for all.
    assert_eq!(
        list(&mut h, ada, v2::ListJoinCodes::default()),
        (vec![second.id], true)
    );
    assert_eq!(
        list(&mut h, ada, inactive()),
        (vec![revoked.id, second.id, first.id], true)
    );
    // Nobody else's, whatever the request says.
    assert_eq!(
        list(
            &mut h,
            ada,
            v2::ListJoinCodes {
                creator_id: owner.user.0,
                ..inactive()
            }
        ),
        (Vec::new(), true)
    );
    assert_eq!(
        list(&mut h, bob, inactive()),
        (Vec::new(), true),
        "Bob has none"
    );
    // With `ManageJoinCodes`: everyone's, or one member's, in pages.
    assert_eq!(
        list(&mut h, owner, inactive()),
        (vec![revoked.id, second.id, first.id, owners.id], true)
    );
    assert_eq!(
        list(
            &mut h,
            owner,
            v2::ListJoinCodes {
                creator_id: owner.user.0,
                ..inactive()
            }
        ),
        (vec![owners.id], true)
    );
    assert_eq!(
        list(
            &mut h,
            owner,
            v2::ListJoinCodes {
                limit: 2,
                ..inactive()
            }
        ),
        (vec![revoked.id, second.id], false)
    );
    assert_eq!(
        list(
            &mut h,
            owner,
            v2::ListJoinCodes {
                limit: 2,
                before_id: second.id,
                ..inactive()
            }
        ),
        (vec![first.id, owners.id], true)
    );
    h.check();
}

// ----------------------------------------------------------------------
// The audit log
// ----------------------------------------------------------------------

#[test]
fn the_audit_log_is_read_by_who_what_and_when() {
    let (mut h, owner) = Harness::open();
    let ada = h.join(2, "Ada");
    let auditor = h.create_role(owner, "Auditor", Permissions::VIEW_AUDIT_LOG);
    h.advance(DAY);
    let middle = h.now;
    let room = h.create_channel(owner, v2::ChannelKind::Text, "room", None);
    h.assign(owner, ada, auditor);
    h.advance(DAY);
    h.create_channel(owner, v2::ChannelKind::Voice, "hall", None);
    h.request_with_reason(
        owner,
        Body::DeleteChannel(v2::DeleteChannel { channel_id: room.0 }),
        "no longer needed",
    );
    let fetch = |h: &mut Harness, request: v2::FetchAuditLog| match h
        .page(ada, Body::FetchAuditLog(request))
    {
        Payload::FetchAuditLog(page) => (page.entries, page.reached_end),
        other => panic!("not a page of the audit log: {other:?}"),
    };
    let actions = |entries: &[v2::AuditEntry]| -> Vec<v2::AuditAction> {
        entries
            .iter()
            .map(|entry| v2::AuditAction::try_from(entry.action).expect("a known action"))
            .collect()
    };
    use v2::AuditAction as A;

    // Newest first.
    let (all, reached_end) = fetch(&mut h, v2::FetchAuditLog::default());
    assert!(reached_end);
    assert_eq!(
        actions(&all),
        [
            A::ChannelDeleted,
            A::ChannelCreated,
            A::RoleAssigned,
            A::ChannelCreated,
            A::RoleCreated,
            A::ServerUpdated,
            A::OwnershipClaimed,
        ]
    );
    // An entry reads on after its target is gone: the name is kept.
    let deleted = &all[0];
    assert_eq!(
        deleted.target,
        Some(v2::AuditTarget {
            kind: v2::AuditTargetKind::Channel as i32,
            id: room.0,
            name: "room".to_owned(),
        })
    );
    assert_eq!(deleted.reason, "no longer needed");
    assert_eq!(deleted.actor_id, owner.user.0);
    assert_eq!(all[6].actor_id, 0, "the server itself");

    // In pages, older and older.
    let (page, reached_end) = fetch(
        &mut h,
        v2::FetchAuditLog {
            limit: 3,
            ..Default::default()
        },
    );
    assert_eq!((page.len(), reached_end), (3, false));
    let (page, reached_end) = fetch(
        &mut h,
        v2::FetchAuditLog {
            limit: 10,
            anchor: Some(v2::fetch_audit_log::Anchor::BeforeId(page[2].id)),
            ..Default::default()
        },
    );
    assert_eq!((page, reached_end), (all[3..].to_vec(), true));
    // Following the log: what came after an entry, oldest first.
    let (page, reached_end) = fetch(
        &mut h,
        v2::FetchAuditLog {
            limit: 2,
            anchor: Some(v2::fetch_audit_log::Anchor::AfterId(all[4].id)),
            ..Default::default()
        },
    );
    assert_eq!(
        (page, reached_end),
        (vec![all[3].clone(), all[2].clone()], false)
    );

    // By action, by actor, by target, by time.
    let (page, _) = fetch(
        &mut h,
        v2::FetchAuditLog {
            action: A::ChannelCreated as i32,
            ..Default::default()
        },
    );
    assert_eq!(page, [all[1].clone(), all[3].clone()]);
    let (page, _) = fetch(
        &mut h,
        v2::FetchAuditLog {
            actor_id: ada.user.0,
            ..Default::default()
        },
    );
    assert!(page.is_empty(), "Ada did nothing the log records");
    let (page, _) = fetch(
        &mut h,
        v2::FetchAuditLog {
            target: Some(v2::AuditTarget {
                kind: v2::AuditTargetKind::Channel as i32,
                id: room.0,
                name: String::new(),
            }),
            ..Default::default()
        },
    );
    assert_eq!(page, [all[0].clone(), all[3].clone()]);
    let (page, _) = fetch(
        &mut h,
        v2::FetchAuditLog {
            target: Some(v2::AuditTarget {
                kind: v2::AuditTargetKind::Channel as i32,
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    assert_eq!(page.len(), 3, "a kind without an id: every target of it");
    let (page, _) = fetch(
        &mut h,
        v2::FetchAuditLog {
            since_ms: middle.0,
            until_ms: middle.0 + DAY,
            ..Default::default()
        },
    );
    assert_eq!(actions(&page), [A::RoleAssigned, A::ChannelCreated]);
    let (page, _) = fetch(
        &mut h,
        v2::FetchAuditLog {
            action: 9999,
            ..Default::default()
        },
    );
    assert!(page.is_empty(), "an action this server does not know");

    // Reading the log needs `ViewAuditLog`, and writes nothing to it.
    assert_eq!(h.world.storage().audit_len().expect("audit log"), 7);
    let bob = h.join(3, "Bob");
    h.bulk_refused(
        bob,
        Body::FetchAuditLog(v2::FetchAuditLog::default()),
        StatusCode::PermissionDenied,
    );
    let _ = OWNER_SEED;
}
