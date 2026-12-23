//! The authorization matrix
//! (`docs/architecture/05-permissions-and-roles.md` section 14,
//! `docs/architecture/04-connection-security.md` section 14): every request
//! of the sixty the wire schema has, refused without its permission and
//! carried out with it, generated from `requirement()`; a hidden channel
//! answered like one that does not exist; the hierarchy rules and the
//! limits, each with the status the client sees; and one audit entry for
//! every administrative request that is carried out.

mod common;

use common::{Client, Harness, code, exporter, key, picture_bytes, public_key, rule, sha512};
use parties_identity::LinkStatement;
use parties_perm::{ChannelId, Permissions, RoleId};
use parties_proto::bytes::Bytes;
use parties_proto::ids::TrackId;
use parties_proto::v2::{self, HierarchyRule, StatusCode, client_frame::Body, response::Payload};
use parties_server::audit::AuditAction;
use parties_server::gate::{
    Place, RequestKind, completed_by_connection, is_administrative, requirement,
    served_by_connection,
};
use parties_server::world::BanRequest;

/// A server with what every sample request needs: an actor who has a role
/// without any permission, a target without a role, two roles below the
/// actor's, and channels of every kind.
struct Fixture {
    h: Harness,
    owner: Client,
    actor: Client,
    target: Client,
    /// The actor's role. It is above `low` and `lower` and starts empty.
    granted: RoleId,
    low: RoleId,
    lower: RoleId,
    text: ChannelId,
    voice: ChannelId,
    category: ChannelId,
    /// A text channel inside `category`.
    child: ChannelId,
}

/// The seed of the key the actor links in the key requests.
const SPARE_KEY: u8 = 50;

/// The emoji of the sample reactions.
const THUMBS_UP: &str = "\u{1F44D}";

/// Sends a sample request the way its kind travels: a bulk request on a
/// bulk stream, every other on the control stream.
fn send(h: &mut Harness, by: Client, body: Body, reason: &str) -> v2::Response {
    if RequestKind::of(&body).is_bulk() {
        h.bulk(by, body)
    } else {
        h.request_with_reason(by, body, reason)
    }
}

/// What the handler of a sample tests beyond its requirement, because of
/// what the sample asks for: someone else's message, an emoji the message
/// does not have yet.
fn handler_permissions(kind: RequestKind) -> Permissions {
    match kind {
        RequestKind::DeleteMessage => Permissions::MANAGE_MESSAGES,
        RequestKind::AddReaction => Permissions::ADD_REACTIONS,
        _ => Permissions::EMPTY,
    }
}

fn fixture() -> Fixture {
    let (mut h, owner) = Harness::open();
    let actor = h.join(2, "Actor");
    let target = h.join(3, "Target");
    // A new role goes directly above `@everyone`, so the first one created
    // ends up on top of the ones created after it.
    let granted = h.create_role(owner, "Granted", Permissions::EMPTY);
    let low = h.create_role(owner, "Low", Permissions::EMPTY);
    let lower = h.create_role(owner, "Lower", Permissions::EMPTY);
    h.assign(owner, actor, granted);
    let text = h.channel("general");
    let voice = h.channel("General");
    let category = h.create_channel(owner, v2::ChannelKind::Category, "Cat", None);
    let child = h.create_channel(owner, v2::ChannelKind::Text, "inside", Some(category));
    h.check();
    Fixture {
        h,
        owner,
        actor,
        target,
        granted,
        low,
        lower,
        text,
        voice,
        category,
        child,
    }
}

impl Fixture {
    /// The owner sets the whole mask of a role.
    fn set_permissions(&mut self, role: RoleId, permissions: Permissions) {
        let base_revision = self.h.durable().roles[&role].revision;
        self.h.ok(
            self.owner,
            Body::UpdateRole(v2::UpdateRole {
                role_id: role.0,
                base_revision,
                permissions: Some(permissions.bits()),
                ..Default::default()
            }),
        );
    }

    fn everyone_permissions(&self) -> Permissions {
        self.h.durable().roles[&self.h.everyone()].role.permissions
    }

    fn link_key_request(&self, seed: u8) -> Body {
        let statement = LinkStatement::new(
            &exporter(self.actor.seed),
            &self.h.world.config().server_identity,
            &public_key(self.actor.seed),
            &public_key(seed),
        )
        .expect("two different keys");
        let proof = statement
            .sign_with_new_key(&key(seed))
            .expect("the new key signs");
        Body::LinkKey(v2::LinkKey {
            key: Some(identity_key(seed)),
            proof: Bytes::copy_from_slice(proof.as_bytes()),
            webauthn: None,
            label: "spare".to_owned(),
        })
    }

    fn role_overwrite(&self, channel: ChannelId, role: RoleId, allow: Permissions) -> Body {
        Body::SetOverwrite(v2::SetOverwrite {
            channel_id: channel.0,
            base_revision: self.h.revision(channel),
            overwrite: Some(v2::Overwrite {
                allow: allow.bits(),
                deny: 0,
                target: Some(v2::overwrite::Target::RoleId(role.0)),
            }),
        })
    }
}

fn identity_key(seed: u8) -> v2::IdentityKey {
    v2::IdentityKey {
        algorithm: v2::KeyAlgorithm::Ed25519 as i32,
        public_key: Bytes::copy_from_slice(public_key(seed).as_bytes()),
    }
}

