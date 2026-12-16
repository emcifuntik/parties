//! Moderation (`docs/rust-rewrite/03-protocol-v2.md` section 5.4,
//! `docs/rust-rewrite/05-permissions-and-roles.md` sections 5 and 8): kick,
//! ban, timeout, nicknames, pictures, and the voice moderation of a member,
//! as requests of a member who holds the permission and ranks above the
//! target, each with its audit entry.

mod common;

use common::{Client, Harness, Login, SECOND, code, picture_bytes, public_key, rule, sha512};
use parties_perm::{ChannelId, Permissions, RoleId, UserId};
use parties_proto::bytes::Bytes;
use parties_proto::codes::CloseCode;
use parties_proto::v2::{self, HierarchyRule, StatusCode, client_frame::Body, response::Payload};
use parties_server::audit::{AuditAction, AuditEntry, AuditTarget};
use parties_server::ids::BanId;
use parties_server::model::{IpRange, JoinCodeStatus};
use parties_server::world::{BanRequest, HostError};
use parties_transport::Refusal;

/// Everything a moderator can be allowed to do to a member.
const ENFORCE: Permissions = Permissions::KICK_MEMBERS
    .union(Permissions::BAN_MEMBERS)
    .union(Permissions::TIMEOUT_MEMBERS)
    .union(Permissions::MANAGE_NICKNAMES)
    .union(Permissions::MUTE_MEMBERS)
    .union(Permissions::DEAFEN_MEMBERS)
    .union(Permissions::MOVE_MEMBERS)
    .union(Permissions::DISCONNECT_MEMBERS);

struct Staffed {
    h: Harness,
    owner: Client,
    /// Holds the role "Enforcer".
    mia: Client,
    /// Holds it too: Mia's equal.
    max: Client,
    /// Holds no role.
    ada: Client,
    enforcer: RoleId,
    general: ChannelId,
    voice: ChannelId,
}

fn staffed() -> Staffed {
    let (mut h, owner) = Harness::open();
    let enforcer = h.create_role(owner, "Enforcer", ENFORCE);
    let mia = h.join(2, "Mia");
    let max = h.join(3, "Max");
    let ada = h.join(4, "Ada");
    h.assign(owner, mia, enforcer);
    h.assign(owner, max, enforcer);
    let general = h.channel("general");
    let voice = h.channel("General");
    h.check();
    Staffed {
        h,
        owner,
        mia,
        max,
        ada,
        enforcer,
        general,
        voice,
    }
}

fn newest(h: &Harness) -> AuditEntry {
    h.world.storage().audit_log(1).expect("audit log").remove(0)
}

fn audit_len(h: &Harness) -> u64 {
    h.world.storage().audit_len().expect("audit log")
}

fn kick(user: UserId) -> Body {
    Body::KickMember(v2::KickMember { user_id: user.0 })
}

fn nickname(user: u64, name: &str) -> Body {
    Body::SetNickname(v2::SetNickname {
        user_id: user,
        nickname: name.to_owned(),
    })
}

fn timeout(user: UserId, seconds: u32) -> Body {
    Body::TimeoutMember(v2::TimeoutMember {
        user_id: user.0,
        duration_seconds: seconds,
    })
}

fn move_to(user: UserId, channel: ChannelId, session: u64) -> Body {
    Body::MoveMember(v2::MoveMember {
        user_id: user.0,
        channel_id: channel.0,
        session_id: session,
    })
}

fn disconnect(user: UserId, session: u64) -> Body {
    Body::DisconnectMember(v2::DisconnectMember {
        user_id: user.0,
        session_id: session,
    })
}

/// Every request that acts on another member, aimed at `user`.
fn every_action(s: &Staffed, user: UserId) -> Vec<Body> {
    vec![
        kick(user),
        Body::BanMember(v2::BanMember {
            user_id: user.0,
            ..Default::default()
        }),
        timeout(user, 60),
        nickname(user.0, "Renamed"),
        Body::RemovePicture(v2::RemovePicture { user_id: user.0 }),
        Body::ServerMute(v2::ServerMute {
            user_id: user.0,
            muted: true,
        }),
        Body::ServerDeafen(v2::ServerDeafen {
            user_id: user.0,
            deafened: true,
        }),
        move_to(user, s.voice, 0),
        disconnect(user, 0),
    ]
}

// ----------------------------------------------------------------------
// Rank
// ----------------------------------------------------------------------

