//! The request gate: what every request needs before it touches state
//! (`docs/rust-rewrite/05-permissions-and-roles.md` section 7.1).
//!
//! [`requirement`] is one exhaustive `match` over the request types of the
//! wire schema: a request added to the schema does not compile until it has
//! an arm here. A requirement names where the permission is evaluated
//! ([`Place`]), which bits are needed, and which hierarchy check applies.
//! The world resolves it against its state, calls the permission engine and
//! hands the handler a proof that the check was made; no handler can be
//! reached without one.
//!
//! Some rules need more than a requirement can say: "no escalation" on the
//! masks a request carries, the rank rules of assigning a role, a user limit
//! that a permission lifts, a permission that depends on whose message it
//! is. The handler of the request applies those, always through a function
//! of `parties-perm`. The table in the documentation of [`requirement`]
//! lists them.
//!
//! The catalogue of requests itself is the wire schema's:
//! [`RequestKind`] is `parties_proto::request::RequestKind`, with the name,
//! the area, the rate class and the kind of stream of every request. This
//! module adds the two things only the server knows: whether a request
//! writes an audit entry ([`is_administrative`]) and which requests the
//! connection task has a hand in ([`served_by_connection`],
//! [`completed_by_connection`]).

use parties_perm::{ChannelId, Denied, Hierarchy, Permissions, RoleId, Rule, UserId};
use parties_proto::ids::MessageId;
use parties_proto::v2::{self, HierarchyRule, Status, StatusCode, client_frame::Body};

pub use parties_proto::request::{Area, RequestKind};

/// Whether a request is administrative: carried out, it writes one entry to
/// the audit log, with the reason of its frame
/// (`docs/rust-rewrite/07-server-management.md` sections 5 and 6).
///
/// `LeaveServer` is administrative although it is the member's own: a member who
/// leaves is on record, as one who is removed is.
///
/// Two requests are administrative only when they act on someone else, as
/// the wire schema's audit actions say: `SetNickname` (one's own nickname
/// is not logged) and `DeleteMessage` (one's own message is not). A request
/// that changes nothing writes nothing.
#[must_use]
pub const fn is_administrative(kind: RequestKind) -> bool {
    match kind {
        RequestKind::DeleteMessage | RequestKind::PinMessage | RequestKind::UnpinMessage => true,
        RequestKind::UpdateServerSettings
        | RequestKind::CreateJoinCode
        | RequestKind::RevokeJoinCode
        | RequestKind::LeaveServer => true,
        RequestKind::FetchServerStats => false,
        _ => matches!(
            kind.area(),
            Area::Moderation | Area::Structure | Area::Roles
        ),
    }
}

/// Whether the connection task answers the request itself, without the
/// world: `LinkReport` reports what the transport measures on that
/// connection. The world answers such a request with `UNSUPPORTED`.
#[must_use]
pub const fn served_by_connection(kind: RequestKind) -> bool {
    matches!(kind, RequestKind::LinkReport)
}

/// Whether the connection task adds to the world's answer before it sends
/// it: the result of `FetchServerStats` leaves the world with the figures
/// the world knows, and the network part fills in the ones only it knows
/// (`unauthenticated_connections`, `ingress_bps`, `egress_bps`).
#[must_use]
pub const fn completed_by_connection(kind: RequestKind) -> bool {
    matches!(kind, RequestKind::FetchServerStats)
}

/// Where the permissions of a requirement are evaluated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    /// Server-wide.
    Server,
    /// In this channel. A channel that does not exist, or that the member
    /// may not view, refuses the request with `NOT_FOUND`: the two cases
    /// look the same.
    Channel(ChannelId),
    /// In the channel that holds this message. A message that does not
    /// exist, or whose channel the member may not view, is `NOT_FOUND`.
    Message(MessageId),
    /// In the voice channel the session is in. A session that is in none
    /// is refused with `FAILED_PRECONDITION`.
    VoiceChannel,
    /// In every voice channel a session of this member is in; server-wide
    /// when the member is in none. A member that does not exist is
    /// `NOT_FOUND`.
    VoiceOf(UserId),
}

