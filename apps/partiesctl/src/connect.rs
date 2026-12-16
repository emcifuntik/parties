//! Signing in: the identity, the server, and whether its key is trusted
//! (`docs/rust-rewrite/07-server-management.md` section 7,
//! `docs/rust-rewrite/04-connection-security.md` section 4).
//!
//! | The command line gives | The server presents | Outcome |
//! |---|---|---|
//! | A join code, or a link with the hash of a key (`#h=`; `#k=` with the whole key is read as its hash) | A key with that hash | Signed in |
//! | A join code or such a link | Another key | Refused, exit code 4. Nothing was sent |
//! | No key, and the server is on record | The key on record | Signed in |
//! | No key, and the server is on record | Another key | Refused, exit code 4. Nothing was sent |
//! | A join code or such a link, and another key is on record | | Refused before connecting, exit code 4 |
//! | No key, nothing on record | Any key | Refused, exit code 4: the six words are printed. Nothing was sent |
//! | The same, with `--trust-on-first-use` | Any key | Signed in; the key goes on record, and that is said |
//!
//! With `--local` the key on record is the one the server's data directory
//! names, next to the local token ([`crate::local`]):
//!
//! | The data directory names | The server on loopback presents | Outcome |
//! |---|---|---|
//! | A key | That key | Signed in with the local token, as a local session |
//! | A key | Another key | Refused, exit code 4. Nothing was sent, the token least of all |
//!
//! The file of known servers plays no part then: the data directory is the
//! record, and whoever can read it is who `--local` is for.
//!
//! "On record" is the file of known servers ([`crate::known`]) for an
//! identity from a key file, and the client database for `--client-data`.
//! The decisions themselves are the engine's ([`parties_core::connect`]):
//! this module loads the record into the engine's database, asks, and
//! writes down what `--trust-on-first-use` accepted.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use parties_core::{
    Connect, ConnectError, Engine, EngineConfig, HeadlessPlatform, LocalToken, NamedKey, ServerRef,
    SessionHandle,
};
use parties_identity::{Host, JoinLink, PublicKey, Zeroizing};
use parties_store::{
    DATABASE_FILE_NAME, IdentitySecret, Keystore, MemoryKeystore, NewKey, NewParty, PartyAddress,
    Store, Timestamp,
};
use parties_transport::Refusal;
use parties_transport::handshake::client::ClientInfo;
use tokio::runtime::Handle;

use crate::command::{IdentitySource, Options, ServerAddress, Target};
use crate::error::{CtlError, TrustFailure};
use crate::identity;
use crate::known::{self, Known};
use crate::local::LocalServer;
use crate::text::visible;
use crate::values;

/// Makes the keystore of the operating system: what `--client-data` reads
/// the identity key from.
pub type KeystoreFactory<'a> = &'a dyn Fn() -> Result<Arc<dyn Keystore>, String>;

/// The join credential of this run, read from wherever the command line
/// said.
pub enum Join {
    /// A join code, whole: where the server is, its key and the secret
    /// that admits. On a server without an owner, the join code the
    /// server printed makes its bearer the owner.
    Code(JoinLink),
    /// The join password.
    Password(Zeroizing<String>),
    /// The local token of the server on this host (`--local`), read from
    /// its data directory.
    Local(LocalToken),
}

/// What a message calls the local token.
const THE_LOCAL_TOKEN: &str = "the local token";

impl Join {
    /// The name of the credential, for messages.
    const fn describe(&self) -> &'static str {
        match self {
            Self::Code(_) => "the join code",
            Self::Password(_) => "the join password",
            Self::Local(_) => THE_LOCAL_TOKEN,
        }
    }
}

/// A signed-in session and the engine that holds it.
pub struct Session {
    /// The engine. Dropping it ends the session.
    pub engine: Engine,
    /// The session.
    pub handle: SessionHandle,
}

/// The identity, ready for an engine: the client database and the keystore
/// that holds the key.
struct Opened {
    store: Store,
    keystore: Arc<dyn Keystore>,
    /// Where a key trusted on first use is written down; `None` when the
    /// client database keeps it, or when there is nowhere to write.
    known_servers: Option<PathBuf>,
    /// Whether the pins live in a file of known servers at all.
    uses_known_servers: bool,
}