#[test]
fn a_moderator_acts_only_on_members_who_rank_below_them() {
    let mut s = staffed();
    let before = s.h.durable().clone();
    // An equal, and oneself: rule H7. Naming oneself in `SetNickname` is
    // the request for one's own nickname, which is not moderation.
    for target in [s.max.user, s.mia.user] {
        for body in every_action(&s, target) {
            if target == s.mia.user && matches!(body, Body::SetNickname(_)) {
                continue;
            }
            let status = s.h.refused(s.mia, body, StatusCode::PermissionDenied);
            assert_eq!(rule(&status), HierarchyRule::H7, "{}", status.message);
            assert_eq!(status.missing_permissions, 0);
        }
    }
    // Someone who ranks higher: rule H5. `Administrator` does not change
    // who outranks whom (H9).
    let high = s.h.create_role(s.owner, "High", Permissions::EMPTY);
    let admin = s.h.role("Admin");
    s.h.assign(s.owner, s.ada, admin);
    s.h.assign(s.owner, s.mia, high);
    let before_ranks = s.h.durable().clone();
    for body in every_action(&s, s.ada.user) {
        let status = s.h.refused(s.mia, body, StatusCode::PermissionDenied);
        assert_eq!(rule(&status), HierarchyRule::H5, "{}", status.message);
    }
    assert_eq!(s.h.durable(), &before_ranks);
    let revoke = |user: UserId, role: RoleId| {
        Body::RevokeRole(v2::RevokeRole {
            user_id: user.0,
            role_id: role.0,
        })
    };
    s.h.ok(s.owner, revoke(s.ada.user, admin));
    s.h.ok(s.owner, revoke(s.mia.user, high));
    s.h.ok(
        s.owner,
        Body::DeleteRole(v2::DeleteRole { role_id: high.0 }),
    );
    // The owner: rule H1. Nobody: not found.
    for body in every_action(&s, s.owner.user) {
        let status = s.h.refused(s.mia, body, StatusCode::PermissionDenied);
        assert_eq!(rule(&status), HierarchyRule::H1, "{}", status.message);
    }
    for body in every_action(&s, UserId(4242)) {
        s.h.refused(s.mia, body, StatusCode::NotFound);
    }
    // Without the permission the rank is not even looked at.
    for body in every_action(&s, s.mia.user) {
        let status = s.h.refused(s.ada, body, StatusCode::PermissionDenied);
        assert_ne!(status.missing_permissions, 0);
        assert_eq!(rule(&status), HierarchyRule::Unspecified);
    }
    // The ranks were arranged and put back; nobody was touched.
    let after = s.h.durable();
    assert_eq!(
        (&after.members, &after.bans, &after.channels),
        (&before.members, &before.bans, &before.channels),
        "nothing happened to anyone"
    );
    assert!(s.h.closed.is_empty());

    // The owner outranks everyone, and the host is bound by rule H1 too.
    s.h.ok(s.owner, timeout(s.mia.user, 60));
    let (result, _) = s.h.world.kick(s.owner.user, "", s.h.now);
    assert_eq!(result, Err(HostError::OwnerIsTarget));
    s.h.check();
}

// ----------------------------------------------------------------------
// Kick and ban
// ----------------------------------------------------------------------

#[test]
fn a_kicked_member_is_removed_and_may_come_back_as_someone_new() {
    let mut s = staffed();
    // Ada has left traces: a role, an overwrite of her own, a message, an
    // upload, a seat in voice.
    let fan = s.h.create_role(s.owner, "Fan", Permissions::EMPTY);
    s.h.assign(s.owner, s.ada, fan);
    let base_revision = s.h.revision(s.general);
    s.h.ok(
        s.owner,
        Body::SetOverwrite(v2::SetOverwrite {
            channel_id: s.general.0,
            base_revision,
            overwrite: Some(v2::Overwrite {
                allow: Permissions::EMBED_LINKS.bits(),
                deny: 0,
                target: Some(v2::overwrite::Target::UserId(s.ada.user.0)),
            }),
        }),
    );
    let message = s.h.send(s.ada, s.general, "I was here");
    s.h.ok(
        s.ada,
        Body::BeginUpload(v2::BeginUpload {
            channel_id: s.general.0,
            name: "unsent".to_owned(),
            size: 10,
            sha512: Bytes::from(vec![1; 64]),
            ..Default::default()
        }),
    );
    let upload = *s.h.durable().uploads.keys().next().expect("the upload");
    s.h.join_voice(s.ada, s.voice);
    s.h.publish(s.ada, v2::TrackKind::Voice, None);

    let mark = s.h.mark(s.owner);
    let response = s.h.request_with_reason(s.mia, kick(s.ada.user), "rude");
    assert_eq!(code(&response), StatusCode::Ok);

    // Her session is told and closed; the others see her go.
    assert_eq!(s.h.closed, [(s.ada.session, CloseCode::Kicked)]);
    assert_eq!(
        s.h.removals,
        [(
            s.ada.session,
            v2::Removed {
                kind: v2::RemovalKind::Kicked as i32,
                reason: "rude".to_owned(),
                ban_expires_at_ms: 0,
            }
        )]
    );
    let seen = s.h.mirror(s.owner).kinds_since(mark);
    assert_eq!(
        seen,
        [
            "TrackUnpublished",
            "VoiceStateUpdated",
            "ChannelUpdated",
            "MemberLeft"
        ],
        "the voice state and the overwrite go before the member does"
    );
    assert!(!s.h.mirror(s.owner).members.contains_key(&s.ada.user.0));
    assert!(s.h.world.routing().is_empty());

    // Nothing of the account is left but what she wrote.
    assert!(!s.h.durable().members.contains_key(&s.ada.user));
    assert_eq!(s.h.world.user_of_key(&public_key(4)), None);
    assert!(s.h.durable().channels[&s.general].overwrites.is_empty());
    assert!(s.h.durable().uploads.is_empty());
    assert_eq!(s.h.removed_attachments, [upload]);
    let read = s.h.history(s.owner, s.general).pop().expect("her message");
    assert_eq!(
        (read.id, read.text.as_str(), read.author_id),
        (message.id, "I was here", 0),
        "a message of someone who is no longer a member has no author"
    );

    let entry = newest(&s.h);
    assert_eq!(entry.action, AuditAction::MemberKicked);
    assert_eq!(entry.target, AuditTarget::Member(s.ada.user));
    assert_eq!(entry.target_name, "Ada", "the name she had");
    assert_eq!(entry.actor, Some(s.mia.user));
    assert_eq!(entry.reason, "rude");

    // She may join again as any new identity may: a new member.
    s.h.refused(s.mia, kick(s.ada.user), StatusCode::NotFound);
    let again = s.h.join(4, "Ada");
    assert_ne!(again.user, s.ada.user);
    assert!(s.h.durable().members[&again.user].roles.is_empty());
    s.h.check();
    s.h.check_chat();
}

