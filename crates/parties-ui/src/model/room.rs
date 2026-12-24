//! What a voice room says about the people in it.

use super::{RoomMember, StreamSource, UserId, VoiceRoom};

impl VoiceRoom {
    /// Whether `user` shares music into the room.
    pub fn shares_music(&self, user: UserId) -> bool {
        self.streams
            .iter()
            .any(|stream| stream.owner == user && stream.source == StreamSource::Music)
    }

    /// Whether `user` shares anything into the room.
    pub fn shares(&self, user: UserId) -> bool {
        self.streams.iter().any(|stream| stream.owner == user)
    }

    /// The people of the room a view draws one by one, less those whose
    /// stream stands in for them. They keep the order of the room, that of
    /// the left panel: who speaks, who is muted and who shares changes what
    /// a tile shows and never the place it has.
    pub fn people_without(
        &self,
        stands_for: impl Fn(UserId) -> bool,
    ) -> impl Iterator<Item = &RoomMember> {
        self.members
            .iter()
            .filter(move |member| !stands_for(member.user))
    }
}