/// Brings the fixture into the state a request of this kind needs and
/// returns one valid request of the kind. The `match` has no wildcard: a
/// new request type needs a sample here before the matrix compiles.
fn prepare(f: &mut Fixture, kind: RequestKind) -> Body {
    match kind {
        RequestKind::UpdateProfile => Body::UpdateProfile(v2::UpdateProfile {
            display_name: Some("Renamed".to_owned()),
            picture_sha512: None,
        }),
        RequestKind::SetPresence => Body::SetPresence(v2::SetPresence {
            presence: v2::Presence::Idle as i32,
        }),
        RequestKind::LinkReport => Body::LinkReport(v2::LinkReport {}),
        RequestKind::ListKeys => Body::ListKeys(v2::ListKeys {}),
        RequestKind::LinkKey => f.link_key_request(SPARE_KEY),
        RequestKind::UnlinkKey => {
            let link = f.link_key_request(SPARE_KEY);
            f.h.ok(f.actor, link);
            Body::UnlinkKey(v2::UnlinkKey {
                key: Some(identity_key(SPARE_KEY)),
            })
        }
        RequestKind::LeaveServer => Body::LeaveServer(v2::LeaveServer {}),
        RequestKind::JoinVoice => Body::JoinVoice(v2::JoinVoice {
            channel_id: f.voice.0,
            ..Default::default()
        }),
        RequestKind::LeaveVoice => {
            f.h.join_voice(f.actor, f.voice);
            Body::LeaveVoice(v2::LeaveVoice {})
        }
        RequestKind::SetVoiceState => {
            f.h.join_voice(f.actor, f.voice);
            Body::SetVoiceState(v2::SetVoiceState {
                self_muted: Some(true),
                self_deafened: None,
            })
        }
        RequestKind::PublishTrack => {
            f.h.join_voice(f.actor, f.voice);
            Body::PublishTrack(v2::PublishTrack {
                kind: v2::TrackKind::Screen as i32,
                codec: v2::VideoCodec::Av1 as i32,
                width: 1920,
                height: 1080,
                ..Default::default()
            })
        }
        RequestKind::UpdateTrack => {
            f.h.join_voice(f.actor, f.voice);
            let track = f.h.publish(f.actor, v2::TrackKind::Screen, None);
            Body::UpdateTrack(v2::UpdateTrack {
                track_id: track.0,
                codec: v2::VideoCodec::H264 as i32,
                width: 1280,
                height: 720,
            })
        }
        RequestKind::UnpublishTrack => {
            f.h.join_voice(f.actor, f.voice);
            let track = f.h.publish(f.actor, v2::TrackKind::Voice, None);
            Body::UnpublishTrack(v2::UnpublishTrack { track_id: track.0 })
        }
        RequestKind::Subscribe | RequestKind::Unsubscribe => {
            f.h.join_voice(f.actor, f.voice);
            f.h.join_voice(f.target, f.voice);
            let track = f.h.publish(f.target, v2::TrackKind::Camera, None);
            if kind == RequestKind::Subscribe {
                Body::Subscribe(v2::Subscribe {
                    track_id: track.0,
                    audio_only: false,
                })
            } else {
                f.h.ok(
                    f.actor,
                    Body::Subscribe(v2::Subscribe {
                        track_id: track.0,
                        audio_only: false,
                    }),
                );
                Body::Unsubscribe(v2::Unsubscribe { track_id: track.0 })
            }
        }
        RequestKind::CreateChannel => Body::CreateChannel(v2::CreateChannel {
            kind: v2::ChannelKind::Text as i32,
            name: "new".to_owned(),
            ..Default::default()
        }),
        RequestKind::UpdateChannel => Body::UpdateChannel(v2::UpdateChannel {
            channel_id: f.text.0,
            base_revision: f.h.revision(f.text),
            topic: Some("a topic".to_owned()),
            ..Default::default()
        }),
        RequestKind::DeleteChannel => Body::DeleteChannel(v2::DeleteChannel {
            channel_id: f.text.0,
        }),
        RequestKind::ReorderChannels => {
            let mut order: Vec<u64> =
                f.h.durable()
                    .children(None)
                    .iter()
                    .map(|channel| channel.id.0)
                    .collect();
            order.reverse();
            Body::ReorderChannels(v2::ReorderChannels {
                parent_id: 0,
                channel_ids: order,
            })
        }
        RequestKind::SetOverwrite => f.role_overwrite(f.text, f.low, Permissions::SEND_MESSAGES),
        RequestKind::DeleteOverwrite => {
            let set = f.role_overwrite(f.text, f.low, Permissions::SEND_MESSAGES);
            f.h.ok(f.owner, set);
            Body::DeleteOverwrite(v2::DeleteOverwrite {
                channel_id: f.text.0,
                base_revision: f.h.revision(f.text),
                target: Some(v2::delete_overwrite::Target::RoleId(f.low.0)),
            })
        }
        RequestKind::SyncChannelPermissions => {
            // The channel differs from its category by one overwrite.
            let set = f.role_overwrite(f.child, f.low, Permissions::SEND_MESSAGES);
            f.h.ok(f.owner, set);
            Body::SyncChannelPermissions(v2::SyncChannelPermissions {
                channel_id: f.child.0,
                base_revision: f.h.revision(f.child),
            })
        }
        RequestKind::CreateRole => Body::CreateRole(v2::CreateRole {
            name: "Fresh".to_owned(),
            color: 0x00FF_8800,
            ..Default::default()
        }),
        RequestKind::UpdateRole => Body::UpdateRole(v2::UpdateRole {
            role_id: f.low.0,
            base_revision: f.h.durable().roles[&f.low].revision,
            color: Some(0x0012_3456),
            ..Default::default()
        }),
        RequestKind::DeleteRole => Body::DeleteRole(v2::DeleteRole { role_id: f.low.0 }),
        RequestKind::ReorderRoles => {
            // Lowest first: the two roles below the actor's swap places.
            let mut order: Vec<(u32, u64)> =
                f.h.durable()
                    .roles
                    .values()
                    .filter(|role| role.role.position != 0)
                    .map(|role| (role.role.position, role.role.id.0))
                    .collect();
            order.sort_unstable();
            let mut order: Vec<u64> = order.into_iter().map(|(_, id)| id).collect();
            assert_eq!(&order[..2], [f.lower.0, f.low.0]);
            order.swap(0, 1);
            Body::ReorderRoles(v2::ReorderRoles { role_ids: order })
        }
        RequestKind::AssignRole => Body::AssignRole(v2::AssignRole {
            user_id: f.target.user.0,
            role_id: f.low.0,
        }),
        RequestKind::RevokeRole => {
            f.h.assign(f.owner, f.target, f.low);
            Body::RevokeRole(v2::RevokeRole {
                user_id: f.target.user.0,
                role_id: f.low.0,
            })
        }
        RequestKind::UpdateServerSettings => Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision: f.h.durable().settings.revision,
            description: Some("A place".to_owned()),
            ..Default::default()
        }),
        RequestKind::CreateJoinCode => Body::CreateJoinCode(v2::CreateJoinCode {
            label: "for someone".to_owned(),
            ..Default::default()
        }),
        RequestKind::RevokeJoinCode => {
            let (record, _) = f.h.create_code(f.actor, v2::CreateJoinCode::default());
            Body::RevokeJoinCode(v2::RevokeJoinCode {
                join_code_id: record.id,
            })
        }
        RequestKind::FetchServerStats => Body::FetchServerStats(v2::FetchServerStats {}),

        RequestKind::SendMessage => Body::SendMessage(v2::SendMessage {
            channel_id: f.text.0,
            text: "hello".to_owned(),
            ..Default::default()
        }),
        RequestKind::EditMessage => {
            let message = f.h.send(f.actor, f.text, "first");
            Body::EditMessage(v2::EditMessage {
                message_id: message.id,
                text: "second".to_owned(),
                mentions: None,
            })
        }
        RequestKind::DeleteMessage => {
            let message = f.h.send(f.target, f.text, "someone else's");
            Body::DeleteMessage(v2::DeleteMessage {
                message_id: message.id,
            })
        }
        RequestKind::AddReaction => {
            let message = f.h.send(f.target, f.text, "react to this");
            Body::AddReaction(v2::AddReaction {
                message_id: message.id,
                emoji: THUMBS_UP.to_owned(),
            })
        }
        RequestKind::RemoveReaction => {
            let message = f.h.send(f.target, f.text, "react to this");
            f.h.ok(
                f.actor,
                Body::AddReaction(v2::AddReaction {
                    message_id: message.id,
                    emoji: THUMBS_UP.to_owned(),
                }),
            );
            Body::RemoveReaction(v2::RemoveReaction {
                message_id: message.id,
                emoji: THUMBS_UP.to_owned(),
                user_id: 0,
            })
        }
        RequestKind::PinMessage => {
            let message = f.h.send(f.target, f.text, "worth keeping");
            Body::PinMessage(v2::PinMessage {
                message_id: message.id,
            })
        }
        RequestKind::UnpinMessage => {
            let message = f.h.send(f.target, f.text, "worth keeping");
            f.h.ok(
                f.owner,
                Body::PinMessage(v2::PinMessage {
                    message_id: message.id,
                }),
            );
            Body::UnpinMessage(v2::UnpinMessage {
                message_id: message.id,
            })
        }
        RequestKind::AckRead => {
            let message = f.h.send(f.target, f.text, "read me");
            Body::AckRead(v2::AckRead {
                channel_id: f.text.0,
                message_id: message.id,
            })
        }
        RequestKind::Typing => Body::Typing(v2::Typing {
            channel_id: f.text.0,
        }),
        RequestKind::BeginUpload => Body::BeginUpload(v2::BeginUpload {
            channel_id: f.text.0,
            name: "notes.txt".to_owned(),
            size: 10,
            sha512: Bytes::from(vec![9; 64]),
            ..Default::default()
        }),

        RequestKind::KickMember => Body::KickMember(v2::KickMember {
            user_id: f.target.user.0,
        }),
        RequestKind::BanMember => Body::BanMember(v2::BanMember {
            user_id: f.target.user.0,
            duration_seconds: 3600,
        }),
        RequestKind::UnbanMember => {
            let banned = f.h.join(SPARE_KEY + 1, "Banned");
            let (ban, outcome) = f.h.world.ban(
                BanRequest {
                    user: banned.user,
                    expires_at: None,
                    reason: String::new(),
                },
                f.h.now,
            );
            f.h.absorb(outcome);
            Body::UnbanMember(v2::UnbanMember {
                ban_id: ban.expect("banned").0,
            })
        }
        RequestKind::TimeoutMember => Body::TimeoutMember(v2::TimeoutMember {
            user_id: f.target.user.0,
            duration_seconds: 60,
        }),
        RequestKind::SetNickname => Body::SetNickname(v2::SetNickname {
            user_id: f.target.user.0,
            nickname: "Nick".to_owned(),
        }),
        RequestKind::ServerMute => {
            f.h.join_voice(f.target, f.voice);
            Body::ServerMute(v2::ServerMute {
                user_id: f.target.user.0,
                muted: true,
            })
        }
        RequestKind::ServerDeafen => {
            f.h.join_voice(f.target, f.voice);
            Body::ServerDeafen(v2::ServerDeafen {
                user_id: f.target.user.0,
                deafened: true,
            })
        }
        RequestKind::MoveMember => {
            let other =
                f.h.create_channel(f.owner, v2::ChannelKind::Voice, "Other", None);
            f.h.join_voice(f.target, f.voice);
            Body::MoveMember(v2::MoveMember {
                user_id: f.target.user.0,
                channel_id: other.0,
                session_id: 0,
            })
        }
        RequestKind::DisconnectMember => {
            f.h.join_voice(f.target, f.voice);
            Body::DisconnectMember(v2::DisconnectMember {
                user_id: f.target.user.0,
                session_id: 0,
            })
        }
        RequestKind::RemovePicture => {
            let data = picture_bytes(4);
            f.h.ok(
                f.target,
                Body::UpdateProfile(v2::UpdateProfile {
                    display_name: None,
                    picture_sha512: Some(Bytes::from(sha512(&data))),
                }),
            );
            f.h.store_picture(f.target, &data);
            Body::RemovePicture(v2::RemovePicture {
                user_id: f.target.user.0,
            })
        }

        RequestKind::FetchHistory => Body::FetchHistory(v2::FetchHistory {
            channel_id: f.text.0,
            ..Default::default()
        }),
        RequestKind::SearchMessages => Body::SearchMessages(v2::SearchMessages {
            query: "hello".to_owned(),
            channel_id: f.text.0,
            ..Default::default()
        }),
        RequestKind::FetchPins => Body::FetchPins(v2::FetchPins {
            channel_id: f.text.0,
        }),
        RequestKind::ListMembers => Body::ListMembers(v2::ListMembers::default()),
        RequestKind::ListBans => Body::ListBans(v2::ListBans::default()),
        RequestKind::ListJoinCodes => Body::ListJoinCodes(v2::ListJoinCodes::default()),
        RequestKind::FetchAuditLog => Body::FetchAuditLog(v2::FetchAuditLog::default()),
        RequestKind::FetchPicture => Body::FetchPicture(v2::FetchPicture {
            sha512: vec![Bytes::from(vec![3; 64])],
        }),
        RequestKind::FetchTrackPreview => {
            f.h.join_voice(f.actor, f.voice);
            f.h.join_voice(f.target, f.voice);
            let track = f.h.publish(f.target, v2::TrackKind::Camera, None);
            Body::FetchTrackPreview(v2::FetchTrackPreview { track_id: track.0 })
        }
    }
}

