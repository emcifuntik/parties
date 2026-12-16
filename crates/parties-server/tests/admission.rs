//! Admission (`docs/rust-rewrite/03-protocol-v2.md` section 4,
//! `docs/rust-rewrite/04-connection-security.md` sections 5.3 and 6): join
//! policies, the life cycle of a join code, the password proof, bans with a
//! clock, the identity level, session limits, and the owner from the
//! configuration (decision D-27).

mod common;

use common::{
    Harness, Login, OWNER_SEED, SECOND, code, exporter, kdf_params, public_key, rule, secret_of,
    whole_code,
};
use parties_identity::handshake::PasswordKey;
use parties_identity::level::identity_level;
use parties_perm::{Permissions, Timestamp};
use parties_proto::bytes::Bytes;
use parties_proto::codes::CloseCode;
use parties_proto::v2::{self, HierarchyRule, StatusCode, client_frame::Body, event};
use parties_server::audit::{AuditAction, AuditTarget};
use parties_server::model::{IpRange, JoinCodeStatus};
use parties_server::world::{BanRequest, HostError};
use parties_transport::Refusal;

fn set_policy(harness: &mut Harness, owner: common::Client, policy: v2::JoinPolicy) {
    let base_revision = harness.durable().settings.revision;
    harness.ok(
        owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            join_policy: Some(policy as i32),
            ..Default::default()
        }),
    );
}

fn single_use(label: &str) -> v2::CreateJoinCode {
    v2::CreateJoinCode {
        label: label.to_owned(),
        ..Default::default()
    }
}

// ----------------------------------------------------------------------
// The owner
// ----------------------------------------------------------------------

#[test]
fn the_configured_owner_key_is_admitted_whatever_the_policy_and_becomes_the_owner() {
    let mut harness = Harness::new();
    assert_eq!(harness.durable().owner, None, "nobody is the owner yet");
    // A new server takes new members with a join code only.
    assert_eq!(
        harness.login(2, &Login::named("Stranger")),
        Err(Refusal::JoinRequired)
    );

    let owner = harness.join(OWNER_SEED, "Owner");
    assert_eq!(harness.durable().owner, Some(owner.user));
    let mirror = harness.mirror(owner);
    assert_eq!(mirror.owner, owner.user.0);
    assert_eq!(
        mirror.server_permissions,
        Permissions::ALL.bits(),
        "the owner's snapshot already says they hold everything"
    );
    harness.check();

    let entries = harness.world.storage().audit_log(10).expect("audit log");
    let actions: Vec<AuditAction> = entries.iter().map(|entry| entry.action).collect();
    assert_eq!(
        actions,
        [AuditAction::OwnershipClaimed],
        "the log says how the server got its owner; a join without a join code is not an entry"
    );
    assert_eq!(entries[0].actor, None, "the host's configuration did it");
}

#[test]
fn the_owner_follows_the_configuration_across_restarts() {
    let (mut harness, owner) = Harness::open();
    let other = harness.join(2, "Other");
    harness.check();

    // The same configuration: the owner stays.
    let harness = harness.restart();
    assert_eq!(harness.durable().owner, Some(owner.user));

    // The host names another key: its account is the owner at once.
    let mut config = harness.world.config().clone();
    config.owner_key = Some(public_key(2));
    let storage = harness.world.into_storage();
    let world = parties_server::World::open(storage, config.clone(), common::T0).expect("opens");
    assert_eq!(world.durable().owner, Some(other.user));

    // A key that has no account yet: nobody is the owner until it signs
    // in.
    config.owner_key = Some(public_key(77));
    let world = parties_server::World::open(world.into_storage(), config.clone(), common::T0)
        .expect("opens");
    assert_eq!(world.durable().owner, None);

    // No configured key: what the database records stays.
    config.owner_key = None;
    let world =
        parties_server::World::open(world.into_storage(), config, common::T0).expect("opens");
    assert_eq!(world.durable().owner, None);
}

#[test]
fn without_an_owner_nobody_passes_as_one() {
    let mut config = common::config();
    config.owner_key = None;
    let mut harness = Harness::with(config);
    // No owner and no join code: nobody gets in under the default policy.
    assert_eq!(
        harness.login(OWNER_SEED, &Login::named("Nobody")),
        Err(Refusal::JoinRequired)
    );
    assert_eq!(harness.durable().owner, None);
    assert!(harness.durable().members.is_empty());
}

// ----------------------------------------------------------------------
// Join policies
// ----------------------------------------------------------------------

