//! The user's own mute.

use super::super::effect::Effect;
use super::super::source::Sources;
use super::super::view::ViewState;
use super::voice;

/// Mutes the user, or lifts the mute that is there.
pub fn toggle(view: &ViewState, sources: &Sources) -> Vec<Effect> {
    voice(view, sources)
        .map(|(_, session)| set(view, sources, !session.data.voice.muted))
        .unwrap_or_default()
}

/// Mutes the user, or lifts their mute.
pub fn set(view: &ViewState, sources: &Sources, muted: bool) -> Vec<Effect> {
    let Some((party, session)) = voice(view, sources) else {
        return Vec::new();
    };
    // A moderator muted the user: the button is off, and so is the hotkey,
    // until they take it back.
    if session.data.own().server_muted {
        return Vec::new();
    }
    let mut effects = vec![Effect::SetMuted {
        session: session.key,
        party,
        muted,
    }];
    // Speaking while deafened makes no sense: unmuting turns the sound back
    // on.
    if !muted && session.data.voice.deafened {
        effects.push(Effect::SetDeafened {
            session: session.key,
            party,
            deafened: false,
        });
    }
    effects
}

#[cfg(test)]
mod tests {
    use super::super::super::source::SessionKey;
    use super::super::super::testing::{NOW, one_party};
    use super::super::route;
    use super::*;
    use crate::commands::Command;

    #[test]
    fn a_mute_that_is_set_does_not_depend_on_the_one_that_is_there() {
        let mut sources = one_party();
        let mut view = ViewState::new(true, "Mila");
        view.front = Some(1);
        for there in [false, true] {
            sources.sessions[0].data.voice.muted = there;
            for muted in [false, true] {
                assert_eq!(
                    route(&mut view, &sources, Command::SetMuted(muted), NOW),
                    [Effect::SetMuted {
                        session: SessionKey(1),
                        party: 1,
                        muted
                    }]
                );
            }
        }
    }
}
