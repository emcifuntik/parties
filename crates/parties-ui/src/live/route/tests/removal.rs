//! Removing a member: the question, and what is sent and said after it.

use super::*;

#[test]
fn kicking_and_banning_ask_first_and_never_about_oneself() {
    let sources = one_party();
    let mut view = on_party();
    view.admin.member_menu = Some(JONAS);
    view.profile_card = Some(JONAS);

    admin(&mut view, &sources, AdminCommand::KickMember(UserId(JONAS)));
    assert_eq!(view.admin.member_menu, None);
    assert_eq!(
        view.profile_card, None,
        "the question takes the place of the card"
    );
    match &view.prompt {
        Some(Prompt::Confirm(confirm)) => {
            assert_eq!(confirm.title, "Kick Jonas?");
            assert_eq!(confirm.action, ConfirmAction::Kick(UserId(JONAS)));
        }
        other => panic!("a question was expected, not {other:?}"),
    }
    let effects = go(&mut view, &sources, Command::AcceptPrompt);
    let ask = request(&effects);
    assert_eq!(
        ask.request,
        PartyRequest::KickMember(v2::KickMember { user_id: JONAS })
    );
    assert_eq!(ask.failed, "Could not kick Jonas.");

    admin(&mut view, &sources, AdminCommand::BanMember(UserId(JONAS)));
    let effects = go(&mut view, &sources, Command::AcceptPrompt);
    let ask = request(&effects);
    assert!(matches!(&ask.request, PartyRequest::BanMember(ban) if ban.user_id == JONAS));
    assert_eq!(ask.then, Then::Refetch(PageKind::Bans));

    admin(&mut view, &sources, AdminCommand::KickMember(UserId(ME)));
    admin(&mut view, &sources, AdminCommand::BanMember(UserId(ME)));
    assert_eq!(view.prompt, None);
}

#[test]
fn a_member_who_leaves_while_the_question_is_open_keeps_their_name() {
    for command in [
        AdminCommand::KickMember(UserId(JONAS)),
        AdminCommand::BanMember(UserId(JONAS)),
    ] {
        let mut sources = one_party();
        let mut view = on_party();
        let failed = match &command {
            AdminCommand::BanMember(_) => "Could not ban Jonas.",
            _ => "Could not kick Jonas.",
        };
        admin(&mut view, &sources, command);

        // He leaves: the directory has him no more, and the session keeps
        // the name he went by.
        let party = data(&mut sources);
        party.members = table(Vec::new(), |member: &v2::Member| member.user_id);
        assert!(party.former.learn(&v2::FormerMember {
            user_id: JONAS,
            name: "Jonas".to_owned(),
        }));
        let effects = go(&mut view, &sources, Command::AcceptPrompt);
        assert_eq!(request(&effects).failed, failed);
    }
}
