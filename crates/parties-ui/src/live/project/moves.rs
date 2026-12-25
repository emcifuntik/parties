//! Who the user may take to another voice room, and which rooms take them.
//!
//! The rule is `parties-perm`'s, over what the session mirrors. It is asked
//! once for a state: the rooms that light up, a drop on one of them and the
//! list of a card all read the answer. The party checks again.

use std::collections::BTreeMap;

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

/// Who is in which voice room, read once for all of them.
struct InVoice {
    /// The rooms the sessions of each member are in, each once.
    rooms_of: BTreeMap<u64, Vec<u64>>,
    /// How many sessions are in each room.
    sessions_in: BTreeMap<u64, usize>,
}

impl InVoice {
    fn of(data: &PartyData) -> Self {
        let mut in_voice = Self {
            rooms_of: BTreeMap::new(),
            sessions_in: BTreeMap::new(),
        };
        for state in data.voice_states.values() {
            let rooms = in_voice.rooms_of.entry(state.user_id).or_default();
            if !rooms.contains(&state.channel_id) {
                rooms.push(state.channel_id);
            }
            *in_voice.sessions_in.entry(state.channel_id).or_default() += 1;
        }
        in_voice
    }

    fn is_in(&self, user: u64, room: u64) -> bool {
        let rooms = self.rooms_of.get(&user);
        rooms.is_some_and(|rooms| rooms.contains(&room))
    }
}

/// The rooms the sessions of a member are in, each once.
pub(in crate::live) fn rooms_of(data: &PartyData, user: u64) -> Vec<u64> {
    let mut in_voice = InVoice::of(data);
    in_voice.rooms_of.remove(&user).unwrap_or_default()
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
        let in_voice = InVoice::of(self.data);
        let mut movable = vec![self.the_user(&rooms, &in_voice)];
        // Most people move nobody but themselves: nobody else is looked at.
        let moves_from = |room: &Room<'_>| room.held.contains(Permissions::MOVE_MEMBERS);
        if rooms.iter().any(moves_from) {
            let rules = PartyRules::of(self.data, self.now_ms);
            let others = in_voice.rooms_of.iter();
            let others = others.filter(|(user, _)| **user != self.data.user_id);
            movable.extend(
                others
                    .filter_map(|(user, sits_in)| self.somebody((*user, sits_in), &rules, &rooms)),
            );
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
    fn the_user(&self, rooms: &[Room<'_>], in_voice: &InVoice) -> Movable {
        let own = self.data.own_room();
        let refused = refused(rooms, |room| {
            let id = room.channel.id;
            // The party takes the seat of another device of the user for
            // the one that joins.
            let seats = Seats {
                taken: in_voice.sessions_in.get(&id).copied().unwrap_or(0),
                limit: if in_voice.is_in(self.data.user_id, id) {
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

    /// Another member, who is in the voice rooms `sits_in`, when the user may
    /// take them out of all of those.
    fn somebody(
        &self,
        (user, sits_in): (u64, &[u64]),
        rules: &PartyRules<'_>,
        rooms: &[Room<'_>],
    ) -> Option<Movable> {
        let member = self.data.member(user)?;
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
            rooms: sits_in.iter().copied().map(RoomId).collect(),
            refused,
        })
    }
}
