//! What a sheet shows: read from the state, by what draws it and by what
//! leaves it.

use super::party_menu::has_rows;
use crate::{
    model::{
        Confirm, Dialog, EmojiTarget, Layer, ListField, Message, MessageId, NewJoinCode, OpenList,
        PartyCard, PartyHeader, Popup, Prompt,
    },
    view_model::ShellModel,
};

/// What a sheet shows.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Shows {
    Question(Confirm),
    /// A join code that is asked about, and the open list of one of its
    /// choices.
    NewCode(NewJoinCode, Option<OpenList>),
    /// One that was made.
    Code(NewJoinCode),
    /// The menu of the party in front.
    PartyMenu(PartyHeader),
    ListedParty(PartyCard),
    /// What can be done with a message, and whether the user may pin it and
    /// delete it whoever wrote it.
    Message(Box<Message>, bool),
    /// Every emoji, for a reaction to a message.
    Emoji(MessageId),
}

impl Shows {
    /// What the state asks to be shown. A question is over anything else.
    pub(super) fn of(model: &ShellModel) -> Option<Self> {
        match model.prompt() {
            Some(Prompt::Confirm(question)) => return Some(Self::Question(question)),
            Some(Prompt::JoinCode(code)) if code.is_made() => return Some(Self::Code(code)),
            Some(Prompt::JoinCode(code)) => {
                return Some(Self::NewCode(code, open_choice(model)));
            }
            _ => {}
        }
        if model.party_menu_signal().get() && has_rows(model) {
            return Some(Self::PartyMenu(model.party()));
        }
        if let Some(EmojiTarget::Reaction(message)) = model.emoji_target() {
            return Some(Self::Emoji(message));
        }
        if model.message_menu_signal().get() {
            let chat = model.chat();
            let entry = chat.menu.and_then(|id| chat.message(id));
            if let Some(entry) = entry {
                return Some(Self::Message(Box::new(entry.clone()), chat.can_moderate));
            }
        }
        let id = model.home_menu()?;
        let party = model
            .home_parties()
            .into_iter()
            .find(|party| party.id == id)?;
        Some(Self::ListedParty(party))
    }

    /// What tells one sheet from another: the same one is not brought anew
    /// when something in it changes.
    pub(super) const fn key(&self) -> &'static str {
        match self {
            Self::Question(_) => "question",
            Self::NewCode(..) => "new-code",
            Self::Code(_) => "code",
            Self::PartyMenu(_) => "party-menu",
            Self::ListedParty(_) => "listed-party",
            Self::Message(..) => "message",
            Self::Emoji(_) => "emoji",
        }
    }

    /// The layer that goes when the sheet is put away. The emoji are none:
    /// they are no part of the state.
    const fn layer(&self) -> Option<Layer> {
        Some(match self {
            Self::Question(_) | Self::NewCode(..) | Self::Code(_) => Layer::Dialog(Dialog::Prompt),
            Self::PartyMenu(_) => Layer::Popup(Popup::PartyMenu),
            Self::ListedParty(_) => Layer::Popup(Popup::HomeMenu),
            Self::Message(..) => Layer::Popup(Popup::MessageMenu),
            Self::Emoji(_) => return None,
        })
    }

    /// Follows the sheet that a finger put away.
    pub(super) fn leave(&self, model: &ShellModel) {
        let Some(layer) = self.layer() else {
            model.close_emoji_picker();
            return;
        };
        let state = model.snapshot();
        // The list of a choice stands in the sheet and goes with it.
        if state.open_list.is_some() {
            model.leave(&state, Layer::Popup(Popup::List));
        }
        model.leave(&state, layer);
    }

    /// Whether a finger may put it away: a code is not shown twice.
    pub(super) const fn may_go(&self) -> bool {
        !matches!(self, Self::Code(_))
    }

    /// Whether the content starts at its top over `before`.
    pub(super) fn starts_anew(&self, before: Option<&Self>) -> bool {
        before.is_none_or(|before| before.key() != self.key() || before.choice() != self.choice())
    }

    /// The choice whose list is open in it.
    pub(super) fn choice(&self) -> Option<ListField> {
        match self {
            Self::NewCode(_, Some(list)) => Some(list.field),
            _ => None,
        }
    }

    /// The layer "back" leaves: the list of a choice goes before its sheet.
    pub(super) fn top_layer(&self) -> Option<Layer> {
        if self.choice().is_some() {
            Some(Layer::Popup(Popup::List))
        } else {
            self.layer()
        }
    }
}

/// Closes the menus that have nothing left to show: nobody would see one
/// open, and it would come up by itself once it had a row again.
pub(super) fn close_empty_menus(model: &ShellModel) {
    let party = model.party_menu_signal();
    if party.get() && !has_rows(model) {
        party.set(false);
    }
    let of_nobody = model
        .home_menu()
        .is_some_and(|id| model.home_parties().iter().all(|party| party.id != id));
    if of_nobody {
        model.home_menu_signal().set(false);
    }
    // The message was deleted, or another chat is on show.
    let menu = model.message_menu_signal();
    if menu.get() {
        let chat = model.chat();
        if chat.menu.and_then(|id| chat.message(id)).is_none() {
            menu.set(false);
        }
    }
    if let Some(EmojiTarget::Reaction(message)) = model.emoji_target()
        && model.chat().message(message).is_none()
    {
        model.close_emoji_picker();
    }
}

/// The open list of one of the choices for a join code.
fn open_choice(model: &ShellModel) -> Option<OpenList> {
    model.open_list().filter(|list| {
        matches!(
            list.field,
            ListField::PromptCodeRole | ListField::PromptCodeExpires
        )
    })
}