fn audit_len(h: &Harness) -> u64 {
    h.world.storage().audit_len().expect("audit log")
}

#[test]
fn every_request_is_refused_without_its_permission_and_carried_out_with_it() {
    assert_eq!(RequestKind::ALL.len(), 61, "the whole catalogue");
    let mut answered_by_the_world = 0;
    for &kind in RequestKind::ALL {
        let mut f = fixture();
        let body = prepare(&mut f, kind);
        assert_eq!(RequestKind::of(&body), kind);
        let requirement = requirement(&body);
        assert_eq!(requirement.kind, kind);

        if served_by_connection(kind) {
            f.h.refused(f.actor, body, StatusCode::Unsupported);
            continue;
        }
        answered_by_the_world += 1;

        // A request on the wrong kind of stream is refused, whoever asks.
        let wrong_stream = if kind.is_bulk() {
            f.h.request(f.owner, body.clone())
        } else {
            let handled = f.h.world.handle_bulk(
                f.owner.session,
                v2::ClientFrame {
                    request_id: 7,
                    reason: String::new(),
                    body: Some(body.clone()),
                },
                f.h.now,
            );
            f.h.absorb(handled.outcome);
            assert_eq!(
                handled.frames.len(),
                1,
                "{}: a refusal is one frame",
                kind.name()
            );
            handled.frames.into_iter().next().expect("one frame")
        };
        assert_eq!(code(&wrong_stream), StatusCode::Invalid, "{}", kind.name());

        // `ViewChannel` is what makes a channel exist for a member; its
        // absence is the hidden-channel test below.
        let needed = (requirement.all_of - Permissions::VIEW_CHANNEL) | handler_permissions(kind);
        if !needed.is_empty() {
            // Nobody holds the permission: not `@everyone`, and the
            // actor's role is empty.
            let everyone = f.h.everyone();
            let without = f.everyone_permissions() - needed;
            f.set_permissions(everyone, without);
            let before = (f.h.durable().clone(), audit_len(&f.h));
            let response = send(&mut f.h, f.actor, body.clone(), "because");
            assert_eq!(
                code(&response),
                StatusCode::PermissionDenied,
                "{}: refused without the permission: {:?}",
                kind.name(),
                response.status
            );
            assert!(response.payload.is_none(), "{}", kind.name());
            let status = response.status.expect("a refusal has a status");
            assert_eq!(
                status.missing_permissions,
                needed.bits(),
                "{}: the refusal names what is missing",
                kind.name()
            );
            assert_eq!(rule(&status), HierarchyRule::Unspecified, "{}", kind.name());
            assert_eq!(
                (f.h.durable(), audit_len(&f.h)),
                (&before.0, before.1),
                "{}: a refused request changes nothing and logs nothing",
                kind.name()
            );
            // Now the actor's role grants exactly what the request needs.
            f.set_permissions(f.granted, needed);
        }

        let entries_before = audit_len(&f.h);
        let response = send(&mut f.h, f.actor, body, "because");
        assert_eq!(
            code(&response),
            StatusCode::Ok,
            "{}: carried out with the permission: {:?}",
            kind.name(),
            response.status
        );
        if kind.is_bulk() || completed_by_connection(kind) {
            assert!(response.payload.is_some(), "{}: a result", kind.name());
        }
        if is_administrative(kind) {
            assert_eq!(
                audit_len(&f.h),
                entries_before + 1,
                "{}: one audit entry",
                kind.name()
            );
            let entry = &f.h.world.storage().audit_log(1).expect("audit log")[0];
            assert_eq!(entry.actor, Some(f.actor.user), "{}", kind.name());
            assert_eq!(entry.reason, "because", "{}", kind.name());
        } else {
            assert_eq!(
                audit_len(&f.h),
                entries_before,
                "{}: no audit entry",
                kind.name()
            );
        }
        f.h.check();
        f.h.check_chat();
    }
    assert_eq!(answered_by_the_world, 60, "all but `LinkReport`");
}

#[test]
fn an_administrative_request_with_a_reason_that_breaks_the_rule_is_refused() {
    for &kind in RequestKind::ALL {
        if !is_administrative(kind) {
            continue;
        }
        let mut f = fixture();
        let body = prepare(&mut f, kind);
        f.set_permissions(f.granted, Permissions::ADMINISTRATOR);
        let before = (f.h.durable().clone(), audit_len(&f.h));
        // A right-to-left override, and a reason of two lines.
        for reason in ["tidy\u{202e} up", "one\ntwo"] {
            let response = f.h.request_with_reason(f.actor, body.clone(), reason);
            assert_eq!(code(&response), StatusCode::Invalid, "{}", kind.name());
            assert!(
                response
                    .status
                    .expect("a status")
                    .message
                    .starts_with("reason:"),
                "{}: the refusal names the field",
                kind.name()
            );
        }
        assert_eq!(
            (f.h.durable(), audit_len(&f.h)),
            (&before.0, before.1),
            "{}: nothing changed",
            kind.name()
        );
    }
}

#[test]
fn a_hidden_channel_is_answered_like_one_that_does_not_exist() {
    let mut checked = 0;
    for &kind in RequestKind::ALL {
        let mut f = fixture();
        let body = prepare(&mut f, kind);
        let channel = match requirement(&body).place {
            Place::Channel(channel) => channel,
            // The samples that name a message name one of this channel.
            Place::Message(_) => f.text,
            _ => continue,
        };
        // The actor holds everything a request could need: only visibility
        // stands in the way.
        f.set_permissions(
            f.granted,
            Permissions::MANAGE_CHANNELS
                | Permissions::MANAGE_ROLES
                | Permissions::MANAGE_MESSAGES
                | Permissions::PIN_MESSAGES,
        );
        checked += 1;

        let everyone = f.h.everyone();
        f.h.overwrite_role(
            f.owner,
            channel,
            everyone,
            Permissions::EMPTY,
            Permissions::VIEW_CHANNEL,
        );
        assert!(!f.h.mirror(f.actor).channels.contains_key(&channel.0));
        let hidden = send(&mut f.h, f.actor, body.clone(), "");
        assert_eq!(code(&hidden), StatusCode::NotFound, "{}", kind.name());

        // The same request for a channel or a message that never existed.
        let mut absent = body.clone();
        match &mut absent {
            Body::JoinVoice(request) => request.channel_id = 999,
            Body::CreateChannel(request) => request.parent_id = 999,
            Body::UpdateChannel(request) => request.channel_id = 999,
            Body::DeleteChannel(request) => request.channel_id = 999,
            Body::ReorderChannels(request) => request.parent_id = 999,
            Body::SetOverwrite(request) => request.channel_id = 999,
            Body::DeleteOverwrite(request) => request.channel_id = 999,
            Body::SyncChannelPermissions(request) => request.channel_id = 999,
            Body::SendMessage(request) => request.channel_id = 999,
            Body::AckRead(request) => request.channel_id = 999,
            Body::Typing(request) => request.channel_id = 999,
            Body::BeginUpload(request) => request.channel_id = 999,
            Body::FetchHistory(request) => request.channel_id = 999,
            Body::SearchMessages(request) => request.channel_id = 999,
            Body::FetchPins(request) => request.channel_id = 999,
            Body::EditMessage(request) => request.message_id = 999,
            Body::DeleteMessage(request) => request.message_id = 999,
            Body::AddReaction(request) => request.message_id = 999,
            Body::RemoveReaction(request) => request.message_id = 999,
            Body::PinMessage(request) => request.message_id = 999,
            Body::UnpinMessage(request) => request.message_id = 999,
            other => panic!("{other:?} names no channel"),
        }
        let missing = send(&mut f.h, f.actor, absent, "");
        assert_eq!(code(&missing), StatusCode::NotFound, "{}", kind.name());
        assert_eq!(
            hidden.status,
            missing.status,
            "{}: the two refusals are the same",
            kind.name()
        );
        f.h.check();
    }
    // Creating and reordering inside a hidden category is the next test:
    // their samples act at the top level.
    assert_eq!(
        checked, 19,
        "every request whose sample names a channel or a message"
    );
}