#[test]
fn a_ban_by_request_answers_with_the_ban() {
    let mut s = staffed();
    let ban = Body::BanMember(v2::BanMember {
        user_id: s.ada.user.0,
        with_address: true,
        duration_seconds: 3600,
        ..Default::default()
    });
    let response = s.h.request_with_reason(s.mia, ban, "spam");
    assert_eq!(code(&response), StatusCode::Ok);
    let Some(Payload::BanMember(v2::BanResult { ban: Some(ban) })) = response.payload else {
        panic!("BanMember answers with the ban");
    };
    assert_eq!(
        ban,
        v2::Ban {
            id: ban.id,
            user_id: s.ada.user.0,
            display_name: "Ada".to_owned(),
            address_range: None,
            with_address: true,
            actor_id: s.mia.user.0,
            reason: "spam".to_owned(),
            expires_at_ms: s.h.now.0 + 3600 * SECOND,
        }
    );
    assert_eq!(s.h.closed, [(s.ada.session, CloseCode::Banned)]);
    assert_eq!(s.h.removals.len(), 1);
    assert_eq!(s.h.removals[0].1.ban_expires_at_ms, ban.expires_at_ms);
    assert!(!s.h.durable().members.contains_key(&s.ada.user));
    let entry = newest(&s.h);
    assert_eq!(
        (entry.action, entry.actor, entry.reason.as_str()),
        (AuditAction::MemberBanned, Some(s.mia.user), "spam")
    );

    // A range of addresses alone removes nobody.
    let range = |address: &[u8], prefix_len: u32| {
        Body::BanMember(v2::BanMember {
            address_range: Some(v2::AddressRange {
                address: Bytes::copy_from_slice(address),
                prefix_len,
            }),
            ..Default::default()
        })
    };
    // Max connects from 198.51.100.3. A range is the owner's to ban
    // (finding C-16): a moderator bans members, with their address.
    let status = s.h.refused(
        s.mia,
        range(&[198, 51, 100, 3], 32),
        StatusCode::PermissionDenied,
    );
    assert!(
        status.message.contains("address_range"),
        "{}",
        status.message
    );
    let response = s.h.request(s.owner, range(&[198, 51, 100, 3], 32));
    assert_eq!(code(&response), StatusCode::Ok);
    assert_eq!(s.h.closed.last(), Some(&(s.max.session, CloseCode::Banned)));
    assert!(s.h.durable().members.contains_key(&s.max.user));
    assert_eq!(s.h.removals.len(), 1, "nobody else was removed");
    assert_eq!(
        newest(&s.h).target_name,
        "198.51.100.3/32",
        "a ban that names no member is known by its range"
    );

    // What names nothing, or no range, is refused, whoever asks.
    for by in [s.mia, s.owner] {
        for bad in [
            Body::BanMember(v2::BanMember::default()),
            Body::BanMember(v2::BanMember {
                with_address: true,
                ..Default::default()
            }),
        ] {
            s.h.refused(by, bad, StatusCode::Invalid);
        }
    }
    for bad in [range(&[1, 2, 3], 24), range(&[1, 2, 3, 4], 33)] {
        s.h.refused(s.owner, bad, StatusCode::Invalid);
    }

    // The list of bans, newest first, for whoever may ban.
    let list = |h: &mut Harness, client: Client, request: v2::ListBans| match h
        .page(client, Body::ListBans(request))
    {
        Payload::ListBans(page) => (
            page.bans.iter().map(|ban| ban.id).collect::<Vec<_>>(),
            page.reached_end,
        ),
        other => panic!("not a page of bans: {other:?}"),
    };
    let ids: Vec<u64> = s.h.durable().bans.keys().rev().map(|ban| ban.0).collect();
    assert_eq!(ids.len(), 2);
    assert_eq!(
        list(&mut s.h, s.mia, v2::ListBans::default()),
        (ids.clone(), true)
    );
    assert_eq!(
        list(
            &mut s.h,
            s.mia,
            v2::ListBans {
                limit: 1,
                before_id: 0
            }
        ),
        (vec![ids[0]], false)
    );
    assert_eq!(
        list(
            &mut s.h,
            s.mia,
            v2::ListBans {
                limit: 1,
                before_id: ids[0]
            }
        ),
        (vec![ids[1]], true)
    );
    let fresh = s.h.join(5, "Fresh");
    s.h.bulk_refused(
        fresh,
        Body::ListBans(v2::ListBans::default()),
        StatusCode::PermissionDenied,
    );

    // Lifting a ban.
    let unban = |ban: u64| Body::UnbanMember(v2::UnbanMember { ban_id: ban });
    let response = s.h.request_with_reason(s.mia, unban(ban.id), "appeal");
    assert_eq!(code(&response), StatusCode::Ok);
    let entry = newest(&s.h);
    assert_eq!(
        (entry.action, entry.target, entry.reason.as_str()),
        (
            AuditAction::MemberUnbanned,
            AuditTarget::Ban(BanId(ban.id)),
            "appeal"
        )
    );
    s.h.refused(s.mia, unban(ban.id), StatusCode::NotFound);
    s.h.login(4, &Login::named("Ada").at_address("192.0.2.77:1"))
        .expect("the ban is lifted, and with it the ban of her address");
    s.h.check();
}

