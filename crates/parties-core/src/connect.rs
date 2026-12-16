//! Connecting to a server for the first time in a run: which server, which
//! key is trusted, and what the client database learns
//! (`docs/rust-rewrite/04-connection-security.md` section 4).
//!
//! | The client knows | The server presents | Outcome |
//! |---|---|---|
//! | A pin on the party's record | The pinned key | [`Connect::Connected`] |
//! | A pin | Another key | [`ConnectError::KeyChanged`], with both fingerprints. Nothing was sent |
//! | A key from a join link, or one the caller vouches for | That key | `Connected`; the key is pinned |
//! | Such a key | Another key | `KeyChanged` |
//! | Nothing | A key some party of the list is pinned to | `Connected`: the server moved, and a pin belongs to the key, not to the address. The record gets the new address |
//! | Nothing | Any other key | [`Connect::TrustNeeded`]: the caller shows the six words and decides |
//!
//! A pin is only ever written for a key the caller vouched for or the user
//! accepted, and only after the server proved that it holds the key and
//! admitted the session. The connect path never replaces a pin.
//!
//! A name may resolve to several addresses. They are tried in order with a
//! stagger ([`Resolver`](crate::Resolver), [`limits`](crate::limits)), each
//! against the same key, and the table above is about the address that
//! wins: with a key, the first that presents it; without one, the first
//! whose handshake completes. An address that presents another key than a
//! known one is passed over, and is a key change only when no address
//! presents the right key. Nothing is sent before the winner is chosen.

use std::sync::Arc;

use parties_identity::{Fingerprint, JoinCode, JoinLink, PublicKey, SixWords, Zeroizing};
use parties_store::{KeyId, NewParty, Party, PartyAddress, PartyId, Store, StoreError, Timestamp};
use parties_transport::handshake::client::{
    LocalToken, OwnerClaimToken, ServerCheck, TrustedServer, UnknownServer,
};
use parties_transport::{
    ClientHandshakeError, ClientSession, ConnectError as TransportConnectError, ConnectionLost,
    ServerTrust,
};
use tokio::sync::{broadcast, mpsc, watch};

use crate::chat::ChatDiagnostics;
use crate::engine::{SessionId, SessionSummary, Shared};
use crate::error::{ConnectError, KeyChange};
use crate::limits::{CHANGE_STREAM_CAPACITY, COMMAND_QUEUE_CAPACITY, MAX_SESSIONS};
use crate::session::link::{self, Credentials, JoinSecret, LinkError, SignedIn};
use crate::session::task::{Outputs, SessionTask};
use crate::session::{SessionHandle, SessionReader};
use crate::state::{SessionState, VoiceDiagnostics};

/// Which server to connect to, and what the caller brings along.
#[derive(Clone)]
pub struct ServerRef {
    target: Target,
    server_key: Option<PublicKey>,
    credentials: Credentials,
}

#[derive(Clone)]
enum Target {
    Party(PartyId),
    Address(PartyAddress),
}

/// The join credential stays out of logs.
impl core::fmt::Debug for ServerRef {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let mut debug = f.debug_struct("ServerRef");
        match &self.target {
            Target::Party(id) => debug.field("party", id),
            Target::Address(address) => debug.field("address", address),
        };
        debug
            .field("server_key", &self.server_key)
            .finish_non_exhaustive()
    }
}

impl ServerRef {
    /// A party of the list in the client database.
    #[must_use]
    pub fn party(id: PartyId) -> Self {
        Self {
            target: Target::Party(id),
            server_key: None,
            credentials: Credentials::default(),
        }
    }

    /// A server at an address the user typed. When the list has a party at
    /// that address, this is that party.
    #[must_use]
    pub fn address(address: PartyAddress) -> Self {
        Self {
            target: Target::Address(address),
            server_key: None,
            credentials: Credentials::default(),
        }
    }

    /// The server of a join link or QR code: its address, the key the link
    /// vouches for and, when the link has one, the join code. This is
    /// authenticated first contact: the user is not asked about the key.
    ///
    /// # Errors
    ///
    /// [`StoreError::Value`] for a link with port 0.
    pub fn link(link: &JoinLink) -> Result<Self, StoreError> {
        let address = PartyAddress::new(link.host().clone(), link.port())?;
        let mut server = Self::address(address).with_server_key(*link.server_key());
        if let Some(code) = link.join_code() {
            server = server.with_join_code(code.clone());
        }
        Ok(server)
    }

