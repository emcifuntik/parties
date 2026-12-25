//! Who may be moved out of a voice channel, and which channel takes them
//! (section 7.2).

mod common;

use common::{EVERYONE, OWNER, role};
use parties_perm::{
    Denied, ENTER_VOICE, MemberView, MoveRefusal, Mover, Permissions, Seats, ServerView, UserId,
    check_enter, check_move_from, check_move_into,
};

const VIEW: Permissions = Permissions::VIEW_CHANNEL;
const CONNECT: Permissions = Permissions::CONNECT;
const MOVE: Permissions = Permissions::MOVE_MEMBERS;
const BYPASS: Permissions = Permissions::BYPASS_USER_LIMIT;
const NONE: Permissions = Permissions::EMPTY;

#[test]
fn being_in_a_voice_channel_needs_to_see_it_and_to_connect() {
    let cases = [
        (NONE, Err(Denied::MissingPermissions(ENTER_VOICE))),
        (VIEW, Err(Denied::MissingPermissions(CONNECT))),
        (CONNECT, Err(Denied::MissingPermissions(VIEW))),
        (VIEW | CONNECT, Ok(())),
        (Permissions::ALL, Ok(())),
    ];
    for (held, expected) in cases {
        assert_eq!(check_enter(held), expected, "{held:?}");
    }
}

#[test]
fn a_member_is_taken_out_by_who_has_the_permission_there_and_the_rank() {
    let everyone = role(EVERYONE.0, 0, NONE);
    let low = role(2, 1, NONE);
    let high = role(3, 2, NONE);
    let server = ServerView::new(OWNER, &everyone);
    let (low, high) = ([&low], [&high]);
    let owner = MemberView::new(OWNER, &[]);
    let junior = MemberView::new(UserId(5), &low);
    let equal = MemberView::new(UserId(6), &low);
    let senior = MemberView::new(UserId(7), &high);
    let missing = Err(Denied::MissingPermissions(MOVE));

    let cases = [
        ("a member below", MOVE, &senior, &junior, Ok(())),
        ("nothing held there", NONE, &senior, &junior, missing),
        ("an equal", MOVE, &equal, &junior, Err(Denied::EqualRank)),
        (
            "a member above",
            MOVE,
            &junior,
            &senior,
            Err(Denied::TargetNotBelowActor),
        ),
        (
            "the owner",
            MOVE,
            &senior,
            &owner,
            Err(Denied::OwnerIsTarget),
        ),
        ("by the owner", Permissions::ALL, &owner, &senior, Ok(())),
        (
            "oneself: that is joining",
            MOVE,
            &junior,
            &junior,
            Err(Denied::EqualRank),
        ),
    ];
    for (name, held, actor, target, expected) in cases {
        assert_eq!(
            check_move_from(held, actor, target, &server),
            expected,
            "{name}"
        );
    }
}

#[test]
fn a_channel_says_the_first_reason_it_does_not_take_somebody() {
    use MoveRefusal::{ActorMayNotEnter, AlreadyThere, Full, MemberMayNotEnter};
    let seats = |taken, limit| Mover::Actor(Seats { taken, limit });
    let member = Mover::Member;

    let cases = [
        (
            "both may enter",
            false,
            ENTER_VOICE,
            member(ENTER_VOICE),
            Ok(()),
        ),
        (
            "they are there, and nobody may enter",
            true,
            NONE,
            member(NONE),
            Err(AlreadyThere),
        ),
        (
            "neither may enter",
            false,
            NONE,
            member(NONE),
            Err(MemberMayNotEnter),
        ),
        (
            "the member sees it and may not connect",
            false,
            ENTER_VOICE,
            member(VIEW),
            Err(MemberMayNotEnter),
        ),
        (
            "the actor may not connect",
            false,
            VIEW,
            member(ENTER_VOICE),
            Err(ActorMayNotEnter),
        ),
        (
            "joining a room without a limit",
            false,
            ENTER_VOICE,
            seats(40, 0),
            Ok(()),
        ),
        (
            "joining the last seat",
            false,
            ENTER_VOICE,
            seats(4, 5),
            Ok(()),
        ),
        (
            "joining a full room",
            false,
            ENTER_VOICE,
            seats(5, 5),
            Err(Full),
        ),
        (
            "joining a full room past its limit",
            false,
            ENTER_VOICE | BYPASS,
            seats(5, 5),
            Ok(()),
        ),
        (
            "joining a full room one may not enter",
            false,
            VIEW,
            seats(5, 5),
            Err(ActorMayNotEnter),
        ),
        (
            "joining where one is",
            true,
            ENTER_VOICE,
            seats(5, 5),
            Err(AlreadyThere),
        ),
    ];
    for (name, there, actor, who, expected) in cases {
        assert_eq!(check_move_into(there, actor, who), expected, "{name}");
    }
}
