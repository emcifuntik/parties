//! Local sessions (`docs/rust-rewrite/07-server-management.md` section 7):
//! what a login that presented the local token is granted by the world,
//! and what it is not.
//!
//! The world is told that a login is local ([`World::admit_local`]); who
//! may say so is decided before it, by `parties_server::local`, whose own
//! tests cover the token, the loopback address and the counting. The same
//! over real connections, from the field of the handshake on, is in
//! `tests/net_local.rs`.
//!
//! [`World::admit_local`]: parties_server::World::admit_local

mod common;

use common::{Client, Harness, Login, OWNER_SEED, SECOND, rule};
use parties_perm::Permissions;
use parties_proto::codes::CloseCode;
use parties_proto::v2::{self, HierarchyRule, StatusCode, client_frame::Body, response::Payload};
use parties_server::audit::{AuditAction, AuditEntry, LOCAL_ORIGIN, LOCAL_ORIGIN_FIELD};
use parties_server::world::BanRequest;
use parties_transport::Refusal;

/// The key of the operator at the host: no member, no code, no rights.
const OPERATOR: u8 = 9;

fn local(name: &str) -> Login {
    Login::named(name).at_address("127.0.0.1:50000")
}

fn create_channel(name: &str) -> Body {
    Body::CreateChannel(v2::CreateChannel {
        kind: v2::ChannelKind::Text as i32,
        name: name.to_owned(),
        ..Default::default()
    })
}

fn kick(user: parties_perm::UserId) -> Body {
    Body::KickMember(v2::KickMember { user_id: user.0 })
}

/// The newest entries of the audit log, newest first.
fn audit(harness: &Harness, limit: usize) -> Vec<AuditEntry> {
    harness
        .world
        .storage()
        .audit_log(limit)
        .expect("the audit log is readable")
}

/// A new server whose owner has signed in. The join policy is the one of a
/// new server: nobody gets in without a credential.
fn server() -> (Harness, Client) {
    let mut harness = Harness::new();
    let owner = harness.join(OWNER_SEED, "Owner");
    assert_eq!(
        harness.login(OPERATOR, &local("Operator")),
        Err(Refusal::JoinRequired),
        "a stranger is not admitted, from loopback or from anywhere"
    );
    (harness, owner)
}

#[test]
fn a_local_session_is_admitted_and_stands_where_the_owner_stands() {
    let (mut harness, owner) = server();
    let operator = harness
        .login_local(OPERATOR, &local("Operator"))
        .expect("the local token admits its bearer");
    assert!(harness.world.session_is_local(operator.session));
    assert!(!harness.world.session_is_local(owner.session));

    // It sees and may do what the owner sees and may do.
    let mine = harness.mirror(operator).clone();
    let owners = harness.mirror(owner).clone();
    assert_eq!(mine.server_permissions, owners.server_permissions);
    assert_eq!(
        Permissions::from_bits_truncate(mine.server_permissions),
        Permissions::ALL
    );
    assert_eq!(mine.channel_permissions, owners.channel_permissions);
    assert_eq!(
        mine.channels.keys().collect::<Vec<_>>(),
        owners.channels.keys().collect::<Vec<_>>()
    );
    assert_eq!(mine.limits, owners.limits);

    // It is not the owner, and nothing durable says it is anything: the
    // owner is the one the server records, the member has no role.
    assert_eq!(mine.owner, owner.user.0, "the snapshot names the owner");
    assert_eq!(harness.durable().owner, Some(owner.user));
    let member = &harness.durable().members[&operator.user];
    assert!(member.roles.is_empty());

    // An administrative request is carried out...
    let Some(Payload::CreateChannel(created)) = harness.ok(operator, create_channel("ops")) else {
        panic!("the channel is created");
    };
    assert!(created.channel.is_some(), "and the session sees it");
    // ...and one that needs the highest rank too: a role above none.
    let role = harness.create_role(operator, "Admin", Permissions::ADMINISTRATOR);
    harness.assign(operator, operator, role);
    assert!(harness.durable().members[&operator.user].has_role(role));
}