    /// Names the key the server must present: one the caller vouches for,
    /// because a link carried it or the user just accepted it. A server
    /// that presents another key is refused, and this key is pinned once
    /// the server has admitted the session.
    #[must_use]
    pub fn with_server_key(mut self, key: PublicKey) -> Self {
        self.server_key = Some(key);
        self
    }

    /// Presents a join code when signing in.
    #[must_use]
    pub fn with_join_code(mut self, code: JoinCode) -> Self {
        self.credentials.join = Some(JoinSecret::Code(code));
        self
    }

    /// Proves knowledge of the join password when signing in. The
    /// password does not leave this process: the server gets a proof bound
    /// to the connection.
    #[must_use]
    pub fn with_password(mut self, password: Zeroizing<String>) -> Self {
        self.credentials.join = Some(JoinSecret::Password(password));
        self
    }

    /// Presents the ownership claim token of a new server when signing in
    /// (`docs/rust-rewrite/07-server-management.md` section 2): the server
    /// admits its bearer once, as the owner.
    ///
    /// The token is a secret. It is used for this one connect, wiped when
    /// the connect is over, never written to the client database and never
    /// to a log. A token that is wrong, spent or expired is refused as a
    /// wrong join code is: [`ConnectError::Refused`] with
    /// [`Refusal::JoinRequired`](parties_transport::Refusal::JoinRequired).
    #[must_use]
    pub fn with_owner_claim(mut self, token: OwnerClaimToken) -> Self {
        self.credentials.join = Some(JoinSecret::OwnerClaim(token));
        self
    }

    /// Presents the local token of a running server when signing in
    /// (`docs/rust-rewrite/07-server-management.md` section 7.1): what
    /// `partiesctl --local` read from the server's data directory. The
    /// server admits its bearer from a loopback address as a local
    /// session, or refuses the sign-in; it never answers with the ordinary
    /// session of the key. A token that is wrong, of an earlier run, or
    /// presented from elsewhere is refused as a wrong join code is:
    /// [`ConnectError::Refused`] with
    /// [`Refusal::JoinRequired`](parties_transport::Refusal::JoinRequired).
    ///
    /// Name the key the server must present with
    /// [`ServerRef::with_server_key`], from the same data directory: the
    /// token is sent only after the server presented that key and proved
    /// that it holds it. A server that presents another key is
    /// [`ConnectError::KeyChanged`], and nothing was sent.
    ///
    /// **A session signed in with a local token never reconnects.** The
    /// token dies with the server's run and is not kept, so there is
    /// nothing to come back with, and coming back without it would be
    /// another kind of session. When the connection of such a session
    /// ends, the session is over: its last state is
    /// [`ConnectionState::Disconnected`](crate::ConnectionState::Disconnected)
    /// with the reason another session would have retried on (the server's
    /// close code, such as `SERVER_SHUTDOWN`, as
    /// [`DisconnectReason::Closed`](crate::DisconnectReason::Closed); a
    /// connection that ended without one as
    /// [`DisconnectReason::Internal`](crate::DisconnectReason::Internal)),
    /// the engine forgets it, and
    /// [`Engine::reconnect`](crate::Engine::reconnect) has nothing to
    /// reconnect.
    ///
    /// The token is a secret. It is used for this one sign-in and wiped
    /// when the sign-in is over; it is never written to the client
    /// database or to a log, and it is in no `Debug` output and in no
    /// state.
    #[must_use]
    pub fn with_local_token(mut self, token: LocalToken) -> Self {
        self.credentials.join = Some(JoinSecret::Local(token));
        self
    }

    /// Signs in with this display name instead of the one in the client
    /// database: the name typed into the join dialog.
    #[must_use]
    pub fn with_display_name(mut self, name: impl Into<String>) -> Self {
        self.credentials.display_name = Some(name.into());
        self
    }
}

/// What connecting led to.
#[derive(Debug)]
pub enum Connect {
    /// The session is signed in.
    Connected(SessionId),
    /// The client has never seen this server and nobody vouches for its
    /// key. The user decides.
    TrustNeeded(Box<TrustPrompt>),
}