/// What a request needs before its handler runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Requirement {
    /// The request type.
    pub kind: RequestKind,
    /// Where the permissions are evaluated.
    pub place: Place,
    /// The permissions the member must hold there, all of them.
    pub all_of: Permissions,
    /// The hierarchy check on the target the request names (rules H2 and
    /// H5). The handler applies the rules a request needs beyond it.
    pub hierarchy: Hierarchy,
}

impl Requirement {
    /// The same requirement with rule H5 against a member: the member has
    /// to rank strictly below the actor.
    const fn over(mut self, user: u64) -> Self {
        self.hierarchy = Hierarchy::TargetMember(UserId(user));
        self
    }

    /// The same requirement with rule H2 against a role.
    const fn over_role(mut self, role: u64) -> Self {
        self.hierarchy = Hierarchy::TargetRole(RoleId(role));
        self
    }
}

const fn at(kind: RequestKind, place: Place, all_of: Permissions) -> Requirement {
    Requirement {
        kind,
        place,
        all_of,
        hierarchy: Hierarchy::None,
    }
}

const fn server(kind: RequestKind, all_of: Permissions) -> Requirement {
    at(kind, Place::Server, all_of)
}

const fn channel(kind: RequestKind, channel: u64, all_of: Permissions) -> Requirement {
    at(kind, Place::Channel(ChannelId(channel)), all_of)
}

const fn message(kind: RequestKind, message: u64, all_of: Permissions) -> Requirement {
    at(kind, Place::Message(MessageId(message)), all_of)
}

const fn voice_of(kind: RequestKind, user: u64, all_of: Permissions) -> Requirement {
    at(kind, Place::VoiceOf(UserId(user)), all_of).over(user)
}

/// A category by its id on the wire, where 0 stands for the top level.
const fn parent_place(parent_id: u64) -> Place {
    if parent_id == 0 {
        Place::Server
    } else {
        Place::Channel(ChannelId(parent_id))
    }
}

/// The permission a track of this kind needs in the voice channel. A voice
/// track needs none to be published: whether it is forwarded depends on
/// `Speak`, continuously, through the routing table. An unknown kind needs
/// nothing here and is refused as invalid by the handler.
const fn publish_permission(kind: i32) -> Permissions {
    if kind == v2::TrackKind::Screen as i32 || kind == v2::TrackKind::ScreenAudio as i32 {
        Permissions::STREAM_SCREEN
    } else if kind == v2::TrackKind::Camera as i32 {
        Permissions::STREAM_CAMERA
    } else if kind == v2::TrackKind::AuxAudio as i32 {
        Permissions::USE_AUX_AUDIO
    } else {
        Permissions::EMPTY
    }
}

/// What reading the chat of a channel needs.
const READ_CHAT: Permissions = Permissions::VIEW_CHANNEL.union(Permissions::READ_MESSAGE_HISTORY);

