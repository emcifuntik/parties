//! Who ranks above whom, and what that lets the user do to a member.

use parties_perm::Permissions;
use parties_proto::v2;

use super::PartyData;
use crate::model::MemberActions;

impl PartyData {
    /// The rank of a member among those who are not the owner: the highest
    /// position among their roles, 0 with only `everyone`.
    fn rank(&self, member: Option<&v2::Member>) -> u32 {
        member
            .and_then(|member| self.top_role(member))
            .map_or(0, |role| role.position)
    }

    /// Whether the user outranks `member` (rules H1, H5 and H7 of the
    /// permissions): nobody outranks the owner or themselves, the owner
    /// outranks everybody else, and anybody else needs a strictly higher
    /// rank. Administrators are bound by it too.
    pub fn outranks(&self, member: &v2::Member) -> bool {
        if member.user_id == self.owner_id || member.user_id == self.user_id {
            return false;
        }
        self.owned() || self.rank(self.member(self.user_id)) > self.rank(Some(member))
    }

    /// What the user may do to `member`, as far as the session can tell:
    /// to themselves, change their own nickname; to anybody they outrank,
    /// what their permissions allow. Whether they can be moved is not said
    /// here: it depends on the rooms. The party checks again.
    pub fn actions_on(&self, member: &v2::Member) -> MemberActions {
        if member.user_id == self.user_id {
            return MemberActions {
                nickname: self.may(Permissions::CHANGE_NICKNAME),
                ..MemberActions::default()
            };
        }
        let below = self.outranks(member);
        MemberActions {
            roles: below && self.may(Permissions::MANAGE_ROLES),
            nickname: below && self.may(Permissions::MANAGE_NICKNAMES),
            mute: below && self.may(Permissions::MUTE_MEMBERS),
            kick: below && self.may(Permissions::KICK_MEMBERS),
            ban: below && self.may(Permissions::BAN_MEMBERS),
            moves: false,
        }
    }
}
