//! The rule a client asks before it moves somebody
//! (`parties_perm::check_move_from`, `parties_perm::check_move_into`) and
//! the server's own answer are the same, for every pair of members and
//! every pair of voice channels of a party that has one of each kind
//! (`docs/architecture/05-permissions-and-roles.md` section 7.2).

mod common;

use common::{Client, Harness, code, viewable};
use parties_perm::{
    ChannelId, MemberView, MoveRefusal, Mover, Permissions, Role, Seats, ServerView, UserId,
    check_move_from, check_move_into,
};
use parties_proto::v2::{self, StatusCode, client_frame::Body};

/// A party with members of every rank and voice channels that differ in
/// who may do what there.
struct Ranks {
    h: Harness,
    members: Vec<(&'static str, Client)>,
    rooms: Vec<(&'static str, ChannelId)>,
}

fn ranks() -> Ranks {
    const NONE: Permissions = Permissions::EMPTY;
    let (mut h, owner) = Harness::open();
    let enforcer = h.create_role(owner, "Enforcer", Permissions::MOVE_MEMBERS);
    let mia = h.join(2, "Mia");
    let max = h.join(3, "Max");
    let ada = h.join(4, "Ada");
    h.assign(owner, mia, enforcer);
    h.assign(owner, max, enforcer);
    let everyone = h.everyone();
    let room = |h: &mut Harness, name| h.create_channel(owner, v2::ChannelKind::Voice, name, None);

    let open = room(&mut h, "open");
    let staff = room(&mut h, "staff");
    h.overwrite_role(owner, staff, enforcer, Permissions::CONNECT, NONE);
    h.overwrite_role(owner, staff, everyone, NONE, Permissions::CONNECT);
    let vault = room(&mut h, "vault");
    h.overwrite_role(owner, vault, everyone, NONE, Permissions::VIEW_CHANNEL);
    let members_only = room(&mut h, "members only");
    h.overwrite_role(owner, members_only, enforcer, NONE, Permissions::CONNECT);
    let quiet = room(&mut h, "quiet");
    h.overwrite_role(owner, quiet, enforcer, NONE, Permissions::MOVE_MEMBERS);

    Ranks {
        h,
        members: vec![("Owner", owner), ("Mia", mia), ("Max", max), ("Ada", ada)],
        rooms: vec![
            ("open", open),
            ("staff", staff),
            ("vault", vault),
            ("members only", members_only),
            ("quiet", quiet),
        ],
    }
}

impl Ranks {
    /// What a member holds in a channel.
    fn held(&self, user: UserId, channel: ChannelId) -> Permissions {
        viewable(self.h.durable(), user, self.h.now)
            .get(&channel)
            .copied()
            .unwrap_or(Permissions::EMPTY)
    }

    /// Whether the rule lets `actor` take `target` out of `from`.
    fn may_take(&self, actor: UserId, target: UserId, from: ChannelId) -> bool {
        let durable = self.h.durable();
        let roles = |user| -> Vec<&Role> {
            let held = durable.members[&user].roles.iter();
            held.map(|role| &durable.roles[role].role).collect()
        };
        let (own, theirs) = (roles(actor), roles(target));
        let server = ServerView::new(
            durable.owner.expect("an owner"),
            &durable.everyone().expect("@everyone").role,
        );
        check_move_from(
            self.held(actor, from),
            &MemberView::new(actor, &own),
            &MemberView::new(target, &theirs),
            &server,
        )
        .is_ok()
    }
}

#[test]
fn the_rule_of_a_move_and_the_servers_gate_agree_everywhere() {
    let mut party = ranks();
    let (members, rooms) = (party.members.clone(), party.rooms.clone());
    let (mut moved, mut refused) = (0, 0);
    for (target_name, target) in &members {
        for (from_name, from) in &rooms {
            if party
                .held(target.user, *from)
                .contains(parties_perm::ENTER_VOICE)
            {
                for (actor_name, actor) in &members {
                    if actor.user == target.user {
                        continue;
                    }
                    for (to_name, to) in &rooms {
                        party.h.join_voice(*target, *from);
                        let into = check_move_into(
                            from == to,
                            party.held(actor.user, *to),
                            Mover::Member(party.held(target.user, *to)),
                        );
                        let takes = party.may_take(actor.user, target.user, *from)
                            && matches!(into, Ok(()) | Err(MoveRefusal::AlreadyThere));
                        let answer = party.h.request(
                            *actor,
                            Body::MoveMember(v2::MoveMember {
                                user_id: target.user.0,
                                channel_id: to.0,
                                session_id: 0,
                            }),
                        );
                        let case = format!("{actor_name}: {target_name}, {from_name} to {to_name}");
                        assert_eq!(code(&answer) == StatusCode::Ok, takes, "{case}");
                        let now = party.h.world.session_voice_channel(target.session);
                        assert_eq!(now, Some(if takes { *to } else { *from }), "{case}");
                        if takes {
                            moved += 1;
                        } else {
                            refused += 1;
                        }
                    }
                }
            }
        }
    }
    assert!(
        moved > 20 && refused > 20,
        "{moved} moved, {refused} refused"
    );
    party.h.check();
}

#[test]
fn the_rule_of_joining_and_the_servers_gate_agree_everywhere() {
    let mut party = ranks();
    let (members, rooms) = (party.members.clone(), party.rooms.clone());
    let (_, owner) = members[0];
    // Every room is for one, and somebody sits in it.
    let regular = party.h.create_role(owner, "Regular", Permissions::EMPTY);
    for ((_, room), seed) in rooms.iter().zip(10..) {
        let enter = parties_perm::ENTER_VOICE;
        party
            .h
            .overwrite_role(owner, *room, regular, enter, Permissions::EMPTY);
        let base_revision = party.h.revision(*room);
        party.h.ok(
            owner,
            Body::UpdateChannel(v2::UpdateChannel {
                channel_id: room.0,
                base_revision,
                user_limit: Some(1),
                ..v2::UpdateChannel::default()
            }),
        );
        let sitter = party.h.join(seed, "Sitter");
        party.h.assign(owner, sitter, regular);
        party.h.join_voice(sitter, *room);
    }
    for (name, member) in &members {
        for (to_name, to) in &rooms {
            let seats = Seats { taken: 1, limit: 1 };
            let into = check_move_into(false, party.held(member.user, *to), Mover::Actor(seats));
            let answer = party.h.request(
                *member,
                Body::JoinVoice(v2::JoinVoice {
                    channel_id: to.0,
                    ..v2::JoinVoice::default()
                }),
            );
            assert_eq!(
                (code(&answer) == StatusCode::Ok),
                into.is_ok(),
                "{name} into {to_name}: {into:?}"
            );
            if into == Err(MoveRefusal::Full) {
                assert_eq!(
                    code(&answer),
                    StatusCode::LimitExceeded,
                    "{name}, {to_name}"
                );
            }
            party
                .h
                .request(*member, Body::LeaveVoice(v2::LeaveVoice::default()));
        }
    }
}
