//! The card of a member: who they are in this party, how loud they are for
//! the user, and what a moderator can do to them.

use super::{Avatar, MemberActions, MemberKey, Presence, RoleId, UserId};

/// The card that opens from a member of the members panel.
#[derive(Clone, Debug, PartialEq)]
pub struct ProfileCard {
    pub user: UserId,
    pub name: String,
    pub avatar: Avatar,
    pub presence: Presence,
    /// The card of the user themself: nothing to turn down, nobody to
    /// moderate.
    pub is_self: bool,
    /// The highest role they hold, shown next to the name.
    pub role: Option<RoleId>,
    /// "Online, in General".
    pub status: String,
    /// "14 Mar 2026".
    pub member_since: String,
    pub key: MemberKey,
    /// The short fingerprint of their key.
    pub fingerprint: String,
    /// How they came in: "Join code from tuxick".
    pub joined_with: String,
    /// How loud they are for the user, in percent. The slider of the card
    /// holds it.
    pub volume: i32,
    /// The user does not hear them, whatever the volume.
    pub muted_for_me: bool,
    /// A moderator muted them for everyone.
    pub server_muted: bool,
    /// What the user may do to them.
    pub actions: MemberActions,
}

impl ProfileCard {
    /// The loudest a member can be made for oneself, in percent.
    pub const VOLUME_MAX: i32 = 200;
}
