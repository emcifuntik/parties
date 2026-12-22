//! What the host can always do (`docs/rust-rewrite/07-server-management.md`
//! sections 2 and 11, `docs/rust-rewrite/14-conflicts-review.md` findings
//! C-3 and C-7, decision D-38): `owner reset` is not undone by the owner
//! key of the configuration, and a backup restored into an empty directory
//! is the same server, which its members sign in to again.
//!
//! The server runs in this process, on a loopback port; what the
//! executable prints is in `tests/process.rs`.

use core::net::SocketAddr;
use core::time::Duration;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parties_identity::{JoinCode, JoinLink, PublicKey, SigningKey};
use parties_server::net::{Server, wall_clock};
use parties_server::world::StartNotice;
use parties_serverd::config::{self, Config};
use parties_serverd::data_dir::DataDir;
use parties_serverd::serve::{self, FirstCode, Opened};
use parties_serverd::{backup, owner};
use parties_transport::handshake::client::{
    Authentication, ClientInfo, JoinCredential, Login, ServerCheck,
};
use parties_transport::{ClientConfig, ClientEndpoint, ClientSession, Refusal, ServerTrust};

/// The longest a step may take on a busy machine.
const STEP: Duration = Duration::from_secs(30);

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "parties-serverd-host-rules-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("a temporary directory");
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A configuration on loopback with its data directory in `root`, read
/// without the environment of whoever runs the tests.
fn configuration(root: &Path) -> Config {
    let port = std::net::UdpSocket::bind("127.0.0.1:0")
        .and_then(|socket| socket.local_addr())
        .expect("a port")
        .port();
    let text = format!(
        "[listen]\naddresses = [\"127.0.0.1\"]\nport = {port}\n\n[backup]\ninterval_hours = 0\n\n[public]\naddress = \"127.0.0.1\"\n"
    );
    config::parse(&text, None, |_| None, Some(root.join("data")), None).expect("a configuration")
}

/// A server over the data directory of `config`, as a start makes it.
struct Running {
    server: Server,
    address: SocketAddr,
    key: PublicKey,
    lock: parties_serverd::data_dir::DataLock,
    first_code: FirstCode,
}

fn start(config: &Config) -> Running {
    let Opened {
        dir,
        lock,
        key,
        world,
        first_code,
        ..
    } = serve::open(config).expect("the data directory opens");
    let public = key.public_key();
    let server = Server::start(world, Arc::new(key), serve::net_config(config, &dir))
        .expect("the server starts");
    let address = server.local_addrs()[0];
    Running {
        server,
        address,
        key: public,
        lock,
        first_code,
    }
}

impl Running {
    async fn stop(self) {
        let world = tokio::time::timeout(STEP, self.server.shutdown())
            .await
            .expect("in time")
            .expect("stopped");
        drop(world.into_storage());
        drop(self.lock);
    }
}

async fn sign_in(
    running: &Running,
    user: &SigningKey,
    join: Option<JoinCode>,
) -> Result<(ClientEndpoint, ClientSession), Refusal> {
    sign_in_pinned(running.address, running.key, user, join).await
}

/// Signs in to the server at `address`, taking it only when it holds
/// `pinned`, as a client that knows the server does.
async fn sign_in_pinned(
    address: SocketAddr,
    pinned: PublicKey,
    user: &SigningKey,
    join: Option<JoinCode>,
) -> Result<(ClientEndpoint, ClientSession), Refusal> {
    let endpoint = ClientEndpoint::bind(
        "127.0.0.1:0".parse().expect("an address"),
        ClientConfig::default(),
    )
    .expect("a client socket");
    let check = tokio::time::timeout(
        STEP,
        endpoint.connect(address, &ServerTrust::pinned(pinned)),
    )
    .await
    .expect("in time")
    .expect("connected");
    let ServerCheck::Trusted(trusted) = check else {
        panic!("the key is pinned");
    };
    let info = ClientInfo {
        name: "parties-serverd tests".to_owned(),
        version: "2.0.0".to_owned(),
        platform: "loopback".to_owned(),
    };
    let greeted = trusted.hello(&info).await.expect("greeted");
    let login = Login {
        display_name: "Somebody".to_owned(),
        join: join.map(JoinCredential::Code),
        ..Login::default()
    };
    match greeted.authenticate(user, &login).await.expect("an answer") {
        Authentication::Accepted(session) => Ok((endpoint, *session)),
        Authentication::Refused(refused) => Err(refused.refusal),
    }
}

fn secret(code: &JoinLink) -> JoinCode {
    code.join_code().expect("the code has a secret").clone()
}

