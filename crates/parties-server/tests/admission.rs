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
use parties_perm::{Permissions, Timestamp};
use parties_proto::bytes::Bytes;
use parties_proto::codes::CloseCode;
use parties_proto::v2::{self, HierarchyRule, StatusCode, client_frame::Body, event};
use parties_server::audit::{AuditAction, AuditTarget};
use parties_server::model::{IpRange, JoinCodeStatus};
use parties_server::world::{BanRequest, HostError, StartNotice};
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

/// The configuration names the owner once (finding C-3): the server
/// records the account, and from then on the record stands. A line that
/// names another key, or a key nobody holds, changes nothing and is said
/// at the start.
#[test]
fn the_recorded_owner_stands_whatever_the_configuration_names_afterwards() {
    let mut harness = Harness::new();
    // The first start: the line names a key that has not signed in yet.
    assert_eq!(
        harness.world.start_notices(),
        [StartNotice::OwnerKeyHasNoAccount]
    );
    let owner = harness.join(OWNER_SEED, "Owner");
    set_policy(&mut harness, owner, v2::JoinPolicy::Open);
    let other = harness.join(2, "Other");
    harness.check();

    // The same configuration: the owner stays, and there is nothing to say.
    let harness = harness.restart();
    assert_eq!(harness.durable().owner, Some(owner.user));
    assert!(harness.world.start_notices().is_empty());

    // The host names the key of another member: the owner stays, and the
    // start says that the line changes nothing.
    let mut config = harness.world.config().clone();
    config.owner_key = Some(public_key(2));
    let mut harness = harness.restart_with(config.clone());
    assert_eq!(harness.durable().owner, Some(owner.user));
    assert_eq!(
        harness.world.start_notices(),
        [StartNotice::OwnerKeyNotTheOwners { owner: owner.user }]
    );
    assert_eq!(harness.world.owner_key_in_effect(), Some(public_key(2)));
    // Signing in with that key makes nobody the owner either.
    let other_again = harness.join(2, "Other");
    assert_eq!(other_again.user, other.user);
    assert_eq!(harness.durable().owner, Some(owner.user));
    assert_eq!(harness.mirror(other_again).owner, owner.user.0);

    // A key that has no account: the same.
    config.owner_key = Some(public_key(77));
    let harness = harness.restart_with(config.clone());
    assert_eq!(harness.durable().owner, Some(owner.user));
    assert_eq!(
        harness.world.start_notices(),
        [StartNotice::OwnerKeyNotTheOwners { owner: owner.user }]
    );

    // No configured key: what the database records stays.
    config.owner_key = None;
    let harness = harness.restart_with(config);
    assert_eq!(harness.durable().owner, Some(owner.user));
    assert!(harness.world.start_notices().is_empty());
    harness.check();
}

/// On a server without an owner the configured key decides: at the start
/// when an account holds it, else when it signs in, which the start says
/// in one line.
#[test]
fn the_configured_key_names_the_owner_of_a_server_that_has_none() {
    // A server whose host named nobody, with two members.
    let mut unowned = common::config();
    unowned.owner_key = None;
    let mut harness = Harness::with(unowned.clone());
    let secret = harness.issue_owner_code();
    let first = harness
        .login(5, &Login::named("First").with_code(&secret))
        .expect("the first join code admits");
    set_policy(&mut harness, first, v2::JoinPolicy::Open);
    let ada = harness.join(2, "Ada");
    let (previous, outcome) = harness.world.reset_owner("handing over", harness.now);
    harness.absorb(outcome);
    assert_eq!(previous, Ok(Some(first.user)));

    // The host names Ada's key: her account is the owner at the start.
    let mut named = unowned.clone();
    named.owner_key = Some(public_key(2));
    let harness = harness.restart_with(named);
    assert_eq!(harness.durable().owner, Some(ada.user));
    assert!(harness.world.start_notices().is_empty());
    let entry = &harness.world.storage().audit_log(1).expect("audit log")[0];
    assert_eq!(
        (entry.action, entry.actor),
        (AuditAction::OwnershipClaimed, None)
    );

    // A new server, and a key nobody holds yet: said at the start, and
    // the key becomes the owner when it signs in.
    let mut named = unowned;
    named.owner_key = Some(public_key(77));
    let mut harness = Harness::with(named);
    assert_eq!(harness.durable().owner, None);
    assert_eq!(
        harness.world.start_notices(),
        [StartNotice::OwnerKeyHasNoAccount]
    );
    assert!(
        harness.world.start_notices()[0]
            .to_string()
            .contains("`key` under `[owner]`")
    );
    let owner = harness.join(77, "Named");
    assert_eq!(harness.durable().owner, Some(owner.user));
    harness.check();
}

