//! Connecting to a server for the first time in a run: which server, which
//! key is trusted, and what the client database learns
//! (`docs/rust-rewrite/04-connection-security.md` section 4).
//!
//! | The client knows | The server presents | Outcome |
//! |---|---|---|
//! | A pin on the party's record | The pinned key | [`Connect::Connected`] |
//! | A pin | Another key | [`ConnectError::KeyChanged`], with both fingerprints. Nothing was sent |
//! | The hash of a key, from a join code (or its link) | A key with that hash | `Connected`; the whole key is pinned |
//! | Such a hash | A key with another hash | `KeyChanged`. Nothing was sent, the secret of the code least of all |
//! | A key the caller vouches for | That key | `Connected`; the key is pinned |
//! | Such a key | Another key | `KeyChanged` |
//! | Nothing | A key some party of the list is pinned to | `Connected`: the server moved, and a pin belongs to the key, not to the address. The record gets the new address |
//! | Nothing | Any other key | [`Connect::TrustNeeded`]: the caller shows the six words and decides |
//!
//! A pin is only ever written for a key the caller vouched for or the user
//! accepted, and only after the server proved that it holds the key and
//! admitted the session. The connect path replaces a pin only when the
//! user asked for it ([`ServerRef::replacing_pin`]): a join code that names
//! another key than the pin, and the user's yes to "Trust the new key".
//!
//! A name may resolve to several addresses. They are tried in order with a
//! stagger ([`Resolver`](crate::Resolver), [`limits`](crate::limits)), each
//! against the same key, and the table above is about the address that
//! wins: with a key or its hash, the first that presents it; without one,
//! the first whose handshake completes. An address that presents another key than a
//! known one is passed over, and is a key change only when no address
//! presents the right key. Nothing is sent before the winner is chosen.

use std::sync::Arc;

use parties_identity::{Fingerprint, JoinCode, JoinLink, KeyHash, PublicKey, SixWords, Zeroizing};
use parties_store::{KeyId, NewParty, Party, PartyAddress, PartyId, Store, StoreError, Timestamp};
use parties_transport::handshake::client::{LocalToken, ServerCheck, TrustedServer, UnknownServer};
use parties_transport::{
    ClientHandshakeError, ClientSession, ConnectError as TransportConnectError, ConnectionLost,
    ServerTrust,
};
use tokio::sync::{broadcast, mpsc, watch};

use crate::cache::seal::{CacheSecret, ServerFolder};
use crate::chat::ChatDiagnostics;
use crate::engine::{SessionId, SessionSummary, Shared};
use crate::error::{ConnectError, KeyChange, NamedKey};
use crate::limits::{CHANGE_STREAM_CAPACITY, COMMAND_QUEUE_CAPACITY, MAX_SESSIONS};
use crate::session::link::{self, Credentials, JoinSecret, LinkError, SignedIn};
use crate::session::task::{Outputs, SessionTask};
use crate::session::{ChannelBinding, SessionHandle, SessionReader};
use crate::state::{SessionState, VoiceDiagnostics};

/// Which server to connect to, and what the caller brings along.
#[derive(Clone)]
pub struct ServerRef {
    target: Target,
    server_key: Option<NamedKey>,
    credentials: Credentials,
    /// The user trusts the named key in place of the pin.
    repin: bool,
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
            repin: false,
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
            repin: false,
        }
    }

    /// The server of a join code, in either spelling (the code, or the
    /// `parties://` link of a QR code): its address, the hash of its key
    /// and, when the code has one, its secret. This is authenticated first
    /// contact: the user is not asked about the key. A server whose key
    /// does not have the hash is refused inside the TLS handshake, before
    /// anything was sent, with [`ConnectError::KeyChanged`]: the secret
    /// never reaches whoever answers at the address without the key. The
    /// whole key of a server that has it is pinned once the server has
    /// admitted the session.
    ///
    /// # Errors
    ///
    /// [`StoreError::Value`] for a code with port 0.
    pub fn link(link: &JoinLink) -> Result<Self, StoreError> {
        let address = PartyAddress::new(link.host().clone(), link.port())?;
        let mut server = Self::address(address).with_key_hash(*link.key_hash());
        if let Some(code) = link.join_code() {
            server = server.with_join_code(code.clone());
        }
        Ok(server)
    }

    /// Names the key the server must present: one the caller vouches for,
    /// because it has it from the server's operator or the user just
    /// accepted it. A server that presents another key is refused, and
    /// this key is pinned once the server has admitted the session.
    #[must_use]
    pub fn with_server_key(mut self, key: PublicKey) -> Self {
        self.server_key = Some(NamedKey::Key(key));
        self
    }

    /// Names the key the server must present by its hash, as a join code
    /// does ([`ServerRef::link`]). A server whose key has another hash is
    /// refused, and the whole key of one that has it is pinned once the
    /// server has admitted the session.
    #[must_use]
    pub fn with_key_hash(mut self, hash: KeyHash) -> Self {
        self.server_key = Some(NamedKey::Hash(hash));
        self
    }

    /// Presents the secret of a join code when signing in. On a server
    /// without an owner, the secret of the join code the server printed at
    /// its start makes its bearer the owner
    /// (`docs/rust-rewrite/07-server-management.md` section 2).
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

    /// The user's "Trust the new key": the key named here (by a join code
    /// the user pasted on purpose) is trusted in place of the party's pin,
    /// which [`ConnectError::LinkContradictsPin`] showed them. The pin is
    /// set aside for this sign-in only. The server must present the named
    /// key in the TLS handshake, as for any code; once it has proved that
    /// it holds it and admitted the session, the pin is replaced by it
    /// ([`Store::repin_party`]) and what the cache kept for the old key is
    /// removed. Without a named key this changes nothing.
    #[must_use]
    pub const fn replacing_pin(mut self) -> Self {
        self.repin = true;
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
    /// The key the server must present, when one is named: whole, or by
    /// the hash of a join code.
    expected: Option<NamedKey>,
    /// Since when the pin is on record.
    pinned_at: Option<Timestamp>,
    /// Whether the key is written to the party's record once the session
    /// is admitted.
    remember: bool,
    /// The pin the user chose to replace: the record is pinned to the key
    /// the server proved instead, once it admitted the session.
    replaced: Option<PublicKey>,
    credentials: Credentials,
}

