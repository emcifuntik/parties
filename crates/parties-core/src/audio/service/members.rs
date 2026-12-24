//! How the user hears single members: what they say, the sound of the stream
//! they share and the music they share, each with a volume and a mute for
//! the user alone.
//!
//! What was set is keyed by the session, as everything the audio thread and
//! the sessions work with. The session is one of a party of the client
//! database, and there it is kept (`audio::keep`): it is put back as the
//! session begins, before its task has started, so that the first packet of
//! a member finds what was set for them, and what is changed is noted to be
//! written.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use parties_audio::playback::MixKind;
use parties_store::limits::MAX_MEMBER_AUDIO_ROWS;
use parties_store::{MemberAudio, PartyId};

use super::{AudioService, Wanted, lock};
use crate::audio::{AudioError, AudioState, UserAudio};
use crate::engine::SessionId;
use crate::limits::{MAX_SESSIONS, MAX_STREAM_AUDIO_ENTRIES, MAX_USER_AUDIO_ENTRIES};

/// How the user hears one thing that comes from the members, by session and
/// user id. Only what differs from [`UserAudio::default`] is held.
pub(in crate::audio) type Volumes = BTreeMap<(SessionId, u64), UserAudio>;

// Whatever the parties of all sessions have on record fits.
const _: () = assert!(
    MAX_SESSIONS * MAX_MEMBER_AUDIO_ROWS <= MAX_USER_AUDIO_ENTRIES
        && MAX_SESSIONS * MAX_MEMBER_AUDIO_ROWS <= MAX_STREAM_AUDIO_ENTRIES
);

/// How many members may differ from the default in this.
const fn most(kind: MixKind) -> usize {
    match kind {
        MixKind::Voice => MAX_USER_AUDIO_ENTRIES,
        MixKind::Stream | MixKind::Aux => MAX_STREAM_AUDIO_ENTRIES,
    }
}

impl Wanted {
    const fn volumes(&self, kind: MixKind) -> &Volumes {
        match kind {
            MixKind::Voice => &self.users,
            MixKind::Stream => &self.streams,
            MixKind::Aux => &self.music,
        }
    }

    const fn volumes_mut(&mut self, kind: MixKind) -> &mut Volumes {
        match kind {
            MixKind::Voice => &mut self.users,
            MixKind::Stream => &mut self.streams,
            MixKind::Aux => &mut self.music,
        }
    }

    fn heard(&self, kind: MixKind, member: (SessionId, u64)) -> UserAudio {
        let set = self.volumes(kind).get(&member);
        set.copied().unwrap_or_default()
    }

    /// Holds how a member is heard. `false`, and nothing changed, when that
    /// is one more than there is room for.
    fn hold(&mut self, kind: MixKind, member: (SessionId, u64), audio: UserAudio) -> bool {
        let volumes = self.volumes_mut(kind);
        if audio == UserAudio::default() {
            volumes.remove(&member);
        } else if volumes.len() < most(kind) || volumes.contains_key(&member) {
            volumes.insert(member, audio);
        } else {
            return false;
        }
        true
    }

    /// How a member is heard, as the client database keeps it.
    fn member_audio(&self, member: (SessionId, u64)) -> MemberAudio {
        MemberAudio {
            voice: self.heard(MixKind::Voice, member).to_store(),
            stream: self.heard(MixKind::Stream, member).to_store(),
            music: self.heard(MixKind::Aux, member).to_store(),
        }
    }

    /// Writes how the members are heard into the state.
    fn publish_members(&self, state: &mut AudioState) {
        for (volumes, shown) in [
            (&self.users, &mut state.users),
            (&self.streams, &mut state.streams),
            (&self.music, &mut state.music),
        ] {
            if **shown != *volumes {
                *shown = Arc::new(volumes.clone());
            }
        }
    }
}

impl AudioService {
    /// Changes how the user hears one member: what they say, the sound of
    /// their stream, or their music. The change waits to be written
    /// ([`AudioService::begin_write`]).
    pub(crate) fn set_member(
        &self,
        kind: MixKind,
        session: SessionId,
        user_id: u64,
        change: impl FnOnce(&mut UserAudio),
    ) -> Result<(), AudioError> {
        self.change(
            |wanted| {
                let member = (session, user_id);
                let before = wanted.heard(kind, member);
                let mut audio = before;
                change(&mut audio);
                if audio == before {
                    return Ok(());
                }
                if !wanted.hold(kind, member, audio) {
                    return Err(AudioError::TooManyUsers);
                }
                self.members_changed();
                if let Some(&party) = wanted.parties.get(&session) {
                    let audio = wanted.member_audio(member);
                    wanted.pending.member_changed(party, user_id, audio);
                }
                Ok(())
            },
            Wanted::publish_members,
        )
    }

    /// A session of `party` begins: its members are heard as the client
    /// database has it from now on.
    pub(crate) fn begin_session(
        &self,
        session: SessionId,
        party: PartyId,
        members: &BTreeMap<u64, MemberAudio>,
    ) {
        self.note(
            |wanted| {
                wanted.parties.insert(session, party);
                for (&user_id, audio) in members {
                    for (kind, heard) in [
                        (MixKind::Voice, audio.voice),
                        (MixKind::Stream, audio.stream),
                        (MixKind::Aux, audio.music),
                    ] {
                        let audio = UserAudio::from_store(heard);
                        // One that finds no room is heard as by default.
                        let _ = wanted.hold(kind, (session, user_id), audio);
                    }
                }
                self.members_changed();
            },
            Wanted::publish_members,
        );
    }