/// What the connect path settled before it reached the server.
struct Plan {
    /// The record of the party, when the list has one.
    party: Option<Party>,
    /// Where to connect.
    address: PartyAddress,
    /// The key the server must present, when one is known.
    pin: Option<PublicKey>,
    /// Since when the pin is on record.
    pinned_at: Option<Timestamp>,
    /// Whether the key is written to the party's record once the session
    /// is admitted.
    remember: bool,
    credentials: Credentials,
}

/// Reads what the client database knows about the server.
fn plan(store: &Store, server: ServerRef) -> Result<Plan, ConnectError> {
    let ServerRef {
        target,
        server_key,
        credentials,
    } = server;
    let (mut party, address) = match target {
        Target::Party(id) => {
            let party = store
                .party(id)
                .map_err(ConnectError::Store)?
                .ok_or(ConnectError::UnknownParty)?;
            let address = party.address.clone();
            (Some(party), address)
        }
        Target::Address(address) => (
            store
                .party_by_address(&address)
                .map_err(ConnectError::Store)?,
            address,
        ),
    };

    if let Some(key) = server_key {
        match party.as_ref().and_then(|party| party.pin) {
            // The caller vouches for another key than the one on record:
            // one of the two is wrong, and the record is not overruled.
            Some(pin) if pin.key != key => {
                return Err(ConnectError::LinkContradictsPin {
                    pinned: pin.key.fingerprint(),
                    link: key.fingerprint(),
                });
            }
            Some(_) => {}
            // A server that moved is on record under its key.
            None if party.is_none() => {
                party = store
                    .party_by_server_key(&key)
                    .map_err(ConnectError::Store)?;
            }
            None => {}
        }
    }

    let record = party.as_ref().and_then(|party| party.pin);
    Ok(Plan {
        party,
        address,
        pin: record.map(|pin| pin.key).or(server_key),
        pinned_at: record.map(|pin| pin.pinned_at),
        remember: true,
        credentials,
    })
}

/// The whole connect path up to the first answer for the caller.
pub(crate) async fn connect(
    shared: &Arc<Shared>,
    server: ServerRef,
) -> Result<Connect, ConnectError> {
    let mut plan = shared
        .with_store(move |store, _| plan(store, server))
        .await
        .ok_or(ConnectError::ShuttingDown)??;

    // Before anything goes on the wire.
    if shared.session_count() >= MAX_SESSIONS {
        return Err(ConnectError::TooManySessions);
    }
    if let Some(session) = plan.pin.and_then(|pin| shared.session_of(&pin)) {
        return Err(ConnectError::AlreadyConnected(session));
    }

    let trust = plan
        .pin
        .map_or_else(ServerTrust::unknown, ServerTrust::pinned);
    let checked = link::open(shared, &plan.address, &trust)
        .await
        .map_err(|error| key_changed(error, &plan))?;
    let unknown = match checked {
        ServerCheck::Trusted(server) => {
            return finish(shared, plan, server).await.map(Connect::Connected);
        }
        ServerCheck::Unknown(unknown) => unknown,
    };

    // Nobody vouched for a key. The list may still know this one: a pin
    // belongs to the key, wherever the server is reached now.
    let key = *unknown.server_key();
    let known = shared
        .with_store(move |store, _| store.party_by_server_key(&key))
        .await
        .ok_or(ConnectError::ShuttingDown)?
        .map_err(ConnectError::Store)?;
    if let Some(party) = known {
        plan.pinned_at = party.pin.map(|pin| pin.pinned_at);
        plan.pin = Some(key);
        plan.party = Some(party);
        if let Some(session) = shared.session_of(&key) {
            unknown.reject();
            return Err(ConnectError::AlreadyConnected(session));
        }
        return finish(shared, plan, unknown.trust())
            .await
            .map(Connect::Connected);
    }

    Ok(Connect::TrustNeeded(Box::new(TrustPrompt {
        shared: Arc::clone(shared),
        plan,
        unknown,
    })))
}

