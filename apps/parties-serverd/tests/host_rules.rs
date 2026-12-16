//! What the host can always do, and what a start refuses
//! (`docs/rust-rewrite/07-server-management.md` section 2,
//! `docs/rust-rewrite/14-conflicts-review.md` findings C-3, C-7 and C-16):
//! `owner reset` is not undone by the owner key of the configuration,
//! `ban list` and `ban remove` work on a stopped server, and a database
//! without its identity key does not start as a new server unasked.
//!
//! The server runs in this process, on a loopback port; what the
//! executable prints is in `tests/process.rs`.

use core::net::SocketAddr;
use core::time::Duration;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parties_identity::{JoinCode, JoinLink, PublicKey, SigningKey};
use parties_server::audit::AuditAction;
use parties_server::model::IpRange;
use parties_server::net::{Server, wall_clock};
use parties_server::world::{BanRequest, StartNotice};
use parties_serverd::config::{self, Config};
use parties_serverd::data_dir::DataDir;
use parties_serverd::serve::{self, FirstCode, Opened};
use parties_serverd::{backup, ban, owner};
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
    let endpoint = ClientEndpoint::bind(
        "127.0.0.1:0".parse().expect("an address"),
        ClientConfig::default(),
    )
    .expect("a client socket");
    let check = tokio::time::timeout(
        STEP,
        endpoint.connect(running.address, &ServerTrust::pinned(running.key)),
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

/// Finding C-16: the bans of a stopped server are listed and lifted from
/// the host, with no connection: a ban can be what keeps everybody who
/// may lift it from connecting.
#[test]
fn bans_are_listed_and_removed_on_a_stopped_server() {
    let root = TempDir::new("bans");
    let config = configuration(&root.0);

    // Before a server ever ran there is nothing to list.
    let error = ban::list(&config).expect_err("no database yet");
    assert!(error.to_string().contains("no database"), "{error}");

    let Opened {
        mut world, lock, ..
    } = serve::open(&config).expect("opens");
    let range = IpRange::new("203.0.0.0".parse().expect("an address"), 16).expect("a range");
    let (banned, _) = world.ban(
        BanRequest {
            address_range: Some(range),
            reason: "a whole provider".to_owned(),
            ..BanRequest::default()
        },
        wall_clock(),
    );
    let first = banned.expect("banned").0;
    let (banned, _) = world.ban(
        BanRequest {
            address_range: Some(
                IpRange::new("2001:db8::".parse().expect("an address"), 32).expect("a range"),
            ),
            ..BanRequest::default()
        },
        wall_clock(),
    );
    let second = banned.expect("banned").0;
    drop(world.into_storage());

    // While a server holds the data directory the commands are refused.
    let error = ban::list(&config).expect_err("the directory is in use");
    assert!(error.to_string().contains("another"), "{error}");
    let error = ban::remove(&config, first).expect_err("the directory is in use");
    assert!(error.to_string().contains("another"), "{error}");
    drop(lock);

    // Stopped: one line for each ban, in the order they were made.
    let listed = ban::list(&config).expect("listed");
    let lines: Vec<&str> = listed.lines().collect();
    assert_eq!(lines.len(), 2, "{listed}");
    assert!(lines[0].starts_with(&first.to_string()), "{listed}");
    assert!(lines[0].contains("addresses 203.0.0.0/16"), "{listed}");
    assert!(lines[0].contains("for good"), "{listed}");
    assert!(lines[0].contains("by the host"), "{listed}");
    assert!(lines[0].contains("reason: a whole provider"), "{listed}");
    assert!(lines[1].starts_with(&second.to_string()), "{listed}");
    assert!(lines[1].contains("addresses 2001:db8::/32"), "{listed}");

    // A ban that is not there is an error that names the list.
    let error = ban::remove(&config, 7).expect_err("no such ban");
    assert!(matches!(error, ban::BanError::NoSuchBan(7)), "{error}");
    assert!(error.to_string().contains("ban list"), "{error}");

    // Removing one prints the line it had, leaves the other, and is in
    // the audit log as the host's doing.
    let removed = ban::remove(&config, first).expect("removed");
    assert_eq!(removed, lines[0]);
    let listed = ban::list(&config).expect("listed");
    assert_eq!(listed.lines().collect::<Vec<_>>(), [lines[1]]);
    let Opened { world, lock, .. } = serve::open(&config).expect("opens");
    assert_eq!(world.durable().bans.len(), 1);
    let entry = &world.storage().audit_log(1).expect("the audit log")[0];
    assert_eq!(entry.action, AuditAction::MemberUnbanned);
    assert_eq!(entry.actor, None);
    assert_eq!(entry.reason, ban::REMOVE_REASON);
    drop(world.into_storage());
    drop(lock);

    ban::remove(&config, second).expect("removed");
    assert_eq!(ban::list(&config).expect("listed"), "no bans\n");
    assert!(
        !DataDir::new(config.data_dir.clone())
            .local_token_file()
            .exists(),
        "an offline command offers no local access"
    );
}

/// Finding C-7, the server's half: a data directory that holds a database
/// and no identity key is a server that lost its key. A start refuses it
/// and says what a new key means for the members; `--new-identity` makes
/// the new key; and a backup holds the key, so that a restore brings the
/// same server back.
#[test]
fn a_database_without_its_identity_key_does_not_start_until_the_host_says_so() {
    let root = TempDir::new("identity");
    let config = configuration(&root.0);
    let dir = DataDir::new(config.data_dir.clone());

    // The first start makes the key; nothing is refused where there is no
    // database yet.
    let Opened {
        key,
        first_start,
        world,
        lock,
        ..
    } = serve::open(&config).expect("opens");
    assert!(first_start);
    let original = key.public_key();
    let made = backup::backup_now(&dir, "test", wall_clock().0).expect("a backup");
    assert!(made.is_file());
    let key_copy = backup::key_of(&made);
    assert!(key_copy.is_file(), "the backup holds the identity key");
    drop(world.into_storage());
    drop(lock);

    // The key is lost.
    let key_file = dir.root().join("identity.key");
    std::fs::remove_file(&key_file).expect("removed");
    let error = match serve::open(&config) {
        Ok(_) => panic!("a database without its key was started as a new server"),
        Err(error) => error.to_string(),
    };
    for said in ["identity.key", "--new-identity", "join code", "backup"] {
        assert!(error.contains(said), "the refusal says {said:?}: {error}");
    }
    assert!(!key_file.exists(), "a refused start makes no key");
    // The offline commands make none either.
    assert!(owner::show(&config).is_err());
    assert!(ban::list(&config).is_err());
    assert!(!key_file.exists());

    // The restore: the key of the backup, put back.
    std::fs::copy(&key_copy, &key_file).expect("copied");
    let Opened {
        key,
        first_start,
        world,
        lock,
        ..
    } = serve::open(&config).expect("opens with the key of the backup");
    assert!(!first_start);
    assert_eq!(key.public_key(), original, "the same server");
    drop(world.into_storage());
    drop(lock);

    // Or the host decides for a new identity.
    std::fs::remove_file(&key_file).expect("removed");
    let mut anew = config.clone();
    anew.new_identity = true;
    let Opened {
        key,
        first_start,
        world,
        lock,
        ..
    } = serve::open(&anew).expect("opens with a new identity");
    assert!(first_start);
    let replaced = key.public_key();
    assert_ne!(
        replaced, original,
        "a new key: a new server to every client"
    );
    drop(world.into_storage());
    drop(lock);
    // The flag never replaces a key that is there.
    let Opened {
        key, world, lock, ..
    } = serve::open(&anew).expect("opens");
    assert_eq!(key.public_key(), replaced);
    drop(world.into_storage());
    drop(lock);
}