/// Finding C-3: `owner reset` takes the ownership from the key the
/// configuration names too, and the next start with the same
/// configuration does not give it back. The start says so, the join code
/// of the reset makes the next owner, and the key the reset set aside is
/// a member's key like any other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_owner_reset_holds_against_the_owner_key_of_the_configuration() {
    let root = TempDir::new("reset");
    let named = SigningKey::from_seed(&[5; 32]);
    let mut config = configuration(&root.0);
    config.owner_key = Some(named.public_key());

    // The configuration names the owner: no first join code, and the key
    // is the owner at its first sign-in.
    let running = start(&config);
    assert!(matches!(running.first_code, FirstCode::NotNeeded));
    let (endpoint, session) = sign_in(&running, &named, None)
        .await
        .expect("the configured key is admitted");
    let me = session.accepted.user_id;
    assert_eq!(session.ready.owner_id, me);
    drop(session);
    drop(endpoint);
    running.stop().await;

    // The reset, run with the same configuration: it is not refused, it
    // takes the ownership, prints a join code and says what happens to
    // the line of the configuration.
    let reset = owner::reset(&config).expect("the reset runs with a configured key");
    assert_eq!(reset.previous, Some(me));
    assert!(
        reset.shown.contains(owner::SET_ASIDE_NOTICE),
        "the reset says that the configured key was set aside"
    );
    let code = reset
        .shown
        .lines()
        .find_map(|line| JoinLink::parse_code(line).ok())
        .expect("the reset prints a join code");

    // `owner show` says what a start will say.
    let shown = owner::show(&config).expect("shown");
    assert!(shown.contains("owner: none"), "{shown}");
    assert!(shown.contains("decided by: the first join code"), "{shown}");
    assert!(
        shown.contains(&format!("note: {}", StartNotice::OwnerKeySetAside)),
        "{shown}"
    );

    // The next start, with the configuration unchanged: the key is not
    // the owner again, and the code of the reset is the first join code.
    let running = start(&config);
    assert_eq!(
        match &running.first_code {
            FirstCode::Code(first) => Some(first.clone()),
            _ => None,
        },
        Some(code.clone()),
        "the start prints the code of the reset again"
    );
    let (endpoint, session) = sign_in(&running, &named, None)
        .await
        .expect("still a member");
    assert_eq!(session.accepted.user_id, me);
    assert_eq!(
        session.ready.owner_id, 0,
        "the server has no owner, whatever the configuration names"
    );
    drop(session);
    drop(endpoint);
    // The code makes the next owner.
    let heir = SigningKey::from_seed(&[6; 32]);
    let (endpoint, session) = sign_in(&running, &heir, Some(secret(&code)))
        .await
        .expect("the code of the reset admits");
    let heir_id = session.accepted.user_id;
    assert_eq!(session.ready.owner_id, heir_id);
    assert_ne!(heir_id, me);
    drop(session);
    drop(endpoint);
    running.stop().await;

    // The owner the code made stands at every later start, and the line
    // of the configuration is said to change nothing.
    let Opened { world, lock, .. } = serve::open(&config).expect("opens");
    assert_eq!(world.durable().owner.map(|owner| owner.0), Some(heir_id));
    assert!(
        matches!(
            world.start_notices(),
            [StartNotice::OwnerKeyNotTheOwners { owner }] if owner.0 == heir_id
        ),
        "{:?}",
        world.start_notices()
    );
    drop(world.into_storage());
    drop(lock);
}

/// Decision D-38, and the server's half of finding C-7: the identity key
/// is in the database, so a backup alone brings the server back. The
/// backup, copied into an empty directory, starts as the same server: the
/// same public key, the same members, and a member whose client pinned
/// that key signs in again without a new join code.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_backup_restored_into_an_empty_directory_is_the_same_server() {
    let root = TempDir::new("restore");
    let config = configuration(&root.0.join("old"));
    let member = SigningKey::from_seed(&[7; 32]);

    let running = start(&config);
    let original = running.key;
    let FirstCode::Code(code) = &running.first_code else {
        panic!("a new server without an owner makes a first join code");
    };
    let code = secret(code);
    let (endpoint, session) = sign_in(&running, &member, Some(code))
        .await
        .expect("the first join code admits");
    let me = session.accepted.user_id;
    drop(session);
    drop(endpoint);
    running.stop().await;
    let dir = DataDir::new(config.data_dir.clone());
    let made = backup::backup_now(&dir, backup::MANUAL_PREFIX, wall_clock().0).expect("a backup");
    // A backup is the database and nothing else.
    let backups: Vec<_> = std::fs::read_dir(dir.backups())
        .expect("backups")
        .map(|entry| entry.expect("an entry").path())
        .collect();
    assert_eq!(backups, core::slice::from_ref(&made));

    // The restore: an empty directory, the backup copied to parties.db.
    let restored = configuration(&root.0.join("new"));
    std::fs::create_dir_all(&restored.data_dir).expect("an empty directory");
    std::fs::copy(&made, restored.data_dir.join("parties.db")).expect("copied");
    let running = start(&restored);
    assert_eq!(running.key, original, "the same server");
    assert!(
        matches!(running.first_code, FirstCode::NotNeeded),
        "the owner of the backup stands"
    );
    let (endpoint, session) = sign_in_pinned(running.address, original, &member, None)
        .await
        .expect("the member of the backup is admitted, with the key it pinned");
    assert_eq!(session.accepted.user_id, me);
    assert_eq!(session.ready.owner_id, me);
    drop(session);
    drop(endpoint);
    running.stop().await;
}

/// A key of the configuration that is read and goes nowhere would look as
/// if it worked.
#[test]
fn the_limits_of_the_configuration_are_the_ones_of_the_server() {
    let read = |text: &str| {
        let config =
            config::parse(text, None, |_| None, Some(PathBuf::from("data")), None).expect("valid");
        serve::net_config(&config, &DataDir::new(config.data_dir.clone())).limits
    };
    assert_eq!(read(""), parties_server::net::limits::NetLimits::default());
    let limits = read(
        "[ceilings]\nmax_unauthenticated = 7\nmax_new_identities_per_address = 9\n\
         [transport]\nalways_retry = true\n",
    );
    assert_eq!(limits.max_unauthenticated, 7);
    assert_eq!(limits.max_new_identities_per_address, 9);
    assert!(limits.always_retry);
}