#[test]
fn every_action_of_a_local_session_is_in_the_audit_log_as_a_local_action() {
    let (mut harness, owner) = server();
    let operator = harness
        .login_local(OPERATOR, &local("Operator"))
        .expect("admitted");

    // The same request, once by the owner and once by the local session.
    harness.request_with_reason(owner, create_channel("by-owner"), "mine");
    harness.request_with_reason(operator, create_channel("by-host"), "from the console");
    let log = audit(&harness, 2);
    let (local_entry, owner_entry) = (&log[0], &log[1]);

    assert_eq!(owner_entry.action, AuditAction::ChannelCreated);
    assert_eq!(owner_entry.actor, Some(owner.user));
    assert!(!owner_entry.is_local());
    assert!(
        owner_entry
            .changes
            .iter()
            .all(|change| change.field != LOCAL_ORIGIN_FIELD)
    );

    assert_eq!(local_entry.action, AuditAction::ChannelCreated);
    assert_eq!(
        local_entry.actor,
        Some(operator.user),
        "the entry names the member the session signed in as"
    );
    assert_eq!(local_entry.reason, "from the console");
    assert!(local_entry.is_local());
    // What a reader of the log is sent says so too.
    let wire = local_entry.to_wire();
    assert_eq!(wire.actor_id, operator.user.0);
    assert_eq!(wire.changes[0].field, LOCAL_ORIGIN_FIELD);
    assert_eq!(wire.changes[0].after, LOCAL_ORIGIN);
    assert!(wire.changes[0].before.is_empty());

    // Other kinds of entries carry the mark as well: a role, a member.
    let role = harness.create_role(operator, "Helper", Permissions::KICK_MEMBERS);
    harness.assign(operator, owner, role);
    for entry in audit(&harness, 2) {
        assert_eq!(entry.actor, Some(operator.user));
        assert!(entry.is_local(), "{:?}", entry.action);
    }
}

#[test]
fn what_a_local_session_grants_ends_with_it() {
    let (mut harness, owner) = server();
    let operator = harness
        .login_local(OPERATOR, &local("Operator"))
        .expect("admitted");
    harness.ok(operator, create_channel("while-local"));
    harness.disconnect(operator);
    harness.check();

    // The key is a member now, and a member is all it is.
    let plain = harness.join(OPERATOR, "Operator");
    assert_eq!(plain.user, operator.user);
    assert!(!harness.world.session_is_local(plain.session));
    let status = harness.refused(plain, create_channel("after"), StatusCode::PermissionDenied);
    assert_ne!(status.missing_permissions, 0);
    assert_ne!(
        harness.mirror(plain).server_permissions,
        harness.mirror(owner).server_permissions
    );
    harness.check();

    // What the member does now is their own action, not a local one.
    harness.ok(
        owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision: harness.durable().settings.revision,
            join_policy: Some(v2::JoinPolicy::Open as i32),
            ..Default::default()
        }),
    );
    let role = harness.create_role(owner, "Builder", Permissions::MANAGE_CHANNELS);
    harness.assign(owner, plain, role);
    harness.ok(plain, create_channel("as-member"));
    let entry = &audit(&harness, 1)[0];
    assert_eq!(entry.actor, Some(plain.user));
    assert!(!entry.is_local());

    // A restart knows no local session: the world keeps none.
    let mut harness = harness.restart();
    let again = harness.join(OPERATOR, "Operator");
    assert!(!harness.world.session_is_local(again.session));
    harness.refused(
        again,
        Body::DeleteRole(v2::DeleteRole { role_id: role.0 }),
        StatusCode::PermissionDenied,
    );
}

#[test]
fn a_member_with_a_local_session_has_no_other_session() {
    let (mut harness, owner) = Harness::open();
    let _ = owner;
    // The key is connected as an ordinary member, twice.
    let first = harness.join(OPERATOR, "Operator");
    let second = harness.join(OPERATOR, "Operator");
    assert_eq!(harness.world.session_count(), 3);

    // The local session begins: the others of the key end.
    let operator = harness
        .login_local(OPERATOR, &local("Operator"))
        .expect("admitted");
    assert_eq!(operator.user, first.user);
    for old in [first, second] {
        assert!(
            harness
                .closed
                .contains(&(old.session, CloseCode::SessionReplaced)),
            "the session that did not present the token is closed"
        );
    }
    assert_eq!(harness.world.session_count(), 2);
    harness.ok(operator, create_channel("ops"));

    // While it lasts, the key gets no session without the token: what
    // the token grants is not shared with a connection from elsewhere.
    assert_eq!(
        harness.login(OPERATOR, &Login::named("Operator")),
        Err(Refusal::SessionLimit)
    );
    assert_eq!(
        harness.login(
            OPERATOR,
            &Login::named("Operator").at_address("203.0.113.7:4000")
        ),
        Err(Refusal::SessionLimit)
    );
    // Another local session of the key is one more local session.
    let twin = harness
        .login_local(OPERATOR, &local("Operator"))
        .expect("admitted");
    assert!(harness.world.session_is_local(twin.session));
    harness.ok(twin, create_channel("more-ops"));

    // One of the two ends: the other still stands where it stood.
    harness.disconnect(operator);
    harness.ok(twin, create_channel("still-ops"));
    assert_eq!(
        harness.login(OPERATOR, &Login::named("Operator")),
        Err(Refusal::SessionLimit)
    );
    // The last one ends: the key is an ordinary member again.
    harness.disconnect(twin);
    let plain = harness.join(OPERATOR, "Operator");
    harness.refused(plain, create_channel("no"), StatusCode::PermissionDenied);
    harness.check();
}

