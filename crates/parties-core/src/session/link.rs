//! Reaching a server and signing in: the steps a first connect and every
//! reconnect share (`docs/rust-rewrite/03-protocol-v2.md` section 4).

use core::net::SocketAddr;

use parties_identity::handshake::{KdfError, KdfParamsError, PasswordKey};
use parties_identity::{JoinCode, PublicKey, Zeroizing};
use parties_proto::bytes::Bytes;
use parties_store::{KeyId, PartyAddress, Store, StoreError};
use parties_transport::handshake::client::{
    Authentication, JoinCredential, LocalToken, Login, OwnerClaimToken, ServerCheck,
    ServerGreeting, TrustedServer,
};
use parties_transport::{
    ClientHandshakeError, ClientSession, ConnectError as TransportConnectError, EndpointError,
    Refusal, ServerTrust,
};

use crate::engine::Shared;
use crate::error::ConnectError;
use crate::platform::PlatformServices;
use crate::reconnect::{
    Verdict, verdict_of_connect_error, verdict_of_handshake_error, verdict_of_refusal,
};
use crate::state::DisconnectReason;

/// What a new identity presents to become a member
/// (`docs/rust-rewrite/04-connection-security.md` section 5.3). It is used
/// for one connect and never stored.
#[derive(Clone)]
pub(crate) enum JoinSecret {
    /// A join code.
    Code(JoinCode),
    /// The join password. The proof made from it is bound to one
    /// connection; the password itself never leaves this process.
    Password(Zeroizing<String>),
    /// The ownership claim token a new server prints at its first start
    /// (`docs/rust-rewrite/12-decisions.md`, Q22 and D-27): its bearer is
    /// admitted once, as the owner. The token wipes itself when dropped.
    OwnerClaim(OwnerClaimToken),
    /// The local token of the server's current run, read from its data
    /// directory (`docs/rust-rewrite/07-server-management.md` section 7.1).
    /// It is good for this sign-in and dies with the server's run: a
    /// session that signed in with it never reconnects
    /// ([`Credentials::signs_in_once`]). The token wipes itself when
    /// dropped.
    Local(LocalToken),
}

/// What a sign-in carries besides the identity key.
#[derive(Clone, Default)]
pub(crate) struct Credentials {
    /// The join credential of a first sign-in. A member needs none.
    pub join: Option<JoinSecret>,
    /// The display name to sign in with instead of the one in the client
    /// database.
    pub display_name: Option<String>,
}

impl Credentials {
    /// Whether the session these credentials sign in is over when its
    /// connection ends: a local token is what makes the session what it
    /// is, and it cannot be presented a second time.
    pub(crate) const fn signs_in_once(&self) -> bool {
        matches!(self.join, Some(JoinSecret::Local(_)))
    }
}

/// Why a server was not reached or did not admit the session.
#[derive(Debug)]
pub(crate) enum LinkError {
    /// The address does not resolve.
    Address,
    /// The socket to connect from could not be opened.
    Endpoint(EndpointError),
    /// The server was not reached, or presented a key that is not the
    /// pin.
    Connect(TransportConnectError),
    /// There is no identity key.
    NoIdentity,
    /// The identity key could not be read.
    Identity(StoreError),
    /// The server's password parameters are out of bounds.
    PasswordParameters(KdfParamsError),
    /// The key of the join password could not be derived.
    Password(KdfError),
    /// The handshake failed.
    Handshake(ClientHandshakeError),
    /// The server refused the sign-in.
    Refused {
        refusal: Refusal,
        server: Box<ServerGreeting>,
    },
    /// The engine is shutting down.
    ShuttingDown,
}

impl LinkError {
    /// What the failure means for a session that is reconnecting.
    pub(crate) fn verdict(&self) -> Verdict {
        match self {
            // A name that does not resolve is a network that is down.
            Self::Address | Self::Endpoint(_) => Verdict::Retry,
            Self::Connect(error) => verdict_of_connect_error(error),
            Self::NoIdentity | Self::Identity(_) => Verdict::Stop(DisconnectReason::Identity),
            // A member presents no password; these cannot happen here.
            Self::PasswordParameters(_) | Self::Password(_) => {
                Verdict::Stop(DisconnectReason::Internal)
            }
            Self::Handshake(error) => verdict_of_handshake_error(error),
            Self::Refused { refusal, .. } => verdict_of_refusal(*refusal),
            Self::ShuttingDown => Verdict::Stop(DisconnectReason::Local),
        }
    }
}

impl From<LinkError> for ConnectError {
    fn from(error: LinkError) -> Self {
        match error {
            LinkError::Address => Self::Address,
            LinkError::Endpoint(error) => Self::Endpoint(error),
            LinkError::Connect(error) => Self::Unreachable(error),
            LinkError::NoIdentity => Self::NoIdentity,
            LinkError::Identity(error) => Self::Identity(error),
            LinkError::PasswordParameters(error) => Self::PasswordParameters(error),
            LinkError::Password(error) => Self::Password(error),
            LinkError::Handshake(error) => Self::Handshake(error),
            LinkError::Refused { refusal, server } => Self::Refused { refusal, server },
            LinkError::ShuttingDown => Self::ShuttingDown,
        }
    }
}

/// A session the server admitted.
pub(crate) struct SignedIn {
    /// The connection, the control stream and the state snapshot.
    pub session: ClientSession,
    /// The identity key that signed in, as the client database knows it.
    pub key: KeyId,
}