/// Names a pin mismatch for what it is: the changed key, with the pin it
/// was checked against. Of a name whose addresses all failed, an address
/// that presented another key is reported so even when another address
/// was not reached: the user is told about the key, and nothing is
/// trusted either way.
fn key_changed(error: LinkError, plan: &Plan) -> ConnectError {
    match (error, plan.pin) {
        (
            LinkError::Connect(TransportConnectError::PinMismatch { presented })
            | LinkError::Inconclusive {
                reached: TransportConnectError::PinMismatch { presented },
            },
            Some(pinned),
        ) => ConnectError::KeyChanged(KeyChange {
            pinned_key: pinned,
            presented_key: presented,
            pinned_at: plan.pinned_at,
        }),
        (error, _) => error.into(),
    }
}

/// Signs in on a connection to a trusted server, writes what the client
/// database learns, and starts the session.
async fn finish(
    shared: &Arc<Shared>,
    plan: Plan,
    server: TrustedServer,
) -> Result<SessionId, ConnectError> {
    let server_key = *server.server_key();
    let signed_in = link::sign_in(shared, server, &plan.credentials).await?;
    admitted(shared, plan, server_key, signed_in).await
}

/// The server admitted the session: writes what the client database
/// learns, and starts the session.
async fn admitted(
    shared: &Arc<Shared>,
    mut plan: Plan,
    server_key: PublicKey,
    signed_in: SignedIn,
) -> Result<SessionId, ConnectError> {
    let SignedIn { session, key } = signed_in;
    // The credentials were for this one sign-in, which is over: they go
    // now, and a secret among them is wiped. What stays of a local token
    // is that the session does not come back.
    let once = plan.credentials.signs_in_once();
    plan.credentials = Credentials::default();
    // The name the list shows: what the server calls itself; `record`
    // falls back to the address while it says nothing.
    let name = session
        .ready
        .settings
        .as_ref()
        .map(|settings| settings.name.clone())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| session.server.server_name.clone());
    let address = plan.address.clone();
    let recorded = shared
        .with_store(move |store, platform| {
            record(store, platform.now(), &plan, &server_key, key, &name)
        })
        .await;
    let party = match recorded {
        Some(Ok(party)) => party,
        // A party whose pin could not be written must not look trusted:
        // the session ends before it began. Dropping it closes the
        // connection with `NORMAL`.
        Some(Err(error)) => return Err(ConnectError::Store(error)),
        None => return Err(ConnectError::ShuttingDown),
    };
    start(shared, session, server_key, address, party, once)
}

