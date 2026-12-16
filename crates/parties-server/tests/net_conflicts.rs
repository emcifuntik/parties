//! What the review of conflicting decisions settled, seen from outside
//! (`docs/rust-rewrite/14-conflicts-review.md`, findings C-16 and C-22):
//! bans of address ranges and the delay of an address, against a real
//! server over real connections.
//!
//! Every connection of these tests comes from the loopback interface: a
//! test may not need a network beyond it. What a peer from another address
//! is answered is tested where an address can be given to a function: the
//! decision in `tests/admission.rs` and `tests/moderation.rs`, the table of
//! the accept loop in `parties_server::net::admission`.

mod wire;

use core::time::Duration;

use parties_perm::Permissions;
use parties_proto::bytes::Bytes;
use parties_proto::v2::{self, StatusCode, client_frame::Body, response::Payload};
use parties_server::local::{LocalAccess, LocalToken};
use parties_server::net::limits::NetLimits;
use parties_transport::handshake::client::{
    self, Authentication, JoinCredential, Login, ServerCheck,
};
use parties_transport::{Refusal, ServerTrust};
use wire::{Raw, TempDir, TestServer, claim, code, sign_in, soon, start, test_limits};

const OWNER: u8 = 1;
const MODERATOR: u8 = 2;
const MEMBER: u8 = 3;
const OPERATOR: u8 = 9;

fn metric(server: &TestServer, name: &str, label: &str, value: &str) -> u64 {
    let prefix = format!("{name}{{{label}=\"{value}\"}} ");
    server
        .server
        .metrics_text()
        .lines()
        .find_map(|line| line.strip_prefix(&prefix).map(str::to_owned))
        .unwrap_or_else(|| panic!("no {prefix} in the metrics"))
        .trim()
        .parse()
        .expect("a count")
}

fn ban_range(address: &[u8], prefix_len: u32) -> Body {
    Body::BanMember(v2::BanMember {
        address_range: Some(v2::AddressRange {
            address: Bytes::copy_from_slice(address),
            prefix_len,
        }),
        ..Default::default()
    })
}

async fn status_of(client: &mut Raw, body: Body) -> (StatusCode, String) {
    let response = client.request(body).await;
    response
        .status
        .map_or((StatusCode::Ok, String::new()), |status| {
            (
                StatusCode::try_from(status.code).expect("a status code"),
                status.message,
            )
        })
}

async fn update_settings(owner: &mut Raw, revision: &mut u64, update: v2::UpdateServerSettings) {
    let payload = owner
        .ok(Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision: *revision,
            ..update
        }))
        .await;
    match payload {
        Some(Payload::UpdateServerSettings(result)) => {
            *revision = result.settings.expect("the settings").revision;
        }
        other => panic!("not the settings: {other:?}"),
    }
}

fn revision_of(client: &Raw) -> u64 {
    client
        .session
        .ready
        .settings
        .as_ref()
        .map_or(0, |settings| settings.revision)
}

/// Finding C-16, the destructive case itself, over the wire: a moderator
/// bans `0.0.0.0/0` and `::/0` and is refused; the owner bans a /16, and
/// then the owner from an address inside it, a loopback peer and a local
/// session still get in.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_ban_of_every_address_is_refused_and_a_banned_range_never_shuts_the_host_out() {
    let dir = TempDir::new("conflicts-range-ban");
    let server = start(dir.path(), test_limits());
    let mut owner = claim(&server, OWNER).await;
    let invitation = owner.create_code().await;
    let mut moderator = sign_in(&server, MODERATOR, Some(code(&invitation)))
        .await
        .expect("the join code admits");
    let role = match owner
        .ok(Body::CreateRole(v2::CreateRole {
            name: "Enforcer".to_owned(),
            permissions: Permissions::BAN_MEMBERS
                .union(Permissions::KICK_MEMBERS)
                .bits(),
            ..Default::default()
        }))
        .await
    {
        Some(Payload::CreateRole(result)) => result.role.expect("the role").id,
        other => panic!("not a role: {other:?}"),
    };
    owner
        .ok(Body::AssignRole(v2::AssignRole {
            user_id: moderator.me(),
            role_id: role,
        }))
        .await;

    // The moderator bans every address there is, and is refused: a range
    // is the owner's to ban.
    for everything in [ban_range(&[0, 0, 0, 0], 0), ban_range(&[0; 16], 0)] {
        let (status, message) = status_of(&mut moderator, everything).await;
        assert_eq!(status, StatusCode::PermissionDenied, "{message}");
    }
    // The owner is refused the same: no range is that wide.
    for everything in [
        ban_range(&[0, 0, 0, 0], 0),
        ban_range(&[0; 16], 0),
        ban_range(&[127, 0, 0, 0], 8),
    ] {
        let (status, message) = status_of(&mut owner, everything).await;
        assert_eq!(status, StatusCode::Invalid, "{message}");
    }
    // Nobody was shut out by any of it.
    let member = sign_in(&server, MEMBER, Some(code(&invitation)))
        .await
        .expect("a newcomer still gets in");

    // The owner bans the /16 every peer of this test comes from, and the
    // IPv6 range the IPv6 loopback address lies in.
    for range in [ban_range(&[127, 0, 0, 0], 16), ban_range(&[0; 16], 32)] {
        let (status, message) = status_of(&mut owner, range).await;
        assert_eq!(status, StatusCode::Ok, "{message}");
    }
    // Nobody who is connected from loopback was closed by it: the owner
    // and the members still get answers.
    for client in [&mut owner, &mut moderator] {
        let (status, _) = status_of(client, Body::ListKeys(v2::ListKeys {})).await;
        assert_eq!(status, StatusCode::Ok);
    }
    drop(member);

    // The owner signs in again from inside the range.
    let again = sign_in(&server, OWNER, None)
        .await
        .expect("a banned address never keeps the owner out");
    assert_eq!(again.me(), owner.me());
    assert_eq!(again.session.ready.owner_id, owner.me());
    // A loopback peer who is an ordinary member: an address ban never
    // applies to loopback.
    let member = sign_in(&server, MEMBER, None)
        .await
        .expect("an address ban never applies to loopback");
    assert_ne!(member.me(), owner.me());
    // A local session.
    let token = LocalToken::generate().expect("random bytes");
    server
        .server
        .set_local_access(Some(LocalAccess::new(&token)));
    let operator = sign_in(
        &server,
        OPERATOR,
        Some(JoinCredential::Local(client::LocalToken::new(
            *token.expose(),
        ))),
    )
    .await
    .expect("a local session gets in");
    assert_eq!(
        operator.session.ready.server_permissions,
        owner.session.ready.server_permissions
    );

    // None of these attempts was turned away before its handshake.
    assert_eq!(
        metric(
            &server,
            "parties_admission_total",
            "decision",
            "refused_backoff"
        ),
        0
    );
    soon(server.server.shutdown()).await.expect("stopped");
}