// ----------------------------------------------------------------------
// Timeout
// ----------------------------------------------------------------------

#[test]
fn a_timeout_lasts_at_most_twenty_eight_days_and_can_be_lifted() {
    let mut s = staffed();
    s.h.join_voice(s.ada, s.voice);
    let response =
        s.h.request_with_reason(s.mia, timeout(s.ada.user, 60), "cool off");
    assert_eq!(code(&response), StatusCode::Ok);
    let until = s.h.now.0 + 60 * SECOND;
    assert_eq!(
        s.h.mirror(s.owner).members[&s.ada.user.0].timeout_until_ms,
        until
    );
    assert_eq!(s.h.world.session_voice_channel(s.ada.session), None);
    s.h.refused(
        s.ada,
        Body::SendMessage(v2::SendMessage {
            channel_id: s.general.0,
            text: "let me speak".to_owned(),
            ..Default::default()
        }),
        StatusCode::PermissionDenied,
    );
    // She can still read.
    assert!(!s.h.history(s.ada, s.general).is_empty());
    let entry = newest(&s.h);
    assert_eq!(
        (entry.action, entry.actor, entry.reason.as_str()),
        (AuditAction::MemberTimedOut, Some(s.mia.user), "cool off")
    );

    // 0 lifts it, and the audit log says who did.
    s.h.ok(s.mia, timeout(s.ada.user, 0));
    assert_eq!(
        s.h.mirror(s.owner).members[&s.ada.user.0].timeout_until_ms,
        0
    );
    let entry = newest(&s.h);
    assert_eq!(
        (entry.action, entry.actor),
        (AuditAction::MemberTimeoutEnded, Some(s.mia.user))
    );
    s.h.send(s.ada, s.general, "thank you");
    // Lifting what is not there changes nothing.
    let entries = audit_len(&s.h);
    s.h.ok(s.mia, timeout(s.ada.user, 0));
    assert_eq!(audit_len(&s.h), entries);

    let longest = 28 * 24 * 60 * 60;
    s.h.refused(s.mia, timeout(s.ada.user, longest + 1), StatusCode::Invalid);
    s.h.ok(s.mia, timeout(s.ada.user, longest));
    // It ends by itself, and then the server is the actor.
    s.h.advance(u64::from(longest) * SECOND);
    assert_eq!(s.h.durable().members[&s.ada.user].timeout_until, None);
    let entry = newest(&s.h);
    assert_eq!(
        (entry.action, entry.actor),
        (AuditAction::MemberTimeoutEnded, None)
    );
    s.h.check();
}

// ----------------------------------------------------------------------
// Nicknames and pictures
// ----------------------------------------------------------------------

