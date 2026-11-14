//! The server as a whole (`docs/rust-rewrite/07-server-management.md`): the
//! claim of ownership, the statistics, and the lists an administrator
//! reads in pages: members, join codes, the audit log.

mod common;

use common::{Client, Harness, Login, OWNER_SEED, SECOND, code, config, public_key};
use parties_perm::{Permissions, UserId};
use parties_proto::bytes::Bytes;
use parties_proto::v2::{self, StatusCode, client_frame::Body, event, response::Payload};
use parties_server::audit::{AuditAction, AuditTarget};
use parties_server::world::HostError;

const DAY: u64 = 24 * 60 * 60 * SECOND;

/// A server with members and no owner: the host names an owner key that
/// has not signed in yet.
fn ownerless() -> (Harness, Client, Client) {
    let (mut h, _owner) = Harness::open();
    h.join(2, "Ada");
    h.join(3, "Bob");
    let mut config = config();
    config.owner_key = Some(public_key(99));
    let mut h = h.restart_with(config);
    assert_eq!(h.durable().owner, None);
    let ada = h.join(2, "Ada");
    let bob = h.join(3, "Bob");
    (h, ada, bob)
}

fn claim(token: &[u8]) -> Body {
    Body::ClaimOwnership(v2::ClaimOwnership {
        token: Bytes::copy_from_slice(token),
    })
}

// ----------------------------------------------------------------------
// Ownership
// ----------------------------------------------------------------------

#[test]
fn a_server_without_an_owner_is_claimed_once_with_the_token() {
    let (mut h, ada, bob) = ownerless();
    // No claim is open: there is nothing to guess.
    h.refused(ada, claim(&[0; 32]), StatusCode::NotFound);

    let (token, outcome) = h.world.issue_owner_claim(h.now);
    h.absorb(outcome);
    let token = token.expect("a claim");
    assert_ne!(token, [0; 32]);
    let stored = h.durable().claim.expect("the claim is recorded");
    assert!(
        !stored
            .token_hash
            .windows(8)
            .any(|window| token.windows(8).any(|part| part == window)),
        "the server keeps a hash, not the token"
    );
    assert_eq!(stored.expires_at.0, h.now.0 + DAY);
    h.check();

    // A token that is wrong, or not a token, is like no token.
    let mut wrong = token;
    wrong[0] ^= 1;
    for bad in [&wrong[..], &token[..31], &token[..0]] {
        h.refused(bob, claim(bad), StatusCode::NotFound);
    }
    assert_eq!(h.durable().owner, None);

    let marks = [ada, bob].map(|client| h.mark(client));
    let response = h.request_with_reason(ada, claim(&token), "first run");
    assert_eq!(code(&response), StatusCode::Ok);
    assert_eq!(h.durable().owner, Some(ada.user));
    assert_eq!(h.durable().claim, None, "the token is spent");
    // Everyone learns who the owner is; the owner now holds everything.
    for (client, mark) in [ada, bob].into_iter().zip(marks) {
        let events = &h.mirror(client).events[mark..];
        assert_eq!(
            events[0].body,
            Some(event::Body::ServerUpdated(v2::ServerUpdated {
                settings: None,
                owner_id: ada.user.0,
            }))
        );
        assert_eq!(h.mirror(client).owner, ada.user.0);
    }
    assert_eq!(h.mirror(ada).server_permissions, Permissions::ALL.bits());
    assert_ne!(h.mirror(bob).server_permissions, Permissions::ALL.bits());
    let entry = &h.world.storage().audit_log(1).expect("audit log")[0];
    assert_eq!(entry.action, AuditAction::OwnershipClaimed);
    assert_eq!(entry.target, AuditTarget::Server);
    assert_eq!(entry.actor, Some(ada.user));
    assert_eq!(entry.reason, "first run");

    // A server that has an owner cannot be claimed, with any token, and
    // the host opens no claim for it.
    h.refused(bob, claim(&token), StatusCode::Conflict);
    let (result, _) = h.world.issue_owner_claim(h.now);
    assert_eq!(result, Err(HostError::FailedPrecondition));
    h.check();
}

#[test]
fn a_claim_expires_after_a_day_and_a_new_one_replaces_the_old() {
    let (mut h, ada, _bob) = ownerless();
    let (first, outcome) = h.world.issue_owner_claim(h.now);
    h.absorb(outcome);
    let first = first.expect("a claim");
    h.advance(DAY - 1);
    // Asking again replaces the claim that was open.
    let (second, outcome) = h.world.issue_owner_claim(h.now);
    h.absorb(outcome);
    let second = second.expect("a claim");
    h.refused(ada, claim(&first), StatusCode::NotFound);

    // The claim survives a restart, and not its day.
    let mut h = h.restart();
    let ada = h.join(2, "Ada");
    h.advance(DAY);
    h.refused(ada, claim(&second), StatusCode::NotFound);
    assert_eq!(h.durable().owner, None);
    let (third, outcome) = h.world.issue_owner_claim(h.now);
    h.absorb(outcome);
    h.ok(ada, claim(&third.expect("a claim")));
    assert_eq!(h.durable().owner, Some(ada.user));
    h.check();
}

#[test]
fn the_configured_owner_key_ends_a_claim() {
    let (mut h, ada, _bob) = ownerless();
    let (token, outcome) = h.world.issue_owner_claim(h.now);
    h.absorb(outcome);
    let token = token.expect("a claim");
    // The key the host named signs in: that member is the owner, and
    // everyone who is connected is told.
    let mark = h.mark(ada);
    let named = h
        .login(99, &Login::named("Named"))
        .expect("the owner's key is admitted");
    assert_eq!(h.durable().owner, Some(named.user));
    assert_eq!(h.durable().claim, None);
    assert!(h.mirror(ada).events[mark..].iter().any(|event| {
        event.body
            == Some(event::Body::ServerUpdated(v2::ServerUpdated {
                settings: None,
                owner_id: named.user.0,
            }))
    }));
    assert_eq!(h.mirror(named).owner, named.user.0);
    h.refused(ada, claim(&token), StatusCode::Conflict);
    let entry = &h.world.storage().audit_log(2).expect("audit log")[0];
    assert_eq!(
        (entry.action, entry.actor),
        (AuditAction::OwnershipClaimed, None),
        "the host's configuration did it"
    );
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
