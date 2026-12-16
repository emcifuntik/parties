//! The join code of a server without an owner, as the executable settles
//! it at a start (`docs/rust-rewrite/07-server-management.md` section 2):
//! made at the first start, the same one again while nobody has used it,
//! gone once somebody has, and never made for a server that was not told
//! where people reach it.
//!
//! The server runs in this process, on a loopback port; what the
//! executable prints and logs is in `tests/process.rs`.

use core::net::SocketAddr;
use core::time::Duration;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parties_identity::{JoinCode, JoinLink, SigningKey};
use parties_server::audit::AuditAction;
use parties_server::net::Server;
use parties_server::world::OWNER_BY_JOIN_CODE;
use parties_serverd::config::{self, Config};
use parties_serverd::data_dir::DataDir;
use parties_serverd::serve::{self, FirstCode, Opened};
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
            "parties-serverd-first-code-{name}-{}",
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

/// A configuration on loopback with its data directory in `root` and
/// `rest` as the other sections, read without the environment of whoever
/// runs the tests.
fn configuration(root: &Path, rest: &str) -> Config {
    let port = std::net::UdpSocket::bind("127.0.0.1:0")
        .and_then(|socket| socket.local_addr())
        .expect("a port")
        .port();
    let text = format!(
        "[listen]\naddresses = [\"127.0.0.1\"]\nport = {port}\n\n[backup]\ninterval_hours = 0\n\n{rest}"
    );
    config::parse(&text, None, |_| None, Some(root.join("data")), None).expect("a configuration")
}

const LOOPBACK: &str = "[public]\naddress = \"127.0.0.1\"\n";

/// Opens the data directory as a start does, and closes it again: what
/// the start settled about the first join code.
fn start_and_stop(config: &Config) -> FirstCode {
    let Opened {
        world,
        lock,
        first_code,
        ..
    } = serve::open(config).expect("the data directory opens");
    drop(world.into_storage());
    drop(lock);
    first_code
}

fn code_of(first_code: FirstCode) -> JoinLink {
    match first_code {
        FirstCode::Code(code) => code,
        other => panic!("a join code, not {other:?}"),
    }
}

fn secret(code: &JoinLink) -> JoinCode {
    code.join_code().expect("the code has a secret").clone()
}

/// The code a start keeps for the next one, as the file holds it.
fn keep(config: &Config, code: &JoinLink) {
    DataDir::new(config.data_dir.clone())
        .write_owner_code(&serve::first_code_text(code))
        .expect("the file is written");
}

async fn sign_in(
    address: SocketAddr,
    server: &JoinLink,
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
        endpoint.connect(address, &ServerTrust::key_hash(*server.key_hash())),
    )
    .await
    .expect("in time")
    .expect("connected");
    let ServerCheck::Trusted(trusted) = check else {
        panic!("the code names the key");
    };
    let info = ClientInfo {
        name: "parties-serverd tests".to_owned(),
        version: "2.0.0".to_owned(),
        platform: "loopback".to_owned(),
    };
    let greeted = trusted.hello(&info).await.expect("greeted");
    let login = Login {
        display_name: "First".to_owned(),
        join: join.map(JoinCredential::Code),
        ..Login::default()
    };
    match greeted.authenticate(user, &login).await.expect("an answer") {
        Authentication::Accepted(session) => Ok((endpoint, *session)),
        Authentication::Refused(refused) => Err(refused.refusal),
    }
}

