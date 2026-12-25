//! What the user may do to another member.

use super::*;

#[test]
fn moderation_is_offered_only_below_the_users_rank_and_only_what_they_may() {
    let mut sources = one_party();
    let party = data(&mut sources);
    party.roles = table(
        vec![
            role(EVERYONE, "everyone", 0, Permissions::EMPTY),
            role(101, "Moderator", 2, Permissions::EMPTY),
            role(102, "Regular", 1, Permissions::EMPTY),
        ],
        |role| role.id,
    );
    // Mila is a moderator; Jonas holds `roles`.
    let members = |roles: Vec<u64>| {
        let mut mila = member(ME, "Mila");
        mila.role_ids = vec![101];
        let mut jonas = member(JONAS, "Jonas");
        jonas.role_ids = roles;
        table(vec![mila, jonas], |member| member.user_id)
    };
    party.members = members(vec![102]);
    // A moderator who may kick and mute, but not ban.
    party.server_permissions = Permissions::KICK_MEMBERS | Permissions::MUTE_MEMBERS;
    let mut view = on_party();
    view.profile_card = Some(JONAS);
    let actions = |sources: &Sources, view: &ViewState| {
        project(sources, view, NOW).profile_card.unwrap().actions
    };
    assert_eq!(
        actions(&sources, &view),
        MemberActions {
            mute: true,
            kick: true,
            ..MemberActions::default()
        },
        "no Ban without the permission"
    );
    // The same rows on the Members page.
    let rows = project(&sources, &view, NOW).party_admin.members.rows;
    let row = rows.iter().find(|row| row.user == UserId(JONAS)).unwrap();
    assert_eq!(row.actions, actions(&sources, &view));

    // The same rank: nothing.
    data(&mut sources).members = members(vec![101]);
    assert_eq!(actions(&sources, &view), MemberActions::default());
    // The owner: nothing, whatever the ranks.
    let party = data(&mut sources);
    party.members = members(Vec::new());
    party.owner_id = JONAS;
    assert_eq!(actions(&sources, &view), MemberActions::default());
    // An administrator is bound by the rank too.
    let party = data(&mut sources);
    party.owner_id = 0;
    party.server_permissions = Permissions::ADMINISTRATOR;
    party.members = members(vec![101]);
    assert_eq!(actions(&sources, &view), MemberActions::default());
    data(&mut sources).members = members(vec![102]);
    // He is in no voice room: there is nowhere to move him from.
    let in_no_room = MemberActions {
        moves: false,
        ..MemberActions::ALL
    };
    assert_eq!(actions(&sources, &view), in_no_room);
}