#[test]
fn the_parent_of_a_new_channel_and_the_destination_of_a_move_must_be_visible() {
    let mut f = fixture();
    f.set_permissions(f.granted, Permissions::MANAGE_CHANNELS);
    let everyone = f.h.everyone();
    f.h.overwrite_role(
        f.owner,
        f.category,
        everyone,
        Permissions::EMPTY,
        Permissions::VIEW_CHANNEL,
    );

    let create = Body::CreateChannel(v2::CreateChannel {
        kind: v2::ChannelKind::Text as i32,
        parent_id: f.category.0,
        name: "sneaky".to_owned(),
        ..Default::default()
    });
    f.h.refused(f.actor, create, StatusCode::NotFound);
    let reorder = Body::ReorderChannels(v2::ReorderChannels {
        parent_id: f.category.0,
        channel_ids: vec![f.child.0],
    });
    f.h.refused(f.actor, reorder, StatusCode::NotFound);
    let base_revision = f.h.revision(f.text);
    let moved = Body::UpdateChannel(v2::UpdateChannel {
        channel_id: f.text.0,
        base_revision,
        parent_id: Some(f.category.0),
        ..Default::default()
    });
    f.h.refused(f.actor, moved, StatusCode::NotFound);
    f.h.check();
}

// ----------------------------------------------------------------------
// Hierarchy rules, with the rule the client is told
// ----------------------------------------------------------------------

fn expect_rule(h: &mut Harness, by: Client, body: Body, expected: HierarchyRule) -> v2::Status {
    let status = h.refused(by, body, StatusCode::PermissionDenied);
    assert_eq!(rule(&status), expected, "{}", status.message);
    status
}

#[test]
fn roles_at_or_above_the_actor_cannot_be_touched() {
    let mut f = fixture();
    f.set_permissions(f.granted, Permissions::MANAGE_ROLES);
    let moderator = f.h.role("Moderator");
    let revision = |f: &Fixture, role: RoleId| f.h.durable().roles[&role].revision;

    // H2: a role above the actor, and the actor's own top role.
    for role in [moderator, f.granted] {
        let update = Body::UpdateRole(v2::UpdateRole {
            role_id: role.0,
            base_revision: revision(&f, role),
            name: Some("Mine now".to_owned()),
            ..Default::default()
        });
        expect_rule(&mut f.h, f.actor, update, HierarchyRule::H2);
        let delete = Body::DeleteRole(v2::DeleteRole { role_id: role.0 });
        expect_rule(&mut f.h, f.actor, delete, HierarchyRule::H2);
    }

    // H2: nobody lifts a role to their own level.
    let positions = |f: &Fixture| {
        let mut roles: Vec<(u32, u64)> =
            f.h.durable()
                .roles
                .values()
                .filter(|role| role.role.position != 0)
                .map(|role| (role.role.position, role.role.id.0))
                .collect();
        roles.sort_unstable();
        roles.into_iter().map(|(_, id)| id).collect::<Vec<_>>()
    };
    let mut lifted = positions(&f);
    assert_eq!(lifted[2], f.granted.0);
    lifted.swap(1, 2);
    expect_rule(
        &mut f.h,
        f.actor,
        Body::ReorderRoles(v2::ReorderRoles { role_ids: lifted }),
        HierarchyRule::H2,
    );

    // H8: `@everyone` is not deleted, moved, assigned or revoked.
    let everyone = f.h.everyone();
    expect_rule(
        &mut f.h,
        f.owner,
        Body::DeleteRole(v2::DeleteRole {
            role_id: everyone.0,
        }),
        HierarchyRule::H8,
    );
    let mut with_everyone = positions(&f);
    with_everyone.insert(0, everyone.0);
    expect_rule(
        &mut f.h,
        f.owner,
        Body::ReorderRoles(v2::ReorderRoles {
            role_ids: with_everyone,
        }),
        HierarchyRule::H8,
    );
    expect_rule(
        &mut f.h,
        f.owner,
        Body::AssignRole(v2::AssignRole {
            user_id: f.target.user.0,
            role_id: everyone.0,
        }),
        HierarchyRule::H8,
    );

    // A member without any role cannot create one: there is no position
    // below theirs (H2).
    f.set_permissions(
        everyone,
        f.everyone_permissions() | Permissions::MANAGE_ROLES,
    );
    expect_rule(
        &mut f.h,
        f.target,
        Body::CreateRole(v2::CreateRole {
            name: "Nope".to_owned(),
            ..Default::default()
        }),
        HierarchyRule::H2,
    );
    f.h.check();
}

#[test]
fn nobody_grants_what_they_do_not_hold() {
    let mut f = fixture();
    f.set_permissions(f.granted, Permissions::MANAGE_ROLES);

    // H4 on a role mask: adding a bit the actor lacks, and removing one.
    let update = |f: &Fixture, permissions: Permissions| {
        Body::UpdateRole(v2::UpdateRole {
            role_id: f.low.0,
            base_revision: f.h.durable().roles[&f.low].revision,
            permissions: Some(permissions.bits()),
            ..Default::default()
        })
    };
    let body = update(&f, Permissions::KICK_MEMBERS | Permissions::SPEAK);
    let status = expect_rule(&mut f.h, f.actor, body, HierarchyRule::H4);
    assert_eq!(
        status.missing_permissions,
        Permissions::KICK_MEMBERS.bits(),
        "the refusal names the bit the actor does not hold"
    );
    f.set_permissions(f.low, Permissions::KICK_MEMBERS);
    let body = update(&f, Permissions::EMPTY);
    expect_rule(&mut f.h, f.actor, body, HierarchyRule::H4);
    // A bit the actor holds can go in.
    let body = update(&f, Permissions::KICK_MEMBERS | Permissions::SPEAK);
    f.h.ok(f.actor, body);

    // H4 on a new role, and on limits: more than the actor's own.
    let create = Body::CreateRole(v2::CreateRole {
        name: "Too much".to_owned(),
        permissions: Permissions::BAN_MEMBERS.bits(),
        ..Default::default()
    });
    expect_rule(&mut f.h, f.actor, create, HierarchyRule::H4);
    let create = Body::CreateRole(v2::CreateRole {
        name: "Too fast".to_owned(),
        limits: Some(v2::RoleLimits {
            max_video_fps: 240,
            ..Default::default()
        }),
        ..Default::default()
    });
    expect_rule(&mut f.h, f.actor, create, HierarchyRule::H4);

    // H4 on assigning: the role carries a bit the actor lacks.
    let assign = Body::AssignRole(v2::AssignRole {
        user_id: f.target.user.0,
        role_id: f.low.0,
    });
    expect_rule(&mut f.h, f.actor, assign, HierarchyRule::H4);

    // H4 on an overwrite: lifting a denial hands the permission out too.
    let everyone = f.h.everyone();
    f.h.overwrite_role(
        f.owner,
        f.text,
        f.lower,
        Permissions::EMPTY,
        Permissions::MANAGE_MESSAGES,
    );
    let lift = Body::DeleteOverwrite(v2::DeleteOverwrite {
        channel_id: f.text.0,
        base_revision: f.h.revision(f.text),
        target: Some(v2::delete_overwrite::Target::RoleId(f.lower.0)),
    });
    let status = expect_rule(&mut f.h, f.actor, lift, HierarchyRule::H4);
    assert_eq!(
        status.missing_permissions,
        Permissions::MANAGE_MESSAGES.bits()
    );
    let _ = everyone;
    f.h.check();
}

