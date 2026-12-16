//! The small dialogs of a party: a few fields, a code shown once, or a
//! question before something that cannot be taken back.

use super::{AdminChannel, MessageId, NewJoinCode, PartyId, Picker, UserId};

/// A small dialog over the window. One is open at a time.
#[derive(Clone, Debug, PartialEq)]
pub enum Prompt {
    /// "Create a voice room" or "Create a text channel".
    CreateChannel(CreateChannel),
    RenameChannel(RenameChannel),
    /// The join code the party menu created, shown in full this once.
    JoinCode(NewJoinCode),
    Confirm(Confirm),
    /// People or roles to pick from: who gets a role, which roles a member
    /// holds.
    Pick(Picker),
    /// The name someone goes by in a party.
    Nickname(Nickname),
    /// A join link as a QR code, for a phone to scan.
    JoinQr(JoinQr),
}

impl Prompt {
    /// The text of the name field, for the dialogs that have one.
    pub fn name(&self) -> Option<&str> {
        match self {
            Self::CreateChannel(create) => Some(&create.name),
            Self::RenameChannel(rename) => Some(&rename.name),
            Self::Nickname(nickname) => Some(&nickname.name),
            // The search field of a list of people.
            Self::Pick(picker) if picker.searchable() => Some(&picker.search),
            Self::JoinCode(_) | Self::Confirm(_) | Self::Pick(_) | Self::JoinQr(_) => None,
        }
    }

    /// Puts `name` into the name field, where there is one.
    pub fn set_name(&mut self, name: String) {
        match self {
            Self::CreateChannel(create) => create.name = name,
            Self::RenameChannel(rename) => rename.name = name,
            Self::Nickname(nickname) => nickname.name = name,
            Self::Pick(picker) if picker.searchable() => picker.search = name,
            Self::JoinCode(_) | Self::Confirm(_) | Self::Pick(_) | Self::JoinQr(_) => {}
        }
    }
}

/// What "Create a voice room" and "Create a text channel" hold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreateChannel {
    /// A voice room, or else a text channel.
    pub voice: bool,
    /// The text in the name field.
    pub name: String,
    /// How many people fit, ready to show: "No limit". Voice rooms only.
    pub user_limit: String,
    /// Only chosen roles can read it. Text channels only.
    pub private: bool,
}

impl CreateChannel {
    pub fn new(voice: bool) -> Self {
        Self {
            voice,
            name: String::new(),
            user_limit: "No limit".to_owned(),
            private: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenameChannel {
    pub channel: AdminChannel,
    /// The text in the name field.
    pub name: String,
}

/// A join code shown as a QR code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JoinQr {
    /// The link the picture holds: the join code in its other spelling,
    /// with the address, the party's key and the secret.
    pub link: String,
    /// The party it lets into.
    pub party: String,
    /// How often the code works and until when, as the view of the code
    /// says it ([`NewJoinCode::validity`]).
    pub validity: String,
}

/// Whose name in a party a dialog changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NicknameOf {
    /// A member of the party in view, renamed by someone who may.
    Member { user: UserId, current: String },
    /// The user themself, in one of their parties.
    Own { party: PartyId, party_name: String },
}

/// The dialog that changes the name someone goes by in a party.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Nickname {
    pub of: NicknameOf,
    /// The text in the name field.
    pub name: String,
}

impl Nickname {
    pub fn title(&self) -> String {
        match &self.of {
            NicknameOf::Member { current, .. } => format!("Nickname of {current}"),
            NicknameOf::Own { party_name, .. } => format!("Your name in {party_name}"),
        }
    }

    /// The line under the field: what an empty field means.
    pub fn hint(&self) -> &'static str {
        match self.of {
            NicknameOf::Member { .. } => "Only this party sees it. Empty keeps the name they have.",
            NicknameOf::Own { .. } => "Only this party sees it. Empty uses your display name.",
        }
    }
}

/// A question before something that cannot be taken back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Confirm {
    pub action: ConfirmAction,
    /// "Kick Maks?"
    pub title: String,
    /// What follows from it, in a sentence or two.
    pub body: String,
    /// The word on the button that goes through with it: "Kick".
    pub accept: String,
}

/// What a [`Confirm`] goes through with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmAction {
    /// Leave the party in view.
    LeaveParty,
    Kick(UserId),
    Ban(UserId),
    /// Delete the role in the role editor.
    DeleteRole,
    DeleteChannel(AdminChannel),
    /// Delete a message of the chat in view.
    DeleteMessage(MessageId),
}
