//! What goes out for the join dialog, and what its query brings back.

use parties_core::ServerAnswer;
use parties_identity::KeyHash;
use parties_store::PartyAddress;

use crate::model::Secret;

/// What the join dialog joins with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JoinTarget {
    /// Which connect of the dialog this is: its outcome carries the number,
    /// so that the answer of one the user gave up is not taken for that of
    /// another ([`JoinAttempts`](super::super::view::JoinAttempts)).
    pub number: u32,
    /// The text of the dialog's one field, trimmed: a join code, or its
    /// link. It names the party's address and key and, usually, the
    /// secret that admits.
    pub code: Secret<String>,
    /// The name the user wants in this party.
    pub name: Option<String>,
    /// The user chose the key the code names over the key this device
    /// trusts for the party at its address: "Trust the new key". The pin
    /// is replaced once the server proved the code's key.
    pub new_key: bool,
}

/// The party the join code in the join dialog names, to ask how it is
/// before the user joins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lookup {
    /// What the field holds, trimmed: what an answer is matched with.
    pub text: Secret<String>,
    /// Where the party is asked.
    pub address: PartyAddress,
    /// The hash the code names the party's key by. An answer names the key
    /// it is signed with: it counts when that key has this hash and the
    /// signature holds under it. The pin of a saved party at the address
    /// goes before it (`parties_core::Lookups::ask`).
    pub key_hash: KeyHash,
    /// Which time this is that the dialog asks: the same address is asked
    /// about anew after the line about it was taken away
    /// ([`ViewState::join_asks`](super::super::view::ViewState::join_asks)).
    pub serial: u32,
}

/// What became of asking the party the join dialog names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Looked {
    /// It is being asked.
    Looking,
    /// It answered, signed by the key the code names (or the pin of the
    /// saved party at the address).
    Found(ServerAnswer),
    /// Something answered with another key than the code names, or with a
    /// signature that does not hold: whatever it says is not shown, and
    /// the dialog says only that somebody answers.
    OtherKey,
    /// Nothing answered there.
    Nobody,
}
