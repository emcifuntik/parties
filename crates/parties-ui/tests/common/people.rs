//! The members of a party as the live core lists them, few or thousands.

use parties_ui::{
    fixtures::{self, Pictures},
    model::{
        Avatar, Member, MemberActions, MemberGroup, MemberKey, MemberList, Presence, ProfileCard,
        RoleId, ShellState, UserId,
    },
};

use super::phone::Phone;

pub fn member(user: u64, presence: Presence, status: &str) -> Member {
    let name = format!("Member {user}");
    Member {
        user: UserId(user),
        avatar: Avatar::monogram(&name),
        name,
        presence,
        status: status.to_owned(),
        speaking: false,
    }
}

fn group(title: &str, members: Vec<Member>) -> MemberGroup {
    MemberGroup {
        title: title.to_owned(),
        count: Some(u32::try_from(members.len()).unwrap()),
        members,
    }
}

/// Those `online`, and those who are not.
pub fn list(
    online: impl IntoIterator<Item = u64>,
    offline: impl IntoIterator<Item = u64>,
) -> MemberList {
    let online = online.into_iter();
    let online = online.map(|user| member(user, Presence::Online, "In General"));
    let offline = offline.into_iter();
    let offline = offline.map(|user| member(user, Presence::Offline, "Last seen yesterday"));
    MemberList {
        groups: vec![
            group("Online", online.collect()),
            group("Offline", offline.collect()),
        ],
        hidden: 0,
    }
}

/// A party with `members`, in which the user is in no room and moderates.
pub fn party_of(members: MemberList) -> ShellState {
    let mut state = fixtures::glass_shell(&Pictures::none());
    state.me.room = None;
    state.members = members;
    state
}

/// The card of a member as the live core fills it: today's protocol does not
/// tell their key.
pub fn card(user: u64) -> ProfileCard {
    let member = member(user, Presence::Online, "Online, in General");
    ProfileCard {
        user: member.user,
        name: member.name,
        avatar: member.avatar,
        presence: member.presence,
        is_self: false,
        role: Some(RoleId(2)),
        status: member.status,
        member_since: "14 Mar 2026".to_owned(),
        key: MemberKey::Software,
        fingerprint: String::new(),
        joined_with: String::new(),
        volume: 100,
        muted_for_me: false,
        server_muted: false,
        actions: MemberActions::ALL,
    }
}

/// Opens the members of the party in front.
pub fn open(state: ShellState, size: (u32, u32)) -> Phone {
    let mut phone = Phone::sized(state, size, super::looks::safe_area(size));
    phone.press("phone-open-members");
    phone.sent();
    phone
}
