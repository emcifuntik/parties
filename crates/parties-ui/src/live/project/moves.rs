//! Who the user may take to another voice room, and which rooms take them.
//!
//! The rule is `parties-perm`'s, over what the session mirrors. It is asked
//! once for a state: the rooms that light up, a drop on one of them and the
//! list of a card all read the answer. The party checks again.

use parties_perm::{ENTER_VOICE, Mover, Permissions, Seats, check_move_from, check_move_into};
use parties_proto::v2::{self, ChannelKind};

use super::super::source::{PartyData, SessionSource, Sources};
use super::super::view::ViewState;
use super::chat::chat_permissions;
use super::party::PartyView;
use super::party_rules::{ChannelRules, PartyRules};
use crate::model::{
    ListField, MemberMoves, Movable, MoveRefusal, MoveUnderWay, OpenList, RoomId, UserId,
};

/// A voice room, and what the user holds in it.
struct Room<'a> {
    channel: &'a v2::Channel,
    rules: ChannelRules,
    held: Permissions,
}

/// The rooms the sessions of a member are in, each once.
pub(in crate::live) fn rooms_of(data: &PartyData, user: u64) -> Vec<u64> {
    let mut rooms = Vec::new();
    for state in data.voice_states.values() {
        if state.user_id == user && !rooms.contains(&state.channel_id) {
            rooms.push(state.channel_id);
        }
    }
    rooms
}

/// Whether `room` takes `user`, by the rule the window shows; `None` when
/// the user may not move them, or they are on the way already.
pub(in crate::live) fn take_into(
    session: &SessionSource,
    sources: &Sources,
    view: &ViewState,
    (user, room): (u64, u64),
    now_ms: i64,
) -> Option<Result<(), MoveRefusal>> {
    let moves = PartyView::new(session, sources, view, now_ms).moves();
    let movable = moves.movable(UserId(user))?;
    Some(movable.taken_by(RoomId(room)))
}

/// The list of the rooms that take the member whose card is open, while it
/// is open and there is one.
pub(in crate::live) fn rooms_to_choose(
    sources: &Sources,
    view: &ViewState,
    now_ms: i64,
) -> Option<OpenList> {
    let session = sources.session_of(view.front?)?;
    if view.open_list != Some(ListField::MoveTo) {
        return None;
    }
    let moves = PartyView::new(session, sources, view, now_ms).moves();
    let member = moves.movable(UserId(view.profile_card?))?;
    let rooms: Vec<(RoomId, String)> = session
        .data
        .channels_of(ChannelKind::Voice)
        .into_iter()
        .map(|room| (RoomId(room.id), room.name.clone()))
        .filter(|(room, _)| !member.is_self && member.taken_by(*room).is_ok())
        .collect();
    (!rooms.is_empty()).then(|| OpenList::of_rooms(ListField::MoveTo, rooms))
}

/// The rooms that refuse, by what `answer` says of each.
fn refused(
    rooms: &[Room<'_>],
    answer: impl Fn(&Room<'_>) -> Result<(), MoveRefusal>,
) -> Vec<(RoomId, MoveRefusal)> {
    rooms
        .iter()
        .filter_map(|room| Some((RoomId(room.channel.id), answer(room).err()?)))
        .collect()
}

impl PartyView<'_> {
    /// The moves of the party in view: none while it is not connected.
    pub fn moves(&self) -> MemberMoves {
        if !self.data.connection.is_connected() {
            return MemberMoves::default();
        }
        let rules = PartyRules::of(self.data, self.now_ms);
        let rooms: Vec<Room<'_>> = self
            .data
            .channels_of(ChannelKind::Voice)
            .into_iter()
            .map(|channel| Room {
                channel,
                rules: ChannelRules::of(channel),
                held: chat_permissions(self.data, channel.id, self.now_ms),
            })
            .collect();
        let mut movable = vec![self.the_user(&rooms)];
        let mut asked = vec![self.data.user_id];
        for state in self.data.voice_states.values() {
            if !asked.contains(&state.user_id) {
                asked.push(state.user_id);
                movable.extend(self.somebody(state.user_id, &rules, &rooms));
            }
        }
        let under_way = self.view.moving.in_party(self.party);
        MemberMoves {
            movable,
            under_way: under_way
                .map(|moving| MoveUnderWay {
                    user: UserId(moving.user),
                    to: RoomId(moving.to),
                    said: moving.said,
                })
                .collect(),
        }
    }

    /// Whether the user may take a member to another room that takes them.
    /// It stays so while the member is on the way: the card says that they
    /// are.
    pub fn can_be_moved(&self, user: u64) -> bool {
        let moves = self.moves();
        let rooms = self.data.channels_of(ChannelKind::Voice);
        let member = moves.movable.iter().find(|one| one.user == UserId(user));
        member.is_some_and(|one| {
            !one.is_self
                && rooms
                    .iter()
                    .any(|room| one.taken_by(RoomId(room.id)).is_ok())
        })
    }

    /// The user themself, who joins a room as by a click on it.
    fn the_user(&self, rooms: &[Room<'_>]) -> Movable {
        let own = self.data.own_room();
        let refused = refused(rooms, |room| {
            let id = room.channel.id;
            let sessions = || {
                let states = self.data.voice_states.values();
                states.filter(move |state| state.channel_id == id)
            };
            // The party takes the seat of another device of the user for
            // the one that joins.
            let own_seat = sessions().any(|state| state.user_id == self.data.user_id);
            let seats = Seats {
                taken: sessions().count(),
                limit: if own_seat {
                    0
                } else {
                    usize::try_from(room.channel.user_limit).unwrap_or(usize::MAX)
                },
            };
            check_move_into(own == Some(id), room.held, Mover::Actor(seats))
        });
        Movable {
            user: UserId(self.data.user_id),
            is_self: true,
            rooms: own.map(RoomId).into_iter().collect(),
            refused,
        }
    }

    /// Another member in a voice room, when the user may take them out of
    /// it.
    fn somebody(&self, user: u64, rules: &PartyRules<'_>, rooms: &[Room<'_>]) -> Option<Movable> {
        let member = self.data.member(user)?;
        let sits_in = rooms_of(self.data, user);
        // What the user holds in every room the member is in.
        let held = rooms
            .iter()
            .filter(|room| sits_in.contains(&room.channel.id))
            .map(|room| room.held)
            .reduce(|all, here| all & here)?;
        let ranked = rules.member(member);
        let actor = rules.member(self.data.own());
        check_move_from(held, &actor.view(), &ranked.view(), &rules.server()).ok()?;
        let knows_roles = rules.knows_roles_of(member);
        let refused = refused(rooms, |room| {
            let id = room.channel.id;
            // A room the client cannot tell about takes them, and the party
            // decides.
            let theirs = if knows_roles {
                rules.held(&ranked, Some(&room.rules))
            } else {
                ENTER_VOICE
            };
            let there = sits_in.iter().all(|sits| *sits == id);
            check_move_into(there, room.held, Mover::Member(theirs))
        });
        Some(Movable {
            user: UserId(user),
            is_self: false,
            rooms: sits_in.into_iter().map(RoomId).collect(),
            refused,
        })
    }
}
