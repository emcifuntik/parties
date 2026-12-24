//! The card of a member, which is about somebody of the party in front.

use super::super::source::Sources;
use super::super::view::ViewState;
use super::front;

/// Closes the card of somebody who is no longer in the party: nobody sees it
/// any more, and it would come up by itself if they joined again.
pub(super) fn forget_gone_member(view: &mut ViewState, sources: &Sources) {
    let is_there = |user| {
        let party = front(view, sources);
        party.is_some_and(|(_, session)| session.data.member(user).is_some())
    };
    if view.profile_card.is_some_and(|user| !is_there(user)) {
        view.profile_card = None;
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::testing::{NOW, one_party, table};
    use super::super::{route, sessions_changed};
    use super::*;
    use crate::commands::Command;
    use crate::model::UserId;

    #[test]
    fn the_card_of_somebody_who_left_does_not_come_back_with_them() {
        let with_them = one_party();
        let mut view = ViewState::new(true, "Mila");
        view.front = Some(1);
        let own = with_them.sessions[0].data.user_id;
        let members = with_them.sessions[0].data.members.values();
        let other = members.map(|member| member.user_id).find(|id| *id != own);
        let other = other.expect("somebody else");
        route(
            &mut view,
            &with_them,
            Command::ToggleProfileCard(UserId(other)),
            NOW,
        );
        assert_eq!(view.profile_card, Some(other));

        // Something else changed: the card stays.
        sessions_changed(&mut view, &with_them.sessions, &with_them, NOW);
        assert_eq!(view.profile_card, Some(other));

        let mut without = with_them.clone();
        without.sessions[0].data.members = table(Vec::new(), |member| member.user_id);
        sessions_changed(&mut view, &with_them.sessions, &without, NOW);
        assert_eq!(view.profile_card, None);
        sessions_changed(&mut view, &without.sessions, &with_them, NOW);
        assert_eq!(view.profile_card, None);
    }
}
