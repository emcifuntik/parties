//! What the engine says of each of its sessions.

use parties_identity::PublicKey;
use parties_store::{PartyAddress, PartyId};

use super::SessionId;
use crate::state::{ConnectionState, SessionState};

/// One session, as the list of sessions shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionSummary {
    /// The id of the session.
    pub id: SessionId,
    /// The party's record in the client database, once there is one.
    pub party: Option<PartyId>,
    /// The identity key of the server.
    pub server_key: PublicKey,
    /// Where the server is reached.
    pub address: PartyAddress,
    /// The name of the server, as it last said. Untrusted text.
    pub name: String,
    /// Where the connection stands.
    pub connection: ConnectionState,
}

impl SessionSummary {
    /// The summary of a session that has just signed in.
    pub(crate) fn new(id: SessionId, state: &SessionState) -> Self {
        Self {
            id,
            party: state.party,
            server_key: state.server_key,
            address: state.address.clone(),
            name: state.server_name().to_owned(),
            connection: state.connection.clone(),
        }
    }
}
