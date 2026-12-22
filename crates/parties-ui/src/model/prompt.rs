//! The small dialogs of a party: a few fields, a code shown once, or a
//! question before something that cannot be taken back.

use super::{AdminChannel, KeyKind, MessageId, NewJoinCode, PartyId, Picker, UserId};

/// A small dialog over the window. One is open at a time.
#[derive(Clone, Debug, PartialEq)]
pub enum Prompt {
    /// "Create a voice room" or "Create a text channel".
    CreateChannel(CreateChannel),
    RenameChannel(RenameChannel),
    /// A join code from the party menu: what it is to be, then, once the
    /// party made it, the code in full this once.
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
            // The note of a join code that is not made yet.
            Self::JoinCode(code) if !code.is_made() => Some(&code.note),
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
            Self::JoinCode(code) if !code.is_made() => code.note = name,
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

impl Confirm {
    /// "Leave party" while the party can be reached: the party ends the
    /// membership, then this device forgets the party.
    pub fn leave(party: &str) -> Self {
        Self {
            action: ConfirmAction::LeaveParty,
            title: format!("Leave {party}?"),
            body: format!(
                "{party} ends your membership: your roles go, and you need a new join code \
                 to come back. Your messages stay."
            ),
            accept: "Leave".to_owned(),
        }
    }

    /// "Leave party" while the party cannot be reached: nothing can end the
    /// membership, so only this device forgets the party.
    pub fn leave_unreachable(id: PartyId, party: &str) -> Self {
        Self {
            action: ConfirmAction::ForgetParty(id),
            title: format!("Leave {party}?"),
            body: format!(
                "{party} cannot be reached, so you stay a member there. The party is only \
                 removed from this device."
            ),
            accept: "Remove from this device".to_owned(),
        }
    }

    /// "Remove from this device" of a card of Home.
    pub fn forget(id: PartyId, party: &str) -> Self {
        Self {
            action: ConfirmAction::ForgetParty(id),
            title: format!("Remove {party} from this device?"),
            body: format!(
                "You stay a member of {party}: only this device forgets it. A join code \
                 brings it back."
            ),
            accept: "Remove".to_owned(),
        }
    }
}

impl Confirm {
    /// "Remove" of a key of "Your keys": the parties stop taking the key,
    /// and this device forgets it.
    pub fn remove_key(key: u32, name: &str, kind: KeyKind) -> Self {
        let left = match kind {
            KeyKind::Passkey => "The passkey itself stays with its provider: delete it there too.",
            KeyKind::HardwareKey => "The hardware key itself keeps what is on it.",
        };
        Self {
            action: ConfirmAction::RemoveKey(key),
            title: format!("Remove {name}?"),
            body: format!("Your parties stop taking this key, and this device forgets it. {left}"),
            accept: "Remove".to_owned(),
        }
    }

    /// "Use another identity": the key leaves this device, and with it
    /// every membership unless its recovery phrase is kept.
    pub fn use_another_identity() -> Self {
        Self {
            action: ConfirmAction::RemoveIdentity,
            title: "Use another identity?".to_owned(),
            body: "Your key is removed from this device. Unless you keep its recovery \
                   phrase, it is lost, and with it your membership of every party."
                .to_owned(),
            accept: "Remove my key".to_owned(),
        }
    }

    /// "Restart to update" while the user is in a voice room: a restart
    /// ends the call, and only they decide that.
    pub fn restart_in_a_call(version: &str) -> Self {
        Self {
            action: ConfirmAction::RestartToUpdate,
            title: "Leave the call and update?".to_owned(),
            body: format!(
                "Parties closes to install version {version} and opens again. You leave the \
                 voice room you are in."
            ),
            accept: "Leave and restart".to_owned(),
        }
    }
}

/// What a [`Confirm`] goes through with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmAction {
    /// Restart into the update that is ready, out of a call.
    RestartToUpdate,
    /// Remove the identity from this device: "Use another identity".
    RemoveIdentity,
    /// Take a passkey or a hardware key out of the identity's keys.
    RemoveKey(u32),
    /// Leave the party in view: the party ends the membership, and the
    /// party is taken off this device's list.
    LeaveParty,
    /// Take a party off this device's list only. The membership stays.
    ForgetParty(PartyId),
    Kick(UserId),
    Ban(UserId),
    /// Delete the role in the role editor.
    DeleteRole,
    DeleteChannel(AdminChannel),
    /// Delete a message of the chat in view.
    DeleteMessage(MessageId),
}