#[test]
fn under_the_open_policy_a_new_identity_becomes_a_member_by_connecting() {
    let (mut harness, owner) = Harness::open();
    let mark = harness.mark(owner);
    let ada = harness.join(2, "  Ada  ");
    assert_eq!(harness.durable().members[&ada.user].display_name, "Ada");
    // The directory gets a member, and the server says so in the default
    // channel.
    assert_eq!(
        harness.mirror(owner).kinds_since(mark),
        ["MemberJoined", "MessageCreated"]
    );
    let general = harness.channel("general");
    let notice = harness
        .history(owner, general)
        .pop()
        .expect("the newest message");
    assert_eq!(notice.author_id, 0, "written by the server");
    assert_eq!(
        notice.system.and_then(|system| system.kind),
        Some(v2::system_notice::Kind::MemberJoined(
            v2::MemberJoinedNotice {
                user_id: ada.user.0,
                join_code_creator_id: 0,
            }
        ))
    );
    // The new member's snapshot was made before the message: they get it
    // as an event, like everyone else.
    assert_eq!(harness.mirror(ada).kinds_since(0), ["MessageCreated"]);
    assert_eq!(
        harness.mirror(owner).members[&ada.user.0].presence,
        v2::Presence::Online as i32
    );
    harness.check();

    // After that the key is enough, whatever the policy.
    harness.disconnect(ada);
    set_policy(&mut harness, owner, v2::JoinPolicy::JoinCode);
    let again = harness.join(2, "Ada");
    assert_eq!(again.user, ada.user);
    assert_ne!(again.session, ada.session);
    harness.check();
}

#[test]
fn a_name_that_cannot_be_stored_does_not_refuse_the_login() {
    let (mut harness, _owner) = Harness::open();
    let member = harness.join(2, "\u{202e}evil");
    let name = harness.durable().members[&member.user].display_name.clone();
    assert!(name.starts_with("Member "), "a fallback name: {name}");

    // A member who brings a bad name keeps the one they have.
    harness.disconnect(member);
    let again = harness.join(2, "");
    assert_eq!(harness.durable().members[&again.user].display_name, name);
    // And a good one replaces it.
    harness.disconnect(again);
    let again = harness.join(2, "Eve");
    assert_eq!(harness.durable().members[&again.user].display_name, "Eve");
    harness.check();
}

#[test]
fn the_password_policy_admits_a_valid_proof_for_this_connection_only() {
    let (mut harness, owner) = Harness::open();
    let params = kdf_params();
    let key = PasswordKey::derive("correct horse", &params).expect("derives");
    let base_revision = harness.durable().settings.revision;
    harness.ok(
        owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            join_policy: Some(v2::JoinPolicy::Password as i32),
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
            ..Default::default()
        }),
    );
    // HelloAck announces the parameters, so a client can derive the key.
    let hello = harness.world.hello_info();
    assert_eq!(hello.join.policy, v2::JoinPolicy::Password as i32);
    assert_eq!(
        hello.join.password_kdf.expect("announced").salt.as_ref(),
        params.salt()
    );
    // Members only learn that a password is set.
    assert!(harness.mirror(owner).settings.join_password_set);

    assert_eq!(
        harness.login(2, &Login::named("No proof")),
        Err(Refusal::JoinRequired)
    );
    let wrong = PasswordKey::derive("wrong horse", &params).expect("derives");
    let login = Login {
        password_proof: Some(wrong.proof(&exporter(2)).as_bytes().to_vec()),
        ..Login::named("Wrong password")
    };
    assert_eq!(harness.login(2, &login), Err(Refusal::JoinRequired));
    // A proof made on another connection is worth nothing here.
    let login = Login {
        password_proof: Some(key.proof(&exporter(3)).as_bytes().to_vec()),
        ..Login::named("Relayed")
    };
    assert_eq!(harness.login(2, &login), Err(Refusal::JoinRequired));
    assert_eq!(harness.durable().members.len(), 1, "nobody got in");

    let login = Login {
        password_proof: Some(key.proof(&exporter(2)).as_bytes().to_vec()),
        ..Login::named("Right")
    };
    let member = harness.login(2, &login).expect("admitted");
    assert!(harness.durable().members.contains_key(&member.user));
    harness.check();
}

#[test]
fn the_password_policy_needs_a_password() {
    let (mut harness, owner) = Harness::open();
    let base_revision = harness.durable().settings.revision;
    let status = harness.refused(
        owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            join_policy: Some(v2::JoinPolicy::Password as i32),
            ..Default::default()
        }),
        StatusCode::Invalid,
    );
    assert!(status.message.contains("join_policy"), "{}", status.message);
}

#[test]
fn the_approval_policy_keeps_strangers_waiting_and_honours_a_join_code() {
    let (mut harness, owner) = Harness::open();
    set_policy(&mut harness, owner, v2::JoinPolicy::Approval);
    assert_eq!(
        harness.login(2, &Login::named("Waiting")),
        Err(Refusal::PendingApproval)
    );
    // A credential that fails can be typed again.
    assert_eq!(
        harness.login(2, &Login::named("Typo").with_code("AAAAA-AAAAA")),
        Err(Refusal::JoinRequired)
    );
    let (_, text) = harness.create_code(owner, single_use("for a friend"));
    harness
        .login(2, &Login::named("Vouched").with_code(&text))
        .expect("a join code vouches for a person under every policy");
    harness.check();
}

// ----------------------------------------------------------------------
// Join codes
// ----------------------------------------------------------------------