/// What a request needs. The `match` is exhaustive on purpose: a new
/// request type must add an arm.
///
/// | Request | Place | Permissions | Applied by the handler |
/// |---|---|---|---|
/// | `UpdateProfile`, `SetPresence`, `ListKeys`, `LinkKey`, `UnlinkKey` | Server | none: the member's own profile and keys | Proof of the new key; the last key stays |
/// | `LeaveServer` | Server | none: the member's own membership | The owner cannot leave while owner |
/// | `LinkReport` | Server | none | Answered by the connection task |
/// | `JoinVoice` | Channel | `ViewChannel`, `Connect` | User limit unless `BypassUserLimit` |
/// | `LeaveVoice`, `SetVoiceState` | Server | none | Needs a voice channel where it says so |
/// | `PublishTrack` | Voice channel | `StreamScreen`, `StreamCamera` or `UseAuxAudio`, by kind; none for voice | Role limits |
/// | `UpdateTrack`, `UnpublishTrack` | Voice channel | none | Own track only; role limits |
/// | `Subscribe`, `Unsubscribe` | Voice channel | none | The track is in that channel |
/// | `SendMessage` | Channel | `SendMessages` | `AttachFiles` with attachments; `ReadMessageHistory` for a reply; `MentionEveryone` for everyone or a role that is not mentionable; slow mode unless `BypassSlowMode` |
/// | `EditMessage` | Channel of the message | `SendMessages` | Own message only; the mention rule of `SendMessage` |
/// | `DeleteMessage` | Channel of the message | none for one's own | `ManageMessages` for someone else's |
/// | `AddReaction` | Channel of the message | none | `AddReactions` for an emoji the message does not have yet; otherwise `AddReactions` or `SendMessages` |
/// | `RemoveReaction` | Channel of the message | none for one's own | `ManageMessages` for someone else's |
/// | `PinMessage`, `UnpinMessage` | Channel of the message | `PinMessages` | 50 pins a channel |
/// | `AckRead` | Channel | none | |
/// | `Typing` | Channel | `SendMessages` | |
/// | `BeginUpload` | Channel | `AttachFiles` | Role limits: upload size, daily quota; the file store's quota; ten uploads a member |
/// | `KickMember` | Server | `KickMembers`, H5 | |
/// | `BanMember` | Server | `BanMembers`; H5 | |
/// | `UnbanMember` | Server | `BanMembers` | |
/// | `TimeoutMember` | Server | `TimeoutMembers`, H5 | At most 28 days |
/// | `SetNickname` | Server | One's own: `ChangeNickname`. Someone else's: `ManageNicknames`, H5 | |
/// | `RemovePicture` | Server | `ManageNicknames`, H5 | |
/// | `ServerMute`, `ServerDeafen`, `DisconnectMember` | The member's voice channels | `MuteMembers`, `DeafenMembers`, `DisconnectMembers`; H5 | |
/// | `MoveMember` | The member's voice channels | `MoveMembers`, H5 | `ViewChannel` and `Connect` in the destination, for the actor and for the member |
/// | `CreateChannel` | Parent category, or server | `ManageChannels` | The overwrites it carries: what `SetOverwrite` needs, but for masks of `ViewChannel` alone, which leave the other bits of the category's |
/// | `ReorderChannels` | Parent category, or server | `ManageChannels` | |
/// | `UpdateChannel`, `DeleteChannel` | Channel | `ManageChannels` | Moving: `ManageChannels` in the destination too |
/// | `SetOverwrite`, `DeleteOverwrite`, `SyncChannelPermissions` | Channel | `ManageRoles` | H1, H4, H6, H7 through `check_set_overwrite` |
/// | `CreateRole` | Server | `ManageRoles` | H2, H4, H8 |
/// | `UpdateRole` | Server | `ManageRoles`, role below the actor (H2) | H4 |
/// | `DeleteRole` | Server | `ManageRoles`, role below the actor (H2) | H8 |
/// | `ReorderRoles` | Server | `ManageRoles` | H2, H8 for every role that moves |
/// | `AssignRole` | Server | `ManageRoles` | H1, H3, H4, H7, H8 |
/// | `RevokeRole` | Server | `ManageRoles` | H1, H3, H7, H8 |
/// | `UpdateServerSettings` | Server | `ManageServer` | Ceilings of the host |
/// | `CreateJoinCode` | Server | `CreateJoinCodes` | `ManageJoinCodes` for more than one use; H3, H4 for the roles it grants |
/// | `RevokeJoinCode` | Server | none for one's own code | `ManageJoinCodes` for someone else's |
/// | `FetchServerStats` | Server | `ManageServer` | |
/// | `FetchHistory`, `FetchPins` | Channel | `ViewChannel`, `ReadMessageHistory` | |
/// | `SearchMessages` | Channel when it names one, else server | `ViewChannel`, `ReadMessageHistory` in the channel; none server-wide | Searches only the channels where the member holds both |
/// | `ListMembers`, `FetchPicture` | Server | none: every member may ask | |
/// | `FetchTrackPreview` | The session's voice channel | none: who may subscribe to a track may fetch its preview | The handler refuses what `Subscribe` refuses |
/// | `ListBans` | Server | `BanMembers` | |
/// | `ListJoinCodes` | Server | none for one's own codes | Without `ManageJoinCodes` only one's own are listed |
/// | `FetchAuditLog` | Server | `ViewAuditLog` | |
#[must_use]
pub fn requirement(body: &Body) -> Requirement {
    use RequestKind as K;
    match body {
        Body::UpdateProfile(_) => server(K::UpdateProfile, Permissions::EMPTY),
        Body::SetPresence(_) => server(K::SetPresence, Permissions::EMPTY),
        Body::LinkReport(_) => server(K::LinkReport, Permissions::EMPTY),
        Body::ListKeys(_) => server(K::ListKeys, Permissions::EMPTY),
        Body::LinkKey(_) => server(K::LinkKey, Permissions::EMPTY),
        Body::UnlinkKey(_) => server(K::UnlinkKey, Permissions::EMPTY),
        Body::LeaveServer(_) => server(K::LeaveServer, Permissions::EMPTY),

        Body::JoinVoice(request) => channel(
            K::JoinVoice,
            request.channel_id,
            Permissions::VIEW_CHANNEL.union(Permissions::CONNECT),
        ),
        Body::LeaveVoice(_) => server(K::LeaveVoice, Permissions::EMPTY),
        Body::SetVoiceState(_) => server(K::SetVoiceState, Permissions::EMPTY),
        Body::PublishTrack(request) => at(
            K::PublishTrack,
            Place::VoiceChannel,
            publish_permission(request.kind),
        ),
        Body::UpdateTrack(_) => at(K::UpdateTrack, Place::VoiceChannel, Permissions::EMPTY),
        Body::UnpublishTrack(_) => at(K::UnpublishTrack, Place::VoiceChannel, Permissions::EMPTY),
        Body::Subscribe(_) => at(K::Subscribe, Place::VoiceChannel, Permissions::EMPTY),
        Body::Unsubscribe(_) => at(K::Unsubscribe, Place::VoiceChannel, Permissions::EMPTY),

        Body::SendMessage(request) => channel(
            K::SendMessage,
            request.channel_id,
            Permissions::SEND_MESSAGES,
        ),
        Body::EditMessage(request) => message(
            K::EditMessage,
            request.message_id,
            Permissions::SEND_MESSAGES,
        ),
        Body::DeleteMessage(request) => {
            message(K::DeleteMessage, request.message_id, Permissions::EMPTY)
        }
        Body::AddReaction(request) => {
            message(K::AddReaction, request.message_id, Permissions::EMPTY)
        }
        Body::RemoveReaction(request) => {
            message(K::RemoveReaction, request.message_id, Permissions::EMPTY)
        }
        Body::PinMessage(request) => {
            message(K::PinMessage, request.message_id, Permissions::PIN_MESSAGES)
        }
        Body::UnpinMessage(request) => message(
            K::UnpinMessage,
            request.message_id,
            Permissions::PIN_MESSAGES,
        ),
        Body::AckRead(request) => channel(K::AckRead, request.channel_id, Permissions::EMPTY),
        Body::Typing(request) => channel(K::Typing, request.channel_id, Permissions::SEND_MESSAGES),
        Body::BeginUpload(request) => channel(
            K::BeginUpload,
            request.channel_id,
            Permissions::ATTACH_FILES,
        ),

        Body::KickMember(request) => {
            server(K::KickMember, Permissions::KICK_MEMBERS).over(request.user_id)
        }
        Body::BanMember(request) => {
            server(K::BanMember, Permissions::BAN_MEMBERS).over(request.user_id)
        }
        Body::UnbanMember(_) => server(K::UnbanMember, Permissions::BAN_MEMBERS),
        Body::TimeoutMember(request) => {
            server(K::TimeoutMember, Permissions::TIMEOUT_MEMBERS).over(request.user_id)
        }
        Body::SetNickname(request) => {
            if request.user_id == 0 {
                server(K::SetNickname, Permissions::CHANGE_NICKNAME)
            } else {
                server(K::SetNickname, Permissions::MANAGE_NICKNAMES).over(request.user_id)
            }
        }
        Body::ServerMute(request) => {
            voice_of(K::ServerMute, request.user_id, Permissions::MUTE_MEMBERS)
        }
        Body::ServerDeafen(request) => voice_of(
            K::ServerDeafen,
            request.user_id,
            Permissions::DEAFEN_MEMBERS,
        ),
        Body::MoveMember(request) => {
            voice_of(K::MoveMember, request.user_id, Permissions::MOVE_MEMBERS)
        }
        Body::DisconnectMember(request) => voice_of(
            K::DisconnectMember,
            request.user_id,
            Permissions::DISCONNECT_MEMBERS,
        ),
        Body::RemovePicture(request) => {
            server(K::RemovePicture, Permissions::MANAGE_NICKNAMES).over(request.user_id)
        }

        Body::CreateChannel(request) => at(
            K::CreateChannel,
            parent_place(request.parent_id),
            Permissions::MANAGE_CHANNELS,
        ),
        Body::UpdateChannel(request) => channel(
            K::UpdateChannel,
            request.channel_id,
            Permissions::MANAGE_CHANNELS,
        ),
        Body::DeleteChannel(request) => channel(
            K::DeleteChannel,
            request.channel_id,
            Permissions::MANAGE_CHANNELS,
        ),
        Body::ReorderChannels(request) => at(
            K::ReorderChannels,
            parent_place(request.parent_id),
            Permissions::MANAGE_CHANNELS,
        ),
        Body::SetOverwrite(request) => channel(
            K::SetOverwrite,
            request.channel_id,
            Permissions::MANAGE_ROLES,
        ),
        Body::DeleteOverwrite(request) => channel(
            K::DeleteOverwrite,
            request.channel_id,
            Permissions::MANAGE_ROLES,
        ),
        Body::SyncChannelPermissions(request) => channel(
            K::SyncChannelPermissions,
            request.channel_id,
            Permissions::MANAGE_ROLES,
        ),

        Body::CreateRole(_) => server(K::CreateRole, Permissions::MANAGE_ROLES),
        Body::UpdateRole(request) => {
            server(K::UpdateRole, Permissions::MANAGE_ROLES).over_role(request.role_id)
        }
        Body::DeleteRole(request) => {
            server(K::DeleteRole, Permissions::MANAGE_ROLES).over_role(request.role_id)
        }
        Body::ReorderRoles(_) => server(K::ReorderRoles, Permissions::MANAGE_ROLES),
        Body::AssignRole(_) => server(K::AssignRole, Permissions::MANAGE_ROLES),
        Body::RevokeRole(_) => server(K::RevokeRole, Permissions::MANAGE_ROLES),

        Body::UpdateServerSettings(_) => {
            server(K::UpdateServerSettings, Permissions::MANAGE_SERVER)
        }
        Body::CreateJoinCode(_) => server(K::CreateJoinCode, Permissions::CREATE_JOIN_CODES),
        Body::RevokeJoinCode(_) => server(K::RevokeJoinCode, Permissions::EMPTY),
        Body::FetchServerStats(_) => server(K::FetchServerStats, Permissions::MANAGE_SERVER),

        Body::FetchHistory(request) => channel(K::FetchHistory, request.channel_id, READ_CHAT),
        Body::SearchMessages(request) => {
            if request.channel_id == 0 {
                server(K::SearchMessages, Permissions::EMPTY)
            } else {
                channel(K::SearchMessages, request.channel_id, READ_CHAT)
            }
        }
        Body::FetchPins(request) => channel(K::FetchPins, request.channel_id, READ_CHAT),
        Body::ListMembers(_) => server(K::ListMembers, Permissions::EMPTY),
        Body::ListBans(_) => server(K::ListBans, Permissions::BAN_MEMBERS),
        Body::ListJoinCodes(_) => server(K::ListJoinCodes, Permissions::EMPTY),
        Body::FetchAuditLog(_) => server(K::FetchAuditLog, Permissions::VIEW_AUDIT_LOG),
        Body::FetchPicture(_) => server(K::FetchPicture, Permissions::EMPTY),
        // Who may watch a track may fetch its preview: the gate of
        // `Subscribe`.
        Body::FetchTrackPreview(_) => at(
            K::FetchTrackPreview,
            Place::VoiceChannel,
            Permissions::EMPTY,
        ),
    }
}

