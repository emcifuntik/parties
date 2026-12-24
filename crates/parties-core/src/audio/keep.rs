//! What the client database keeps of the audio, and when it is written.
//!
//! Two things are kept: the settings of the page "Voice and audio"
//! (`parties_store::settings::VoiceSettings`), and how the user hears single
//! members of a party (`parties_store::MemberAudio`). The engine reads and
//! writes both; a caller only sets them.
//!
//! - **What changed is noted** ([`Pending`]) under the lock of what is
//!   wanted, and written once nothing has changed for
//!   [`SETTINGS_PERSIST_DELAY`]: a slider that is dragged is one write.
//!   [`Engine::close`](crate::Engine::close) writes it at once.
//! - **The writes are in order.** What waits is taken while the store is
//!   held, so of two writes the second carries the newer values; and a
//!   session that begins writes what waits before it reads, so that a party
//!   the user left a moment ago is found as they left it.
//! - **A write that fails is told in the log**, and what one hears stays as
//!   it was set.

use std::collections::BTreeMap;
use std::sync::Arc;

use parties_store::settings::VoiceSettings;
use parties_store::{MemberAudio, PartyId, Store, StoreError};

use super::AudioSettings;
use super::service::{AudioService, lock};
use crate::engine::Shared;
use crate::limits::{MAX_USER_AUDIO_ENTRIES, SETTINGS_PERSIST_DELAY};

/// What was changed and is not written yet.
#[derive(Clone, Debug, Default)]
pub(super) struct Pending {
    settings: bool,
    /// How the members are heard that were changed, with the number of the
    /// change. At most [`MAX_USER_AUDIO_ENTRIES`]; past that the one changed
    /// longest ago goes unwritten.
    members: BTreeMap<(PartyId, u64), (u64, MemberAudio)>,
    /// How many changes there were.
    changes: u64,
    /// A write is on its way.
    writing: bool,
}

impl Pending {
    /// The settings or the devices were set, and `changed` or not.
    pub(super) const fn settings_changed(&mut self, changed: bool) {
        if changed {
            self.settings = true;
            self.changes += 1;
        }
    }

    /// How the user hears a member of `party` was changed to `audio`.
    pub(super) fn member_changed(&mut self, party: PartyId, user_id: u64, audio: MemberAudio) {
        self.changes += 1;
        self.members.insert((party, user_id), (self.changes, audio));
        if self.members.len() > MAX_USER_AUDIO_ENTRIES {
            let changed = |(_, (change, _)): &(&(PartyId, u64), &(u64, MemberAudio))| *change;
            let oldest = self.members.iter().min_by_key(changed);
            if let Some(oldest) = oldest.map(|(member, _)| *member) {
                self.members.remove(&oldest);
            }
        }
    }
}

/// The row of the settings: the settings and the names of the two devices.
#[derive(Debug)]
pub(super) struct UnsavedSettings {
    settings: AudioSettings,
    input: Option<String>,
    output: Option<String>,
}

impl UnsavedSettings {
    /// Writes them into the row, which has settings of others as well.
    pub(super) fn write(self, voice: &mut VoiceSettings) {
        self.settings.to_store(voice);
        voice.input_device = self.input;
        voice.output_device = self.output;
    }
}

/// What a write to the client database carries.
#[derive(Debug)]
pub(super) struct Unsaved {
    pub(super) settings: Option<UnsavedSettings>,
    /// By party, the member changed last at the end.
    pub(super) members: BTreeMap<PartyId, Vec<(u64, MemberAudio)>>,
}

impl AudioService {
    /// Whether the caller is to see to the write of what changed: something
    /// did, and no write is on its way.
    pub(super) fn begin_write(&self) -> bool {
        let pending = &mut lock(&self.inner.wanted).pending;
        let waits = pending.settings || !pending.members.is_empty();
        waits && !core::mem::replace(&mut pending.writing, true)
    }

    /// How many changes there were that the client database keeps.
    fn changes(&self) -> u64 {
        lock(&self.inner.wanted).pending.changes
    }

    /// What the client database does not have; `None` when it has all. A
    /// change after this call starts a write of its own.
    pub(super) fn take_unsaved(&self) -> Option<Unsaved> {
        let mut wanted = lock(&self.inner.wanted);
        wanted.pending.writing = false;
        let settings = core::mem::take(&mut wanted.pending.settings).then(|| {
            let state = self.inner.state.borrow();
            UnsavedSettings {
                settings: wanted.settings,
                input: wanted.input.saved_name(&state.input),
                output: wanted.output.saved_name(&state.output),
            }
        });
        let mut changed: Vec<_> = core::mem::take(&mut wanted.pending.members)
            .into_iter()
            .collect();
        changed.sort_unstable_by_key(|(_, (change, _))| *change);
        let mut members: BTreeMap<PartyId, Vec<(u64, MemberAudio)>> = BTreeMap::new();
        for ((party, user_id), (_, audio)) in changed {
            members.entry(party).or_default().push((user_id, audio));
        }
        (settings.is_some() || !members.is_empty()).then_some(Unsaved { settings, members })
    }
}

/// Sees to it that what changed is written to the client database, once for
/// all the changes that follow each other within [`SETTINGS_PERSIST_DELAY`].
pub(super) fn persist(engine: &Arc<Shared>) {
    if !engine.audio.begin_write() {
        // Nothing changed, or the write on its way will take the newest.
        return;
    }
    let shared = Arc::clone(engine);
    engine.runtime.spawn(async move {
        let mut seen = shared.audio.changes();
        loop {
            tokio::time::sleep(SETTINGS_PERSIST_DELAY).await;
            let changes = shared.audio.changes();
            if changes == seen {
                break;
            }
            seen = changes;
        }
        write_unsaved(&shared).await;
    });
}

/// Writes what the client database does not have yet. The engine does it as
/// it closes, too: a change made right before the program ends is kept.
pub(crate) async fn write_unsaved(engine: &Arc<Shared>) {
    let shared = Arc::clone(engine);
    // `None`: the runtime is ending, and nothing is written any more.
    let _ = engine
        .with_store(move |store, _| write_into(store, &shared.audio))
        .await;
}

fn write_into(store: &mut Store, audio: &AudioService) {
    // Taken while the store is held: of two writes, the one that comes
    // second carries the newer values.
    let Some(unsaved) = audio.take_unsaved() else {
        return;
    };
    if let Some(settings) = unsaved.settings
        && let Err(error) = write_settings(store, settings)
    {
        tracing::warn!(%error, "the audio settings were not written");
    }
    for (party, members) in unsaved.members {
        match store.set_member_audio(party, &members) {
            // A party that was taken off the list meanwhile keeps nothing.
            Ok(()) | Err(StoreError::UnknownParty) => {}
            Err(error) => tracing::warn!(%error, "the volumes of members were not written"),
        }
    }
}

fn write_settings(store: &mut Store, settings: UnsavedSettings) -> Result<(), StoreError> {
    let mut voice = store.voice_settings()?;
    settings.write(&mut voice);
    store.set_voice_settings(&voice)
}

/// How the user hears the members of `party`: what the client database has,
/// once it has what is still to be written. What cannot be read is the
/// default: it is not worth failing a sign-in for.
pub(crate) fn members_of(
    store: &mut Store,
    audio: &AudioService,
    party: PartyId,
) -> BTreeMap<u64, MemberAudio> {
    write_into(store, audio);
    store.member_audio(party).unwrap_or_else(|error| {
        tracing::warn!(%error, "the volumes of members could not be read");
        BTreeMap::new()
    })
}