#[test]
fn a_single_use_join_code_admits_exactly_one_new_identity() {
    let mut harness = Harness::new();
    let owner = harness.join(OWNER_SEED, "Owner");
    let mark = harness.mark(owner);
    let (record, whole) = harness.create_code(owner, single_use("for Ada"));
    // The answer is the whole code; a login sends its secret alone.
    assert_eq!(whole.len(), 94, "a name of 17 characters and a secret");
    assert_eq!(whole_code(&whole).host().to_string(), common::PUBLIC_HOST);
    let text = secret_of(&whole);
    assert_eq!(text.len(), 10, "ten symbols, without the separator");
    assert_eq!(record.max_uses, 1);
    assert_eq!(record.state, v2::JoinCodeState::Active as i32);
    assert_eq!(record.creator_id, owner.user.0);
    assert_eq!(harness.mirror(owner).kinds_since(mark), ["JoinCodeChanged"]);

    // The server keeps a hash, not the code.
    let stored = harness
        .durable()
        .join_codes
        .values()
        .next()
        .expect("the code");
    assert!(!stored.code_hash.iter().all(|byte| *byte == 0));
    assert!(
        !format!("{stored:?}").contains(&text) && !format!("{stored:?}").contains(&whole),
        "the code is nowhere in the record"
    );

    assert_eq!(
        harness.login(2, &Login::named("Guess").with_code("00000-00000")),
        Err(Refusal::JoinRequired)
    );
    // People type codes in lower case, with a hyphen, with O for 0.
    let typed = format!("{}-{}", &text[..5], &text[5..]).to_lowercase();
    let ada = harness
        .login(2, &Login::named("Ada").with_code(&typed))
        .expect("the code admits");
    assert_eq!(
        harness.login(3, &Login::named("Bob").with_code(&text)),
        Err(Refusal::JoinRequired),
        "the code is spent"
    );

    let stored = &harness.durable().join_codes[&parties_proto::ids::JoinCodeId(record.id)];
    assert_eq!(stored.status(harness.now), JoinCodeStatus::Spent);
    assert_eq!(stored.redeemed_by, [ada.user]);
    let member = &harness.durable().members[&ada.user];
    assert_eq!(member.joined_with_code, Some(stored.id));
    assert_eq!(member.invited_by, Some(owner.user));

    // The creator hears that the code was redeemed, and by whom.
    let last = harness
        .mirror(owner)
        .events
        .iter()
        .rev()
        .find_map(|event| match &event.body {
            Some(event::Body::JoinCodeChanged(changed)) => changed.join_code.clone(),
            _ => None,
        })
        .expect("a JoinCodeChanged");
    assert_eq!(last.state, v2::JoinCodeState::Spent as i32);
    assert_eq!(last.redeemed_by, [ada.user.0]);
    assert_eq!(last.uses, 1);

    // Both ends of the code's life are in the audit log.
    let entries = harness.world.storage().audit_log(20).expect("audit log");
    assert!(entries.iter().any(|entry| {
        entry.action == AuditAction::JoinCodeCreated && entry.actor == Some(owner.user)
    }));
    let joined = entries
        .iter()
        .find(|entry| entry.action == AuditAction::JoinCodeRedeemed)
        .expect("the join is recorded");
    assert_eq!(joined.target, AuditTarget::JoinCode(stored.id));
    assert_eq!(joined.target_name, "for Ada", "the label of the code");
    assert_eq!(joined.actor, Some(ada.user));
    assert!(
        joined
            .changes
            .iter()
            .any(|change| change.field == "creator_id" && change.after == owner.user.0.to_string())
    );
    assert!(
        !entries
            .iter()
            .any(|entry| format!("{entry:?}").contains(&text)),
        "the code itself is never logged"
    );
    harness.check();

    // Later connections need no code: the key is a member.
    harness.disconnect(ada);
    harness.join(2, "Ada");
}

#[test]
fn a_join_code_grants_its_roles_and_only_roles_its_creator_could_assign() {
    let (mut harness, owner) = Harness::open();
    let moderator = harness.role("Moderator");
    let admin = harness.role("Admin");
    let helper = harness.create_role(owner, "Helper", Permissions::EMPTY);

    let (record, text) = harness.create_code(
        owner,
        v2::CreateJoinCode {
            role_ids: vec![helper.0],
            ..single_use("with a role")
        },
    );
    assert_eq!(record.role_ids, [helper.0]);
    set_policy(&mut harness, owner, v2::JoinPolicy::JoinCode);
    let ada = harness
        .login(2, &Login::named("Ada").with_code(&text))
        .expect("admitted");
    assert_eq!(harness.durable().members[&ada.user].roles, [helper]);
    assert_eq!(
        harness.mirror(owner).members[&ada.user.0].role_ids,
        [helper.0]
    );

    // A moderator may create codes, but not one that hands out a role at
    // or above their own (H3), or one they do not hold the bits of (H4).
    let moderator_client = {
        let (_, text) = harness.create_code(owner, single_use("mod"));
        let client = harness
            .login(3, &Login::named("Mod").with_code(&text))
            .expect("admitted");
        harness.assign(owner, client, moderator);
        client
    };
    for (role, expected) in [(moderator, HierarchyRule::H3), (admin, HierarchyRule::H3)] {
        let status = harness.refused(
            moderator_client,
            Body::CreateJoinCode(v2::CreateJoinCode {
                role_ids: vec![role.0],
                ..single_use("too much")
            }),
            StatusCode::PermissionDenied,
        );
        assert_eq!(rule(&status), expected);
    }
    let status = harness.refused(
        moderator_client,
        Body::CreateJoinCode(v2::CreateJoinCode {
            role_ids: vec![harness.everyone().0],
            ..single_use("everyone")
        }),
        StatusCode::PermissionDenied,
    );
    assert_eq!(rule(&status), HierarchyRule::H8);
    // Helper is below Moderator and holds nothing: that one is fine.
    harness.create_code(
        moderator_client,
        v2::CreateJoinCode {
            role_ids: vec![helper.0],
            ..single_use("fine")
        },
    );

    // A role that is deleted is no longer granted.
    harness.ok(
        owner,
        Body::DeleteRole(v2::DeleteRole { role_id: helper.0 }),
    );
    assert!(
        harness
            .durable()
            .join_codes
            .values()
            .all(|code| code.roles.is_empty())
    );
    harness.check();
}