/// `owner reset` is not undone by the configuration at the next start
/// (finding C-3): the key the configuration names is set aside, names
/// nobody while the line stays as it is, and is in effect again when the
/// line names another key.
#[test]
fn an_owner_reset_is_not_undone_by_the_configured_key_at_the_next_start() {
    let (mut harness, owner) = Harness::open();
    let ada = harness.join(2, "Ada");
    let configured = harness.world.config().clone();
    assert_eq!(configured.owner_key, Some(public_key(OWNER_SEED)));

    let (previous, outcome) = harness.world.reset_owner("lost trust", harness.now);
    harness.absorb(outcome);
    assert_eq!(previous, Ok(Some(owner.user)));
    assert_eq!(harness.durable().owner, None);
    assert_eq!(harness.world.owner_key_in_effect(), None);

    // The start after it, with the configuration as it was: the key names
    // nobody, the start says so, and the first join code can be made.
    let mut harness = harness.restart();
    assert_eq!(harness.durable().owner, None, "the reset stands");
    assert_eq!(
        harness.world.start_notices(),
        [StartNotice::OwnerKeySetAside]
    );
    assert_eq!(harness.world.owner_key_in_effect(), None);
    // The former owner signs in as the member they are, and owns nothing.
    let former = harness.join(OWNER_SEED, "Owner");
    assert_eq!(former.user, owner.user);
    assert_eq!(harness.durable().owner, None);
    harness.disconnect(former);
    // Another start says the same again: the mark is not spent by a start.
    let harness = harness.restart();
    assert_eq!(harness.durable().owner, None);
    assert_eq!(
        harness.world.start_notices(),
        [StartNotice::OwnerKeySetAside]
    );

    // A command run without the configuration (as `owner show` without
    // `--config`) does not forget what was set aside.
    let mut bare = configured.clone();
    bare.owner_key = None;
    let harness = harness.restart_with(bare).restart_with(configured.clone());
    assert_eq!(harness.durable().owner, None);
    assert_eq!(
        harness.world.start_notices(),
        [StartNotice::OwnerKeySetAside]
    );

    // The first join code decides now, also for the holder of the key
    // that was set aside.
    let mut harness = harness;
    let secret = harness.issue_owner_code();
    let ada_again = harness
        .login(2, &Login::named("Ada").with_code(&secret))
        .expect("the first join code admits");
    assert_eq!(ada_again.user, ada.user);
    assert_eq!(harness.durable().owner, Some(ada.user));
    // With an owner recorded, nothing is set aside any more, and the line
    // is what it is on any server with an owner: without effect.
    let harness = harness.restart();
    assert_eq!(harness.durable().owner, Some(ada.user));
    assert_eq!(
        harness.world.start_notices(),
        [StartNotice::OwnerKeyNotTheOwners { owner: ada.user }]
    );
    harness.check();
}