#[test]
fn rank_decides_who_may_change_whose_roles_and_overwrites() {
    let mut f = fixture();
    f.set_permissions(f.granted, Permissions::MANAGE_ROLES);
    let moderator = f.h.role("Moderator");
    let senior = f.h.join(4, "Senior");
    f.h.assign(f.owner, senior, moderator);
    let peer = f.h.join(5, "Peer");
    f.h.assign(f.owner, peer, f.granted);

    let assign = |user: Client, role: RoleId| {
        Body::AssignRole(v2::AssignRole {
            user_id: user.user.0,
            role_id: role.0,
        })
    };
    // H3: the member who would gain the role outranks the actor.
    expect_rule(&mut f.h, f.actor, assign(senior, f.low), HierarchyRule::H3);
    // H7: equal top positions.
    expect_rule(&mut f.h, f.actor, assign(peer, f.low), HierarchyRule::H7);
    // H1: nobody but the owner changes the owner's roles.
    expect_rule(&mut f.h, f.actor, assign(f.owner, f.low), HierarchyRule::H1);
    // H3: nobody drops their own top role.
    let revoke = Body::RevokeRole(v2::RevokeRole {
        user_id: f.actor.user.0,
        role_id: f.granted.0,
    });
    expect_rule(&mut f.h, f.actor, revoke, HierarchyRule::H3);
    // A role below one's own can be taken, by oneself too.
    f.h.ok(f.actor, assign(f.actor, f.low));

    // H6: an overwrite for a role at or above the actor, or for a member
    // who is not below the actor; nobody edits their own member overwrite.
    let overwrite = |f: &Fixture, target: v2::overwrite::Target| {
        Body::SetOverwrite(v2::SetOverwrite {
            channel_id: f.text.0,
            base_revision: f.h.revision(f.text),
            overwrite: Some(v2::Overwrite {
                allow: Permissions::SEND_MESSAGES.bits(),
                deny: 0,
                target: Some(target),
            }),
        })
    };
    let body = overwrite(&f, v2::overwrite::Target::RoleId(moderator.0));
    expect_rule(&mut f.h, f.actor, body, HierarchyRule::H6);
    let body = overwrite(&f, v2::overwrite::Target::UserId(senior.user.0));
    expect_rule(&mut f.h, f.actor, body, HierarchyRule::H6);
    let body = overwrite(&f, v2::overwrite::Target::UserId(f.actor.user.0));
    expect_rule(&mut f.h, f.actor, body, HierarchyRule::H7);
    let body = overwrite(&f, v2::overwrite::Target::UserId(f.owner.user.0));
    expect_rule(&mut f.h, f.actor, body, HierarchyRule::H1);
    // A member below the actor is fine.
    let body = overwrite(&f, v2::overwrite::Target::UserId(f.target.user.0));
    f.h.ok(f.actor, body);

    // An administrator is bound by rank like anyone (H9 never refuses by
    // itself): the Admin role does not let its holder touch a peer.
    let admin = f.h.role("Admin");
    let admin_a = f.h.join(6, "Admin A");
    let admin_b = f.h.join(7, "Admin B");
    f.h.assign(f.owner, admin_a, admin);
    f.h.assign(f.owner, admin_b, admin);
    expect_rule(&mut f.h, admin_a, assign(admin_b, f.low), HierarchyRule::H7);
    let revoke = Body::RevokeRole(v2::RevokeRole {
        user_id: admin_b.user.0,
        role_id: admin.0,
    });
    expect_rule(&mut f.h, admin_a, revoke, HierarchyRule::H3);
    f.h.check();
}

#[test]
fn an_overwrite_cannot_name_a_server_scope_bit_or_allow_and_deny_one_bit() {
    let mut f = fixture();
    let overwrite = |f: &Fixture, allow: Permissions, deny: Permissions| {
        Body::SetOverwrite(v2::SetOverwrite {
            channel_id: f.text.0,
            base_revision: f.h.revision(f.text),
            overwrite: Some(v2::Overwrite {
                allow: allow.bits(),
                deny: deny.bits(),
                target: Some(v2::overwrite::Target::RoleId(f.low.0)),
            }),
        })
    };
    // For the owner too.
    let body = overwrite(&f, Permissions::KICK_MEMBERS, Permissions::EMPTY);
    f.h.refused(f.owner, body, StatusCode::Invalid);
    let body = overwrite(&f, Permissions::SPEAK, Permissions::SPEAK);
    f.h.refused(f.owner, body, StatusCode::Invalid);
    let mut body = overwrite(&f, Permissions::SPEAK, Permissions::EMPTY);
    if let Body::SetOverwrite(request) = &mut body
        && let Some(overwrite) = &mut request.overwrite
    {
        overwrite.allow |= 1 << 63;
    }
    f.h.refused(f.owner, body, StatusCode::Invalid);
    assert!(f.h.durable().channels[&f.text].overwrites.is_empty());
    f.h.check();
}

// ----------------------------------------------------------------------
// Limits
// ----------------------------------------------------------------------

#[test]
fn a_full_voice_channel_takes_only_members_who_may_bypass_the_limit() {
    let mut f = fixture();
    let base_revision = f.h.revision(f.voice);
    f.h.ok(
        f.owner,
        Body::UpdateChannel(v2::UpdateChannel {
            channel_id: f.voice.0,
            base_revision,
            user_limit: Some(1),
            ..Default::default()
        }),
    );
    f.h.join_voice(f.target, f.voice);
    let join = Body::JoinVoice(v2::JoinVoice {
        channel_id: f.voice.0,
        ..Default::default()
    });
    f.h.refused(f.actor, join.clone(), StatusCode::LimitExceeded);
    // Joining again from the session that is inside is not a second seat.
    f.h.ok(f.target, join.clone());

    f.set_permissions(f.granted, Permissions::BYPASS_USER_LIMIT);
    f.h.ok(f.actor, join);
    f.h.check();
}

/// Finding C-21: a member whose connection dropped signs in again before
/// the server gave the dead session up, and joins the room they were in.
/// The seat the older session still holds is their own: it is ended, not
/// counted against the limit of the room.
#[test]
fn a_member_takes_over_the_seat_of_their_older_session_in_a_full_room() {
    let mut f = fixture();
    let base_revision = f.h.revision(f.voice);
    f.h.ok(
        f.owner,
        Body::UpdateChannel(v2::UpdateChannel {
            channel_id: f.voice.0,
            base_revision,
            user_limit: Some(2),
            ..Default::default()
        }),
    );
    let join = || {
        Body::JoinVoice(v2::JoinVoice {
            channel_id: f.voice.0,
            ..Default::default()
        })
    };
    f.h.join_voice(f.target, f.voice);
    f.h.join_voice(f.actor, f.voice);
    f.h.publish(f.actor, v2::TrackKind::Camera, None);
    // The room is full. The actor's connection is gone, the server does
    // not know it yet, and the actor is back.
    f.h.advance(common::SECOND);
    let back = f.h.join(2, "Actor");
    assert_eq!(back.user, f.actor.user);
    f.h.ok(back, join());

    assert_eq!(f.h.world.session_voice_channel(back.session), Some(f.voice));
    assert_eq!(
        f.h.world.session_voice_channel(f.actor.session),
        None,
        "the older session lost its seat"
    );
    assert_eq!(
        f.h.world.session_voice_channel(f.target.session),
        Some(f.voice)
    );
    // The older session is still connected: it lost a seat, not its
    // connection, and what it published is over.
    assert!(
        f.h.world
            .sessions()
            .any(|session| session == f.actor.session)
    );
    assert!(f.h.closed.is_empty());
    assert!(f.h.mirror(f.target).tracks.is_empty());
    assert_eq!(f.h.mirror(f.target).voice.len(), 2, "two seats, as before");
    f.h.check();

    // The older session cannot take the seat back from the newer one, and
    // a seat of somebody else is nobody's to take.
    f.h.refused(f.actor, join(), StatusCode::LimitExceeded);
    let other = f.h.join(40, "Other");
    f.h.refused(other, join(), StatusCode::LimitExceeded);
    f.h.check();

    // In a room with space the same member sits twice, as before: two
    // devices are two seats.
    let base_revision = f.h.revision(f.voice);
    f.h.ok(
        f.owner,
        Body::UpdateChannel(v2::UpdateChannel {
            channel_id: f.voice.0,
            base_revision,
            user_limit: Some(3),
            ..Default::default()
        }),
    );
    f.h.ok(f.actor, join());
    assert_eq!(f.h.world.session_voice_channel(back.session), Some(f.voice));
    assert_eq!(
        f.h.world.session_voice_channel(f.actor.session),
        Some(f.voice)
    );
    f.h.check();
}