#[test]
fn a_nickname_is_ones_own_to_set_and_a_moderators_to_change() {
    let mut s = staffed();
    let shown = |s: &Staffed, user: UserId| s.h.mirror(s.owner).members[&user.0].nickname.clone();

    // One's own: `ChangeNickname`, no rank, and no entry in the audit log.
    let entries = audit_len(&s.h);
    let mark = s.h.mark(s.owner);
    s.h.ok(s.ada, nickname(0, "  Addie  "));
    assert_eq!(shown(&s, s.ada.user), "Addie", "stored in its normal form");
    assert_eq!(s.h.mirror(s.owner).kinds_since(mark), ["MemberUpdated"]);
    // Naming oneself is the same request.
    s.h.ok(s.ada, nickname(s.ada.user.0, "Ad"));
    assert_eq!(shown(&s, s.ada.user), "Ad");
    assert_eq!(audit_len(&s.h), entries);
    // The same nickname again tells nobody.
    let mark = s.h.mark(s.owner);
    s.h.ok(s.ada, nickname(0, "Ad"));
    assert!(s.h.mirror(s.owner).kinds_since(mark).is_empty());

    // Someone else's: `ManageNicknames` and rank.
    let status = s.h.refused(
        s.ada,
        nickname(s.max.user.0, "Maximus"),
        StatusCode::PermissionDenied,
    );
    assert_eq!(
        status.missing_permissions,
        Permissions::MANAGE_NICKNAMES.bits()
    );
    let response =
        s.h.request_with_reason(s.mia, nickname(s.ada.user.0, "Ada L."), "by request");
    assert_eq!(code(&response), StatusCode::Ok);
    assert_eq!(shown(&s, s.ada.user), "Ada L.");
    let entry = newest(&s.h);
    assert_eq!(entry.action, AuditAction::NicknameChanged);
    assert_eq!(entry.target, AuditTarget::Member(s.ada.user));
    assert_eq!(
        entry
            .changes
            .iter()
            .map(|change| (
                change.field.as_str(),
                change.before.as_str(),
                change.after.as_str()
            ))
            .collect::<Vec<_>>(),
        [("nickname", "Ad", "Ada L.")]
    );

    // Empty restores the display name; a nickname is under the rule of a
    // display name.
    s.h.ok(s.mia, nickname(s.ada.user.0, "   "));
    assert_eq!(shown(&s, s.ada.user), "");
    for bad in ["x".repeat(33), "evil\u{202e}".to_owned()] {
        let status = s.h.refused(s.ada, nickname(0, &bad), StatusCode::Invalid);
        assert!(status.message.starts_with("nickname:"));
    }

    // Without `ChangeNickname` a member keeps the name they have.
    let everyone = s.h.everyone();
    let base_revision = s.h.durable().roles[&everyone].revision;
    let without = s.h.durable().roles[&everyone].role.permissions - Permissions::CHANGE_NICKNAME;
    s.h.ok(
        s.owner,
        Body::UpdateRole(v2::UpdateRole {
            role_id: everyone.0,
            base_revision,
            permissions: Some(without.bits()),
            ..Default::default()
        }),
    );
    let status =
        s.h.refused(s.ada, nickname(0, "Again"), StatusCode::PermissionDenied);
    assert_eq!(
        status.missing_permissions,
        Permissions::CHANGE_NICKNAME.bits()
    );
    let _ = s.enforcer;
    s.h.check();
}

#[test]
fn a_moderator_can_remove_a_members_picture() {
    let mut s = staffed();
    let data = picture_bytes(1);
    let announce = |h: &mut Harness, client: Client| {
        h.ok(
            client,
            Body::UpdateProfile(v2::UpdateProfile {
                display_name: None,
                picture_sha512: Some(Bytes::from(sha512(&data))),
            }),
        );
    };
    announce(&mut s.h, s.ada);
    s.h.store_picture(s.ada, &data);
    announce(&mut s.h, s.max);
    assert_eq!(s.h.durable().pictures.len(), 1, "two members, one picture");

    let remove = |user: UserId| Body::RemovePicture(v2::RemovePicture { user_id: user.0 });
    let mark = s.h.mark(s.owner);
    let response =
        s.h.request_with_reason(s.mia, remove(s.ada.user), "not for here");
    assert_eq!(code(&response), StatusCode::Ok);
    assert_eq!(s.h.mirror(s.owner).kinds_since(mark), ["MemberUpdated"]);
    assert!(
        s.h.mirror(s.owner).members[&s.ada.user.0]
            .picture_sha512
            .is_empty()
    );
    assert_eq!(s.h.durable().pictures.len(), 1, "Max still uses it");
    let entry = newest(&s.h);
    assert_eq!(
        (entry.action, entry.target, entry.reason.as_str()),
        (
            AuditAction::PictureRemoved,
            AuditTarget::Member(s.ada.user),
            "not for here"
        )
    );
    // Nothing to remove: nothing happens and nothing is logged.
    let entries = audit_len(&s.h);
    s.h.ok(s.mia, remove(s.ada.user));
    assert_eq!(audit_len(&s.h), entries);
    // The member chooses a picture again when they like.
    announce(&mut s.h, s.ada);
    assert!(
        !s.h.mirror(s.owner).members[&s.ada.user.0]
            .picture_sha512
            .is_empty()
    );
    s.h.check();
}

// ----------------------------------------------------------------------
// Voice
// ----------------------------------------------------------------------