/// The way back for a host who reset by mistake: a line that names
/// another key is in effect, and so is the old line after it.
#[test]
fn a_key_that_was_set_aside_is_in_effect_again_once_the_line_named_another() {
    let (mut harness, owner) = Harness::open();
    let ada = harness.join(2, "Ada");
    let configured = harness.world.config().clone();
    let (_, outcome) = harness.world.reset_owner("", harness.now);
    harness.absorb(outcome);

    // The line names Ada's key: she is the owner at the start.
    let mut other = configured.clone();
    other.owner_key = Some(public_key(2));
    let mut harness = harness.restart_with(other.clone());
    assert_eq!(harness.durable().owner, Some(ada.user));
    assert!(harness.world.start_notices().is_empty());

    // A second reset sets Ada's key aside, and the first key, named
    // again, is in effect: its holder is the owner at the start.
    let (_, outcome) = harness.world.reset_owner("", harness.now);
    harness.absorb(outcome);
    let harness = harness.restart_with(other);
    assert_eq!(harness.durable().owner, None);
    let harness = harness.restart_with(configured);
    assert_eq!(harness.durable().owner, Some(owner.user));
    harness.check();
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
    assert_eq!(whole.len(), 56, "a name of 17 characters and a secret");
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

/// Finding C-20: no client can raise an identity level yet, so a minimum
/// above zero would shut every newcomer out with nothing they could do.
/// The server refuses to set one.
#[test]
fn a_minimum_identity_level_above_zero_cannot_be_set() {
    let (mut harness, owner) = Harness::open();
    let base_revision = harness.durable().settings.revision;
    let status = harness.refused(
        owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            min_identity_level: Some(1),
            ..Default::default()
        }),
        StatusCode::Unsupported,
    );
    assert_eq!(
        status.message,
        parties_server::world::MIN_IDENTITY_LEVEL_UNSUPPORTED
    );
    assert_eq!(harness.durable().settings.min_identity_level, 0);
    assert_eq!(harness.durable().settings.revision, base_revision);
    assert_eq!(harness.world.hello_info().join.min_identity_level, 0);
    // Zero is what it is, and setting it is no error.
    harness.ok(
        owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            min_identity_level: Some(0),
            ..Default::default()
        }),
    );
    // A newcomer whose key has no level at all gets in.
    harness.join(2, "Worker");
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