/// The hierarchy rule as the wire names it.
#[must_use]
pub const fn rule_to_wire(rule: Rule) -> HierarchyRule {
    match rule {
        Rule::H1 => HierarchyRule::H1,
        Rule::H2 => HierarchyRule::H2,
        Rule::H3 => HierarchyRule::H3,
        Rule::H4 => HierarchyRule::H4,
        Rule::H5 => HierarchyRule::H5,
        Rule::H6 => HierarchyRule::H6,
        Rule::H7 => HierarchyRule::H7,
        Rule::H8 => HierarchyRule::H8,
        Rule::H10 => HierarchyRule::H10,
    }
}

/// The status a client sees for a refusal of the permission engine, the one
/// place where a [`Denied`] becomes a wire status.
///
/// | Refusal | Code | Fields |
/// |---|---|---|
/// | A missing permission | `PERMISSION_DENIED` | `missing_permissions` |
/// | A hierarchy rule | `PERMISSION_DENIED` | `rule`; for H4 on a mask also the bits as `missing_permissions` |
/// | An overwrite that names a server-scope bit, or allows and denies one bit | `INVALID` | |
#[must_use]
pub fn status_of_denied(denied: &Denied) -> Status {
    let (code, missing) = match denied {
        Denied::MissingPermissions(missing) => (StatusCode::PermissionDenied, missing.bits()),
        Denied::PermissionEscalation(bits) => (StatusCode::PermissionDenied, bits.bits()),
        Denied::ServerScopeInOverwrite(_) | Denied::OverlappingOverwrite(_) => {
            (StatusCode::Invalid, 0)
        }
        Denied::OwnerIsTarget
        | Denied::RoleNotBelowActor
        | Denied::AssignedRoleNotBelowActor
        | Denied::AssignTargetNotBelowActor
        | Denied::LimitEscalation(_)
        | Denied::TargetNotBelowActor
        | Denied::ManageRolesRequired
        | Denied::OverwriteTargetNotBelowActor
        | Denied::EqualRank
        | Denied::EveryoneRole
        | Denied::OwnerCannotLeave => (StatusCode::PermissionDenied, 0),
    };
    Status {
        code: code as i32,
        message: denied.to_string(),
        retry_after_ms: 0,
        missing_permissions: missing,
        rule: denied
            .rule()
            .map_or(HierarchyRule::Unspecified, rule_to_wire) as i32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalogue_has_sixty_one_requests_and_the_bulk_ones_are_never_audited() {
        assert_eq!(RequestKind::ALL.len(), 61);
        for &kind in RequestKind::ALL {
            if kind.is_bulk() {
                assert!(!is_administrative(kind), "{}", kind.name());
            }
            if matches!(
                kind.area(),
                Area::Structure | Area::Roles | Area::Moderation
            ) {
                assert!(is_administrative(kind), "{}", kind.name());
            }
            if matches!(kind.area(), Area::Session | Area::Voice) {
                assert_eq!(
                    is_administrative(kind),
                    kind == RequestKind::LeaveServer,
                    "{}",
                    kind.name()
                );
            }
        }
        assert!(served_by_connection(RequestKind::LinkReport));
        assert!(completed_by_connection(RequestKind::FetchServerStats));
        let body = Body::JoinVoice(v2::JoinVoice::default());
        assert_eq!(requirement(&body).kind, RequestKind::JoinVoice);
    }

    #[test]
    fn a_refusal_names_its_rule_and_its_bits() {
        let status = status_of_denied(&Denied::MissingPermissions(Permissions::KICK_MEMBERS));
        assert_eq!(status.code, StatusCode::PermissionDenied as i32);
        assert_eq!(status.missing_permissions, Permissions::KICK_MEMBERS.bits());
        assert_eq!(status.rule, HierarchyRule::Unspecified as i32);

        let status = status_of_denied(&Denied::EqualRank);
        assert_eq!(status.code, StatusCode::PermissionDenied as i32);
        assert_eq!(status.rule, HierarchyRule::H7 as i32);

        let status = status_of_denied(&Denied::PermissionEscalation(Permissions::SPEAK));
        assert_eq!(status.rule, HierarchyRule::H4 as i32);
        assert_eq!(status.missing_permissions, Permissions::SPEAK.bits());

        let status = status_of_denied(&Denied::OverlappingOverwrite(Permissions::SPEAK));
        assert_eq!(status.code, StatusCode::Invalid as i32);
        assert_eq!(status.rule, HierarchyRule::Unspecified as i32);
    }

    #[test]
    fn the_permission_to_publish_depends_on_the_kind_of_track() {
        let publish = |kind: v2::TrackKind| {
            requirement(&Body::PublishTrack(v2::PublishTrack {
                kind: kind as i32,
                ..Default::default()
            }))
        };
        assert_eq!(publish(v2::TrackKind::Voice).all_of, Permissions::EMPTY);
        assert_eq!(
            publish(v2::TrackKind::Screen).all_of,
            Permissions::STREAM_SCREEN
        );
        assert_eq!(
            publish(v2::TrackKind::ScreenAudio).all_of,
            Permissions::STREAM_SCREEN
        );
        assert_eq!(
            publish(v2::TrackKind::Camera).all_of,
            Permissions::STREAM_CAMERA
        );
        assert_eq!(
            publish(v2::TrackKind::AuxAudio).all_of,
            Permissions::USE_AUX_AUDIO
        );
        assert_eq!(publish(v2::TrackKind::Voice).place, Place::VoiceChannel);
    }

    #[test]
    fn a_request_about_oneself_and_one_about_someone_else_need_different_things() {
        let nickname = |user_id| {
            requirement(&Body::SetNickname(v2::SetNickname {
                user_id,
                nickname: "x".to_owned(),
            }))
        };
        assert_eq!(nickname(0).all_of, Permissions::CHANGE_NICKNAME);
        assert_eq!(nickname(0).hierarchy, Hierarchy::None);
        assert_eq!(nickname(7).all_of, Permissions::MANAGE_NICKNAMES);
        assert_eq!(nickname(7).hierarchy, Hierarchy::TargetMember(UserId(7)));

        let ban = |user_id| {
            requirement(&Body::BanMember(v2::BanMember {
                user_id,
                ..Default::default()
            }))
        };
        assert_eq!(ban(7).hierarchy, Hierarchy::TargetMember(UserId(7)));

        let search = |channel_id| {
            requirement(&Body::SearchMessages(v2::SearchMessages {
                channel_id,
                ..Default::default()
            }))
        };
        assert_eq!(search(0).place, Place::Server);
        assert_eq!(search(4).place, Place::Channel(ChannelId(4)));
        assert_eq!(search(4).all_of, READ_CHAT);
    }
}