#[test]
fn a_code_for_several_uses_needs_manage_join_codes_and_counts_its_uses() {
    let (mut harness, owner) = Harness::open();
    let member = harness.join(2, "Member");
    let status = harness.refused(
        member,
        Body::CreateJoinCode(v2::CreateJoinCode {
            max_uses: 2,
            ..single_use("party")
        }),
        StatusCode::PermissionDenied,
    );
    assert_eq!(
        status.missing_permissions,
        Permissions::MANAGE_JOIN_CODES.bits()
    );

    let (record, text) = harness.create_code(
        owner,
        v2::CreateJoinCode {
            max_uses: 2,
            ..single_use("party")
        },
    );
    set_policy(&mut harness, owner, v2::JoinPolicy::JoinCode);
    harness
        .login(3, &Login::named("One").with_code(&text))
        .expect("first use");
    let id = parties_proto::ids::JoinCodeId(record.id);
    assert_eq!(
        harness.durable().join_codes[&id].status(harness.now),
        JoinCodeStatus::Active
    );
    harness
        .login(4, &Login::named("Two").with_code(&text))
        .expect("second use");
    assert_eq!(
        harness.durable().join_codes[&id].status(harness.now),
        JoinCodeStatus::Spent
    );
    assert_eq!(
        harness.login(5, &Login::named("Three").with_code(&text)),
        Err(Refusal::JoinRequired)
    );
    harness.check();
}

#[test]
fn a_join_code_expires_and_can_be_revoked() {
    let mut harness = Harness::new();
    let owner = harness.join(OWNER_SEED, "Owner");

    // The default lifetime is seven days; a code that expires at T has
    // expired at T.
    let (record, text) = harness.create_code(owner, single_use("slow"));
    let week = 7 * 24 * 60 * 60 * SECOND;
    assert_eq!(record.expires_at_ms, harness.now.0 + week);
    assert_eq!(
        harness.world.next_deadline(),
        Some(Timestamp(record.expires_at_ms))
    );

    harness.advance(week - 1);
    let mark = harness.mark(owner);
    harness.advance(1);
    assert_eq!(
        harness.mirror(owner).kinds_since(mark),
        ["JoinCodeChanged"],
        "the creator hears that the code expired"
    );
    assert_eq!(
        harness.login(2, &Login::named("Late").with_code(&text)),
        Err(Refusal::JoinRequired)
    );

    // Revoking: an active code stops admitting; a code that is over cannot
    // be revoked again.
    let (record, text) = harness.create_code(owner, single_use("revoked"));
    harness.ok(
        owner,
        Body::RevokeJoinCode(v2::RevokeJoinCode {
            join_code_id: record.id,
        }),
    );
    assert_eq!(
        harness.login(2, &Login::named("Revoked").with_code(&text)),
        Err(Refusal::JoinRequired)
    );
    harness.refused(
        owner,
        Body::RevokeJoinCode(v2::RevokeJoinCode {
            join_code_id: record.id,
        }),
        StatusCode::FailedPrecondition,
    );
    harness.refused(
        owner,
        Body::RevokeJoinCode(v2::RevokeJoinCode {
            join_code_id: 12345,
        }),
        StatusCode::NotFound,
    );
    harness.check();

    // Long after they expired, the server forgets the codes.
    assert_eq!(harness.durable().join_codes.len(), 2);
    harness.advance(week + 30 * 24 * 60 * 60 * SECOND);
    assert!(harness.durable().join_codes.is_empty());
    harness.check();
}

