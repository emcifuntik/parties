//! Home: the user's parties and their state, the identity card, and the
//! "Add a party" card.

use super::{Avatar, PartyIcon, PartyId, Picture, Secret};
use crate::msg;

/// What the Home view shows besides the user's own profile, which is
/// [`SelfState`](super::SelfState).
#[derive(Clone, Debug, PartialEq)]
pub struct Home {
    pub parties: Vec<PartyCard>,
    pub identity: IdentityCard,
}

/// One row of "Your parties".
#[derive(Clone, Debug, PartialEq)]
pub struct PartyCard {
    pub id: PartyId,
    pub name: String,
    pub icon: PartyIcon,
    /// The picture the party chose for itself; `None` draws `icon`. Known
    /// for a party the client is signed in to.
    pub picture: Option<Picture>,
    /// Host and port, as the party was added.
    pub address: String,
    /// The party only admits members with a join code ("Private").
    pub locked: bool,
    pub link: PartyLink,
    /// The voice rooms with people in them. Known for a connected party.
    pub rooms: Vec<RoomPreview>,
}

/// How the client stands with a party.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PartyLink {
    /// The client is connected to it.
    Connected {
        online: u32,
        capacity: u32,
        latency_ms: u32,
    },
    /// It answers the server query; the client is not connected to it.
    Reachable {
        /// How many are signed in; `None` when the party keeps that to its
        /// members.
        online: Option<u32>,
        /// How many it admits; 0 when it has no limit or does not tell.
        capacity: u32,
        latency_ms: u32,
    },
    /// It does not answer. `last_seen` is ready to show: "3 days ago", or
    /// [`Self::NEVER_SEEN`].
    Offline { last_seen: String },
    /// Something answers the server query at its address, with another
    /// key than the one the client has pinned for the party: whoever is
    /// there is not the party the user saved. Nothing of what it said is
    /// shown, and the party is not online.
    OtherServer,
    /// The connection dropped and the client is trying again.
    Reconnecting { attempt: u32 },
}

impl PartyLink {
    /// What stands for the time in [`Self::Offline`] of a party that never
    /// answered on this device.
    pub const NEVER_SEEN: &str = "never";

    /// The party answers right now.
    pub const fn is_online(&self) -> bool {
        matches!(self, Self::Connected { .. } | Self::Reachable { .. })
    }

    pub const fn is_connected(&self) -> bool {
        matches!(self, Self::Connected { .. })
    }

    /// Who is there, of a party that answers: "12 of 64 online". It may keep
    /// its numbers to its members, and it may have no limit.
    pub fn attendance(&self) -> Option<String> {
        match self {
            Self::Connected {
                online, capacity, ..
            } => Some(msg::home_members_online(online, capacity)),
            Self::Reachable {
                online, capacity, ..
            } => Some(match (online, capacity) {
                (Some(online), 0) => msg::home_online_count(online),
                (Some(online), capacity) => msg::home_members_online(online, capacity),
                (None, _) => msg::home_party_online().to_owned(),
            }),
            Self::Offline { .. } | Self::OtherServer | Self::Reconnecting { .. } => None,
        }
    }
}

/// A voice room with people in it, as a party row previews it.
#[derive(Clone, Debug, PartialEq)]
pub struct RoomPreview {
    pub name: String,
    /// The first few people of the room, for the row of pictures.
    pub avatars: Vec<Avatar>,
    /// Everyone in the room, the ones without a picture here included.
    pub people: u32,
}

/// The user's key, as Home shows it under the profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdentityCard {
    /// The short form of the key fingerprint: "5E:7A:91:C2:4D:3F:08:B1".
    pub fingerprint: String,
    pub key: KeyStorage,
}

/// Where the identity key is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyStorage {
    /// In the operating system's keystore on this device.
    Device,
    /// On a hardware key; each start of the client asks for it once.
    HardwareKey,
    /// In a passkey, with a copy in this device's keystore.
    Passkey,
}

impl KeyStorage {
    /// The line under the fingerprint.
    pub fn label(self) -> &'static str {
        match self {
            Self::Device => msg::home_key_device(),
            Self::HardwareKey => msg::home_key_hardware(),
            Self::Passkey => msg::home_key_passkey(),
        }
    }
}

/// The "Join a party" dialog, while it is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JoinDialog {
    /// The text in the one field of the dialog: a join code, or the
    /// `parties://` link that is another spelling of one.
    pub code: Secret<String>,
    /// What that text holds, read from the text alone: shown before
    /// anything is sent anywhere.
    pub holds: JoinHolds,
    /// What the party the code names answered.
    pub server: JoinServer,
    /// The name the user wants in this party.
    pub name: String,
    /// Why the last attempt was refused, ready to show.
    pub error: Option<String>,
}