    /// A session ended: what was set for its members goes with it, but for
    /// what the client database keeps or is still to be told.
    pub(crate) fn forget_session(&self, session: SessionId) {
        self.clear_route(session);
        self.note(
            |wanted| {
                wanted.parties.remove(&session);
                for kind in MixKind::ALL {
                    let volumes = wanted.volumes_mut(kind);
                    volumes.retain(|(owner, _), _| *owner != session);
                }
                self.members_changed();
            },
            Wanted::publish_members,
        );
    }

    /// How the user hears a member of a session.
    pub(crate) fn heard(&self, kind: MixKind, session: SessionId, user_id: u64) -> UserAudio {
        lock(&self.inner.wanted).heard(kind, (session, user_id))
    }

    /// A number that changes whenever a member's volume or mute does.
    pub(crate) fn users_generation(&self) -> u64 {
        self.inner.io.users_generation()
    }

    fn members_changed(&self) {
        let generation = &self.inner.io.users_generation;
        generation.fetch_add(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use parties_store::settings::VoiceSettings;
    use parties_store::{Heard, NewParty, PartyAddress, Store, Timestamp};

    use super::*;
    use crate::audio::AudioHost;

    const SESSION: SessionId = SessionId(1);

    /// A service whose thread is never started.
    fn service() -> AudioService {
        let service = AudioService::new(&VoiceSettings::default(), Box::new(AudioHost::silent));
        service.shutdown();
        service
    }

    /// Two parties of one database.
    fn parties() -> [PartyId; 2] {
        let mut store = Store::open_in_memory().expect("a database");
        ["192.0.2.1", "192.0.2.2"].map(|host| {
            let host = parties_identity::Host::parse(host).expect("a host");
            let address = PartyAddress::new(host, 7800).expect("an address");
            store
                .add_party(
                    &NewParty::new(address, "Night Shift"),
                    Timestamp::from_unix_millis(0),
                )
                .expect("a party")
        })
    }

    #[test]
    fn member_settings_are_bounded_and_only_differences_are_kept() {
        let service = service();
        let set = |user, change: fn(&mut UserAudio)| {
            service.set_member(MixKind::Voice, SESSION, user, change)
        };
        for user in 0..MAX_USER_AUDIO_ENTRIES as u64 {
            set(user, |audio| audio.muted = true).expect("room for the member");
        }
        assert_eq!(
            set(u64::MAX, |audio| audio.volume = 0.5),
            Err(AudioError::TooManyUsers)
        );
        // Changing one that is held is fine, and the default frees a slot.
        set(3, |audio| audio.volume = 0.5).expect("the member is held");
        set(4, |audio| audio.muted = false).expect("back to the default");
        set(u64::MAX, |audio| audio.volume = 0.5).expect("a slot is free");
        let users = Arc::clone(&service.state().borrow().users);
        assert_eq!(
            users.values().filter(|audio| audio.muted).count(),
            MAX_USER_AUDIO_ENTRIES - 1
        );
        assert!(service.heard(MixKind::Voice, SESSION, 3).muted);
        assert!(!service.heard(MixKind::Voice, SESSION, 4).muted);
        assert!(!service.heard(MixKind::Voice, SessionId(2), 3).muted);

        let generation = service.users_generation();
        service.forget_session(SESSION);
        assert!(service.inner.state.borrow().users.is_empty());
        assert_ne!(service.users_generation(), generation);
    }

    #[test]
    fn a_session_begins_with_what_its_party_has_on_record_and_notes_what_changes() {
        let service = service();
        let [night, day] = parties();
        let mila = MemberAudio {
            voice: Heard {
                volume: 40,
                muted: false,
            },
            music: Heard {
                volume: 100,
                muted: true,
            },
            ..MemberAudio::default()
        };
        service.begin_session(SESSION, night, &[(7, mila)].into());
        service.begin_session(SessionId(2), day, &BTreeMap::new());
        let state = service.state().borrow().clone();
        assert!((state.user(SESSION, 7).volume - 0.4).abs() < 1e-6);
        assert!(state.music(SESSION, 7).muted);
        assert!(state.streams.is_empty());
        assert_eq!(state.user(SessionId(2), 7), UserAudio::default());
        // What came from the database is not written back to it.
        assert!(!service.begin_write());

        // A change of one thing is written with the others as they are; a
        // change that is none is not.
        for (session, muted) in [(SESSION, true), (SessionId(2), false)] {
            service
                .set_member(MixKind::Stream, session, 7, |audio| audio.muted = muted)
                .expect("room for the member");
        }
        assert!(service.begin_write());
        assert!(!service.begin_write(), "a write is on its way");
        // The session ends before that: what was changed is written all the
        // same.
        service.forget_session(SESSION);
        let unsaved = service.take_unsaved().expect("a change waits");
        assert!(unsaved.settings.is_none());
        let changed = MemberAudio {
            stream: Heard {
                volume: 100,
                muted: true,
            },
            ..mila
        };
        assert_eq!(unsaved.members, [(night, vec![(7, changed)])].into());
        assert!(service.take_unsaved().is_none());
    }
}