#[test]
fn the_lifetime_and_the_number_of_unused_codes_are_bounded_by_the_settings() {
    let (mut harness, owner) = Harness::open();
    let base_revision = harness.durable().settings.revision;
    harness.ok(
        owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            max_join_code_lifetime_seconds: Some(3600),
            max_unused_join_codes_per_member: Some(2),
            ..Default::default()
        }),
    );
    let status = harness.refused(
        owner,
        Body::CreateJoinCode(v2::CreateJoinCode {
            lifetime_seconds: 3601,
            ..single_use("too long")
        }),
        StatusCode::Invalid,
    );
    assert!(status.message.contains("lifetime_seconds"));
    // Without a lifetime, the default is cut to what the server allows.
    let (record, _) = harness.create_code(owner, single_use("default"));
    assert_eq!(record.expires_at_ms, harness.now.0 + 3600 * SECOND);

    let (second, _) = harness.create_code(owner, single_use("second"));
    harness.refused(
        owner,
        Body::CreateJoinCode(single_use("third")),
        StatusCode::LimitExceeded,
    );
    // A code that is no longer unused makes room.
    harness.ok(
        owner,
        Body::RevokeJoinCode(v2::RevokeJoinCode {
            join_code_id: second.id,
        }),
    );
    harness.create_code(owner, single_use("third"));
    harness.check();
}

#[test]
fn revoking_someone_elses_code_needs_manage_join_codes() {
    let (mut harness, owner) = Harness::open();
    let ada = harness.join(2, "Ada");
    let bob = harness.join(3, "Bob");
    let (record, _) = harness.create_code(ada, single_use("ada's"));
    // Only the creator and the members who manage join codes heard of it.
    assert!(
        harness
            .mirror(bob)
            .events
            .iter()
            .all(|event| { !matches!(event.body, Some(event::Body::JoinCodeChanged(_))) })
    );
    assert!(
        harness
            .mirror(owner)
            .events
            .iter()
            .any(|event| { matches!(event.body, Some(event::Body::JoinCodeChanged(_))) })
    );

    let revoke = Body::RevokeJoinCode(v2::RevokeJoinCode {
        join_code_id: record.id,
    });
    let status = harness.refused(bob, revoke.clone(), StatusCode::PermissionDenied);
    assert_eq!(
        status.missing_permissions,
        Permissions::MANAGE_JOIN_CODES.bits()
    );
    harness.ok(owner, revoke);
    harness.check();
}

// ----------------------------------------------------------------------
// Identity level, member limit, session limits
// ----------------------------------------------------------------------

#[test]
fn a_new_identity_needs_the_minimum_identity_level() {
    let (mut harness, owner) = Harness::open();
    let base_revision = harness.durable().settings.revision;
    harness.ok(
        owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            min_identity_level: Some(6),
            ..Default::default()
        }),
    );
    assert_eq!(harness.world.hello_info().join.min_identity_level, 6);

    let key = public_key(2);
    let weak = (0..)
        .find(|counter| identity_level(&key, *counter) < 6)
        .expect("a counter");
    let strong = (0..)
        .find(|counter| identity_level(&key, *counter) >= 6)
        .expect("a counter");
    let login = |counter| Login {
        level_counter: counter,
        ..Login::named("Worker")
    };
    assert_eq!(
        harness.login(2, &login(weak)),
        Err(Refusal::IdentityLevelTooLow)
    );
    let member = harness.login(2, &login(strong)).expect("admitted");
    assert!(harness.durable().members[&member.user].identity_level >= 6);

    // A member is a member: the level is asked of new identities only.
    harness.disconnect(member);
    harness.login(2, &login(weak)).expect("the key is enough");
    harness.check();
}

#[test]
fn a_full_server_refuses_new_members_and_new_sessions() {
    let (mut harness, owner) = Harness::open();
    let base_revision = harness.durable().settings.revision;
    harness.ok(
        owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            max_members: Some(2),
            ..Default::default()
        }),
    );
    let ada = harness.join(2, "Ada");
    assert_eq!(
        harness.login(3, &Login::named("Bob")),
        Err(Refusal::ServerFull),
        "the server takes two members"
    );

    let base_revision = harness.durable().settings.revision;
    harness.ok(
        owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            max_members: Some(0),
            max_sessions: Some(2),
            ..Default::default()
        }),
    );
    assert_eq!(
        harness.login(3, &Login::named("Bob")),
        Err(Refusal::ServerFull),
        "two sessions are connected"
    );
    harness.disconnect(ada);
    harness.join(3, "Bob");
    harness.check();

    // The setting cannot pass the ceiling of the host.
    let ceiling = harness.world.config().max_sessions;
    let base_revision = harness.durable().settings.revision;
    let status = harness.refused(
        owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            max_sessions: Some(ceiling + 1),
            ..Default::default()
        }),
        StatusCode::Invalid,
    );
    assert!(status.message.contains("max_sessions"));
}