#[test]
fn the_first_start_makes_a_join_code_that_holds_the_configured_address() {
    let root = TempDir::new("holds");
    let config = configuration(
        &root.0,
        "[public]\naddress = \"voice.example.org\"\nport = 7801\n",
    );
    let Opened {
        world,
        lock,
        key,
        first_start,
        first_code,
        dir,
    } = serve::open(&config).expect("the data directory opens");
    assert!(first_start);
    let code = code_of(first_code);
    assert_eq!(code.host().to_string(), "voice.example.org");
    assert_eq!(
        code.port(),
        7801,
        "the public port, not the one it listens on"
    );
    assert!(code.key_hash().matches(&key.public_key()));
    assert!(world.owner_code_is_open(&secret(&code)));
    assert!(!world.has_owner());

    // What the operator is shown names the code on a line of its own, and
    // where it leads.
    let text = serve::first_code_text(&code);
    assert!(text.lines().any(|line| line == code.to_code().as_str()));
    assert!(text.contains("no owner yet"), "{}", text.as_str());
    assert!(text.contains("voice.example.org:7801"), "{}", text.as_str());
    assert_eq!(serve::kept_secret(&text), Some(secret(&code)));
    assert_eq!(serve::kept_secret("nothing here\n\n"), None);
    // The code that only says where the server is holds no secret to keep.
    let bare = world.join_link(None).expect("an address code");
    assert_eq!(serve::kept_secret(&serve::address_code_text(&bare)), None);
    assert!(!dir.owner_code_file().exists(), "opening writes no file");
    drop(world.into_storage());
    drop(lock);
}

#[test]
fn an_unused_code_is_the_code_of_the_next_start_and_its_file_is_private() {
    let root = TempDir::new("survives");
    let config = configuration(&root.0, LOOPBACK);
    let first = code_of(start_and_stop(&config));
    keep(&config, &first);
    let file = DataDir::new(config.data_dir.clone()).owner_code_file();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&file)
            .expect("there")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    #[cfg(windows)]
    {
        let list = parties_serverd::private_file::windows_acl::show(&file).expect("icacls runs");
        assert!(!list.contains("(I)"), "nothing inherited: {list}");
        for broad in ["Everyone", "BUILTIN\\Users", "Authenticated Users"] {
            assert!(!list.contains(broad), "{broad} in {list}");
        }
    }

    // Twice more: the same code each time.
    assert_eq!(code_of(start_and_stop(&config)), first);
    assert_eq!(code_of(start_and_stop(&config)), first);
    assert!(file.exists());

    // The host changed where the server is reached: the secret the
    // operator holds stays, and the code says the new place.
    let mut moved = config.clone();
    moved.public_address = Some("party.example.net".parse().expect("a host"));
    moved.public_port = Some(7900);
    let second = code_of(start_and_stop(&moved));
    assert_eq!(second.join_code(), first.join_code());
    assert_eq!(second.host().to_string(), "party.example.net");
    assert_eq!(second.port(), 7900);

    // A file that was lost, or that holds something else: a new code, and
    // the one of before is good for nothing.
    std::fs::write(&file, "not a join code\n").expect("overwritten");
    let third = code_of(start_and_stop(&config));
    assert_ne!(third.join_code(), first.join_code());
    std::fs::remove_file(&file).expect("removed");
    let fourth = code_of(start_and_stop(&config));
    assert_ne!(fourth.join_code(), third.join_code());
    let Opened { world, lock, .. } = serve::open(&config).expect("opens");
    assert!(!world.owner_code_is_open(&secret(&first)));
    assert!(!world.owner_code_is_open(&secret(&third)));
    drop(world.into_storage());
    drop(lock);
}

#[test]
fn without_a_public_address_no_code_is_made() {
    let root = TempDir::new("no-address");
    let config = configuration(&root.0, "");
    assert!(matches!(
        start_and_stop(&config),
        FirstCode::NoPublicAddress
    ));
    let dir = DataDir::new(config.data_dir.clone());
    assert!(!dir.owner_code_file().exists());
    // Nothing was issued behind the operator's back either.
    let Opened { world, lock, .. } = serve::open(&config).expect("opens");
    assert_eq!(world.durable().owner_code, None);
    assert_eq!(world.join_link(None), None);
    drop(world.into_storage());
    drop(lock);
    assert!(serve::NO_PUBLIC_ADDRESS_NOTICE.contains("[public]"));
    assert!(serve::NO_PUBLIC_ADDRESS_NOTICE.contains("PARTIES_PUBLIC_ADDRESS"));

    // Told where it is reached, the next start makes the code.
    let mut told = config.clone();
    told.public_address = Some("192.0.2.7".parse().expect("a host"));
    let code = code_of(start_and_stop(&told));
    assert_eq!(code.host().to_string(), "192.0.2.7");
    assert_eq!(code.port(), config.port, "the port it listens on");
}

