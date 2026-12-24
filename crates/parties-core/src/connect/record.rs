//! What a successful sign-in leaves in the client database.

use parties_identity::PublicKey;
use parties_store::{KeyId, NewParty, PartyId, Store, StoreError, Timestamp};

use super::Plan;

/// Writes a successful sign-in to the client database: the party's record
/// with its pin, and that the key signed in there.
pub(super) fn record(
    store: &mut Store,
    now: Timestamp,
    plan: &Plan,
    server_key: &PublicKey,
    key: KeyId,
    name: &str,
) -> Result<PartyId, StoreError> {
    let party = match &plan.party {
        Some(party) => {
            if plan.replaced.is_some() {
                // The user's "Trust the new key", now that the server
                // proved it.
                store.repin_party(party.id, server_key, now)?;
            } else if party.pin.is_none() && plan.remember {
                store.pin_party(party.id, server_key, now)?;
            }
            if party.address != plan.address
                && let Err(error) = store.set_party_address(party.id, &plan.address)
            {
                tracing::warn!(%error, "the new address of a party was not recorded");
            }
            if !name.is_empty()
                && party.name != name
                && let Err(error) = store.set_party_name(party.id, name)
            {
                // A name the list cannot hold: the old one stays.
                tracing::debug!(%error, "the name of a party was not recorded");
            }
            party.id
        }
        None => {
            let mut new = NewParty::new(plan.address.clone(), name);
            new.server_key = plan.remember.then_some(*server_key);
            match store.add_party(&new, now) {
                // A name the list cannot hold (empty, too long, a
                // character it refuses): the address stands in.
                Err(StoreError::Text { .. }) => {
                    new.name = plan.address.to_string();
                    store.add_party(&new, now)?
                }
                added => added?,
            }
        }
    };
    // From here on nothing is worth failing a sign-in for.
    if let Err(error) = store
        .record_connected(party, now)
        .and_then(|()| store.set_key_linked(key, party, now))
        .and_then(|()| store.record_key_used(key, now))
    {
        tracing::warn!(%error, "a sign-in was not recorded in the client database");
    }
    Ok(party)
}