#[test]
fn a_member_at_their_session_limit_replaces_their_oldest_session() {
    let (mut harness, owner) = Harness::open();
    let base_revision = harness.durable().settings.revision;
    harness.ok(
        owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            max_sessions_per_member: Some(2),
            ..Default::default()
        }),
    );
    let first = harness.join(2, "Ada");
    harness.advance(SECOND);
    let second = harness.join(2, "Ada");
    harness.advance(SECOND);
    assert!(harness.closed.is_empty());
    let third = harness.join(2, "Ada");
    assert_eq!(
        harness.closed,
        [(first.session, CloseCode::SessionReplaced)]
    );
    let connected: Vec<_> = harness.world.sessions().collect();
    assert!(connected.contains(&second.session) && connected.contains(&third.session));
    assert!(!connected.contains(&first.session));
    // The member never went offline.
    assert_eq!(
        harness.mirror(owner).members[&first.user.0].presence,
        v2::Presence::Online as i32
    );
    harness.check();
}

// ----------------------------------------------------------------------
// Bans
// ----------------------------------------------------------------------

#[test]
fn a_ban_removes_the_member_and_refuses_their_key_until_it_ends() {
    let (mut harness, owner) = Harness::open();
    let ada = harness.join(2, "Ada");
    let until = Timestamp(harness.now.0 + 60 * SECOND);
    let (result, outcome) = harness.world.ban(
        BanRequest {
            user: Some(ada.user),
            expires_at: Some(until),
            reason: "spam".to_owned(),
            ..Default::default()
        },
        harness.now,
    );
    let ban = result.expect("banned");
    assert!(outcome.address_bans.is_none(), "no address was banned");
    harness.absorb(outcome);
    assert_eq!(harness.closed, [(ada.session, CloseCode::Banned)]);
    // Their session was told why before it was closed; the others see a
    // member leave.
    assert_eq!(
        harness.removals,
        [(
            ada.session,
            v2::Removed {
                kind: v2::RemovalKind::Banned as i32,
                reason: "spam".to_owned(),
                ban_expires_at_ms: until.0,
            }
        )]
    );
    assert!(!harness.mirror(owner).members.contains_key(&ada.user.0));
    assert_eq!(
        harness.login(2, &Login::named("Ada")),
        Err(Refusal::Banned {
            expires_at_ms: until.0
        })
    );
    // A banned member is removed. The ban keeps the name they had and the
    // keys of their account.
    assert!(!harness.durable().members.contains_key(&ada.user));
    let record = &harness.durable().bans[&ban];
    assert_eq!(record.user, Some(ada.user));
    assert_eq!(record.display_name, "Ada");
    assert_eq!(record.keys, [public_key(2)]);
    harness.check();

    // A ban until T has ended at T.
    harness.advance(60 * SECOND - 1);
    assert!(matches!(
        harness.login(2, &Login::named("Ada")),
        Err(Refusal::Banned { .. })
    ));
    harness.advance(1);
    assert!(harness.durable().bans.is_empty(), "the ban is gone");
    // They come back as any new identity does: a new member.
    let again = harness.join(2, "Ada");
    assert_ne!(again.user, ada.user);

    let entries = harness.world.storage().audit_log(20).expect("audit log");
    let created = entries
        .iter()
        .find(|entry| entry.action == AuditAction::MemberBanned)
        .expect("the ban is recorded");
    assert_eq!(created.target, AuditTarget::Member(ada.user));
    assert_eq!(created.target_name, "Ada");
    assert_eq!(created.reason, "spam");
    assert_eq!(created.actor, None, "the host has no user id");
    let lifted = entries
        .iter()
        .find(|entry| entry.action == AuditAction::MemberUnbanned)
        .expect("the end of the ban is recorded");
    assert_eq!(lifted.target, AuditTarget::Ban(ban));
    assert_eq!(lifted.actor, None, "the server did it");
    harness.check();
}

#[test]
fn a_ban_with_the_address_covers_where_the_member_came_from() {
    let (mut harness, _owner) = Harness::open();
    let ada = harness
        .login(2, &Login::named("Ada").at_address("203.0.113.7:5000"))
        .expect("in");
    let neighbour = harness
        .login(3, &Login::named("Neighbour").at_address("203.0.113.7:6000"))
        .expect("in");
    let (result, outcome) = harness.world.ban(
        BanRequest {
            user: Some(ada.user),
            with_address: true,
            ..Default::default()
        },
        harness.now,
    );
    let ban = result.expect("banned");
    assert!(outcome.address_bans.is_some(), "an address is banned too");
    harness.absorb(outcome);
    // Whoever else is connected from there is closed, and stays a member.
    assert!(harness.closed.contains(&(ada.session, CloseCode::Banned)));
    assert!(
        harness
            .closed
            .contains(&(neighbour.session, CloseCode::Banned))
    );
    assert!(harness.durable().members.contains_key(&neighbour.user));
    assert_eq!(harness.removals.len(), 1, "only the banned member is told");
    // A new key from that address gets nowhere; the old key from another
    // address neither.
    assert_eq!(
        harness.login(4, &Login::named("Sock").at_address("203.0.113.7:1")),
        Err(Refusal::Banned { expires_at_ms: 0 })
    );
    assert_eq!(
        harness.login(2, &Login::named("Ada").at_address("192.0.2.9:1")),
        Err(Refusal::Banned { expires_at_ms: 0 })
    );
    // The address is recorded and shown to nobody: the wire form only says
    // that there is one.
    let wire = harness.durable().bans[&ban].to_wire();
    assert!(wire.with_address);
    assert!(wire.address_range.is_none());
    harness.check();
}

