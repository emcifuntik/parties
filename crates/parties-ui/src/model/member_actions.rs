//! What the user may do to one member.

/// What the user may do to one member, as far as the permissions and the
/// rank the session mirrors tell: nothing to the owner, nor to a member of
/// the same rank or a higher one. The party checks again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemberActions {
    pub roles: bool,
    pub nickname: bool,
    pub mute: bool,
    /// Take them to another voice room, one of which would take them.
    pub moves: bool,
    pub kick: bool,
    pub ban: bool,
}

impl MemberActions {
    /// Everything: what an owner may do to anybody else.
    pub const ALL: Self = Self {
        roles: true,
        nickname: true,
        mute: true,
        moves: true,
        kick: true,
        ban: true,
    };

    /// Whether a menu of the Members page has anything to offer: a menu with
    /// no row is no menu.
    pub const fn any(self) -> bool {
        self.roles || self.nickname || self.mute || self.kick || self.ban
    }

    /// Whether any of the moderation, which removes or silences, is
    /// offered.
    pub const fn moderates(self) -> bool {
        self.mute || self.moves || self.kick || self.ban
    }
}