fn local(error: impl core::fmt::Display) -> CtlError {
    CtlError::Local(error.to_string())
}

/// Opens the identity of a key file: a client database in memory with the
/// key in a keystore in memory, and, with `use_known_servers`, the known
/// servers as its parties.
fn open_key_file(
    file: &Path,
    options: &Options,
    env: &dyn Fn(&str) -> Option<String>,
    notes: &mut Vec<String>,
    use_known_servers: bool,
) -> Result<Opened, CtlError> {
    let key = identity::read_key_file(file).map_err(local)?;
    let now = Timestamp::now();
    let mut store = Store::open_in_memory().map_err(local)?;
    let keystore = Arc::new(MemoryKeystore::new());
    store
        .add_key(
            &*keystore,
            NewKey::Device {
                secret: &IdentitySecret::from_key(key),
                label: "partiesctl",
            },
            now,
        )
        .map_err(local)?;

    let known_servers = use_known_servers
        .then(|| {
            options
                .known_servers
                .clone()
                .or_else(|| known::default_path(env))
        })
        .flatten();
    if let Some(path) = &known_servers {
        let (servers, bad) = known::load(path).map_err(local)?;
        if !bad.is_empty() {
            notes.push(format!(
                "warning: {}: {} line(s) are not `host:port <server key>` and were skipped (first: line {})",
                path.display(),
                bad.len(),
                bad[0]
            ));
        }
        for server in servers {
            let Ok(address) = PartyAddress::new(server.host.clone(), server.port) else {
                continue;
            };
            let mut party = NewParty::new(address.clone(), address.to_string());
            party.server_key = Some(server.key);
            // The first line of an address stands: a second one is not a
            // way to replace a pin.
            if store.add_party(&party, now).is_err() {
                notes.push(format!(
                    "warning: {}: a second entry for {address} was skipped",
                    path.display()
                ));
            }
        }
    }
    Ok(Opened {
        store,
        keystore,
        known_servers,
        uses_known_servers: use_known_servers,
    })
}

/// Opens the identity of a desktop client: its database, and its key in
/// the keystore of the operating system.
fn open_client_data(directory: &Path, keystore: KeystoreFactory<'_>) -> Result<Opened, CtlError> {
    let path = directory.join(DATABASE_FILE_NAME);
    // `Store::open` would make a new database: a wrong directory must not
    // leave one behind.
    if !path.is_file() {
        return Err(CtlError::Local(format!(
            "{}: not the data directory of a client (there is no {DATABASE_FILE_NAME} in it)",
            directory.display()
        )));
    }
    let store =
        Store::open(&path).map_err(|error| local(format!("{}: {error}", path.display())))?;
    if store.identity().map_err(local)?.is_none() {
        return Err(CtlError::Local(format!(
            "{}: this client has no identity yet",
            directory.display()
        )));
    }
    let keystore = keystore().map_err(|error| {
        CtlError::Local(format!(
            "the keystore of the operating system cannot be used: {error}"
        ))
    })?;
    Ok(Opened {
        store,
        keystore,
        known_servers: None,
        uses_known_servers: false,
    })
}

fn open_identity(
    options: &Options,
    env: &dyn Fn(&str) -> Option<String>,
    keystore: KeystoreFactory<'_>,
    notes: &mut Vec<String>,
    known_servers: bool,
) -> Result<Opened, CtlError> {
    match &options.identity {
        Some(IdentitySource::KeyFile(file)) => {
            open_key_file(file, options, env, notes, known_servers)
        }
        Some(IdentitySource::ClientData(directory)) => open_client_data(directory, keystore),
        None => Err(CtlError::Local("no identity was given".to_owned())),
    }
}

/// The public key of the identity the command line names, without
/// connecting anywhere: `identity show`.
///
/// # Errors
///
/// [`CtlError::Local`] when the identity cannot be read.
pub fn public_key(options: &Options, keystore: KeystoreFactory<'_>) -> Result<PublicKey, CtlError> {
    match &options.identity {
        Some(IdentitySource::KeyFile(file)) => identity::read_key_file(file)
            .map(|key| key.public_key())
            .map_err(local),
        Some(IdentitySource::ClientData(directory)) => {
            let opened = open_client_data(directory, keystore)?;
            let identity = opened
                .store
                .identity()
                .map_err(local)?
                .ok_or_else(|| local("this client has no identity yet"))?;
            opened
                .store
                .signing_key(&*opened.keystore, identity.primary.id)
                .map(|key| key.public_key())
                .map_err(local)
        }
        None => Err(CtlError::Local("no identity was given".to_owned())),
    }
}

