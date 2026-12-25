//! Reaching a server and signing in: the steps a first connect and every
//! reconnect share (`docs/architecture/03-protocol-v2.md` section 4).

use parties_identity::handshake::{KdfError, KdfParamsError, PasswordKey};
use parties_identity::{JoinCode, PublicKey, Zeroizing};
use parties_proto::bytes::Bytes;
use parties_store::{KeyId, PartyAddress, Store, StoreError};
use parties_transport::handshake::client::{
    Authentication, JoinCredential, LocalToken, Login, ServerCheck, ServerGreeting, TrustedServer,
};
use parties_transport::{
    ClientHandshakeError, ClientSession, ConnectError as TransportConnectError, EndpointError,
    Refusal, ServerTrust,
};

use crate::engine::Shared;
use crate::error::ConnectError;
use crate::limits::{ADDRESS_STAGGER, CONNECT_RESOLVE_TIMEOUT};
use crate::platform::PlatformServices;
use crate::reconnect::{
    Verdict, verdict_of_connect_error, verdict_of_handshake_error, verdict_of_refusal,
};
use crate::resolve;
use crate::state::{DisconnectReason, texts};

/// What a new identity presents to become a member
/// (`docs/architecture/04-connection-security.md` section 5.3). It is used
/// for one connect and never stored.
#[derive(Clone)]
pub(crate) enum JoinSecret {
    /// The secret of a join code. The join code a server without an owner
    /// printed at its start makes its bearer the owner
    /// (`docs/architecture/07-server-management.md` section 2).
    Code(JoinCode),
    /// The join password. The proof made from it is bound to one
    /// connection; the password itself never leaves this process.
    Password(Zeroizing<String>),
    /// The local token of the server's current run, read from its data
    /// directory (`docs/architecture/07-server-management.md` section 7.1).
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
    /// pin. Of several addresses, the failure that says most
    /// ([`failure_of`]). A final failure (another key, an unusable
    /// certificate, another major version) is this only when every
    /// address was reached and none was the server.
    Connect(TransportConnectError),
    /// Of the addresses of a name, one was reached and is not the server
    /// (`reached`: another key, an unusable certificate, another major
    /// version), and another was not reached at all: the server may be
    /// behind that one. A first connect reports what was reached, a key
    /// change above all; a reconnect tries again, so that an address that
    /// is not the server cannot end a session while the server's own
    /// address is briefly down.
    Inconclusive {
        /// The final failure of an address that was reached.
        reached: TransportConnectError,
    },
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
            Self::Address | Self::Endpoint(_) | Self::Inconclusive { .. } => Verdict::Retry,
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
            LinkError::Inconclusive { reached } => Self::Unreachable(reached),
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

/// Whether a refused sign-in says that the identity is no member of the
/// server: it never was, it was removed while it was away, or it is
/// banned. What the cache on disk holds of such a server is removed
/// ([`crate::cache`]).
pub(crate) const fn not_a_member(refusal: &Refusal) -> bool {
    matches!(
        refusal,
        Refusal::JoinRequired | Refusal::PendingApproval | Refusal::Banned { .. }
    )
}

/// A session the server admitted.
pub(crate) struct SignedIn {
    /// The connection, the control stream and the state snapshot.
    pub session: ClientSession,
    /// The identity key that signed in, as the client database knows it.
    pub key: KeyId,
}

/// How much a failure to reach one address says, for [`failure_of`]: a
/// final failure (an address that was reached and is not the server)
/// above one of the network, and within each the more telling first.
fn weight(error: &LinkError) -> (bool, u8) {
    match error {
        LinkError::Connect(error) => weight_of(error),
        // The socket of a family could not be opened.
        _ => (false, 0),
    }
}

/// [`weight`] of a failure of the transport: whether the address was
/// reached and is not the server, and how telling the failure is.
const fn weight_of(error: &TransportConnectError) -> (bool, u8) {
    match error {
        TransportConnectError::PinMismatch { .. } => (true, 3),
        TransportConnectError::Certificate(_) => (true, 2),
        TransportConnectError::ProtocolMismatch => (true, 1),
        TransportConnectError::Refused => (false, 4),
        TransportConnectError::Connection(_) => (false, 3),
        TransportConnectError::Timeout => (false, 2),
        TransportConnectError::Invalid(_) => (false, 1),
    }
}

/// The one failure of a connect whose addresses all failed, given their
/// failures in the order of the list.
///
/// The failure that says most is reported, the earliest address first
/// among equals. A final failure (another key above all) is reported as
/// final only when every address was reached: when another address was
/// not, the server may be behind it, and the failure is
/// [`LinkError::Inconclusive`], which a reconnect tries again after.
fn failure_of(failures: Vec<LinkError>) -> LinkError {
    let reached_everywhere = failures.iter().all(|failure| weight(failure).0);
    let mut best: Option<LinkError> = None;
    for failure in failures {
        if best
            .as_ref()
            .is_none_or(|best| weight(&failure) > weight(best))
        {
            best = Some(failure);
        }
    }
    match best {
        None => LinkError::Address,
        Some(LinkError::Connect(reached)) if weight_of(&reached).0 && !reached_everywhere => {
            LinkError::Inconclusive { reached }
        }
        Some(best) => best,
    }
}

/// Connects to a server and checks the key it presents against `trust`,
/// inside the TLS handshake. Nothing has been sent to the server when this
/// returns.
///
/// A name is resolved again on every call ([`EngineConfig::resolver`]),
/// and its addresses are tried in order with a stagger
/// ([`crate::resolve`]). Every attempt checks the key against the same
/// `trust`; the first whose TLS handshake completes with a key `trust`
/// accepts wins, and the others are dropped, which closes their
/// connections. Nothing of the user's goes out before that: the TLS
/// handshake carries no client certificate, no server name, no session
/// ticket and no early data, and `Hello` and the sign-in are sent only on
/// the winner, by the caller. An address whose key is not the pin fails
/// its attempt inside the TLS handshake, before the client has sent its
/// own `Finished`, and the next address is tried at once: an address that
/// is not the server can neither be trusted nor keep the server's own
/// address from being reached.
///
/// Without a pin (`ServerTrust::unknown`), whatever key completes a
/// handshake first comes back as [`ServerCheck::Unknown`], to be shown to
/// the user: with nothing to tell the addresses apart, that is the first
/// address that answers, the first of the list unless it fails or is slow.
///
/// [`EngineConfig::resolver`]: crate::EngineConfig::resolver
pub(crate) async fn open(
    shared: &Shared,
    address: &PartyAddress,
    trust: &ServerTrust,
) -> Result<ServerCheck, LinkError> {
    let servers = resolve::addresses(
        &shared.runtime,
        &shared.config.resolver,
        address,
        CONNECT_RESOLVE_TIMEOUT,
        (),
    )
    .await;
    if servers.is_empty() {
        return Err(LinkError::Address);
    }
    resolve::staggered(&servers, ADDRESS_STAGGER, |server| async move {
        // A family this machine has no socket for fails this address
        // alone.
        let endpoint = shared.endpoint(server).map_err(LinkError::Endpoint)?;
        endpoint
            .connect(server, trust)
            .await
            .map_err(LinkError::Connect)
    })
    .await
    .map_err(failure_of)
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
    let server_greeting = texts::of_greeting(greeted.server().clone());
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
        Authentication::Refused(refused) => {
            if not_a_member(&refused.refusal) {
                // Whatever an earlier membership left on disk of this
                // server goes now: this run never had its key, and the
                // user is no member to be given it.
                shared.forget_server(&server_greeting.server_key).await;
            }
            Err(LinkError::Refused {
                refusal: refused.refusal,
                server: Box::new(server_greeting),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use parties_identity::SigningKey;

    use super::*;

    fn other_key() -> PublicKey {
        SigningKey::from_seed(&[7; 32]).public_key()
    }

    fn mismatch() -> LinkError {
        LinkError::Connect(TransportConnectError::PinMismatch {
            presented: other_key(),
        })
    }

    fn connect(error: TransportConnectError) -> LinkError {
        LinkError::Connect(error)
    }

    #[test]
    fn another_key_everywhere_is_a_key_change_and_ends_a_reconnect() {
        let failure = failure_of(vec![
            mismatch(),
            connect(TransportConnectError::ProtocolMismatch),
        ]);
        assert!(
            matches!(
                &failure,
                LinkError::Connect(TransportConnectError::PinMismatch { presented })
                    if *presented == other_key()
            ),
            "{failure:?}"
        );
        assert!(matches!(
            failure.verdict(),
            Verdict::Stop(DisconnectReason::KeyChanged { .. })
        ));
    }

    #[test]
    fn another_key_at_one_address_and_silence_at_another_is_not_final() {
        // The first address is somebody else; the second, where the
        // server may be, did not answer: a reconnect tries again.
        for silent in [
            connect(TransportConnectError::Timeout),
            connect(TransportConnectError::Refused),
            LinkError::Endpoint(EndpointError::Io(std::io::Error::other("no IPv6"))),
        ] {
            let failure = failure_of(vec![mismatch(), silent]);
            assert!(
                matches!(
                    &failure,
                    LinkError::Inconclusive {
                        reached: TransportConnectError::PinMismatch { .. }
                    }
                ),
                "{failure:?}"
            );
            assert_eq!(failure.verdict(), Verdict::Retry);
            // A first connect is told what was reached.
            assert!(matches!(
                ConnectError::from(failure),
                ConnectError::Unreachable(TransportConnectError::PinMismatch { .. })
            ));
        }
        // The same for another major version at one address.
        let failure = failure_of(vec![
            connect(TransportConnectError::Timeout),
            connect(TransportConnectError::ProtocolMismatch),
        ]);
        assert_eq!(failure.verdict(), Verdict::Retry);
    }

    #[test]
    fn without_a_final_failure_the_most_telling_one_is_reported() {
        let failure = failure_of(vec![
            connect(TransportConnectError::Timeout),
            connect(TransportConnectError::Refused),
            connect(TransportConnectError::Timeout),
        ]);
        assert!(matches!(
            failure,
            LinkError::Connect(TransportConnectError::Refused)
        ));
        let failure = failure_of(vec![connect(TransportConnectError::Timeout)]);
        assert!(matches!(
            failure,
            LinkError::Connect(TransportConnectError::Timeout)
        ));
        assert_eq!(failure.verdict(), Verdict::Retry);
        assert!(matches!(failure_of(Vec::new()), LinkError::Address));
    }
}