/// Reads what the client database knows about the server.
fn plan(store: &Store, server: ServerRef) -> Result<Plan, ConnectError> {
    let ServerRef {
        target,
        server_key,
        credentials,
        repin,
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

    if let Some(named) = server_key {
        match party.as_ref().and_then(|party| party.pin) {
            // The user chose the named key over the pin: the pin is set
            // aside, and replaced once the server proved the named key.
            Some(pin) if repin && !named.is(&pin.key) => {
                return Ok(Plan {
                    party,
                    address,
                    expected: Some(named),
                    pinned_at: None,
                    remember: true,
                    replaced: Some(pin.key),
                    credentials,
                });
            }
            // The caller vouches for another key than the one on record:
            // one of the two is wrong, and the record is not overruled.
            Some(pin) if !named.is(&pin.key) => {
                return Err(ConnectError::LinkContradictsPin {
                    pinned: pin.key.fingerprint(),
                    link: named,
                });
            }
            Some(_) => {}
            // A server that moved is on record under its key.
            None if party.is_none() => {
                party = known_as(store, &named).map_err(ConnectError::Store)?;
            }
            None => {}
        }
    }

    // A pin on record is the whole key, whatever names the key now: a
    // code that names the pinned key by its hash changes nothing.
    let record = party.as_ref().and_then(|party| party.pin);
    Ok(Plan {
        party,
        address,
        expected: record.map(|pin| NamedKey::Key(pin.key)).or(server_key),
        pinned_at: record.map(|pin| pin.pinned_at),
        remember: true,
        replaced: None,
        credentials,
    })
}

/// The party of the list that is pinned to the key that is named. A hash
/// is held against the pins of the list, of which there are few.
fn known_as(store: &Store, named: &NamedKey) -> Result<Option<Party>, StoreError> {
    match named {
        NamedKey::Key(key) => store.party_by_server_key(key),
        NamedKey::Hash(hash) => Ok(store
            .parties()?
            .into_iter()
            .find(|party| party.pin.is_some_and(|pin| hash.matches(&pin.key)))),
    }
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
    if let Some(session) = plan.expected.and_then(|named| shared.session_named(&named)) {
        return Err(ConnectError::AlreadyConnected(session));
    }

    let trust = match plan.expected {
        None => ServerTrust::unknown(),
        Some(NamedKey::Key(pin)) => ServerTrust::pinned(pin),
        Some(NamedKey::Hash(hash)) => ServerTrust::key_hash(hash),
    };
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
        plan.expected = Some(NamedKey::Key(key));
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

/// Names a pin mismatch for what it is: the changed key, with the pin, or
/// the hash of a join code, that it was checked against. Of a name whose addresses all failed, an address
/// that presented another key is reported so even when another address
/// was not reached: the user is told about the key, and nothing is
/// trusted either way.
fn key_changed(error: LinkError, plan: &Plan) -> ConnectError {
    match (error, plan.expected) {
        (
            LinkError::Connect(TransportConnectError::PinMismatch { presented })
            | LinkError::Inconclusive {
                reached: TransportConnectError::PinMismatch { presented },
            },
            Some(trusted),
        ) => ConnectError::KeyChanged(KeyChange {
            trusted,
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
    let replaced = plan.replaced;
    let recorded = shared
        .with_store(move |store, platform| {
            record(store, platform.now(), &plan, &server_key, key, &name)
        })
        .await;
    let party = match recorded {
        Some(Ok(party)) => {
            // The old key is no longer pinned: what the cache kept of its
            // server goes, as when the list stops pinning it elsewhere.
            if let (Some(old), Some(disk)) = (replaced, shared.pictures.disk.as_ref()) {
                disk.remove_server(&ServerFolder::of(&old));
            }
            party
        }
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
    let mut ready = core::mem::take(&mut session.ready);
    // The cache key is the task's to hold, and no part of the state.
    let cache_key = CacheSecret::take(&mut ready);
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
        let binding = ChannelBinding::default();
        let handle = SessionHandle::new(id, commands, reader, shared.pictures(), binding.clone());
        let outputs = Outputs {
            snapshot,
            changes,
            diagnostics,
            chat_diagnostics,
            video_diagnostics,
            session_diagnostics,
        };
        let task = SessionTask::new(id, Arc::clone(shared), queue, state, outputs);
        let task = task.with_cache_key(cache_key).with_binding(binding);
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
        plan.expected = Some(NamedKey::Key(key));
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
