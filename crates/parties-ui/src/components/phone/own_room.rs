//! The voice room of the user as the phone shows it, which is the one they are
//! on the way into from the press on: who is in it, which streams there are to
//! watch, and which one is.

use super::connection_lost::lost_in_front;
use crate::{
    model::{
        RoomActivity, RoomMember, RoomRef, RoomStream, SelfState, StreamSource, StreamView, UserId,
        VoiceRoom,
    },
    view_model::ShellModel,
};

/// The user's own room, while it is one of the party in front.
#[derive(Clone, Debug)]
pub(super) struct OwnRoom {
    pub(super) room: VoiceRoom,
    pub(super) me: UserId,
    /// The user is not let in yet: they hear nobody, and watch nothing.
    pub(super) is_ahead: bool,
    view: Option<StreamView>,
}

/// The room of the party in front that is the user's: the one they are on the
/// way into, or else the one they are in.
pub(super) fn room_shown(me: &SelfState) -> Option<&RoomRef> {
    let ahead = me.room_ahead().filter(|room| room.party.is_none());
    ahead.or_else(|| me.room_here())
}

impl OwnRoom {
    pub(super) fn of(model: &ShellModel) -> Option<Self> {
        let me = model.me();
        let own = room_shown(&me)?;
        let is_ahead = me.room_ahead() == Some(own);
        let mut room = model
            .voice_rooms()
            .into_iter()
            .find(|room| room.id == own.id)?;
        if is_ahead {
            for person in &mut room.members {
                if person.activity == RoomActivity::Speaking {
                    person.activity = RoomActivity::Listening;
                }
            }
        }
        Some(Self {
            room,
            me: me.user,
            is_ahead,
            view: model.stream_view().filter(|_| !is_ahead),
        })
    }

    /// Everybody in the order they stand in: the user, once they are in, then
    /// the others as the party has them. Nobody's place changes because they
    /// speak.
    pub(super) fn people(&self) -> impl Iterator<Item = &RoomMember> {
        let is_me = |person: &&RoomMember| person.user == self.me;
        let members = &self.room.members;
        let me = members.iter().filter(is_me).filter(|_| !self.is_ahead);
        me.chain(members.iter().filter(move |person| !is_me(person)))
    }

    pub(super) fn person(&self, user: UserId) -> Option<&RoomMember> {
        self.room.members.iter().find(|person| person.user == user)
    }

    /// The streams with who shares each. Whoever left shares none.
    fn streams(&self) -> impl Iterator<Item = (&RoomStream, &RoomMember)> {
        let streams = self.room.streams.iter();
        streams.filter_map(|stream| Some((stream, self.person(stream.owner)?)))
    }

    /// The streams that can be watched. The user does not watch their own.
    fn pictures(&self) -> impl Iterator<Item = (&RoomStream, &RoomMember)> {
        self.streams()
            .filter(|(stream, _)| stream.source != StreamSource::Music && stream.owner != self.me)
    }

    pub(super) fn music(&self) -> impl Iterator<Item = (&RoomStream, &RoomMember)> {
        self.streams()
            .filter(|(stream, _)| stream.source == StreamSource::Music)
    }