/// Whether a new connection from loopback gets as far as the server's
/// certificate, or is turned away before any handshake.
async fn reaches_the_handshake(server: &TestServer) -> bool {
    let endpoint = wire::client_endpoint();
    soon(endpoint.connect(
        server.address,
        &ServerTrust::pinned(server.key.public_key()),
    ))
    .await
    .is_ok()
}

/// One connection that signs in without any credential as often as a
/// connection may, and the refusal that ended it. The server holds a
/// refusal against the address when the handshake ends with it.
async fn every_attempt(server: &TestServer, seed: u8) -> Refusal {
    let endpoint = wire::client_endpoint();
    let check = soon(endpoint.connect(
        server.address,
        &ServerTrust::pinned(server.key.public_key()),
    ))
    .await
    .expect("connected");
    let ServerCheck::Trusted(trusted) = check else {
        panic!("the key is pinned");
    };
    let mut greeted = soon(trusted.hello(&wire::client_info()))
        .await
        .expect("greeted");
    loop {
        match soon(greeted.authenticate(&wire::key(seed), &Login::default()))
            .await
            .expect("an answer")
        {
            Authentication::Accepted(_) => panic!("a stranger was admitted"),
            Authentication::Refused(refused) => match refused.retry {
                Some(next) => greeted = *next,
                None => return refused.refusal,
            },
        }
    }
}

/// Waits until the server has seen the end of `count` handshakes that were
/// refused: it learns of the end of a connection a moment after the client
/// does.
async fn refused_logins(server: &TestServer, count: u64) {
    soon(async {
        while metric(server, "parties_handshakes_total", "result", "auth_failed") < count {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
}

/// Finding C-22: a refusal that says something about the server ("server
/// full") is not held against the address, so that members behind one
/// address are not delayed by it; a refusal that says something about the
/// peer (no valid credential) is.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_full_server_delays_nobody_and_a_wrong_credential_delays_the_address() {
    let dir = TempDir::new("conflicts-delay");
    // A delay long enough that no attempt of this test could outlast it.
    let limits = NetLimits {
        auth_backoff_base: Duration::from_secs(600),
        auth_backoff_max: Duration::from_secs(600),
        ..NetLimits::default()
    };
    let server = start(dir.path(), limits);
    let mut owner = claim(&server, OWNER).await;
    let invitation = owner.create_code().await;
    let mut revision = revision_of(&owner);
    update_settings(
        &mut owner,
        &mut revision,
        v2::UpdateServerSettings {
            max_sessions: Some(1),
            ..Default::default()
        },
    )
    .await;

    // The server is full. A newcomer with a good join code is told so,
    // again and again, and every attempt reaches the handshake.
    for attempt in 1..=3 {
        assert_eq!(
            sign_in(&server, MEMBER, Some(code(&invitation)))
                .await
                .err(),
            Some(Refusal::ServerFull),
            "attempt {attempt}"
        );
        refused_logins(&server, attempt).await;
    }
    assert_eq!(
        metric(
            &server,
            "parties_admission_total",
            "decision",
            "refused_backoff"
        ),
        0,
        "no attempt was turned away for the refusals before it"
    );
    // The owner makes room, and the newcomer is in at once.
    update_settings(
        &mut owner,
        &mut revision,
        v2::UpdateServerSettings {
            max_sessions: Some(10),
            ..Default::default()
        },
    )
    .await;
    let member = sign_in(&server, MEMBER, Some(code(&invitation)))
        .await
        .expect("admitted as soon as there is room");

    // A stranger without a credential: that is held against the address,
    // and the next attempt from it does not get a handshake.
    assert_eq!(every_attempt(&server, 40).await, Refusal::JoinRequired);
    refused_logins(&server, 4).await;
    assert!(
        !reaches_the_handshake(&server).await,
        "the address waits out its delay"
    );
    assert_eq!(
        metric(
            &server,
            "parties_admission_total",
            "decision",
            "refused_backoff"
        ),
        1
    );
    drop(member);
    soon(server.server.shutdown()).await.expect("stopped");
}