/// Finding C-8: a ban revokes the join codes the member still holds,
/// whatever `revoke_join_codes` says. The flag stays on the wire and
/// decides nothing: a banned member does not come back with a code of
/// their own and a new identity.
#[test]
fn a_ban_always_revokes_the_join_codes_the_member_still_holds() {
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
            revoke_join_codes: false,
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

// ----------------------------------------------------------------------
// What the review of conflicting decisions settled
// (docs/rust-rewrite/14-conflicts-review.md)
// ----------------------------------------------------------------------

fn range(network: &str, prefix_len: u8) -> IpRange {
    IpRange::new(network.parse().expect("an address"), prefix_len).expect("a range")
}

/// Finding C-16, the case itself: the owner bans a /16, and then the
/// owner from an address inside it and a local session still get in,
/// while an ordinary member from it does not. The key is looked at before
/// the address for the owner; for everyone else the address decides.
#[test]
fn a_banned_range_keeps_out_members_and_never_the_owner_or_a_local_session() {
    let mut harness = Harness::new();
    let owner = harness
        .login(
            OWNER_SEED,
            &Login::named("Owner").at_address("203.0.113.1:4000"),
        )
        .expect("the owner");
    set_policy(&mut harness, owner, v2::JoinPolicy::Open);
    let ada = harness
        .login(2, &Login::named("Ada").at_address("203.0.113.7:5000"))
        .expect("in");
    let bob = harness
        .login(3, &Login::named("Bob").at_address("192.0.2.1:5000"))
        .expect("in");

    let response = harness.request(
        owner,
        Body::BanMember(v2::BanMember {
            address_range: Some(range("203.0.0.0", 16).to_wire()),
            ..Default::default()
        }),
    );
    assert_eq!(common::code(&response), StatusCode::Ok);
    // Ada is closed. The owner, who sits in the same range, is not, and
    // neither is Bob, who is elsewhere.
    assert_eq!(harness.closed, [(ada.session, CloseCode::Banned)]);

    // An ordinary member from the range, and a newcomer: refused.
    assert_eq!(
        harness.login(2, &Login::named("Ada").at_address("203.0.113.7:5001")),
        Err(Refusal::Banned { expires_at_ms: 0 })
    );
    assert_eq!(
        harness.login(9, &Login::named("New").at_address("203.0.200.200:1")),
        Err(Refusal::Banned { expires_at_ms: 0 })
    );
    // The same member from elsewhere is a member: the ban is on addresses.
    harness
        .login(2, &Login::named("Ada").at_address("192.0.2.9:1"))
        .expect("another address");

    // The owner from inside the range: admitted, at a new connection too.
    harness.disconnect(owner);
    let owner = harness
        .login(
            OWNER_SEED,
            &Login::named("Owner").at_address("203.0.113.1:4001"),
        )
        .expect("a banned address never keeps the owner out");
    assert_eq!(harness.durable().owner, Some(owner.user));

    // A local session is admitted whatever is banned.
    let operator = harness
        .login_local(20, &Login::named("Operator").at_address("127.0.0.1:6000"))
        .expect("the local console gets in");
    harness.disconnect(operator);
    let _ = bob;
    harness.check();
}

/// Finding C-16: a ban on addresses never holds a loopback address, in
/// the world and in what the accept loop is given. A ban of a key holds
/// there as anywhere.
#[test]
fn a_ban_on_addresses_never_holds_a_loopback_address() {
    let (mut harness, owner) = Harness::open();
    for wide in [range("127.0.0.0", 16), range("::", 32)] {
        let (result, outcome) = harness.world.ban(
            BanRequest {
                address_range: Some(wide),
                ..Default::default()
            },
            harness.now,
        );
        result.expect("banned");
        if let Some(published) = &outcome.address_bans {
            for loopback in ["127.0.0.1", "::1", "::ffff:127.0.0.1"] {
                assert_eq!(
                    published.banned(loopback.parse().expect("an address"), harness.now),
                    None,
                    "{loopback} under {wide}"
                );
            }
        }
        harness.absorb(outcome);
    }
    assert!(harness.closed.is_empty());
    let ada = harness
        .login(2, &Login::named("Ada").at_address("127.0.0.1:5000"))
        .expect("loopback is never banned by address");
    harness
        .login(3, &Login::named("Bob").at_address("[::1]:5000"))
        .expect("nor is the IPv6 loopback");
    assert_eq!(harness.durable().bans.len(), 2, "the bans are on record");

    // A ban of the member, with the address: the key is refused on
    // loopback too, and loopback itself is not banned with it.
    let (result, outcome) = harness.world.ban(
        BanRequest {
            user: Some(ada.user),
            with_address: true,
            ..Default::default()
        },
        harness.now,
    );
    result.expect("banned");
    harness.absorb(outcome);
    assert_eq!(
        harness.login(2, &Login::named("Ada").at_address("127.0.0.1:5001")),
        Err(Refusal::Banned { expires_at_ms: 0 })
    );
    harness
        .login(5, &Login::named("Dee").at_address("127.0.0.1:5002"))
        .expect("the address of a banned member is no ban of loopback");
    let _ = owner;
    harness.check();
}

/// Finding C-17: one seat above the cap on sessions is kept for the owner
/// and for a local session, so that a full server does not shut out who
/// can make room. Nobody else gets it, and there is one.
#[test]
fn a_full_server_keeps_one_seat_for_the_owner_and_for_a_local_session() {
    let (mut harness, owner) = Harness::open();
    let ada = harness.join(2, "Ada");
    let base_revision = harness.durable().settings.revision;
    harness.ok(
        owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            max_sessions: Some(2),
            ..Default::default()
        }),
    );
    // The server is full: the owner and Ada.
    assert_eq!(
        harness.login(3, &Login::named("Bob")),
        Err(Refusal::ServerFull)
    );
    assert_eq!(
        harness.login(2, &Login::named("Ada")),
        Err(Refusal::ServerFull),
        "a member's second device is a session like any other"
    );

    // The owner, from a second device (or back before the server gave up
    // the connection that dropped): admitted on the seat that is kept.
    let second = harness
        .login(OWNER_SEED, &Login::named("Owner"))
        .expect("the owner gets in when the server is full");
    // It is one seat: with it taken, the local console is refused too.
    assert_eq!(
        harness.login_local(20, &Login::named("Operator")),
        Err(Refusal::ServerFull)
    );
    assert_eq!(
        harness.login(OWNER_SEED, &Login::named("Owner")),
        Err(Refusal::ServerFull)
    );

    // And the other way round: the local console takes the seat.
    harness.disconnect(second);
    let operator = harness
        .login_local(20, &Login::named("Operator"))
        .expect("the local console gets in when the server is full");
    assert_eq!(
        harness.login(OWNER_SEED, &Login::named("Owner")),
        Err(Refusal::ServerFull)
    );
    harness.disconnect(operator);
    let _ = ada;
    harness.check();
}