#[test]
fn muting_needs_the_permission_in_the_channel_the_member_is_in() {
    let (mut h, owner) = Harness::open();
    let usher = h.create_role(owner, "Usher", Permissions::EMPTY);
    let uma = h.join(2, "Uma");
    let ada = h.join(3, "Ada");
    h.assign(owner, uma, usher);
    let hall = h.channel("General");
    let lobby = h.create_channel(owner, v2::ChannelKind::Voice, "lobby", None);
    // Ushers may mute and deafen in the hall, and nowhere else.
    h.overwrite_role(
        owner,
        hall,
        usher,
        Permissions::MUTE_MEMBERS | Permissions::DEAFEN_MEMBERS,
        Permissions::EMPTY,
    );
    let mute = |on: bool| {
        Body::ServerMute(v2::ServerMute {
            user_id: ada.user.0,
            muted: on,
        })
    };
    let deafen = |on: bool| {
        Body::ServerDeafen(v2::ServerDeafen {
            user_id: ada.user.0,
            deafened: on,
        })
    };

    // Ada is in no voice channel: the permission would have to be held
    // server-wide.
    let status = h.refused(uma, mute(true), StatusCode::PermissionDenied);
    assert_eq!(status.missing_permissions, Permissions::MUTE_MEMBERS.bits());

    h.join_voice(ada, hall);
    h.join_voice(uma, hall);
    let track = h.publish(ada, v2::TrackKind::Voice, None);
    assert_eq!(
        h.world.routing().track(track).expect("routed").recipients[..],
        [uma.session]
    );
    let response = h.request_with_reason(uma, mute(true), "too loud");
    assert_eq!(code(&response), StatusCode::Ok);
    assert!(h.mirror(owner).members[&ada.user.0].server_muted);
    assert!(
        !h.world
            .routing()
            .track(track)
            .expect("still published")
            .may_send,
        "a muted member's audio is not forwarded"
    );
    let entry = newest(&h);
    assert_eq!(
        (entry.action, entry.actor, entry.reason.as_str()),
        (AuditAction::MemberServerMuted, Some(uma.user), "too loud")
    );
    h.ok(uma, deafen(true));
    assert!(h.mirror(owner).members[&ada.user.0].server_deafened);
    assert_eq!(newest(&h).action, AuditAction::MemberServerDeafened);
    // Setting what is set changes nothing.
    let entries = audit_len(&h);
    h.ok(uma, mute(true));
    assert_eq!(audit_len(&h), entries);

    // The mute is on the member: it follows her to the lobby, where the
    // usher has no say.
    h.join_voice(ada, lobby);
    assert!(h.durable().members[&ada.user].server_muted);
    h.refused(uma, mute(false), StatusCode::PermissionDenied);
    h.refused(uma, deafen(false), StatusCode::PermissionDenied);
    h.join_voice(ada, hall);
    h.ok(uma, mute(false));
    h.ok(uma, deafen(false));
    assert!(!h.mirror(owner).members[&ada.user.0].server_muted);
    h.check();
}

#[test]
fn a_member_is_moved_to_a_voice_channel_they_may_be_in() {
    let mut s = staffed();
    let lobby =
        s.h.create_channel(s.owner, v2::ChannelKind::Voice, "lobby", None);
    let staff_room =
        s.h.create_channel(s.owner, v2::ChannelKind::Voice, "staff room", None);
    let vault =
        s.h.create_channel(s.owner, v2::ChannelKind::Voice, "vault", None);
    let everyone = s.h.everyone();
    // The staff room: enforcers only. The vault: nobody but the owner.
    s.h.overwrite_role(
        s.owner,
        staff_room,
        s.enforcer,
        Permissions::VIEW_CHANNEL,
        Permissions::EMPTY,
    );
    for hidden in [staff_room, vault] {
        s.h.overwrite_role(
            s.owner,
            hidden,
            everyone,
            Permissions::EMPTY,
            Permissions::VIEW_CHANNEL,
        );
    }

    // Nobody to move yet.
    s.h.refused(
        s.mia,
        move_to(s.ada.user, lobby, 0),
        StatusCode::FailedPrecondition,
    );
    s.h.join_voice(s.ada, s.voice);
    let camera = s.h.publish(s.ada, v2::TrackKind::Camera, None);

    // Where: a voice channel the moderator can see and connect to, and
    // where the member may be.
    s.h.refused(
        s.mia,
        move_to(s.ada.user, s.general, 0),
        StatusCode::Invalid,
    );
    s.h.refused(s.mia, move_to(s.ada.user, vault, 0), StatusCode::NotFound);
    s.h.refused(
        s.mia,
        move_to(s.ada.user, ChannelId(4242), 0),
        StatusCode::NotFound,
    );
    s.h.refused(
        s.mia,
        move_to(s.ada.user, staff_room, 0),
        StatusCode::FailedPrecondition,
    );
    s.h.overwrite_role(
        s.owner,
        lobby,
        s.enforcer,
        Permissions::EMPTY,
        Permissions::CONNECT,
    );
    let status = s.h.refused(
        s.mia,
        move_to(s.ada.user, lobby, 0),
        StatusCode::PermissionDenied,
    );
    assert_eq!(status.missing_permissions, Permissions::CONNECT.bits());
    let base_revision = s.h.revision(lobby);
    s.h.ok(
        s.owner,
        Body::DeleteOverwrite(v2::DeleteOverwrite {
            channel_id: lobby.0,
            base_revision,
            target: Some(v2::delete_overwrite::Target::RoleId(s.enforcer.0)),
        }),
    );
    assert_eq!(
        s.h.world.session_voice_channel(s.ada.session),
        Some(s.voice),
        "nothing moved so far"
    );

    let mark = s.h.mark(s.owner);
    let response =
        s.h.request_with_reason(s.mia, move_to(s.ada.user, lobby, 0), "wrong room");
    assert_eq!(code(&response), StatusCode::Ok);
    assert_eq!(s.h.world.session_voice_channel(s.ada.session), Some(lobby));
    assert_eq!(
        s.h.mirror(s.owner).kinds_since(mark),
        ["TrackUnpublished", "VoiceStateUpdated"],
        "her tracks end, and everyone sees one change of her voice state"
    );
    assert!(s.h.world.routing().track(camera).is_none());
    assert_eq!(
        s.h.mirror(s.owner).voice[&s.ada.session.0].channel_id,
        lobby.0
    );
    let entry = newest(&s.h);
    assert_eq!(
        (entry.action, entry.actor, entry.reason.as_str()),
        (AuditAction::MemberMoved, Some(s.mia.user), "wrong room")
    );
    // Moving her to where she is changes nothing.
    let entries = audit_len(&s.h);
    s.h.ok(s.mia, move_to(s.ada.user, lobby, 0));
    assert_eq!(audit_len(&s.h), entries);

    // One session of several, by its id.
    let second = s.h.join(4, "Ada");
    s.h.join_voice(second, s.voice);
    s.h.ok(s.mia, move_to(s.ada.user, s.voice, s.ada.session.0));
    assert_eq!(
        [s.ada, second].map(|client| s.h.world.session_voice_channel(client.session)),
        [Some(s.voice), Some(s.voice)]
    );
    s.h.refused(
        s.mia,
        move_to(s.ada.user, lobby, s.mia.session.0),
        StatusCode::NotFound,
    );
    // All of them at once.
    s.h.ok(s.mia, move_to(s.ada.user, lobby, 0));
    assert_eq!(
        [s.ada, second].map(|client| s.h.world.session_voice_channel(client.session)),
        [Some(lobby), Some(lobby)]
    );
    s.h.check();
}