/// What the text in the join dialog holds. It is read from the text alone,
/// so the dialog can say where a code leads before the client has sent
/// anything there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JoinHolds {
    /// The field is empty.
    Nothing,
    /// The text is shorter than a join code: it is still being typed.
    Unfinished,
    /// The text is no join code. `reason` says what is wrong with it, ready
    /// to show: a typing mistake above all, which the check of a code
    /// tells before anything is sent.
    Invalid { reason: String },
    /// A whole join code, or its link.
    Party {
        /// Host and port the code leads to, ready to show.
        address: String,
        /// The code has a secret that admits its bearer. One without only
        /// says where the party is: enough for a member, and for a party
        /// that anyone may join.
        admits: bool,
    },
}

impl JoinHolds {
    /// What the dialog says about a code that is none, when the check of
    /// its symbols failed.
    pub fn typing_mistake() -> &'static str {
        msg::join_typing_mistake()
    }

    /// The line about the key: the same for every whole code, since a code
    /// always names the party's key, by a hash of it.
    pub fn key_line() -> &'static str {
        msg::join_key_line()
    }

    /// The line under the key line of a code without a secret.
    pub fn address_only_line() -> &'static str {
        msg::join_address_only()
    }

    /// Whether the text is a whole join code.
    pub const fn is_party(&self) -> bool {
        matches!(self, Self::Party { .. })
    }
}

/// The check of a party's key, while its dialog is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustDialog {
    pub party_name: String,
    /// Host and port the client connected to.
    pub address: String,
    pub kind: TrustKind,
}

/// Why the key of a party is shown to the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrustKind {
    /// The client has never connected to this party.
    FirstContact {
        /// The short form of the party's key fingerprint.
        fingerprint: String,
        /// The key is the one the invite link named.
        matches_link: bool,
        /// Keep the key as the party's pin.
        remember: bool,
    },
    /// The party presents another key than the one the client trusts. The
    /// connection is refused; a new join code from the party's owner is
    /// the way back.
    KeyChanged {
        known: String,
        /// Since when the known key is trusted, ready to show: "14 Mar 2026".
        trusted_since: String,
        presented: String,
    },
    /// A join code the user pasted names another key than the one this
    /// device trusts for the party at its address. Nothing was sent; the
    /// user may trust the code's key instead ("Trust the new key").
    NewKeyInCode {
        /// The six words of the key this device trusts.
        known: String,
        /// The hash the code names the key by: a code carries no more of
        /// it, so it has no words.
        named: String,
    },
}

impl TrustKind {
    /// The key the user is asked about, as the question shows it: what
    /// "Trust" must name. `None` where nothing can be trusted.
    pub fn asks_about(&self) -> Option<&str> {
        match self {
            Self::FirstContact { fingerprint, .. } => Some(fingerprint),
            Self::NewKeyInCode { named, .. } => Some(named),
            Self::KeyChanged { .. } => None,
        }
    }
}

/// What the party the join dialog names answered, when it was asked how it
/// is. A name and a count are shown only from an answer a key the client
/// trusts signed: the pin of a saved party. A join code names its key by a
/// hash, which no signature can be checked against, so for the code of a
/// party that is not saved the dialog says that somebody answers and not
/// who they say they are ([`JoinServer::Answers`]): the key is checked in
/// the handshake of "Join", before anything is sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JoinServer {
    /// The field names no party yet.
    Unknown,
    /// The field holds a link that came from outside the window (the
    /// command line, the system's link handler): its author chose the
    /// host, so nothing is sent there until the user acts.
    NotAsked,
    /// The party is being asked.
    Looking,
    /// "Join" was pressed, and the client connects to the party.
    Joining,
    /// Somebody answers at the address of the code, and nobody vouches
    /// for what the answer says: nothing of it is shown.
    Answers,
    /// The party answers, and its pinned key signed the answer.
    Found {
        name: String,
        /// How many are signed in; `None` when the party keeps that to its
        /// members.
        online: Option<u32>,
        /// It only admits new members with a join code.
        needs_code: bool,
    },
    /// Nothing answers there; or, at the address of a saved party, nothing
    /// that its pinned key signed.
    Unreachable,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_party_is_online_when_it_answers() {
        let online = PartyLink::Reachable {
            online: Some(7),
            capacity: 32,
            latency_ms: 41,
        };
        assert!(online.is_online());
        assert!(!online.is_connected());
        assert!(!PartyLink::Reconnecting { attempt: 3 }.is_online());
        // Somebody else at the party's address is not the party.
        assert!(!PartyLink::OtherServer.is_online());
        assert!(!PartyLink::OtherServer.is_connected());
        assert!(
            !PartyLink::Offline {
                last_seen: "3 days ago".to_owned()
            }
            .is_online()
        );
    }
}
