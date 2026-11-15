//! Local access over real connections
//! (`docs/rust-rewrite/07-server-management.md` section 7.1): a login that
//! presents the local token in `local_token` of `Authenticate`, from the
//! loopback interface, against a real server.
//!
//! What only a function can be given (an address that is not loopback) is
//! tested in `parties_server::local`; what the world grants a local session
//! in `tests/local.rs`.

mod wire;

use core::time::Duration;

use parties_proto::v2::{self, StatusCode, client_frame::Body, response::Payload};
use parties_server::audit::AuditAction;
use parties_server::local::{LocalAccess, LocalToken};
use parties_server::net::limits::NetLimits;
use parties_server::outcome::Outcome;
use parties_transport::Refusal;
use parties_transport::handshake::client::{self, JoinCredential, OwnerClaimToken};
use wire::{Raw, TempDir, TestServer, claim, sign_in, soon, start, start_with, test_limits};

fn local_logins(server: &TestServer, result: &str) -> u64 {
    metric(
        &server.server.metrics_text(),
        &format!("parties_local_logins_total{{result=\"{result}\"}} "),
    )
}

fn metric(metrics: &str, label: &str) -> u64 {
    metrics
        .lines()
        .find_map(|line| line.strip_prefix(label))
        .unwrap_or_else(|| panic!("no {label} in the metrics"))
        .trim()
        .parse()
        .expect("a count")
}

/// The credential of a login that presents `token` as the local token.
fn local(token: &[u8; 32]) -> Option<JoinCredential> {
    Some(JoinCredential::Local(client::LocalToken::new(*token)))
}

/// Makes a local token and tells the server to accept it, as the
/// executable does once the token's file is written.
fn offer(server: &TestServer) -> LocalToken {
    let token = LocalToken::generate().expect("random bytes");
    server
        .server
        .set_local_access(Some(LocalAccess::new(&token)));
    token
}

fn create_channel(name: &str) -> Body {
    Body::CreateChannel(v2::CreateChannel {
        kind: v2::ChannelKind::Text as i32,
        name: name.to_owned(),
        ..Default::default()
    })
}