#[test]
fn the_owner_is_out_of_reach_of_a_local_session_and_stays_the_owner() {
    let (mut harness, owner) = server();
    let operator = harness
        .login_local(OPERATOR, &local("Operator"))
        .expect("admitted");

    // Rule H1: nobody acts on the owner.
    let actions = [
        kick(owner.user),
        Body::BanMember(v2::BanMember {
            user_id: owner.user.0,
            ..Default::default()
        }),
        Body::TimeoutMember(v2::TimeoutMember {
            user_id: owner.user.0,
            duration_seconds: 60,
        }),
        Body::ServerMute(v2::ServerMute {
            user_id: owner.user.0,
            muted: true,
        }),
    ];
    for body in actions {
        let status = harness.refused(operator, body, StatusCode::PermissionDenied);
        assert_eq!(rule(&status), HierarchyRule::H1, "{}", status.message);
    }
    assert!(harness.durable().members.contains_key(&owner.user));

    // The ownership is not the local session's to take: no request makes
    // an owner, and a server with an owner has no join code that does.
    let (issued, _) = harness.world.issue_owner_code(harness.now);
    assert_eq!(
        issued,
        Err(parties_server::world::HostError::FailedPrecondition)
    );
    assert_eq!(harness.durable().owner, Some(owner.user));
    assert_eq!(harness.mirror(operator).owner, owner.user.0);

    // The other way round (finding C-18): while the local session lasts
    // its member is protected as the owner is, from the owner too. It
    // stands where the owner stands, and that would be worth little if it
    // could be thrown out meanwhile.
    let status = harness.refused(owner, kick(operator.user), StatusCode::PermissionDenied);
    assert!(
        status.message.contains("local session"),
        "{}",
        status.message
    );
    assert!(harness.closed.is_empty());
    assert!(harness.durable().members.contains_key(&operator.user));

    // Once the session is over, its member is a member like any other:
    // the owner can remove them, and the host lets the operator in again.
    harness.disconnect(operator);
    harness.ok(owner, kick(operator.user));
    assert!(!harness.durable().members.contains_key(&operator.user));
    harness.check();
    let back = harness
        .login_local(OPERATOR, &local("Operator"))
        .expect("admitted");
    assert_ne!(back.user, operator.user, "a new member");
}