/// What this program says about itself in `Hello`.
fn client_info() -> ClientInfo {
    ClientInfo {
        name: "partiesctl".to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        platform: std::env::consts::OS.to_owned(),
    }
}

/// The name of a refusal in the protocol.
const fn refusal_name(refusal: Refusal) -> &'static str {
    match refusal {
        Refusal::BadSignature => "BAD_SIGNATURE",
        Refusal::JoinRequired => "JOIN_REQUIRED",
        Refusal::PendingApproval => "PENDING_APPROVAL",
        Refusal::Banned { .. } => "BANNED",
        Refusal::ServerFull => "SERVER_FULL",
        Refusal::SessionLimit => "SESSION_LIMIT",
        Refusal::IdentityLevelTooLow => "IDENTITY_LEVEL_TOO_LOW",
        Refusal::UnsupportedVersion => "UNSUPPORTED_VERSION",
        Refusal::Unknown(_) => "UNKNOWN",
    }
}

fn refused(refusal: Refusal, join: Option<&'static str>) -> CtlError {
    let name = refusal_name(refusal);
    let advice = match (refusal, join) {
        // The server says no more than "refused", whatever was wrong; what
        // follows is what it can have been.
        (Refusal::JoinRequired, Some(THE_LOCAL_TOKEN)) => "the server did not accept the local token: the server was restarted since the token was read, it runs without local access, or local sign-ins from this address are locked out for a while after wrong tokens".to_owned(),
        (Refusal::JoinRequired, Some(credential)) => {
            format!("{credential} was not accepted: it is wrong, spent or expired")
        }
        (Refusal::JoinRequired, None) => "this identity is not a member, and the server admits a new one only with a join credential (--join-code-stdin, --password-stdin, or `owner claim` for a server without an owner)".to_owned(),
        (Refusal::PendingApproval, _) => {
            "the request to join waits for a moderator's approval".to_owned()
        }
        (Refusal::Banned { expires_at_ms: 0 }, _) => "this identity or its address is banned".to_owned(),
        (Refusal::Banned { expires_at_ms }, _) => format!(
            "this identity or its address is banned until {}",
            crate::text::time(expires_at_ms)
        ),
        (other, _) => other.to_string(),
    };
    CtlError::Connect {
        kind: "sign_in_refused",
        message: format!("the server did not admit the identity ({name}): {advice}"),
        refusal: Some(name),
    }
}

fn unreachable(error: impl core::fmt::Display) -> CtlError {
    CtlError::Connect {
        kind: "unreachable",
        message: format!(
            "could not connect to the server: {}",
            visible(&error.to_string())
        ),
        refusal: None,
    }
}

fn connect_error(error: ConnectError, join: Option<&'static str>) -> CtlError {
    match error {
        ConnectError::KeyChanged(change) => CtlError::Trust(match change.trusted {
            NamedKey::Key(trusted) => TrustFailure::Changed {
                trusted: trusted.fingerprint(),
                trusted_words: trusted.fingerprint().words(),
                presented: change.presented(),
                presented_words: change.presented_words(),
            },
            // The key of a join code: the client has its hash, and no
            // fingerprint of a key it never held.
            NamedKey::Hash(named) => TrustFailure::NotTheNamedKey {
                named,
                presented: change.presented(),
                presented_words: change.presented_words(),
            },
        }),
        ConnectError::LinkContradictsPin { pinned, link } => {
            CtlError::Trust(TrustFailure::Contradiction {
                trusted: pinned,
                link,
            })
        }
        ConnectError::Refused { refusal, .. } => refused(refusal, join),
        ConnectError::Address => unreachable("the address of the server does not resolve"),
        ConnectError::Endpoint(error) => unreachable(error),
        ConnectError::Unreachable(error) => unreachable(error),
        ConnectError::Handshake(error) => unreachable(error),
        ConnectError::PasswordParameters(error) => unreachable(error),
        ConnectError::Password(error) => unreachable(error),
        other @ (ConnectError::UnknownParty
        | ConnectError::NoIdentity
        | ConnectError::Identity(_)
        | ConnectError::Store(_)
        | ConnectError::TooManySessions
        | ConnectError::AlreadyConnected(_)
        | ConnectError::ShuttingDown) => local(other),
    }
}

