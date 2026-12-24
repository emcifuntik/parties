//! The names people go by in a party: the dialog that changes one, and what
//! it asks of the party.

use parties_proto::v2;

use super::super::effect::{Effect, PartyRequest, Then};
use super::super::source::Sources;
use super::super::view::ViewState;
use super::{ask, front};
use crate::model::{Nickname, NicknameOf, PartyId, Prompt};
use crate::msg;

/// The name the user goes by in a party, and the name they have without a
/// nickname there: of its session while there is one, else of the record.
fn own_names(sources: &Sources, party: u64) -> (Option<String>, String) {
    match sources.session_of(party) {
        Some(session) => {
            let own = session.data.own();
            (
                Some(own.nickname.clone()).filter(|nickname| !nickname.is_empty()),
                own.display_name.clone(),
            )
        }
        None => (
            sources
                .party(party)
                .and_then(|record| record.nickname.clone()),
            sources.client.settings.account.display_name.clone(),
        ),
    }
}

/// Opens the dialog that changes the user's name in `party`.
pub(super) fn ask_own_name(view: &mut ViewState, sources: &Sources, party: u64) {
    if sources.party(party).is_none() {
        return;
    }
    let (nickname, display_name) = own_names(sources, party);
    view.prompt = Some(Prompt::Nickname(Nickname {
        of: NicknameOf::Own {
            party: PartyId(party),
            party_name: sources.party_name(party),
        },
        name: nickname.unwrap_or(display_name),
    }));
}

/// Goes through with the dialog of a name in a party.
pub(super) fn set_nickname(view: &ViewState, sources: &Sources, nickname: Nickname) -> Vec<Effect> {
    let typed = nickname.name.trim().to_owned();
    match nickname.of {
        // An empty field, or the display name itself, leaves no name of
        // its own there.
        NicknameOf::Own {
            party: PartyId(party),
            party_name,
        } => {
            let (current, display_name) = own_names(sources, party);
            let wanted = Some(typed).filter(|name| !name.is_empty() && *name != display_name);
            if wanted == current {
                return Vec::new();
            }
            // A session that has ended is nobody to tell either: it stays
            // in the sources until the engine drops it.
            let live = sources.session_of(party).filter(|session| {
                !matches!(
                    session.data.connection,
                    parties_core::ConnectionState::Disconnected(_)
                )
            });
            match live {
                Some(session) => vec![ask(
                    party,
                    session,
                    PartyRequest::SetNickname(v2::SetNickname {
                        user_id: session.data.user_id,
                        nickname: wanted.clone().unwrap_or_default(),
                    }),
                    msg::failed_change_own_name(&party_name),
                    Then::KeepNickname(wanted),
                )],
                // Nobody to tell: the record keeps it for the next sign-in
                // to show on the Profile page.
                None => vec![Effect::SaveNickname {
                    party,
                    nickname: wanted,
                }],
            }
        }
        // An empty field keeps the name they have.
        NicknameOf::Member { user, current } => {
            let Some((party, session)) = front(view, sources) else {
                return Vec::new();
            };
            if typed.is_empty() || typed == current {
                return Vec::new();
            }
            let own = user.0 == session.data.user_id;
            vec![ask(
                party,
                session,
                PartyRequest::SetNickname(v2::SetNickname {
                    user_id: user.0,
                    nickname: typed.clone(),
                }),
                msg::failed_change_nickname(&current),
                if own {
                    Then::KeepNickname(Some(typed))
                } else {
                    Then::Nothing
                },
            )]
        }
    }
}