#[test]
fn a_ban_can_revoke_the_join_codes_the_member_still_holds() {
    let (mut harness, owner) = Harness::open();
    let ada = harness.join(2, "Ada");
    let (_, unused) = harness.create_code(ada, single_use("unused"));
    let (spent, text) = harness.create_code(ada, single_use("spent"));
    let friend = harness
        .login(3, &Login::named("Friend").with_code(&text))
        .expect("in");
    let (result, outcome) = harness.world.ban(
        BanRequest {
            user: Some(ada.user),
            revoke_join_codes: true,
            ..Default::default()
        },
        harness.now,
    );
    result.expect("banned");
    harness.absorb(outcome);
    set_policy(&mut harness, owner, v2::JoinPolicy::JoinCode);
    assert_eq!(
        harness.login(4, &Login::named("Late").with_code(&unused)),
        Err(Refusal::JoinRequired),
        "the unused code no longer admits anyone"
    );
    let statuses: Vec<JoinCodeStatus> = harness
        .durable()
        .join_codes
        .values()
        .map(|code| code.status(harness.now))
        .collect();
    assert_eq!(statuses, [JoinCodeStatus::Revoked, JoinCodeStatus::Spent]);
    // Whoever came in with a code of theirs stays.
    assert!(harness.durable().members.contains_key(&friend.user));
    let entries = harness.world.storage().audit_log(20).expect("audit log");
    assert!(
        entries
            .iter()
            .any(|entry| entry.action == AuditAction::JoinCodeRevoked && entry.actor.is_none())
    );
    let _ = spent;
    harness.check();
}

#[test]
fn a_ban_without_an_end_lasts_until_it_is_lifted() {
    let (mut harness, _owner) = Harness::open();
    let ada = harness.join(2, "Ada");
    let (result, outcome) = harness.world.ban(
        BanRequest {
            user: Some(ada.user),
            ..Default::default()
        },
        harness.now,
    );
    let ban = result.expect("banned");
    harness.absorb(outcome);
    harness.advance(365 * 24 * 60 * 60 * SECOND);
    assert_eq!(
        harness.login(2, &Login::named("Ada")),
        Err(Refusal::Banned { expires_at_ms: 0 })
    );
    let (result, outcome) = harness.world.unban(ban, "appeal", harness.now);
    result.expect("lifted");
    harness.absorb(outcome);
    harness.join(2, "Ada");
    let (result, _) = harness.world.unban(ban, "", harness.now);
    assert_eq!(result, Err(HostError::NotFound));
    harness.check();
}

#[test]
fn a_ban_on_addresses_covers_new_identities_and_is_published_for_the_accept_loop() {
    let (mut harness, owner) = Harness::open();
    let ada = harness
        .login(2, &Login::named("Ada").at_address("203.0.113.7:5000"))
        .expect("in");
    let bob = harness
        .login(3, &Login::named("Bob").at_address("192.0.2.1:5000"))
        .expect("in");
    let range = IpRange::new("203.0.113.0".parse().expect("address"), 24).expect("range");
    let (result, outcome) = harness.world.ban(
        BanRequest {
            address_range: Some(range),
            reason: "flood".to_owned(),
            ..Default::default()
        },
        harness.now,
    );
    result.expect("banned");
    let published = outcome
        .address_bans
        .clone()
        .expect("the accept loop gets the new bans");
    harness.absorb(outcome);
    assert_eq!(harness.closed, [(ada.session, CloseCode::Banned)]);
    assert_eq!(
        published.banned("203.0.113.200".parse().expect("address"), harness.now),
        Some(None)
    );
    assert_eq!(
        published.banned("192.0.2.1".parse().expect("address"), harness.now),
        None
    );
    assert_eq!(harness.world.address_bans(), published);

    // A new key from the banned range gets nowhere; the same member from
    // elsewhere does, and so does the owner from inside the range.
    assert_eq!(
        harness.login(4, &Login::named("New key").at_address("203.0.113.9:1")),
        Err(Refusal::Banned { expires_at_ms: 0 })
    );
    assert_eq!(
        harness.login(
            4,
            &Login::named("Mapped").at_address("[::ffff:203.0.113.9]:1")
        ),
        Err(Refusal::Banned { expires_at_ms: 0 }),
        "an IPv4 peer of a dual-stack socket"
    );
    harness
        .login(2, &Login::named("Ada").at_address("192.0.2.50:1"))
        .expect("in");
    harness.disconnect(owner);
    harness
        .login(
            OWNER_SEED,
            &Login::named("Owner").at_address("203.0.113.1:1"),
        )
        .expect("the owner is never refused for a ban");
    let _ = bob;
    harness.check();
}