#[test]
fn role_limits_bound_video_tracks_and_their_height() {
    let mut f = fixture();
    f.h.join_voice(f.actor, f.voice);
    let publish = |kind: v2::TrackKind, height: u32| {
        Body::PublishTrack(v2::PublishTrack {
            kind: kind as i32,
            codec: v2::VideoCodec::Av1 as i32,
            width: 1920,
            height,
            ..Default::default()
        })
    };
    // `@everyone` starts with 1440 pixels and two video tracks.
    let status = f.h.refused(
        f.actor,
        publish(v2::TrackKind::Screen, 2160),
        StatusCode::LimitExceeded,
    );
    assert!(status.message.contains("max_video_height"));
    f.h.ok(f.actor, publish(v2::TrackKind::Screen, 1440));
    let camera = match f.h.ok(f.actor, publish(v2::TrackKind::Camera, 720)) {
        Some(Payload::PublishTrack(result)) => result.track.expect("the track").id,
        other => panic!("not a track: {other:?}"),
    };
    let status = f.h.refused(
        f.actor,
        publish(v2::TrackKind::Camera, 720),
        StatusCode::LimitExceeded,
    );
    assert!(status.message.contains("max_published_video_tracks"));
    // The limit is the member's, across their sessions.
    let second = f.h.join(2, "Actor");
    f.h.join_voice(second, f.voice);
    f.h.refused(
        second,
        publish(v2::TrackKind::Camera, 720),
        StatusCode::LimitExceeded,
    );

    // A role raises the limit; the channel's own cap still bounds it.
    let base_revision = f.h.durable().roles[&f.granted].revision;
    f.h.ok(
        f.owner,
        Body::UpdateRole(v2::UpdateRole {
            role_id: f.granted.0,
            base_revision,
            limits: Some(v2::RoleLimits {
                max_video_height: 2160,
                max_published_video_tracks: 3,
                ..Default::default()
            }),
            ..Default::default()
        }),
    );
    let update = |height: u32| {
        Body::UpdateTrack(v2::UpdateTrack {
            track_id: camera,
            codec: v2::VideoCodec::Av1 as i32,
            width: 3840,
            height,
        })
    };
    f.h.ok(f.actor, update(2160));
    let base_revision = f.h.revision(f.voice);
    f.h.ok(
        f.owner,
        Body::UpdateChannel(v2::UpdateChannel {
            channel_id: f.voice.0,
            base_revision,
            limit_caps: Some(v2::LimitCaps {
                max_video_height: Some(720),
                ..Default::default()
            }),
            ..Default::default()
        }),
    );
    f.h.refused(f.actor, update(1080), StatusCode::LimitExceeded);
    f.h.ok(f.actor, update(720));
    f.h.check();
}

#[test]
fn a_session_has_one_voice_track_one_auxiliary_track_and_one_audio_per_screen() {
    let mut f = fixture();
    f.h.join_voice(f.actor, f.voice);
    let publish = |kind: v2::TrackKind, linked: u32| {
        Body::PublishTrack(v2::PublishTrack {
            kind: kind as i32,
            linked_track_id: linked,
            ..Default::default()
        })
    };
    f.h.ok(f.actor, publish(v2::TrackKind::Voice, 0));
    f.h.refused(
        f.actor,
        publish(v2::TrackKind::Voice, 0),
        StatusCode::Conflict,
    );
    f.h.ok(f.actor, publish(v2::TrackKind::AuxAudio, 0));
    f.h.refused(
        f.actor,
        publish(v2::TrackKind::AuxAudio, 0),
        StatusCode::Conflict,
    );

    // Screen audio belongs to a screen track of the same session.
    f.h.refused(
        f.actor,
        publish(v2::TrackKind::ScreenAudio, 0),
        StatusCode::Invalid,
    );
    let screen = f.h.publish(f.actor, v2::TrackKind::Screen, None);
    f.h.ok(f.actor, publish(v2::TrackKind::ScreenAudio, screen.0));
    f.h.refused(
        f.actor,
        publish(v2::TrackKind::ScreenAudio, screen.0),
        StatusCode::Conflict,
    );
    f.h.join_voice(f.target, f.voice);
    f.h.refused(
        f.target,
        publish(v2::TrackKind::ScreenAudio, screen.0),
        StatusCode::Invalid,
    );
    f.h.refused(
        f.actor,
        Body::PublishTrack(v2::PublishTrack {
            kind: 77,
            ..Default::default()
        }),
        StatusCode::Invalid,
    );

    // Ending the screen ends its audio.
    let before = f.h.world.routing().len();
    f.h.ok(
        f.actor,
        Body::UnpublishTrack(v2::UnpublishTrack { track_id: screen.0 }),
    );
    assert_eq!(f.h.world.routing().len(), before - 2);
    // Somebody else's track is not found.
    let voice =
        f.h.mirror(f.target)
            .tracks
            .values()
            .find(|track| track.kind == v2::TrackKind::Voice as i32)
            .expect("the actor's voice track")
            .id;
    f.h.refused(
        f.target,
        Body::UnpublishTrack(v2::UnpublishTrack { track_id: voice }),
        StatusCode::NotFound,
    );
    f.h.check();
    let _ = TrackId(voice);
}

#[test]
fn the_server_holds_a_bounded_number_of_roles_and_channels() {
    let (mut h, owner) = Harness::open();
    let bound = parties_server::bounds::MAX_ROLES;
    let existing = h.durable().roles.len();
    for index in existing..bound {
        h.create_role(owner, &format!("Role {index}"), Permissions::EMPTY);
    }
    h.refused(
        owner,
        Body::CreateRole(v2::CreateRole {
            name: "One too many".to_owned(),
            ..Default::default()
        }),
        StatusCode::LimitExceeded,
    );
    h.check();

    let bound = parties_server::bounds::MAX_CHANNELS;
    let existing = h.durable().channels.len();
    for index in existing..bound {
        h.create_channel(
            owner,
            v2::ChannelKind::Text,
            &format!("channel-{index}"),
            None,
        );
    }
    h.refused(
        owner,
        Body::CreateChannel(v2::CreateChannel {
            kind: v2::ChannelKind::Text as i32,
            name: "one-too-many".to_owned(),
            ..Default::default()
        }),
        StatusCode::LimitExceeded,
    );
    // A snapshot with every role and every channel still fits.
    h.join(2, "Late");
    h.check();
}

// ----------------------------------------------------------------------
// Revisions, validation, the edges of the gate
// ----------------------------------------------------------------------

#[test]
fn an_update_based_on_an_old_revision_gets_the_current_value() {
    let mut f = fixture();
    let stale_channel = Body::UpdateChannel(v2::UpdateChannel {
        channel_id: f.text.0,
        base_revision: f.h.revision(f.text) + 5,
        name: Some("late".to_owned()),
        ..Default::default()
    });
    let response = f.h.request(f.owner, stale_channel);
    assert_eq!(code(&response), StatusCode::Conflict);
    match response.payload {
        Some(Payload::UpdateChannel(result)) => {
            let channel = result.channel.expect("the current channel");
            assert_eq!(channel.name, "general");
            assert_eq!(channel.revision, f.h.revision(f.text));
        }
        other => panic!("the conflict carries the channel, not {other:?}"),
    }

    let stale_role = Body::UpdateRole(v2::UpdateRole {
        role_id: f.low.0,
        base_revision: 0,
        name: Some("late".to_owned()),
        ..Default::default()
    });
    let response = f.h.request(f.owner, stale_role);
    assert_eq!(code(&response), StatusCode::Conflict);
    assert!(matches!(response.payload, Some(Payload::UpdateRole(result))
        if result.role.as_ref().is_some_and(|role| role.name == "Low")));

    let stale_settings = Body::UpdateServerSettings(v2::UpdateServerSettings {
        base_revision: 0,
        name: Some("late".to_owned()),
        ..Default::default()
    });
    let response = f.h.request(f.owner, stale_settings);
    assert_eq!(code(&response), StatusCode::Conflict);
    assert!(
        matches!(response.payload, Some(Payload::UpdateServerSettings(result))
        if result.settings.as_ref().is_some_and(|settings| settings.name == "Parties"))
    );

    for body in [
        f.role_overwrite(f.text, f.low, Permissions::SPEAK),
        Body::DeleteOverwrite(v2::DeleteOverwrite {
            channel_id: f.text.0,
            base_revision: f.h.revision(f.text),
            target: Some(v2::delete_overwrite::Target::RoleId(f.low.0)),
        }),
        Body::SyncChannelPermissions(v2::SyncChannelPermissions {
            channel_id: f.child.0,
            base_revision: f.h.revision(f.child),
        }),
    ] {
        let mut stale = body;
        match &mut stale {
            Body::SetOverwrite(request) => request.base_revision += 1,
            Body::DeleteOverwrite(request) => request.base_revision += 1,
            Body::SyncChannelPermissions(request) => request.base_revision += 1,
            _ => unreachable!(),
        }
        let response = f.h.request(f.owner, stale);
        assert_eq!(code(&response), StatusCode::Conflict);
        assert!(
            response.payload.is_some(),
            "the conflict carries the channel"
        );
    }
    f.h.check();
}