#[test]
fn a_member_is_taken_out_of_voice() {
    let mut s = staffed();
    s.h.refused(
        s.mia,
        disconnect(s.ada.user, 0),
        StatusCode::FailedPrecondition,
    );
    s.h.join_voice(s.ada, s.voice);
    s.h.publish(s.ada, v2::TrackKind::Voice, None);
    let mark = s.h.mark(s.owner);
    let response =
        s.h.request_with_reason(s.mia, disconnect(s.ada.user, 0), "enough");
    assert_eq!(code(&response), StatusCode::Ok);
    assert_eq!(s.h.world.session_voice_channel(s.ada.session), None);
    assert_eq!(
        s.h.mirror(s.owner).kinds_since(mark),
        ["TrackUnpublished", "VoiceStateUpdated"]
    );
    assert!(s.h.closed.is_empty(), "out of voice, not off the server");
    let entry = newest(&s.h);
    assert_eq!(
        (entry.action, entry.actor, entry.reason.as_str()),
        (AuditAction::MemberDisconnected, Some(s.mia.user), "enough")
    );
    // She may come back.
    s.h.join_voice(s.ada, s.voice);
    s.h.refused(
        s.mia,
        disconnect(s.ada.user, s.max.session.0),
        StatusCode::NotFound,
    );
    s.h.check();
}

// ----------------------------------------------------------------------
// The host
// ----------------------------------------------------------------------

#[test]
fn the_host_does_the_same_things_without_being_a_member() {
    let mut s = staffed();
    let (result, _) = s.h.world.kick(s.ada.user, "bad\nreason", s.h.now);
    assert_eq!(
        result,
        Err(HostError::Invalid),
        "the host's reasons are under the same rule"
    );
    let (result, outcome) = s.h.world.kick(s.ada.user, "from the console", s.h.now);
    result.expect("kicked");
    s.h.absorb(outcome);
    assert_eq!(s.h.closed, [(s.ada.session, CloseCode::Kicked)]);
    let entry = newest(&s.h);
    assert_eq!(
        (entry.action, entry.actor, entry.reason.as_str()),
        (AuditAction::MemberKicked, None, "from the console")
    );
    let (result, _) = s.h.world.kick(s.ada.user, "", s.h.now);
    assert_eq!(result, Err(HostError::NotFound));
    // Rank does not bind the host: an enforcer is deafened like anyone.
    let (result, outcome) = s.h.world.set_server_deafen(s.mia.user, true, "", s.h.now);
    result.expect("deafened");
    s.h.absorb(outcome);
    assert!(s.h.mirror(s.owner).members[&s.mia.user.0].server_deafened);
    s.h.check();
}

// ----------------------------------------------------------------------
// What the review of conflicting decisions settled
// (docs/rust-rewrite/14-conflicts-review.md)
// ----------------------------------------------------------------------

fn ban_range(address: &[u8], prefix_len: u32) -> Body {
    Body::BanMember(v2::BanMember {
        address_range: Some(v2::AddressRange {
            address: Bytes::copy_from_slice(address),
            prefix_len,
        }),
        ..Default::default()
    })
}