fn timed_out() -> CtlError {
    CtlError::Connect {
        kind: "timeout",
        message: "could not connect to the server: no answer in time".to_owned(),
        refusal: None,
    }
}

/// The server on this host, as its data directory describes it
/// (`docs/rust-rewrite/07-server-management.md` section 7.1): where it
/// listens on loopback, with the key it must present as the trust anchor,
/// and its local token as the join credential of the sign-in.
///
/// From here on `--local` is `--server` with that key and that credential:
/// the engine connects, refuses a server that presents another key before
/// anything is sent ([`ConnectError::KeyChanged`], exit code 4), and only
/// then signs in with the token.
///
/// # Errors
///
/// A [`CtlError`] when no data directory is known or its file cannot be
/// used ([`crate::local::read`]).
fn local_server(
    data_dir: Option<&Path>,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<(ServerAddress, Join), CtlError> {
    let Some(directory) = crate::local::data_dir(data_dir, env) else {
        return Err(CtlError::Local(format!(
            "the data directory of the server is not known: give --server-data DIR, or set {}",
            crate::local::ENV_DATA_DIR
        )));
    };
    let LocalServer {
        address,
        key,
        token,
    } = crate::local::read(&directory)?;
    let host = Host::from_ip(address.ip()).map_err(local)?;
    Ok((
        ServerAddress {
            host,
            port: address.port(),
            key: Some(NamedKey::Key(key)),
            join_code: None,
        },
        Join::Local(LocalToken::new(*token.expose())),
    ))
}

/// Connects to the server of the command line and signs in.
///
/// `notes` gets what the user should read besides the result: a key that
/// was trusted on first use, a file that could not be written.
///
/// # Errors
///
/// A [`CtlError`]: the identity cannot be read (exit code 1), the server
/// was not reached or did not admit the identity (3), or its key is not
/// trusted (4).
pub async fn connect(
    options: &Options,
    join: Option<Join>,
    env: &dyn Fn(&str) -> Option<String>,
    keystore: KeystoreFactory<'_>,
    notes: &mut Vec<String>,
) -> Result<Session, CtlError> {
    let found;
    let (server, join, is_local): (&ServerAddress, Option<Join>, bool) = match &options.server {
        Some(Target::Server(server)) => match &join {
            // `--server` beside a join code says where to connect; the
            // code still says which key must answer there.
            Some(Join::Code(code)) => {
                found = server_beside_code(server, code)?;
                (&found, join, false)
            }
            _ => (server, join, false),
        },
        Some(Target::Local { data_dir }) => {
            // The local token is the join credential of this sign-in.
            let (address, token) = local_server(data_dir.as_deref(), env)?;
            found = address;
            (&found, Some(token), true)
        }
        // A join code names its server.
        None => match &join {
            Some(Join::Code(code)) => {
                found = values::server_of(code);
                (&found, join, false)
            }
            _ => return Err(CtlError::Local("no server was given".to_owned())),
        },
    };
    // With `--local` the data directory is the record of the server's key:
    // the file of known servers is neither read nor written.
    let opened = open_identity(options, env, keystore, notes, !is_local)?;
    let platform = Arc::new(HeadlessPlatform::new(opened.keystore, client_info()));
    let config = EngineConfig {
        request_timeout: options.timeout,
        bulk_timeout: options.timeout,
        runtime: Some(Handle::current()),
        ..EngineConfig::default()
    };
    let engine = Engine::with_config(platform, opened.store, config).map_err(local)?;

    let address = PartyAddress::new(server.host.clone(), server.port).map_err(local)?;
    let mut reference = ServerRef::address(address.clone());
    reference = match server.key {
        Some(NamedKey::Key(key)) => reference.with_server_key(key),
        Some(NamedKey::Hash(hash)) => reference.with_key_hash(hash),
        None => reference,
    };
    let described = join.as_ref().map(Join::describe);
    reference = match join {
        Some(Join::Code(code)) => match code.join_code() {
            Some(secret) => reference.with_join_code(secret.clone()),
            None => reference,
        },
        Some(Join::Password(password)) => reference.with_password(password),
        // Sent only after the server presented the key of the data
        // directory, which is the pin of this reference. A session signed
        // in with it never reconnects: when the server goes, it is over.
        Some(Join::Local(token)) => reference.with_local_token(token),
        // The code of a join link, when the command line names no other.
        None => match &server.join_code {
            Some(code) => reference.with_join_code(code.clone()),
            None => reference,
        },
    };
    let described = described.or(server.join_code.as_ref().map(|_| "the join code"));
    if let Some(name) = &options.display_name {
        reference = reference.with_display_name(name.clone());
    }

    let shown_address = address.to_string();
    let to_error = |error: ConnectError, described: Option<&'static str>| {
        // With `--local` the key on record is the one of the data
        // directory, whole, and what was not sent is the local token.
        if let (true, ConnectError::KeyChanged(change)) = (is_local, &error)
            && let Some(recorded) = change.pinned()
        {
            return CtlError::Trust(TrustFailure::LocalMismatch {
                address: shown_address.clone(),
                recorded,
                presented: change.presented(),
            });
        }
        connect_error(error, described)
    };
    let connected = tokio::time::timeout(options.timeout, engine.connect(reference))
        .await
        .map_err(|_| timed_out())?
        .map_err(|error| to_error(error, described))?;
    let id = match connected {
        Connect::Connected(id) => id,
        Connect::TrustNeeded(prompt) => {
            let key = *prompt.server_key();
            if !options.trust_on_first_use {
                let failure = TrustFailure::Unknown {
                    address: address.to_string(),
                    fingerprint: prompt.fingerprint(),
                    words: prompt.words(),
                };
                prompt.reject();
                return Err(CtlError::Trust(failure));
            }
            let words = prompt.words();
            let id = tokio::time::timeout(options.timeout, prompt.accept(true))
                .await
                .map_err(|_| timed_out())?
                .map_err(|error| to_error(error, described))?;
            notes.push(format!(
                "note: trusted the key of {address} on first use: {words}"
            ));
            if opened.uses_known_servers {
                let entry = Known {
                    host: server.host.clone(),
                    port: server.port,
                    key,
                };
                match &opened.known_servers {
                    Some(path) => match known::append(path, &entry) {
                        Ok(()) => notes.push(format!(
                            "note: recorded it in {}; the server must present this key from now on",
                            path.display()
                        )),
                        Err(error) => notes.push(format!(
                            "warning: the key could not be recorded ({error}): it is trusted for this run only"
                        )),
                    },
                    None => notes.push(
                        "warning: there is no file of known servers (give --known-servers FILE): the key is trusted for this run only"
                            .to_owned(),
                    ),
                }
            }
            id
        }
    };
    let handle = engine
        .session(id)
        .ok_or(CtlError::Request(parties_core::RequestError::NoSuchSession))?;
    Ok(Session { engine, handle })
}