#[test]
fn values_that_fail_validation_are_refused_as_invalid_and_name_the_field() {
    let mut f = fixture();
    let cases: Vec<(Body, &str)> = vec![
        (
            Body::CreateChannel(v2::CreateChannel {
                kind: v2::ChannelKind::Text as i32,
                name: "  ".to_owned(),
                ..Default::default()
            }),
            "name",
        ),
        (
            Body::CreateChannel(v2::CreateChannel {
                kind: 9,
                name: "x".to_owned(),
                ..Default::default()
            }),
            "kind",
        ),
        (
            Body::CreateChannel(v2::CreateChannel {
                kind: v2::ChannelKind::Category as i32,
                parent_id: f.category.0,
                name: "nested".to_owned(),
                ..Default::default()
            }),
            "parent_id",
        ),
        (
            Body::CreateChannel(v2::CreateChannel {
                kind: v2::ChannelKind::Text as i32,
                parent_id: f.text.0,
                name: "under a channel".to_owned(),
                ..Default::default()
            }),
            "parent_id",
        ),
        (
            Body::CreateChannel(v2::CreateChannel {
                kind: v2::ChannelKind::Text as i32,
                name: "slow".to_owned(),
                slow_mode_seconds: 100_000,
                ..Default::default()
            }),
            "slow_mode_seconds",
        ),
        (
            Body::CreateRole(v2::CreateRole {
                name: "a\u{202e}b".to_owned(),
                ..Default::default()
            }),
            "name",
        ),
        (
            Body::CreateRole(v2::CreateRole {
                name: "Colour".to_owned(),
                color: 0x0100_0000,
                ..Default::default()
            }),
            "color",
        ),
        (
            Body::CreateRole(v2::CreateRole {
                name: "Mask".to_owned(),
                permissions: 1 << 63,
                ..Default::default()
            }),
            "mask",
        ),
        (
            Body::UpdateProfile(v2::UpdateProfile {
                display_name: Some("x".repeat(33)),
                picture_sha512: None,
            }),
            "display_name",
        ),
        (
            Body::UpdateProfile(v2::UpdateProfile {
                display_name: None,
                picture_sha512: Some(Bytes::from_static(&[1, 2, 3])),
            }),
            "picture_sha512",
        ),
        (
            Body::JoinVoice(v2::JoinVoice {
                channel_id: f.text.0,
                ..Default::default()
            }),
            "channel_id",
        ),
        (
            Body::JoinVoice(v2::JoinVoice {
                channel_id: f.voice.0,
                decode_codecs: vec![42],
                ..Default::default()
            }),
            "decode_codecs",
        ),
        (
            Body::ReorderRoles(v2::ReorderRoles {
                role_ids: vec![f.low.0, f.low.0],
            }),
            "role_ids",
        ),
        (
            Body::UpdateServerSettings(v2::UpdateServerSettings {
                base_revision: f.h.durable().settings.revision,
                join_policy: Some(0),
                ..Default::default()
            }),
            "join_policy",
        ),
        (
            Body::UpdateServerSettings(v2::UpdateServerSettings {
                base_revision: f.h.durable().settings.revision,
                // Where the server says who joined: a text channel.
                default_channel_id: Some(f.voice.0),
                ..Default::default()
            }),
            "default_channel_id",
        ),
        (
            Body::UpdateServerSettings(v2::UpdateServerSettings {
                base_revision: f.h.durable().settings.revision,
                join_password: Some(v2::JoinPassword {
                    kdf: Some(v2::PasswordKdf {
                        algorithm: v2::KdfAlgorithm::Argon2id as i32,
                        salt: Bytes::from_static(&[1; 16]),
                        memory_kib: 8,
                        iterations: 1,
                        parallelism: 1,
                    }),
                    key: Bytes::from_static(&[2; 32]),
                }),
                ..Default::default()
            }),
            "join_password",
        ),
    ];
    let before = f.h.durable().clone();
    for (body, field) in cases {
        let status = f.h.refused(f.owner, body, StatusCode::Invalid);
        assert!(
            status.message.contains(field),
            "the refusal names {field}: {}",
            status.message
        );
    }
    assert_eq!(f.h.durable(), &before, "nothing was changed");
    f.h.check();
}

#[test]
fn what_the_server_does_not_carry_out_is_unsupported() {
    let mut f = fixture();
    // A request of a later version decodes to a frame without a body.
    let handled = f.h.world.handle(
        f.actor.session,
        v2::ClientFrame {
            request_id: 7,
            reason: String::new(),
            body: None,
        },
        f.h.now,
    );
    assert_eq!(handled.response.request_id, 7);
    assert_eq!(code(&handled.response), StatusCode::Unsupported);
    assert!(handled.outcome.is_empty());

    // The flag that promises hardware keys cannot be set while the server
    // does not verify them.
    f.h.refused(
        f.owner,
        Body::CreateRole(v2::CreateRole {
            name: "Vault".to_owned(),
            requires_hardware_key: true,
            ..Default::default()
        }),
        StatusCode::Unsupported,
    );
    let base_revision = f.h.durable().roles[&f.low].revision;
    f.h.refused(
        f.owner,
        Body::UpdateRole(v2::UpdateRole {
            role_id: f.low.0,
            base_revision,
            requires_hardware_key: Some(true),
            ..Default::default()
        }),
        StatusCode::Unsupported,
    );
    // And neither can a hardware key be linked.
    f.h.refused(
        f.actor,
        Body::LinkKey(v2::LinkKey {
            key: Some(v2::IdentityKey {
                algorithm: v2::KeyAlgorithm::WebauthnEs256 as i32,
                public_key: Bytes::from_static(&[4; 65]),
            }),
            ..Default::default()
        }),
        StatusCode::Unsupported,
    );
    f.h.check();
}

#[test]
fn a_session_the_world_does_not_know_gets_no_request_through() {
    let mut f = fixture();
    let ghost = Client {
        seed: 9,
        session: parties_proto::ids::SessionId(1),
        user: f.actor.user,
    };
    let before = f.h.durable().clone();
    f.h.refused(
        ghost,
        Body::CreateRole(v2::CreateRole {
            name: "Ghost".to_owned(),
            ..Default::default()
        }),
        StatusCode::FailedPrecondition,
    );
    assert_eq!(f.h.durable(), &before);
    // The same after the session ended.
    let actor = f.actor;
    f.h.disconnect(actor);
    let before = f.h.durable().clone();
    let handled = f.h.world.handle(
        actor.session,
        v2::ClientFrame {
            request_id: 1,
            reason: String::new(),
            body: Some(Body::ListKeys(v2::ListKeys {})),
        },
        f.h.now,
    );
    assert_eq!(code(&handled.response), StatusCode::FailedPrecondition);
    assert_eq!(f.h.durable(), &before);
}

// ----------------------------------------------------------------------
// Keys
// ----------------------------------------------------------------------