/// Finding C-16, the destructive case: a moderator bans `0.0.0.0/0` and
/// `::/0` and is refused, because a range is the owner's to ban; and the
/// owner is refused too, because no range is wider than a /16 of IPv4 or
/// a /32 of IPv6. The host's own call is held to the least prefix as
/// well. Nothing is banned by any of it.
#[test]
fn nobody_bans_every_address_and_only_the_owner_bans_a_range() {
    let mut s = staffed();
    let everything_v4 = || ban_range(&[0, 0, 0, 0], 0);
    let everything_v6 = || ban_range(&[0; 16], 0);

    for all in [everything_v4(), everything_v6()] {
        let status = s.h.refused(s.mia, all, StatusCode::PermissionDenied);
        assert!(
            status.message.contains("only the owner"),
            "{}",
            status.message
        );
    }
    // Also a range the owner could ban, and a range beside a member.
    s.h.refused(
        s.mia,
        ban_range(&[203, 0, 113, 0], 24),
        StatusCode::PermissionDenied,
    );
    s.h.refused(
        s.mia,
        Body::BanMember(v2::BanMember {
            user_id: s.ada.user.0,
            address_range: Some(v2::AddressRange {
                address: Bytes::copy_from_slice(&[203, 0, 113, 0]),
                prefix_len: 24,
            }),
            ..Default::default()
        }),
        StatusCode::PermissionDenied,
    );

    for too_wide in [
        everything_v4(),
        everything_v6(),
        ban_range(&[10, 0, 0, 0], 8),
        ban_range(&[10, 0, 0, 0], 15),
        ban_range(
            &[0x20, 0x01, 0x0d, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            31,
        ),
    ] {
        let status = s.h.refused(s.owner, too_wide, StatusCode::Invalid);
        assert!(status.message.contains("/16"), "{}", status.message);
    }
    for wide in [
        IpRange::new("0.0.0.0".parse().expect("an address"), 0).expect("a range"),
        IpRange::new("::".parse().expect("an address"), 0).expect("a range"),
        IpRange::new("10.0.0.0".parse().expect("an address"), 15).expect("a range"),
    ] {
        let (result, _) = s.h.world.ban(
            BanRequest {
                address_range: Some(wide),
                ..Default::default()
            },
            s.h.now,
        );
        assert_eq!(result, Err(HostError::Invalid), "{wide}");
    }
    assert!(s.h.durable().bans.is_empty(), "nothing was banned");
    assert!(s.h.closed.is_empty());
    assert!(s.h.durable().members.contains_key(&s.ada.user));

    // The least prefixes themselves are the owner's to ban.
    for least in [
        ban_range(&[203, 0, 0, 0], 16),
        ban_range(
            &[0x20, 0x01, 0x0d, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            32,
        ),
    ] {
        let response = s.h.request(s.owner, least);
        assert_eq!(code(&response), StatusCode::Ok);
    }
    assert_eq!(s.h.durable().bans.len(), 2);
    // A moderator still bans a member with the address they came from.
    let response = s.h.request(
        s.mia,
        Body::BanMember(v2::BanMember {
            user_id: s.ada.user.0,
            with_address: true,
            ..Default::default()
        }),
    );
    assert_eq!(code(&response), StatusCode::Ok);
    s.h.check();
}

/// Finding C-8: a kick revokes the unused join codes of the member it
/// removes, each with an audit entry, and tells whoever lists the codes.
/// A kicked member does not come back as someone new with a code of
/// their own.
#[test]
fn a_kick_revokes_the_join_codes_the_member_still_holds() {
    let mut s = staffed();
    let (unused, unused_text) = s.h.create_code(
        s.ada,
        v2::CreateJoinCode {
            label: "unused".to_owned(),
            ..Default::default()
        },
    );
    let (spent, spent_text) = s.h.create_code(
        s.ada,
        v2::CreateJoinCode {
            label: "spent".to_owned(),
            ..Default::default()
        },
    );
    let friend =
        s.h.login(7, &Login::named("Friend").with_code(&spent_text))
            .expect("in");
    let (other, other_text) = s.h.create_code(
        s.max,
        v2::CreateJoinCode {
            label: "of Max".to_owned(),
            ..Default::default()
        },
    );
    let base_revision = s.h.durable().settings.revision;
    s.h.ok(
        s.owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            join_policy: Some(v2::JoinPolicy::JoinCode as i32),
            ..Default::default()
        }),
    );

    let before = audit_len(&s.h);
    let response = s.h.request_with_reason(s.mia, kick(s.ada.user), "spam");
    assert_eq!(code(&response), StatusCode::Ok);
    let status_of = |h: &Harness, id: u64| {
        h.durable()
            .join_codes
            .values()
            .find(|code| code.id.0 == id)
            .expect("the code")
            .status(h.now)
    };
    assert_eq!(status_of(&s.h, unused.id), JoinCodeStatus::Revoked);
    assert_eq!(status_of(&s.h, spent.id), JoinCodeStatus::Spent);
    assert_eq!(
        status_of(&s.h, other.id),
        JoinCodeStatus::Active,
        "the codes of others are theirs"
    );
    // The kick and the revocation, each on record under the moderator.
    assert_eq!(audit_len(&s.h), before + 2);
    let entries = s.h.world.storage().audit_log(2).expect("audit log");
    let actions: Vec<AuditAction> = entries.iter().map(|entry| entry.action).collect();
    assert!(actions.contains(&AuditAction::MemberKicked), "{actions:?}");
    assert!(
        actions.contains(&AuditAction::JoinCodeRevoked),
        "{actions:?}"
    );
    assert!(entries.iter().all(|entry| entry.actor == Some(s.mia.user)));

    // Ada, as someone new, with the code she kept: not admitted.
    assert_eq!(
        s.h.login(40, &Login::named("Ada again").with_code(&unused_text)),
        Err(Refusal::JoinRequired)
    );
    // Whoever came in with a code of hers stays, and a code of somebody
    // else admits as before.
    assert!(s.h.durable().members.contains_key(&friend.user));
    s.h.login(41, &Login::named("Guest").with_code(&other_text))
        .expect("the code of a member admits");
    s.h.check();
}
