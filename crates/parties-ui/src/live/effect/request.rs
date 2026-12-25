//! What the window asks a party for.

use parties_proto::v2;

/// The requests the window sends: the messages of the schema.
#[derive(Clone, Debug, PartialEq)]
pub enum PartyRequest {
    SetPresence(v2::SetPresence),
    SetNickname(v2::SetNickname),
    UpdateProfile(v2::UpdateProfile),
    CreateChannel(v2::CreateChannel),
    UpdateChannel(v2::UpdateChannel),
    DeleteChannel(v2::DeleteChannel),
    SetOverwrite(v2::SetOverwrite),
    DeleteOverwrite(v2::DeleteOverwrite),
    CreateRole(v2::CreateRole),
    UpdateRole(v2::UpdateRole),
    DeleteRole(v2::DeleteRole),
    RevokeRole(v2::RevokeRole),
    AssignRole(v2::AssignRole),
    ReorderRoles(v2::ReorderRoles),
    ReorderChannels(v2::ReorderChannels),
    KickMember(v2::KickMember),
    BanMember(v2::BanMember),
    UnbanMember(v2::UnbanMember),
    ServerMute(v2::ServerMute),
    MoveMember(v2::MoveMember),
    /// Boxed: it is several times the size of the other requests.
    UpdateServerSettings(Box<v2::UpdateServerSettings>),
    CreateJoinCode(v2::CreateJoinCode),
    RevokeJoinCode(v2::RevokeJoinCode),
    FetchServerStats(v2::FetchServerStats),
}
