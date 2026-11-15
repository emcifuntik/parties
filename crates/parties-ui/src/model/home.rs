//! Home: the user's parties and their state, the identity card, and the
//! "Add a party" card.

use super::{Avatar, PartyIcon, PartyId};

/// What the Home view shows besides the user's own profile, which is
/// [`SelfState`](super::SelfState).
#[derive(Clone, Debug, PartialEq)]
pub struct Home {
    pub parties: Vec<PartyCard>,
    pub identity: IdentityCard,
    /// The text in the join code field.
    pub join_code: String,
}

/// One row of "Your parties".
#[derive(Clone, Debug, PartialEq)]
pub struct PartyCard {
    pub id: PartyId,
    pub name: String,
    pub icon: PartyIcon,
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
    /// It does not answer. `last_seen` is ready to show: "3 days ago".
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
    /// The party answers right now.
    pub const fn is_online(&self) -> bool {
        matches!(self, Self::Connected { .. } | Self::Reachable { .. })
    }

    pub const fn is_connected(&self) -> bool {
        matches!(self, Self::Connected { .. })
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
    /// On a hardware key; every sign-in asks for it.
    HardwareKey,
    /// In a passkey, with a copy in this device's keystore.
    Passkey,
}

impl KeyStorage {
    /// The line under the fingerprint.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Device => "Key kept on this device",
            Self::HardwareKey => "Signed in with a hardware key",
            Self::Passkey => "Key kept in a passkey",
        }
    }
}

/// The "Join a party" dialog, while it is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JoinDialog {
    /// The text in the address field: a host and port, or an invite link.
    pub address: String,
    /// What is known about that address.
    pub server: JoinServer,
    /// The text typed as the join code, as typed.
    pub code: String,
    /// The name the user wants in this party.
    pub name: String,
    /// Why the last attempt was refused, ready to show.
    pub error: Option<String>,
}

impl JoinDialog {
    /// Characters in a join code.
    pub const CODE_LEN: usize = 10;

    /// The characters of a join code as its boxes show them: letters and
    /// digits only, upper case, at most ten.
    pub fn code_characters(typed: &str) -> Vec<char> {
        typed
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|character| character.to_ascii_uppercase())
            .take(Self::CODE_LEN)
            .collect()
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
    /// connection is refused.
    KeyChanged {
        known: String,
        /// Since when the known key is trusted, ready to show: "14 Mar 2026".
        trusted_since: String,
        presented: String,
    },
}

/// What the client knows about the address in the join dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JoinServer {
    /// Nothing was typed yet.
    Unknown,
    /// The field holds a link that came from outside the window (the
    /// command line, the system's link handler): its author chose the
    /// host, so nothing is sent there until the user acts.
    NotAsked,
    /// The address is being asked.
    Looking,
    /// A party answers there.
    Found {
        name: String,
        /// How many are signed in; `None` when the party keeps that to its
        /// members.
        online: Option<u32>,
        /// It only admits new members with a join code.
        needs_code: bool,
        /// Whether the answer was checked against a key the client has
        /// for the party: the key of a join link, the pin of a saved
        /// party, or a key the user accepted on the way. Without one
        /// (a typed address) anyone who can answer from that address
        /// could have said it, and the dialog says so.
        verified: bool,
    },
    /// Nothing answers there.
    Unreachable,
}

impl JoinServer {
    /// Whether the dialog says that nobody vouches for what was found:
    /// a party answered, and the client had no key to check it against.
    pub const fn is_unverified(&self) -> bool {
        matches!(
            self,
            Self::Found {
                verified: false,
                ..
            }
        )
    }
}

/// A downloaded update that a restart installs. The title bar shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateNotice {
    pub version: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_boxes_of_a_join_code_show_letters_and_digits_in_upper_case() {
        assert_eq!(
            JoinDialog::code_characters("k7qmd-4xr2p"),
            ['K', '7', 'Q', 'M', 'D', '4', 'X', 'R', '2', 'P']
        );
        assert_eq!(JoinDialog::code_characters(" ab c "), ['A', 'B', 'C']);
        // Ten at most, whatever was pasted.
        assert_eq!(
            JoinDialog::code_characters("ABCDEFGHIJKLMNOP").len(),
            JoinDialog::CODE_LEN
        );
        assert!(JoinDialog::code_characters("-- --").is_empty());
    }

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
