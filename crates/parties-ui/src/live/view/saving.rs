//! The saves of the party settings that are under way.

use crate::live::effect::{Effect, SettingsSave, Then};
use crate::live::source::Sources;
use crate::live::view::ViewState;

/// The saves under way: at most one of the profile and one of a role in
/// each party. A second one is not sent meanwhile, for it would name a
/// revision the party has left behind, and the button is at rest.
///
/// A save begins with `CommitPartyProfile` or `SaveRole`, when there is
/// something to send: the button of the bar, Enter in the name, and in the
/// description Enter with the key of commands. Whichever it was, it ends
///
/// - at once when its request finds no place in the queue of the driver
///   ([`ViewState::not_asked`]);
/// - when the request fails, be it refused, out of time or without a
///   connection ([`Saves::failed`]);
/// - when the party has taken it ([`Saves::taken`]) and the window has the
///   revision the answer names, or a later one ([`Saves::follow`]). The
///   answer and the change come apart, in either order; where the party
///   found nothing to change there is only the answer. A role that is gone
///   has nothing to wait for, and neither has a party without a session:
///   its next one begins with all there is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Saves(Vec<Saving>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Saving {
    party: u64,
    save: SettingsSave,
    /// The revision at which the party has it, once it said so.
    taken: Option<u64>,
}

impl Saves {
    pub fn of_the_profile(&self, party: u64) -> bool {
        self.of(party)
            .any(|saving| saving.save == SettingsSave::Profile)
    }

    /// Whether a role of the party is being saved, whichever it is.
    pub fn of_a_role(&self, party: u64) -> bool {
        self.of(party)
            .any(|saving| matches!(saving.save, SettingsSave::Role(_)))
    }

    fn of(&self, party: u64) -> impl Iterator<Item = &Saving> {
        self.0.iter().filter(move |saving| saving.party == party)
    }

    pub fn begin(&mut self, party: u64, save: SettingsSave) {
        let taken = None;
        self.0.push(Saving { party, save, taken });
    }

    /// The party has what was saved, at `revision`.
    pub fn taken(&mut self, party: u64, save: SettingsSave, revision: u64) {
        for saving in &mut self.0 {
            if (saving.party, saving.save) == (party, save) {
                saving.taken = Some(revision);
            }
        }
    }

    /// The party does not have it.
    pub fn failed(&mut self, party: u64, save: SettingsSave) {
        self.0
            .retain(|saving| (saving.party, saving.save) != (party, save));
    }

    /// Ends the saves whose change the window has.
    pub fn follow(&mut self, sources: &Sources) {
        self.0.retain(|saving| {
            let Some(taken) = saving.taken else {
                return true;
            };
            let Some(session) = sources.session_of(saving.party) else {
                return false;
            };
            let here = match saving.save {
                SettingsSave::Profile => Some(session.data.settings.revision),
                SettingsSave::Role(role) => {
                    (session.data.roles.get(role.0)).map(|role| role.revision)
                }
            };
            here.is_some_and(|here| here < taken)
        });
    }
}

impl ViewState {
    /// Nobody runs `effects`, and nothing will be said of them: what the
    /// window counts as under way because of them is not.
    pub fn not_asked(&mut self, effects: &[Effect]) {
        self.attaching.not_asked(effects);
        for effect in effects {
            match effect {
                Effect::Request(ask) => match ask.then {
                    Then::Saved(save) => self.admin.saves.failed(ask.party, save),
                    Then::Moved { number, .. } => self.moving.failed(number),
                    _ => {}
                },
                // Nobody is on the way into a room for it.
                Effect::JoinVoice(join) => self.room_presses.ended(join.number),
                Effect::AskKey { request, .. } if self.keys.request() == Some(*request) => {
                    self.end_key_request();
                }
                Effect::RemoveKey { key } => {
                    self.keys.removing.retain(|removing| removing != key);
                }
                _ => {}
            }
        }
    }
}
