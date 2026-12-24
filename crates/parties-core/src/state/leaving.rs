//! What the mirror does when members leave the server: with an event while
//! it is connected, or unseen while the connection was lost.

use parties_proto::v2;

use super::change::{Change, Row};
use super::{SessionState, Table};

impl SessionState {
    /// Keeps the names of those the directory held before a new snapshot
    /// and does not hold now: they went while the connection was lost. A
    /// partial directory does not say who went.
    pub(super) fn keep_names_of_missing(&mut self, before: &Table<u64, v2::Member>) {
        if self.members_partial {
            return;
        }
        for member in before.values() {
            if !self.members.contains(member.user_id) {
                self.former.keep(member);
            }
        }
    }

    /// A member left the server: the record goes, and with it what the
    /// member had in voice. A server sends those events too; the mirror
    /// does not depend on it. Their name stays for what they wrote.
    pub(super) fn member_left(&mut self, user_id: u64, changes: &mut Vec<Change>) {
        self.member_count = self.member_count.saturating_sub(1);
        changes.push(Change::Server);
        if let Some(member) = self.members.get(user_id) {
            self.former.keep(member);
        }
        if self.members.remove(user_id) {
            changes.push(Change::Member(Row::Removed(user_id)));
        }
        let sessions = self
            .voice_states
            .ids_where(|state| state.user_id == user_id);
        self.drop_voice_states(&sessions, changes);
        let tracks = self.tracks.ids_where(|track| track.user_id == user_id);
        self.drop_tracks(&tracks, changes);
    }
}