/// Finding C-8: at redemption a join code grants the roles its creator
/// can still assign. A role the creator lost the standing to give is
/// dropped; the code still admits.
#[test]
fn a_join_code_grants_only_the_roles_its_creator_can_still_assign() {
    let (mut harness, owner) = Harness::open();
    // "Staff" may manage roles and join codes; "Helper" and "Guest" are
    // below it.
    let staff = harness.create_role(
        owner,
        "Staff",
        Permissions::MANAGE_ROLES.union(Permissions::CREATE_JOIN_CODES),
    );
    let helper = harness.create_role(owner, "Helper", Permissions::EMPTY);
    let guest = harness.create_role(owner, "Guest", Permissions::EMPTY);
    let mia = harness.join(2, "Mia");
    harness.assign(owner, mia, staff);
    set_policy(&mut harness, owner, v2::JoinPolicy::JoinCode);

    let with_roles = |label: &str| v2::CreateJoinCode {
        label: label.to_owned(),
        role_ids: vec![helper.0, guest.0],
        ..Default::default()
    };
    let (_, while_staff) = harness.create_code(mia, with_roles("while staff"));
    let (_, after_demotion) = harness.create_code(mia, with_roles("after demotion"));
    let (_, after_deletion) = harness.create_code(mia, with_roles("after deletion"));

    // As things are, the code grants what it names.
    let first = harness
        .login(3, &Login::named("First").with_code(&while_staff))
        .expect("in");
    assert_eq!(
        harness.durable().members[&first.user].roles,
        [helper, guest]
    );

    // Mia loses "Staff": she can assign nothing any more, and her code
    // grants nothing. It still admits.
    harness.ok(
        owner,
        Body::RevokeRole(v2::RevokeRole {
            user_id: mia.user.0,
            role_id: staff.0,
        }),
    );
    let second = harness
        .login(4, &Login::named("Second").with_code(&after_demotion))
        .expect("the code still admits");
    assert_eq!(harness.durable().members[&second.user].roles, []);
    assert_eq!(
        harness.durable().members[&second.user].invited_by,
        Some(mia.user),
        "who invited is still recorded"
    );

    // Mia is staff again, and one of the two roles is deleted: the other
    // is granted.
    harness.assign(owner, mia, staff);
    harness.ok(owner, Body::DeleteRole(v2::DeleteRole { role_id: guest.0 }));
    let third = harness
        .login(5, &Login::named("Third").with_code(&after_deletion))
        .expect("in");
    assert_eq!(harness.durable().members[&third.user].roles, [helper]);
    harness.check();
}