    /// The stream that is watched.
    pub(super) fn watched(&self) -> Option<Watched<'_>> {
        let view = self.view.as_ref()?;
        let (stream, owner) = self
            .pictures()
            .find(|(stream, _)| (stream.owner, stream.source) == (view.owner, view.source))?;
        Some(Watched {
            stream,
            owner,
            view,
        })
    }

    /// The stream on the stage: the one that is watched, else the first
    /// screen, else the first camera.
    pub(super) fn on_stage(&self) -> Option<(&RoomStream, &RoomMember)> {
        let first = |source| {
            self.pictures()
                .find(move |(stream, _)| stream.source == source)
        };
        self.watched()
            .map(|watched| (watched.stream, watched.owner))
            .or_else(|| first(StreamSource::Screen))
            .or_else(|| first(StreamSource::Camera))
    }

    /// The screens beside what is on the stage. A camera is on the tile of its
    /// person ([`Self::camera_of`]).
    pub(super) fn beside_stage(&self) -> impl Iterator<Item = (&RoomStream, &RoomMember)> {
        let on_stage = self.on_stage().map(|(stream, _)| key_of(stream));
        self.pictures().filter(move |(stream, _)| {
            stream.source == StreamSource::Screen && Some(key_of(stream)) != on_stage
        })
    }

    /// The camera of `user`, unless the stage shows it: as its picture, or as
    /// the small one on the screen they share.
    pub(super) fn camera_of(&self, user: UserId) -> Option<&RoomStream> {
        let camera = (user, StreamSource::Camera);
        let on_stage = self.on_stage().map(|(stream, _)| key_of(stream));
        let is_inset = self.watched().is_some_and(|watched| {
            let inset = watched.view.camera;
            watched.owner.user == user && inset.is_some_and(|inset| !inset.hidden)
        });
        if is_inset || on_stage == Some(camera) {
            return None;
        }
        let mut streams = self.streams().map(|(stream, _)| stream);
        streams.find(|stream| key_of(stream) == camera)
    }

    /// Who of the others speaks: the last of them.
    pub(super) fn speaker(&self) -> Option<UserId> {
        let mut others = self.room.members.iter().rev();
        others
            .find(|person| person.user != self.me && person.activity == RoomActivity::Speaking)
            .map(|person| person.user)
    }
}

/// The watched stream with who shares it and how it is watched.
#[derive(Clone, Copy)]
pub(super) struct Watched<'a> {
    pub(super) stream: &'a RoomStream,
    pub(super) owner: &'a RoomMember,
    pub(super) view: &'a StreamView,
}

/// What tells one stream of a room from another.
pub(super) const fn key_of(stream: &RoomStream) -> (UserId, StreamSource) {
    (stream.owner, stream.source)
}

/// Whether there is a watched stream that can be seen: one whose party is
/// lost has no picture to show.
pub(super) fn can_fill(model: &ShellModel) -> bool {
    lost_in_front(model).is_none()
        && OwnRoom::of(model).is_some_and(|room| room.watched().is_some())
}

/// Whether the watched stream has the phone for itself.
pub(super) fn is_filled(model: &ShellModel) -> bool {
    model.stream_fullscreen() && can_fill(model)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{Pictures, glass_shell, glass_streams};

    fn streams() -> OwnRoom {
        OwnRoom::of(&ShellModel::new(glass_streams(&Pictures::none()))).expect("the user is in it")
    }

    fn keys<'a>(
        streams: impl Iterator<Item = (&'a RoomStream, &'a RoomMember)>,
    ) -> Vec<(u64, StreamSource)> {
        streams
            .map(|(stream, _)| (stream.owner.0, stream.source))
            .collect()
    }

    #[test]
    fn the_first_screen_is_on_the_stage_before_any_camera() {
        let mut own = streams();
        own.room
            .streams
            .sort_by_key(|stream| stream.source == StreamSource::Screen);
        let on_stage = |own: &OwnRoom| own.on_stage().map(|(stream, _)| key_of(stream));
        assert_eq!(on_stage(&own), Some((UserId(4), StreamSource::Screen)));
        assert_eq!(keys(own.beside_stage()), [(3, StreamSource::Screen)]);
        own.room
            .streams
            .retain(|stream| stream.source == StreamSource::Camera);
        // The user's own camera comes first there, and is not to be watched.
        assert_eq!(own.room.streams[0].owner, own.me);
        assert_eq!(on_stage(&own), Some((UserId(2), StreamSource::Camera)));
    }

    #[test]
    fn who_left_shares_nothing() {
        let mut own = streams();
        own.room.members.retain(|person| person.user != UserId(4));
        assert_eq!(
            own.on_stage().map(|(stream, _)| stream.owner),
            Some(UserId(3))
        );
    }

    #[test]
    fn the_user_comes_first_and_the_others_keep_their_order() {
        let own = OwnRoom::of(&ShellModel::new(glass_shell(&Pictures::none()))).unwrap();
        let mut order: Vec<u64> = own
            .room
            .members
            .iter()
            .map(|person| person.user.0)
            .collect();
        order.retain(|user| *user != own.me.0);
        order.insert(0, own.me.0);
        let people: Vec<u64> = own.people().map(|person| person.user.0).collect();
        assert_eq!(people, order);
    }
}