#[test]
fn a_key_is_linked_with_a_proof_for_this_connection_and_the_last_key_stays() {
    let mut f = fixture();
    let list = |h: &mut Harness, client: Client| match h.ok(client, Body::ListKeys(v2::ListKeys {}))
    {
        Some(Payload::ListKeys(result)) => result.keys,
        other => panic!("not a list of keys: {other:?}"),
    };
    let keys = list(&mut f.h, f.actor);
    assert_eq!(keys.len(), 1);
    assert!(keys[0].current);
    assert_eq!(keys[0].last_used_at_ms, f.h.now.0);

    // A proof made by another key, or for another connection, or for
    // another server, does not verify.
    let good = f.link_key_request(SPARE_KEY);
    let Body::LinkKey(good_request) = &good else {
        unreachable!()
    };
    let mut wrong_key = good_request.clone();
    wrong_key.key = Some(identity_key(51));
    f.h.refused(f.actor, Body::LinkKey(wrong_key), StatusCode::Invalid);
    f.h.refused(f.target, good.clone(), StatusCode::Invalid);
    let mut short = good_request.clone();
    short.proof = Bytes::from_static(&[0; 10]);
    f.h.refused(f.actor, Body::LinkKey(short), StatusCode::Invalid);

    f.h.ok(f.actor, good.clone());
    // A key belongs to one account.
    f.h.refused(f.actor, good, StatusCode::Conflict);
    let keys = list(&mut f.h, f.actor);
    assert_eq!(keys.len(), 2);
    assert_eq!(keys[1].label, "spare");
    assert!(!keys[1].current);
    // A member's own keys are not the audit log's business.
    assert!(
        f.h.world
            .storage()
            .audit_log(100)
            .expect("audit log")
            .iter()
            .all(|entry| entry.actor != Some(f.actor.user)),
    );

    // The linked key signs in as the same member.
    let spare = f.h.join(SPARE_KEY, "Actor");
    assert_eq!(spare.user, f.actor.user);
    assert!(list(&mut f.h, spare)[1].current);

    // Removing a key closes the other sessions that signed in with it.
    f.h.ok(
        f.actor,
        Body::UnlinkKey(v2::UnlinkKey {
            key: Some(identity_key(SPARE_KEY)),
        }),
    );
    assert_eq!(
        f.h.closed,
        [(
            spare.session,
            parties_proto::codes::CloseCode::SessionReplaced
        )]
    );
    assert_eq!(f.h.world.user_of_key(&public_key(SPARE_KEY)), None);
    // The last key cannot be removed, and a key of someone else is not
    // found.
    f.h.refused(
        f.actor,
        Body::UnlinkKey(v2::UnlinkKey {
            key: Some(identity_key(f.actor.seed)),
        }),
        StatusCode::FailedPrecondition,
    );
    f.h.refused(
        f.actor,
        Body::UnlinkKey(v2::UnlinkKey {
            key: Some(identity_key(f.target.seed)),
        }),
        StatusCode::NotFound,
    );
    f.h.check();
}

/// Finding C-3: the key the configuration names as the owner's cannot be
/// unlinked, and the refusal names the setting the host changes first.
/// Where the configuration names no key, the same key goes as any other.
#[test]
fn the_key_the_configuration_names_cannot_be_unlinked() {
    let mut f = fixture();
    // The owner links a second key, so that the configured one is not the
    // last of the account.
    let owner = f.owner;
    f.actor = owner;
    let link = f.link_key_request(SPARE_KEY);
    f.h.ok(owner, link);

    let configured = Body::UnlinkKey(v2::UnlinkKey {
        key: Some(identity_key(common::OWNER_SEED)),
    });
    let status =
        f.h.refused(owner, configured.clone(), StatusCode::FailedPrecondition);
    assert_eq!(status.message, parties_server::world::CONFIGURED_OWNER_KEY);
    assert!(
        status.message.contains("`key` under `[owner]`")
            && status.message.contains("PARTIES_OWNER_KEY"),
        "the refusal names the setting: {}",
        status.message
    );
    assert_eq!(
        f.h.world.user_of_key(&public_key(common::OWNER_SEED)),
        Some(owner.user)
    );
    f.h.check();

    // The host removes the line: the key is a key like any other.
    let mut config = f.h.world.config().clone();
    config.owner_key = None;
    let mut h = f.h.restart_with(config);
    let owner = h.join(SPARE_KEY, "Owner");
    assert_eq!(h.durable().owner, Some(owner.user));
    h.ok(owner, configured);
    assert_eq!(h.world.user_of_key(&public_key(common::OWNER_SEED)), None);
    h.check();
}

// ----------------------------------------------------------------------
// The audit log
// ----------------------------------------------------------------------

#[test]
fn the_audit_log_records_what_changed_and_never_a_secret() {
    let mut f = fixture();
    let newest = |h: &Harness| h.world.storage().audit_log(1).expect("audit log").remove(0);

    // Before and after values of what changed, and only of that.
    let base_revision = f.h.durable().roles[&f.low].revision;
    f.h.request_with_reason(
        f.owner,
        Body::UpdateRole(v2::UpdateRole {
            role_id: f.low.0,
            base_revision,
            name: Some("Lowest".to_owned()),
            permissions: Some(Permissions::SPEAK.bits()),
            ..Default::default()
        }),
        "  tidy up\n",
    );
    let entry = newest(&f.h);
    assert_eq!(entry.action, AuditAction::RoleUpdated);
    assert_eq!(
        entry.target_name, "Low",
        "the name the role had when the entry was written"
    );
    assert_eq!(entry.actor, Some(f.owner.user));
    assert_eq!(
        entry.target,
        parties_server::audit::AuditTarget::Role(f.low)
    );
    assert_eq!(entry.reason, "tidy up", "the reason is stored trimmed");
    let fields: Vec<(&str, &str, &str)> = entry
        .changes
        .iter()
        .map(|change| {
            (
                change.field.as_str(),
                change.before.as_str(),
                change.after.as_str(),
            )
        })
        .collect();
    let speak = Permissions::SPEAK.bits().to_string();
    assert_eq!(
        fields,
        [
            ("name", "Low", "Lowest"),
            ("permissions", "0", speak.as_str())
        ]
    );
    // The identifier of an entry says when it was written.
    let written = parties_proto::ids::TimeSortableId::from_raw(entry.id.0)
        .expect("an identifier")
        .unix_ms();
    assert_eq!(written, f.h.now.0);

    // A request that changes nothing writes nothing.
    let entries = audit_len(&f.h);
    let base_revision = f.h.durable().roles[&f.low].revision;
    f.h.ok(
        f.owner,
        Body::UpdateRole(v2::UpdateRole {
            role_id: f.low.0,
            base_revision,
            name: Some("Lowest".to_owned()),
            ..Default::default()
        }),
    );
    assert_eq!(audit_len(&f.h), entries);
    assert_eq!(
        f.h.durable().roles[&f.low].revision,
        base_revision,
        "and no revision"
    );

    // A secret is recorded as changed, never by value.
    let key = [0xC7u8; 32];
    let base_revision = f.h.durable().settings.revision;
    f.h.ok(
        f.owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision,
            join_password: Some(v2::JoinPassword {
                kdf: Some(v2::PasswordKdf {
                    algorithm: v2::KdfAlgorithm::Argon2id as i32,
                    salt: Bytes::from_static(&[5; 16]),
                    memory_kib: 19 * 1024,
                    iterations: 2,
                    parallelism: 1,
                }),
                key: Bytes::copy_from_slice(&key),
            }),
            name: Some("Renamed".to_owned()),
            ..Default::default()
        }),
    );
    let entry = newest(&f.h);
    assert_eq!(entry.action, AuditAction::ServerUpdated);
    let password = entry
        .changes
        .iter()
        .find(|change| change.field == "join_password")
        .expect("the change of the password is recorded");
    assert!(password.secret, "the entry says that it changed");
    assert_eq!(
        (password.before.as_str(), password.after.as_str()),
        ("", ""),
        "and never to what"
    );
    let printed = format!("{entry:?}");
    assert!(!printed.contains("199") && !printed.to_lowercase().contains("c7c7"));
    // Nor do members ever get it: the settings only say that one is set.
    let settings = &f.h.mirror(f.actor).settings;
    assert!(settings.join_password_set);
    f.h.check();
}

#[test]
fn an_account_holds_a_bounded_number_of_keys() {
    let mut f = fixture();
    let bound = parties_server::bounds::MAX_KEYS_PER_ACCOUNT;
    // The account has the key it signed in with; the rest are linked.
    for seed in 51..51 + u8::try_from(bound - 1).expect("a small bound") {
        let link = f.link_key_request(seed);
        f.h.ok(f.actor, link);
    }
    assert_eq!(f.h.durable().members[&f.actor.user].keys.len(), bound);
    let one_more = f.link_key_request(90);
    f.h.refused(f.actor, one_more, StatusCode::LimitExceeded);
    f.h.check();
}