/// Writes a successful sign-in to the client database: the party's record
/// with its pin, and that the key signed in there.
fn record(
    store: &mut Store,
    now: Timestamp,
    plan: &Plan,
    server_key: &PublicKey,
    key: KeyId,
    name: &str,
) -> Result<PartyId, StoreError> {
    let party = match &plan.party {
        Some(party) => {
            if party.pin.is_none() && plan.remember {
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

/// Starts the task of an admitted session and adds it to the engine. With
/// `once`, the session signed in with a credential that is good for one
/// sign-in, and never reconnects.
fn start(
    shared: &Arc<Shared>,
    mut session: ClientSession,
    server_key: PublicKey,
    address: PartyAddress,
    party: PartyId,
    once: bool,
) -> Result<SessionId, ConnectError> {
    // The state a caller reads the moment `connect` returns is the
    // server's snapshot, not an empty one.
    let ready = core::mem::take(&mut session.ready);
    let state = SessionState::new(server_key, address, Some(party), ready, &session.accepted);
    // When the engine is full or already has this server, the session is
    // dropped here, which closes its connection with `NORMAL`.
    let (id, task) = shared.register(&server_key, |id| {
        let summary = SessionSummary {
            id,
            party: state.party,
            server_key,
            address: state.address.clone(),
            name: state.server_name().to_owned(),
            connection: state.connection.clone(),
        };
        let (commands, queue) = mpsc::channel(COMMAND_QUEUE_CAPACITY);
        let (snapshot, snapshots) = watch::channel(Arc::new(state.clone()));
        let (changes, subscription) = broadcast::channel(CHANGE_STREAM_CAPACITY);
        let (diagnostics, sampled) = watch::channel(VoiceDiagnostics::default());
        let (chat_diagnostics, counted) = watch::channel(ChatDiagnostics::default());
        let (video_diagnostics, watched) = watch::channel(Arc::default());
        let (session_diagnostics, linked) = watch::channel(Arc::default());
        let reader = SessionReader::new(snapshots, subscription, sampled, counted, watched, linked);
        let handle = SessionHandle::new(id, commands, reader, shared.pictures());
        let outputs = Outputs {
            snapshot,
            changes,
            diagnostics,
            chat_diagnostics,
            video_diagnostics,
            session_diagnostics,
        };
        let task = SessionTask::new(id, Arc::clone(shared), queue, state, outputs);
        let task = if once { task.signed_in_once() } else { task };
        (handle, summary, task)
    })?;
    shared.runtime.spawn(task.run(session));
    Ok(id)
}

/// A server the client has never seen, waiting for the user's decision
/// (`docs/rust-rewrite/04-connection-security.md` section 4, "Confirmed by
/// the user").
///
/// The TLS handshake is done and nothing has been sent. The server's
/// deadline to authenticate keeps running while the user reads the words;
/// a user who takes longer loses nothing, because
/// [`TrustPrompt::accept`] then connects again with the accepted key as
/// its pin. Dropping the prompt rejects the key.
pub struct TrustPrompt {
    shared: Arc<Shared>,
    plan: Plan,
    unknown: UnknownServer,
}

impl core::fmt::Debug for TrustPrompt {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("TrustPrompt")
            .field("address", &self.plan.address)
            .field("server_key", self.unknown.server_key())
            .finish_non_exhaustive()
    }
}

impl TrustPrompt {
    /// The key the server presented. The whole key becomes the pin; the
    /// fingerprint and the words are how people compare it.
    #[must_use]
    pub const fn server_key(&self) -> &PublicKey {
        self.unknown.server_key()
    }

    /// The fingerprint of the key.
    #[must_use]
    pub fn fingerprint(&self) -> Fingerprint {
        self.unknown.server_key().fingerprint()
    }

    /// The six words of the key, to show to the user.
    #[must_use]
    pub fn words(&self) -> SixWords {
        self.fingerprint().words()
    }

    /// The address the client connected to.
    #[must_use]
    pub const fn address(&self) -> &PartyAddress {
        &self.plan.address
    }

    /// Waits until the server has closed the waiting connection, which it
    /// does at its deadline to authenticate. The prompt stays good:
    /// accepting connects again.
    pub async fn expired(&self) -> ConnectionLost {
        self.unknown.closed().await
    }

    /// The user accepted the key: the handshake goes on and the session
    /// signs in. With `remember` the key becomes the pin of the party's
    /// record; without it the key is trusted for this session only, and
    /// the next connect asks again.
    ///
    /// # Errors
    ///
    /// A [`ConnectError`]. After [`ConnectError::Refused`] with
    /// `JOIN_REQUIRED`, connect again with
    /// [`ServerRef::with_server_key`] and a join credential: the key was
    /// accepted, and the user is not asked twice.
    pub async fn accept(self, remember: bool) -> Result<SessionId, ConnectError> {
        let Self {
            shared,
            mut plan,
            unknown,
        } = self;
        let key = *unknown.server_key();
        plan.pin = Some(key);
        plan.remember = remember;
        if let Some(session) = shared.session_of(&key) {
            unknown.reject();
            return Err(ConnectError::AlreadyConnected(session));
        }

        let address = plan.address.clone();
        let credentials = plan.credentials.clone();
        match link::sign_in(&shared, unknown.trust(), &credentials).await {
            Ok(signed_in) => admitted(&shared, plan, key, signed_in).await,
            // The connection did not last: the user took longer than the
            // server's deadline. Connect again, with the accepted key as
            // the pin.
            Err(LinkError::Handshake(
                ClientHandshakeError::Connection(_) | ClientHandshakeError::Timeout,
            )) => {
                let server = link::open_pinned(&shared, &address, key)
                    .await
                    .map_err(|error| key_changed(error, &plan))?;
                finish(&shared, plan, server).await
            }
            Err(error) => Err(error.into()),
        }
    }

    /// The user turned the key down. The connection closes with `NORMAL`;
    /// the server has learned nothing about the client, and nothing was
    /// written.
    pub fn reject(self) {
        self.unknown.reject();
    }
}