#[test]
fn where_the_configuration_names_the_owner_there_is_no_first_code() {
    let root = TempDir::new("configured");
    let config = configuration(&root.0, LOOPBACK);
    // A code from a start before the host named an owner, and its file.
    let stale = code_of(start_and_stop(&config));
    keep(&config, &stale);
    let mut named = config.clone();
    named.owner_key = Some(SigningKey::from_seed(&[5; 32]).public_key());
    assert!(matches!(start_and_stop(&named), FirstCode::NotNeeded));
    let dir = DataDir::new(config.data_dir.clone());
    assert!(
        !dir.owner_code_file().exists(),
        "the file of a code that makes no owner goes"
    );
    let Opened { world, lock, .. } = serve::open(&named).expect("opens");
    assert!(!world.owner_code_is_open(&secret(&stale)));
    drop(world.into_storage());
    drop(lock);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn whoever_joins_with_the_first_code_is_the_owner_and_no_later_start_makes_one() {
    let root = TempDir::new("used");
    let config = configuration(&root.0, LOOPBACK);
    let opened = serve::open(&config).expect("the data directory opens");
    let dir = opened.dir.clone();
    let FirstCode::Code(code) = &opened.first_code else {
        panic!("a first start has a join code");
    };
    let code = code.clone();
    keep(&config, &code);
    let server = Server::start(
        opened.world,
        Arc::new(opened.key),
        serve::net_config(&config, &dir),
    )
    .expect("the server starts");
    let address = server.local_addrs()[0];
    assert_eq!(code.port(), address.port());

    // Without the code a stranger is not let in; with it, they own the
    // server.
    let user = SigningKey::from_seed(&[21; 32]);
    assert_eq!(
        sign_in(address, &code, &user, None).await.err(),
        Some(Refusal::JoinRequired)
    );
    let (endpoint, session) = sign_in(address, &code, &user, Some(secret(&code)))
        .await
        .expect("the first join code admits");
    let me = session.accepted.user_id;
    assert_eq!(session.ready.owner_id, me);

    // A used code cannot be used again.
    let other = SigningKey::from_seed(&[22; 32]);
    assert_eq!(
        sign_in(address, &code, &other, Some(secret(&code)))
            .await
            .err(),
        Some(Refusal::JoinRequired)
    );
    drop(session);
    drop(endpoint);
    let world = tokio::time::timeout(STEP, server.shutdown())
        .await
        .expect("in time")
        .expect("stopped");
    assert!(
        !dir.owner_code_file().exists(),
        "the file of a used code is removed while the server runs"
    );

    // The audit log names it: who became the owner, and by what.
    let entry = world
        .storage()
        .audit_log(8)
        .expect("the audit log")
        .into_iter()
        .find(|entry| entry.action == AuditAction::OwnershipClaimed)
        .expect("the change of owner is recorded");
    assert_eq!(entry.actor.map(|actor| actor.0), Some(me));
    let wire = entry.to_wire();
    assert!(
        wire.changes
            .iter()
            .any(|change| change.field == "by" && change.after == OWNER_BY_JOIN_CODE),
        "{:?}",
        wire.changes
    );
    assert!(
        !format!("{wire:?}").contains(secret(&code).expose_compact().as_str()),
        "the log does not hold the secret"
    );
    drop(world.into_storage());
    drop(opened.lock);

    // The second start, and every later one: no code.
    assert!(matches!(start_and_stop(&config), FirstCode::NotNeeded));
    assert!(matches!(start_and_stop(&config), FirstCode::NotNeeded));
    assert!(!dir.owner_code_file().exists());
}