async fn is_local(server: &TestServer, raw: &Raw) -> bool {
    let session = parties_proto::ids::SessionId(raw.session_id());
    server
        .server
        .with_world(move |world, _| (world.session_is_local(session), Outcome::default()))
        .await
        .expect("the world answers")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_local_token_admits_a_stranger_as_a_local_session_over_the_wire() {
    let dir = TempDir::new("local-admitted");
    let server = start(dir.path(), test_limits());
    // The owner, by the claim: the one to compare with.
    let owner = claim(&server, 1).await;

    // A server starts without local access; the host turns it on once the
    // token is safely in its file.
    assert!(!server.server.has_local_access());
    let token = offer(&server);
    assert!(server.server.has_local_access());

    // A key the server has never seen, no join code: refused as a
    // stranger, admitted with the token.
    assert_eq!(
        sign_in(&server, 9, None).await.err(),
        Some(Refusal::JoinRequired)
    );
    let mut operator = sign_in(&server, 9, local(token.expose()))
        .await
        .expect("the local token admits its bearer");
    assert!(is_local(&server, &operator).await);
    assert!(!is_local(&server, &owner).await);
    assert_eq!(local_logins(&server, "admitted"), 1);
    assert_eq!(local_logins(&server, "refused"), 0);

    // It stands where the owner stands, and is not the owner.
    assert_eq!(
        operator.session.ready.server_permissions,
        owner.session.ready.server_permissions
    );
    assert_eq!(operator.session.ready.owner_id, owner.me());
    assert_ne!(operator.me(), owner.me());
    let created = operator.ok(create_channel("ops")).await;
    assert!(matches!(created, Some(Payload::CreateChannel(_))));

    // What it did is in the audit log under its member, as a local action;
    // what the owner does is not.
    let mut owner = owner;
    owner.ok(create_channel("by-owner")).await;
    let log = server
        .server
        .with_world(|world, _| (world.storage().audit_log(2), Outcome::default()))
        .await
        .expect("the world answers")
        .expect("the audit log is readable");
    assert_eq!(log[0].action, AuditAction::ChannelCreated);
    assert_eq!(log[0].actor.map(|actor| actor.0), Some(owner.me()));
    assert!(!log[0].is_local());
    assert_eq!(log[1].actor.map(|actor| actor.0), Some(operator.me()));
    assert!(log[1].is_local());

    // While the local session lasts, its key gets no other session: what
    // the token grants stays with the connection that presented it.
    assert_eq!(
        sign_in(&server, 9, None).await.err(),
        Some(Refusal::SessionLimit)
    );
    // The session ends, and the key is a member like any other.
    drop(operator);
    let mut plain = loop {
        // The server notices the closed connection within moments; and a
        // refusal that ends a connection delays the address for a moment
        // (a millisecond, with the limits of these tests).
        tokio::time::sleep(Duration::from_millis(50)).await;
        match sign_in(&server, 9, None).await {
            Ok(raw) => break raw,
            Err(Refusal::SessionLimit) => {}
            Err(other) => panic!("refused with {other:?}"),
        }
    };
    assert!(!is_local(&server, &plain).await);
    let refused = plain.request(create_channel("no")).await;
    assert_eq!(
        refused.status.map(|status| status.code),
        Some(StatusCode::PermissionDenied as i32)
    );

    // Nothing of the token is in the metrics.
    let metrics = server.server.metrics_text();
    let hex: String = token.expose().iter().map(|b| format!("{b:02x}")).collect();
    assert!(!metrics.contains(&hex));

    drop(plain);
    drop(owner);
    soon(server.server.shutdown()).await.expect("stopped");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_token_of_an_earlier_run_and_a_token_in_another_field_admit_nobody() {
    let dir = TempDir::new("local-earlier");
    let server = start(dir.path(), test_limits());
    let earlier = offer(&server);
    // A restart makes a new token and keeps nothing of the one before.
    let current = offer(&server);

    assert_eq!(
        sign_in(&server, 9, local(earlier.expose())).await.err(),
        Some(Refusal::JoinRequired),
        "the token of the run before"
    );
    assert_eq!(local_logins(&server, "refused"), 1);
    assert_eq!(local_logins(&server, "admitted"), 0);

    // The only other field of a login that takes 32 bytes is the ownership
    // claim. The local token in it is a wrong claim token and nothing
    // more.
    let as_claim = sign_in(
        &server,
        9,
        Some(JoinCredential::OwnerClaim(OwnerClaimToken::new(
            *current.expose(),
        ))),
    )
    .await;
    assert_eq!(as_claim.err(), Some(Refusal::JoinRequired));
    assert_eq!(
        local_logins(&server, "refused"),
        1,
        "that was no local login"
    );

    // A server that has ended its local access (the first step of a clean
    // stop) accepts no token, the right one included.
    server.server.set_local_access(None);
    assert_eq!(
        sign_in(&server, 9, local(current.expose())).await.err(),
        Some(Refusal::JoinRequired)
    );
    assert_eq!(local_logins(&server, "refused"), 2);

    // The current token still works once local access is back: none of
    // the above was more than three wrong credentials.
    server
        .server
        .set_local_access(Some(LocalAccess::new(&current)));
    let operator = sign_in(&server, 9, local(current.expose()))
        .await
        .expect("admitted");
    assert!(is_local(&server, &operator).await);
    drop(operator);
    soon(server.server.shutdown()).await.expect("stopped");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_who_presents_a_wrong_local_token_is_refused_not_admitted_as_a_member() {
    let dir = TempDir::new("local-member");
    let server = start(dir.path(), test_limits());
    let owner = claim(&server, 1).await;
    drop(owner);
    let token = offer(&server);

    // The owner's own key, with a wrong local token: the login asked for a
    // local session and does not get the ordinary one of the key instead.
    assert_eq!(
        sign_in(&server, 1, local(&[0; 32])).await.err(),
        Some(Refusal::JoinRequired)
    );
    // Without the token the owner signs in as ever; with the right one the
    // session is a local one.
    let plain = sign_in(&server, 1, None)
        .await
        .expect("the owner signs in as ever");
    assert!(!is_local(&server, &plain).await);
    drop(plain);
    let as_local = sign_in(&server, 1, local(token.expose()))
        .await
        .expect("admitted");
    assert!(is_local(&server, &as_local).await);
    drop(as_local);
    soon(server.server.shutdown()).await.expect("stopped");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wrong_local_tokens_are_counted_and_lock_the_address_out() {
    let dir = TempDir::new("local-lockout");
    let limits = NetLimits {
        max_join_failures_per_address: 3,
        ..test_limits()
    };
    let server = start_with(dir.path(), limits, wire::transport());
    let token = offer(&server);

    // Wrong tokens, each answered alike.
    let wrong: [Option<JoinCredential>; 2] = [local(&[7; 32]), local(&[0; 32])];
    for credential in wrong {
        assert_eq!(
            sign_in(&server, 9, credential).await.err(),
            Some(Refusal::JoinRequired)
        );
    }
    assert_eq!(local_logins(&server, "refused"), 2);
    // Not locked out yet: a third failure makes the lockout.
    assert_eq!(
        sign_in(&server, 9, local(&[1; 32])).await.err(),
        Some(Refusal::JoinRequired)
    );
    assert_eq!(local_logins(&server, "refused"), 3);

    // Locked out: the right token is refused too, unseen, with the same
    // answer.
    assert_eq!(
        sign_in(&server, 9, local(token.expose())).await.err(),
        Some(Refusal::JoinRequired)
    );
    assert_eq!(local_logins(&server, "refused"), 4);
    assert_eq!(local_logins(&server, "admitted"), 0);

    // The lockout is in the audit log, once, without what was presented.
    let log = server
        .server
        .with_world(|world, _| (world.storage().audit_log(10), Outcome::default()))
        .await
        .expect("the world answers")
        .expect("the audit log is readable");
    let lockouts: Vec<_> = log
        .iter()
        .filter(|entry| entry.action == AuditAction::JoinLockout)
        .collect();
    assert_eq!(lockouts.len(), 1, "{log:?}");
    assert_eq!(lockouts[0].actor, None);
    let hex: String = token.expose().iter().map(|b| format!("{b:02x}")).collect();
    assert!(!format!("{log:?}").contains(&hex));

    // A client that left after one refusal had attempts left: like a wrong
    // join code, that is not yet a failed authentication of the address.
    let failed = |server: &TestServer| {
        metric(
            &server.server.metrics_text(),
            "parties_handshakes_total{result=\"auth_failed\"} ",
        )
    };
    assert_eq!(failed(&server), 0);
    // A connection that uses up its three attempts is one: it is closed
    // with `AUTH_FAILED`, and the address gets the delay before its next
    // attempt that every failed login gets.
    assert_eq!(three_attempts(&server, 9).await, Refusal::JoinRequired);
    assert_eq!(local_logins(&server, "refused"), 7);
    soon(async {
        while failed(&server) != 1 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    soon(server.server.shutdown()).await.expect("stopped");
}

/// One connection that presents a wrong local token as often as a
/// connection may sign in, and the last refusal it got.
async fn three_attempts(server: &TestServer, seed: u8) -> Refusal {
    use parties_transport::ServerTrust;
    use parties_transport::handshake::client::{Authentication, Login, ServerCheck};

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
    let mut attempts = 0;
    loop {
        let login = Login {
            join: local(&[9; 32]),
            ..Login::default()
        };
        attempts += 1;
        match soon(greeted.authenticate(&wire::key(seed), &login))
            .await
            .expect("an answer")
        {
            Authentication::Accepted(_) => panic!("a wrong token was accepted"),
            Authentication::Refused(refused) => match refused.retry {
                Some(next) => greeted = *next,
                None => {
                    assert_eq!(attempts, 3, "a connection has three attempts");
                    return refused.refusal;
                }
            },
        }
    }
}
