//! What the end of a request on a session does to the view state.

use parties_core::RequestError;
use parties_proto::v2::ChannelKind;

use super::super::admin::move_refused;
use super::{edited_role, first_page, new_code};
use crate::live::effect::{Answer, Effect, PageKind, Then};
use crate::live::project::rooms_of;
use crate::live::source::Sources;
use crate::live::text;
use crate::live::view::{Saving, ViewState};
use crate::model::{AdminChannel, ChannelId, Prompt, RoomId};

/// The request is over: the party answered it, or it was not done, which
/// is told.
pub(super) fn requested(
    view: &mut ViewState,
    sources: &Sources,
    party: u64,
    failed: &str,
    then: Then,
    result: Result<Answer, RequestError>,
    now_ms: i64,
) -> Vec<Effect> {
    if let Then::Moved(user) = then {
        view.moving.answered(party, user, result.is_ok(), now_ms);
    }
    if view.front == Some(party) {
        save_ended(view, &then, result.is_ok());
    }
    match result {
        Ok(answer) => answered(view, sources, party, then, answer, now_ms),
        // A page that only refreshes what it shows says nothing.
        Err(_) if then == Then::KeepStats => Vec::new(),
        // A party makes join codes only once its host told it the
        // address people reach it at. The status says that the party
        // cannot, and of the things a member can run into this is the
        // one: the sentence names it, and what the host has to do.
        Err(RequestError::FailedPrecondition { .. })
            if matches!(then, Then::ShowCodeInPrompt | Then::ShowCodeOnPage) =>
        {
            view.failed(text::no_join_codes().to_owned(), now_ms);
            Vec::new()
        }
        Err(error) => {
            let said = match then {
                Then::Moved(user) => {
                    let session = sources.session_of(party);
                    let rooms = session.map(|session| rooms_of(&session.data, user));
                    move_refused(failed, &error, rooms.is_some_and(|rooms| !rooms.is_empty()))
                }
                _ => text::refused(failed, &error),
            };
            view.failed(said, now_ms);
            Vec::new()
        }
    }
}

/// A save of the settings of the party in front has ended.
fn save_ended(view: &mut ViewState, then: &Then, taken: bool) {
    let admin = &mut view.admin;
    match then {
        Then::ProfileSaved if taken => admin.profile.saving.iter_mut().for_each(Saving::taken),
        Then::ProfileSaved => admin.profile.saving = None,
        Then::RoleSaved(role) => {
            let ended = admin.role_saving.as_mut().filter(|(id, _)| id == role);
            match ended {
                Some((_, saving)) if taken => saving.taken(),
                Some(_) => admin.role_saving = None,
                None => {}
            }
        }
        _ => {}
    }
}

/// The request was answered: what the window does about it.
fn answered(
    view: &mut ViewState,
    sources: &Sources,
    party: u64,
    then: Then,
    answer: Answer,
    now_ms: i64,
) -> Vec<Effect> {
    let Some(session) = sources.session_of(party) else {
        return Vec::new();
    };
    let data = &session.data;
    let fetch = |kind| Effect::Fetch {
        session: session.key,
        party,
        page: first_page(kind),
    };
    match (then, answer) {
        (Then::ShowCodeInPrompt, Answer::JoinCode(result)) => {
            let pages = view.admin.pages.entry(party).or_default();
            let listed = pages.codes_loaded;
            // The code is in the list of the Join codes page from now on;
            // its full text is in the dialog and nowhere else.
            if let Some(code) = new_code(data, pages, &result, now_ms)
                && view.front == Some(party)
            {
                view.prompt = Some(Prompt::JoinCode(code));
            }
            if listed {
                vec![fetch(PageKind::JoinCodes)]
            } else {
                Vec::new()
            }
        }
        (Then::ShowCodeOnPage, Answer::JoinCode(result)) => {
            let pages = view.admin.pages.entry(party).or_default();
            if let Some(code) = new_code(data, pages, &result, now_ms)
                && view.front == Some(party)
            {
                view.admin.created = Some(code);
            }
            vec![fetch(PageKind::JoinCodes)]
        }
        (Then::EditNewRole, Answer::Role(role)) => {
            if view.front == Some(party) {
                view.admin.role_draft = Some(edited_role(data, &role));
                view.admin.role_name_typed = None;
            }
            Vec::new()
        }
        (Then::NewChannel, Answer::Channel(channel)) => {
            if view.front == Some(party) {
                let created = if channel.kind == ChannelKind::Voice as i32 {
                    AdminChannel::Voice(RoomId(channel.id))
                } else {
                    AdminChannel::Text(ChannelId(channel.id))
                };
                view.admin.channel = Some(created);
                view.admin.override_target = None;
                view.admin.extra_overrides.clear();
                view.admin.channel_name.clone_from(&channel.name);
                view.admin.channel_topic.clone_from(&channel.topic);
            }
            Vec::new()
        }
        (Then::KeepStats, Answer::Stats(stats)) => {
            view.admin.pages.entry(party).or_default().stats = Some(stats);
            Vec::new()
        }
        (Then::Refetch(kind), _) => vec![fetch(kind)],
        (Then::KeepNickname(nickname), _) => vec![Effect::SaveNickname { party, nickname }],
        _ => Vec::new(),
    }
}