/// Resolves the address of a party. A name is looked up; of several
/// addresses the first is taken.
async fn resolve(address: &PartyAddress) -> Result<SocketAddr, LinkError> {
    if let Some(ip) = address.host().ip() {
        return Ok(SocketAddr::new(ip, address.port()));
    }
    let name = address.host().name().ok_or(LinkError::Address)?;
    tokio::net::lookup_host((name, address.port()))
        .await
        .ok()
        .and_then(|mut addresses| addresses.next())
        .ok_or(LinkError::Address)
}

/// Connects to a server and checks the key it presents against `trust`,
/// inside the TLS handshake. Nothing has been sent to the server when this
/// returns.
pub(crate) async fn open(
    shared: &Shared,
    address: &PartyAddress,
    trust: &ServerTrust,
) -> Result<ServerCheck, LinkError> {
    let server = resolve(address).await?;
    let endpoint = shared.endpoint(server).map_err(LinkError::Endpoint)?;
    endpoint
        .connect(server, trust)
        .await
        .map_err(LinkError::Connect)
}

/// Connects to a server whose key is pinned: the reconnect path.
pub(crate) async fn open_pinned(
    shared: &Shared,
    address: &PartyAddress,
    pin: PublicKey,
) -> Result<TrustedServer, LinkError> {
    match open(shared, address, &ServerTrust::pinned(pin)).await? {
        ServerCheck::Trusted(server) => Ok(server),
        // A pinned key is trusted or the connection fails; a transport
        // that says otherwise is not believed.
        ServerCheck::Unknown(unknown) => {
            unknown.reject();
            Err(LinkError::Connect(TransportConnectError::Invalid(
                "the pin was not checked".to_owned(),
            )))
        }
    }
}

/// What the client database says about the user: the key to sign in with,
/// the display name and the hash of the profile picture.
struct Identity {
    key: KeyId,
    signing_key: parties_identity::SigningKey,
    display_name: String,
    picture_sha512: Bytes,
}

fn load_identity(store: &Store, platform: &dyn PlatformServices) -> Result<Identity, LinkError> {
    let identity = store
        .identity()
        .map_err(LinkError::Identity)?
        .ok_or(LinkError::NoIdentity)?;
    let key = identity.primary.id;
    let signing_key = store
        .signing_key(platform.keystore(), key)
        .map_err(LinkError::Identity)?;
    // The profile is not what signs in: without it the server keeps the
    // name and the picture it has.
    let display_name = store
        .account_settings()
        .map(|account| account.display_name)
        .unwrap_or_default();
    let picture_sha512 = store
        .profile_picture_info()
        .ok()
        .flatten()
        .map(|picture| Bytes::copy_from_slice(&picture.sha512))
        .unwrap_or_default();
    Ok(Identity {
        key,
        signing_key,
        display_name,
        picture_sha512,
    })
}

/// Runs the handshake on a connection to a trusted server: `Hello`, the
/// server's proof, `Authenticate`, the state snapshot.
pub(crate) async fn sign_in(
    shared: &Shared,
    server: TrustedServer,
    credentials: &Credentials,
) -> Result<SignedIn, LinkError> {
    let identity = shared
        .with_store(|store, platform| load_identity(store, platform))
        .await
        .ok_or(LinkError::ShuttingDown)??;

    let greeted = server
        .hello(&shared.platform.client_info())
        .await
        .map_err(LinkError::Handshake)?;

    let join = match &credentials.join {
        None => None,
        Some(JoinSecret::Code(code)) => Some(JoinCredential::Code(code.clone())),
        Some(JoinSecret::OwnerClaim(token)) => Some(JoinCredential::OwnerClaim(token.clone())),
        Some(JoinSecret::Local(token)) => Some(JoinCredential::Local(token.clone())),
        Some(JoinSecret::Password(password)) => {
            match greeted
                .server()
                .password_kdf()
                .map_err(LinkError::PasswordParameters)?
            {
                // The server has no password: it gets none.
                None => None,
                Some(params) => {
                    // Argon2id takes the time and the memory the server
                    // asked for, within the bounds just checked.
                    let password = password.clone();
                    let key = shared
                        .runtime
                        .spawn_blocking(move || PasswordKey::derive(&password, &params))
                        .await
                        .map_err(|_| LinkError::ShuttingDown)?
                        .map_err(LinkError::Password)?;
                    Some(JoinCredential::PasswordProof(key.proof(greeted.exporter())))
                }
            }
        }
    };

    let login = Login {
        display_name: credentials
            .display_name
            .clone()
            .unwrap_or(identity.display_name),
        picture_sha512: identity.picture_sha512,
        // The identity level is not kept by the client database yet.
        identity_level_counter: 0,
        join,
    };
    let server_greeting = greeted.server().clone();
    match greeted
        .authenticate(&identity.signing_key, &login)
        .await
        .map_err(LinkError::Handshake)?
    {
        Authentication::Accepted(session) => Ok(SignedIn {
            session: *session,
            key: identity.key,
        }),
        // The connection could try again after `JOIN_REQUIRED`; the caller
        // asks the user first and connects anew.
        Authentication::Refused(refused) => Err(LinkError::Refused {
            refusal: refused.refusal,
            server: Box::new(server_greeting),
        }),
    }
}