/// Finding C-18: every action on another member is refused while that
/// member has a live local session, for a moderator, for the owner and
/// for the host; and none of them is refused once the session is over.
#[test]
fn the_member_of_a_live_local_session_is_protected_as_the_owner_is() {
    let (mut harness, owner) = server();
    harness.ok(
        owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision: harness.durable().settings.revision,
            join_policy: Some(v2::JoinPolicy::Open as i32),
            ..Default::default()
        }),
    );
    let moderator_role = harness.create_role(
        owner,
        "Enforcer",
        Permissions::KICK_MEMBERS
            .union(Permissions::BAN_MEMBERS)
            .union(Permissions::TIMEOUT_MEMBERS)
            .union(Permissions::MOVE_MEMBERS),
    );
    let mia = harness.join(3, "Mia");
    harness.assign(owner, mia, moderator_role);
    // The operator is an ordinary member first, below the moderator.
    let member = harness.join(OPERATOR, "Operator");
    harness.disconnect(member);
    let operator = harness
        .login_local(OPERATOR, &local("Operator"))
        .expect("admitted");
    assert_eq!(operator.user, member.user);
    let voice = harness.channel("General");
    let other = harness.create_channel(owner, v2::ChannelKind::Voice, "Other", None);
    harness.join_voice(operator, voice);

    let actions = || {
        [
            kick(operator.user),
            Body::BanMember(v2::BanMember {
                user_id: operator.user.0,
                ..Default::default()
            }),
            Body::TimeoutMember(v2::TimeoutMember {
                user_id: operator.user.0,
                duration_seconds: 60,
            }),
            Body::MoveMember(v2::MoveMember {
                user_id: operator.user.0,
                channel_id: other.0,
                session_id: 0,
            }),
        ]
    };
    for by in [mia, owner] {
        for body in actions() {
            let status = harness.refused(by, body, StatusCode::PermissionDenied);
            assert!(
                status.message.contains("local session"),
                "{}",
                status.message
            );
        }
    }
    // The host's own calls are held to it as well, as they are for the
    // owner.
    let (kicked, _) = harness.world.kick(operator.user, "", harness.now);
    assert_eq!(kicked, Err(parties_server::world::HostError::OwnerIsTarget));
    let (banned, _) = harness.world.ban(
        BanRequest {
            user: Some(operator.user),
            ..BanRequest::default()
        },
        harness.now,
    );
    assert_eq!(banned, Err(parties_server::world::HostError::OwnerIsTarget));
    assert!(harness.closed.is_empty());
    assert!(harness.durable().bans.is_empty());
    assert!(
        harness.durable().members[&operator.user]
            .timeout_until
            .is_none()
    );
    assert_eq!(
        harness.world.session_voice_channel(operator.session),
        Some(voice)
    );

    // The session ends, and the moderator may act on the member again.
    harness.disconnect(operator);
    harness.ok(mia, kick(operator.user));
    assert!(!harness.durable().members.contains_key(&operator.user));
    harness.check();
}

#[test]
fn a_ban_and_the_member_limit_do_not_refuse_a_local_login() {
    let (mut harness, owner) = Harness::open();
    let banned = harness.join(OPERATOR, "Operator");
    // The key is banned, with the address it comes from.
    let (result, outcome) = harness.world.ban(
        BanRequest {
            user: Some(banned.user),
            with_address: true,
            ..BanRequest::default()
        },
        harness.now,
    );
    harness.absorb(outcome);
    result.expect("banned");
    assert!(matches!(
        harness.login(OPERATOR, &Login::named("Operator")),
        Err(Refusal::Banned { .. })
    ));
    // The server takes no more members.
    harness.ok(
        owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision: harness.durable().settings.revision,
            max_members: Some(1),
            ..Default::default()
        }),
    );
    assert_eq!(
        harness.login(10, &Login::named("Stranger")),
        Err(Refusal::ServerFull)
    );

    // File access to the server outranks both.
    let operator = harness
        .login_local(OPERATOR, &local("Operator"))
        .expect("the host vouches for the key");
    assert_ne!(operator.user, banned.user, "the banned account is gone");
    harness.ok(operator, create_channel("ops"));

    // The cap on sessions is the one thing that still holds, with the one
    // seat above it that is kept for the owner and for a local session
    // (finding C-17).
    harness.ok(
        owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision: harness.durable().settings.revision,
            max_sessions: Some(2),
            ..Default::default()
        }),
    );
    harness
        .login_local(11, &local("Second operator"))
        .expect("the seat above the cap");
    assert_eq!(
        harness.login_local(12, &local("Third operator")),
        Err(Refusal::ServerFull)
    );
}

#[test]
fn a_local_login_brings_no_other_credential_with_it() {
    // A server without an owner, with the join code that makes one.
    let mut harness = Harness::with(parties_server::settings::WorldConfig::new(
        common::public_key(200),
    ));
    let shown = harness.issue_owner_code();
    let secret = shown.parse().expect("a secret");
    assert!(harness.world.owner_code_is_open(&secret));

    // A local session is not an owner, and it spends no join code: the
    // local token is its credential, and it brings no other, whatever the
    // login says besides.
    let operator = harness
        .login_local(OPERATOR, &local("Operator").with_code(&shown))
        .expect("admitted");
    assert_eq!(harness.durable().owner, None);
    assert!(harness.world.owner_code_is_open(&secret));
    assert_eq!(harness.mirror(operator).owner, 0);
    // It manages the server all the same, which is what it is for.
    harness.ok(operator, create_channel("ops"));
    // The join code is still what makes an owner: presented by a login of
    // its own, once the local session is over.
    harness.advance(SECOND);
    harness.disconnect(operator);
    let owner = harness
        .login(OPERATOR, &local("Operator").with_code(&shown))
        .expect("the owner's join code admits");
    assert_eq!(owner.user, operator.user);
    assert_eq!(harness.durable().owner, Some(operator.user));
}
