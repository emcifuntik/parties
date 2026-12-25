//! Attaching files to the message being written: when the user is asked for
//! some.

use super::super::super::effect::{ChatCall, ChatKey, Effect};
use super::super::super::source::ChatData;
use super::super::super::view::ViewState;
use super::call;
use crate::model::Chat;
use crate::msg;

/// Asks for files for `chat`, as many as its message still takes. While the
/// ones of an earlier choice are on their way, for whatever chat, nobody is
/// asked: a phone gets one choice after the other.
pub(super) fn attach(
    view: &mut ViewState,
    chat: ChatKey,
    window: &ChatData,
    now_ms: i64,
) -> Vec<Effect> {
    if view.files_coming.is_some() {
        return Vec::new();
    }
    let room = Chat::MAX_UPLOADS.saturating_sub(window.uploads.len());
    if room == 0 {
        view.failed(msg::chat_error_attachments(), now_ms);
        return Vec::new();
    }
    vec![call(chat, ChatCall::Attach { room })]
}

#[cfg(test)]
mod tests {
    use parties_proto::v2::ChannelKind;

    use super::super::super::super::effect::{ChatDone, Outcome};
    use super::super::super::super::project::project;
    use super::super::super::super::source::{SessionKey, Sources};
    use super::super::super::super::testing::{
        self, GENERAL, NOW, channel, chat, data, party_data,
    };
    use super::super::super::{route, settle};
    use super::*;
    use crate::commands::Command;
    use crate::model::{ChannelId, FilesComing, PartyId, View};

    /// A second text channel of every party.
    const CLIPS: u64 = 52;
    const NIGHT: ChatKey = ChatKey {
        session: SessionKey(1),
        party: 1,
        channel: GENERAL,
    };

    /// Two parties, and the window on #general of the first.
    fn two_parties() -> (ViewState, Sources) {
        let mut sources = testing::sources(vec![
            (1, "Night Shift", Some(party_data("Night Shift"))),
            (2, "Day Shift", Some(party_data("Day Shift"))),
        ]);
        for session in &mut sources.sessions {
            let text = |id, name| (id, channel(id, ChannelKind::Text, name));
            session.data.channels = [text(GENERAL, "general"), text(CLIPS, "clips")]
                .into_iter()
                .collect();
            for id in [GENERAL, CLIPS] {
                session.data.chats.insert(id, chat(id, Vec::new()));
            }
        }
        let mut view = ViewState::new(true, "Mila");
        view.front = Some(1);
        view.view = View::Party(PartyId(1));
        (view, sources)
    }

    fn hears(view: &mut ViewState, sources: &Sources, done: ChatDone) {
        settle(view, sources, Outcome::Chat { chat: NIGHT, done }, NOW);
    }

    fn coming(view: &ViewState, sources: &Sources) -> FilesComing {
        project(sources, view, NOW).chat.files_coming
    }

    fn attaches(view: &mut ViewState, sources: &Sources) -> bool {
        !route(view, sources, Command::AttachFile, NOW).is_empty()
    }

    #[test]
    fn files_are_on_their_way_to_the_chat_they_were_chosen_for() {
        let (mut view, sources) = two_parties();
        // The question alone says nothing.
        assert!(attaches(&mut view, &sources));
        assert_eq!(coming(&view, &sources), FilesComing::No);
        hears(&mut view, &sources, ChatDone::FilesChosen);
        assert_eq!(coming(&view, &sources), FilesComing::Here);
        // One choice after the other, whatever chat that is for.
        assert!(!attaches(&mut view, &sources));
        assert!(view.toasts.is_empty(), "the button is off");

        let clips = Command::SelectChannel(ChannelId(CLIPS));
        route(&mut view, &sources, clips, NOW);
        assert_eq!(coming(&view, &sources), FilesComing::Elsewhere);
        assert!(!attaches(&mut view, &sources));
        // The same channel of another party is another one.
        view.front = Some(2);
        view.view = View::Party(PartyId(2));
        assert_eq!(coming(&view, &sources), FilesComing::Elsewhere);
        assert!(!attaches(&mut view, &sources));

        // They are here, with nobody looking.
        hears(&mut view, &sources, ChatDone::FilesHere);
        assert_eq!(coming(&view, &sources), FilesComing::No);
        assert!(attaches(&mut view, &sources));
    }

    #[test]
    fn a_text_goes_out_while_files_are_on_their_way() {
        let (mut view, sources) = two_parties();
        hears(&mut view, &sources, ChatDone::FilesChosen);
        view.draft = "Look at these".to_owned();
        let sent = route(&mut view, &sources, Command::SendDraft, NOW);
        assert_eq!(sent.len(), 1);
        assert_eq!(coming(&view, &sources), FilesComing::Here);
    }

    #[test]
    fn nothing_is_left_standing_when_the_chat_or_its_party_is_gone() {
        let (mut view, mut sources) = two_parties();
        hears(&mut view, &sources, ChatDone::FilesChosen);
        data(&mut sources).channels = [(CLIPS, channel(CLIPS, ChannelKind::Text, "clips"))]
            .into_iter()
            .collect();
        assert_eq!(coming(&view, &sources), FilesComing::Elsewhere);
        sources.sessions.remove(0);
        view.front = Some(2);
        view.view = View::Party(PartyId(2));
        assert_eq!(coming(&view, &sources), FilesComing::Elsewhere);
        hears(&mut view, &sources, ChatDone::FilesHere);
        assert_eq!(coming(&view, &sources), FilesComing::No);
        assert!(view.toasts.is_empty());
    }
}
