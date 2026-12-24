//! What a sheet shows: read from the state, by what draws it and by what
//! leaves it.

use super::{member, party_menu::has_rows, whole::Whole};
use crate::{
    model::{
        Confirm, Dialog, EmojiTarget, KeyDialog, Layer, ListField, Message, MessageId, NewJoinCode,
        OpenList, PartyCard, PartyHeader, Popup, Prompt, Secret, SettingsPage, View,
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
    /// Somebody of the party in front, and what can be done about them.
    Member(Box<member::Shown>),
    /// The words that bring the key of the user back.
    Phrase(Secret<Vec<String>>),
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
        if let Some(id) = model.home_menu() {
            let mut parties = model.home_parties().into_iter();
            let party = parties.find(|party| party.id == id)?;
            return Some(Self::ListedParty(party));
        }
        match model.switcher().view {
            View::Party(_) => member::Shown::of(model).map(|shown| Self::Member(Box::new(shown))),
            View::Settings => match model.key_dialog() {
                Some(KeyDialog::RecoveryPhrase(words)) if may_show_words(model) => {
                    Some(Self::Phrase(words))
                }
                _ => None,
            },
            View::Home => None,
        }
    }

    /// What tells one sheet from another: the same one is not brought anew
    /// when something in it changes.
    pub(super) fn key(&self) -> String {
        let name = match self {
            Self::Question(_) => "question",
            Self::NewCode(..) => "new-code",
            Self::Code(_) => "code",
            Self::PartyMenu(_) => "party-menu",
            Self::ListedParty(_) => "listed-party",
            Self::Message(..) => "message",
            Self::Emoji(_) => "emoji",
            // Another member is another sheet: a finger that is on this one
            // must not find somebody else under it.
            Self::Member(shown) => return format!("member-{}", shown.card.user.0),
            Self::Phrase(_) => "phrase",
        };
        name.to_owned()
    }

    /// The layer that goes when the sheet is put away. The emoji are none:
    /// they are no part of the state.
    const fn layer(&self) -> Option<Layer> {
        Some(match self {
            Self::Question(_) | Self::NewCode(..) | Self::Code(_) => Layer::Dialog(Dialog::Prompt),
            Self::PartyMenu(_) => Layer::Popup(Popup::PartyMenu),
            Self::ListedParty(_) => Layer::Popup(Popup::HomeMenu),
            Self::Message(..) => Layer::Popup(Popup::MessageMenu),
            Self::Member(shown) => Layer::ProfileCard(shown.card.user),
            Self::Phrase(_) => Layer::Dialog(Dialog::Key),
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

/// Whether the words of the recovery phrase may be on show: over "Keys", the
/// page that asks for them, and not over a page that has the whole window.
pub(super) fn may_show_words(model: &ShellModel) -> bool {
    model.switcher().view == View::Settings
        && model.settings_page() == SettingsPage::Keys
        && Whole::of(model).is_none()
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