/// Reads the join code a server returned: the whole code, with the
/// address its host configured, the hash of its key and the secret. A
/// code that names another key than the server of the session has is not
/// one of this server's, and is no answer.
#[must_use]
pub fn created_code(session: &SessionHandle, text: &str) -> Option<JoinLink> {
    let code = JoinLink::parse_code(text).ok()?;
    let fits = code.join_code().is_some() && code.key_hash().matches(&session.state().server_key);
    fits.then_some(code)
}

/// The server to connect to when `--server` stands beside a join code:
/// where `--server` says, with the key and the secret of the code.
///
/// # Errors
///
/// A usage error when `--server` names another key than the code: one of
/// the two is not the server the user means.
fn server_beside_code(server: &ServerAddress, code: &JoinLink) -> Result<ServerAddress, CtlError> {
    let same = |named: NamedKey| match named {
        NamedKey::Key(key) => code.key_hash().matches(&key),
        NamedKey::Hash(hash) => hash == *code.key_hash(),
    };
    if server.key.is_some_and(|named| !same(named)) {
        return Err(CtlError::Usage(
            "error: --server names another server key than the join code: one of them is not the server you mean".to_owned(),
        ));
    }
    Ok(ServerAddress {
        host: server.host.clone(),
        port: server.port,
        key: Some(NamedKey::Hash(*code.key_hash())),
        join_code: code.join_code().cloned(),
    })
}