#[test]
fn the_owner_cannot_be_banned_and_a_ban_needs_a_target_and_a_future_end() {
    let (mut harness, owner) = Harness::open();
    let ban = |user, expires_at| BanRequest {
        user,
        expires_at,
        ..Default::default()
    };
    let (result, _) = harness.world.ban(ban(Some(owner.user), None), harness.now);
    assert_eq!(result, Err(HostError::OwnerIsTarget));
    let (result, _) = harness.world.ban(ban(None, None), harness.now);
    assert_eq!(result, Err(HostError::Invalid));
    let (result, _) = harness
        .world
        .ban(ban(Some(parties_perm::UserId(4242)), None), harness.now);
    assert_eq!(result, Err(HostError::NotFound));
    let ada = harness.join(2, "Ada");
    let (result, _) = harness
        .world
        .ban(ban(Some(ada.user), Some(harness.now)), harness.now);
    assert_eq!(result, Err(HostError::Invalid));
    assert!(harness.durable().bans.is_empty());
    assert!(harness.closed.is_empty());
    harness.check();
}

// ----------------------------------------------------------------------
// Presence across connections
// ----------------------------------------------------------------------

#[test]
fn a_connection_that_drops_and_comes_back_causes_no_presence_event() {
    let (mut harness, owner) = Harness::open();
    let ada = harness.join(2, "Ada");
    let mark = harness.mark(owner);
    harness.disconnect(ada);
    harness.advance(2 * SECOND);
    let ada = harness.join(2, "Ada");
    assert!(harness.mirror(owner).kinds_since(mark).is_empty());
    harness.check();

    // Gone for longer than the grace period: offline, then online again.
    harness.disconnect(ada);
    harness.advance(5 * SECOND);
    assert_eq!(harness.mirror(owner).kinds_since(mark), ["PresenceUpdated"]);
    assert_eq!(
        harness.mirror(owner).members[&ada.user.0].presence,
        v2::Presence::Offline as i32
    );
    assert_eq!(
        harness.durable().members[&ada.user].last_seen_at,
        Some(Timestamp(harness.now.0 - 5 * SECOND)),
        "last seen is when the session ended"
    );
    harness.check();
    harness.join(2, "Ada");
    assert_eq!(
        harness.mirror(owner).kinds_since(mark),
        ["PresenceUpdated", "PresenceUpdated"]
    );
    harness.check();
}

#[test]
fn the_most_present_session_decides_what_the_directory_shows() {
    let (mut harness, owner) = Harness::open();
    let desk = harness.join(2, "Ada");
    let phone = harness.join(2, "Ada");
    let set = |harness: &mut Harness, client, presence: v2::Presence| {
        harness.request(
            client,
            Body::SetPresence(v2::SetPresence {
                presence: presence as i32,
            }),
        )
    };
    let shown = |harness: &Harness| harness.mirror(owner).members[&desk.user.0].presence;

    assert_eq!(
        code(&set(&mut harness, desk, v2::Presence::DoNotDisturb)),
        StatusCode::Ok
    );
    assert_eq!(
        shown(&harness),
        v2::Presence::Online as i32,
        "the phone is online"
    );
    set(&mut harness, phone, v2::Presence::Idle);
    assert_eq!(shown(&harness), v2::Presence::Idle as i32);
    harness.disconnect(phone);
    assert_eq!(shown(&harness), v2::Presence::DoNotDisturb as i32);
    // Offline is the server's to set.
    for presence in [v2::Presence::Offline, v2::Presence::Unspecified] {
        assert_eq!(
            code(&set(&mut harness, desk, presence)),
            StatusCode::Invalid
        );
    }
    harness.check();
}

#[test]
fn a_snapshot_too_large_to_send_refuses_the_login_before_anything_is_committed() {
    let mut harness = Harness::new();
    let owner = harness.join(OWNER_SEED, "Owner");
    let (record, text) = harness.create_code(owner, single_use("for later"));

    // 400 channels with the longest topic there is, in a script that takes
    // three bytes per character: more than the sixteen frames of a
    // snapshot hold.
    let topic = "\u{20ac}".repeat(1024);
    for index in 0..400 {
        harness.ok(
            owner,
            Body::CreateChannel(v2::CreateChannel {
                kind: v2::ChannelKind::Text as i32,
                name: format!("channel-{index}"),
                topic: topic.clone(),
                ..Default::default()
            }),
        );
    }
    let members = harness.durable().members.len();
    assert_eq!(
        harness.login(2, &Login::named("Ada").with_code(&text)),
        Err(Refusal::ServerFull)
    );
    // Nothing happened: no member, and the code is still good.
    assert_eq!(harness.durable().members.len(), members);
    let id = parties_proto::ids::JoinCodeId(record.id);
    assert_eq!(
        harness.durable().join_codes[&id].status(harness.now),
        JoinCodeStatus::Active
    );
    harness.check();

    // With fewer channels the same login goes through.
    for index in 0..200 {
        let channel = harness.channel(&format!("channel-{index}"));
        harness.ok(
            owner,
            Body::DeleteChannel(v2::DeleteChannel {
                channel_id: channel.0,
            }),
        );
    }
    harness
        .login(2, &Login::named("Ada").with_code(&text))
        .expect("the snapshot fits now");
    harness.check();
}
