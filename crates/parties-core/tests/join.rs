//! Becoming a member with the join password
//! (`docs/rust-rewrite/04-connection-security.md` section 5.3).

mod support;

use parties_core::{Connect, ConnectError, ServerRef};
use parties_identity::Zeroizing;
use parties_identity::handshake::{PasswordKdfParams, PasswordKey};
use parties_proto::bytes::Bytes;
use parties_proto::prost::Message;
use parties_proto::v2::authenticate::JoinCredential;
use parties_proto::v2::{JoinPolicy, JoinRequirements, KdfAlgorithm, PasswordKdf};
use parties_transport::{Refusal, ServerConfig};
use support::{Client, TestServer, snapshot, soon};

const PASSWORD: &str = "correct horse battery staple";

/// A server that asks for the join password, with the cheapest parameters
/// a client accepts.
fn password_server() -> TestServer {
    let salt = [7u8; 16];
    let params = PasswordKdfParams::new(
        PasswordKdfParams::MIN_MEMORY_KIB,
        PasswordKdfParams::MIN_ITERATIONS,
        1,
        &salt,
    )
    .expect("parameters within the bounds");
    let key = PasswordKey::derive(PASSWORD, &params).expect("the key of the password");
    let join = JoinRequirements {
        policy: JoinPolicy::Password.into(),
        password_kdf: Some(PasswordKdf {
            algorithm: KdfAlgorithm::Argon2id.into(),
            salt: Bytes::copy_from_slice(&salt),
            memory_kib: params.memory_kib(),
            iterations: params.iterations(),
            parallelism: params.parallelism(),
        }),
        ..JoinRequirements::default()
    };
    let server =
        TestServer::start_announcing(1, snapshot("Night Shift"), ServerConfig::default(), join);
    server.script(|script| script.password = Some(key));
    server
}

fn reference(server: &TestServer) -> ServerRef {
    ServerRef::link(&server.link(None)).expect("a link")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_join_password_is_proven_and_never_sent() {
    let mut server = password_server();
    let client = Client::new(9);

    // Without the password, and with a wrong one: a join credential is
    // required, and the answer says what the server asks for.
    for attempt in [
        reference(&server),
        reference(&server).with_password(Zeroizing::new("guess".to_owned())),
    ] {
        let refused = soon(client.engine.connect(attempt)).await;
        let Err(ConnectError::Refused {
            refusal,
            server: greeting,
        }) = refused
        else {
            panic!("the server asks for the password: {refused:?}");
        };
        assert_eq!(refusal, Refusal::JoinRequired);
        assert_eq!(greeting.join.policy, JoinPolicy::Password as i32);
        assert!(greeting.password_kdf().expect("good parameters").is_some());
    }
    assert!(server.no_peer());

    // With it, the session is admitted.
    let admitted = reference(&server).with_password(Zeroizing::new(PASSWORD.to_owned()));
    let outcome = soon(client.engine.connect(admitted))
        .await
        .expect("the proof verifies");
    assert!(matches!(outcome, Connect::Connected(_)));

    // What crossed the wire is a proof of 32 bytes, not the password.
    let peer = server.peer().await;
    let Some(JoinCredential::PasswordProof(proof)) = &peer.authenticate.join_credential else {
        panic!("the login carries a password proof");
    };
    assert_eq!(proof.len(), 32);
    let login = peer.authenticate.encode_to_vec();
    assert!(
        !login
            .windows(PASSWORD.len())
            .any(|window| window == PASSWORD.as_bytes())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn password_parameters_out_of_bounds_are_refused_by_the_client() {
    // A hostile server asks for a key derivation that is too cheap to
    // resist a search of the password.
    let join = JoinRequirements {
        policy: JoinPolicy::Password.into(),
        password_kdf: Some(PasswordKdf {
            algorithm: KdfAlgorithm::Argon2id.into(),
            salt: Bytes::from_static(&[7; 16]),
            memory_kib: 8,
            iterations: 1,
            parallelism: 1,
        }),
        ..JoinRequirements::default()
    };
    let mut server =
        TestServer::start_announcing(1, snapshot("Night Shift"), ServerConfig::default(), join);
    let client = Client::new(9);

    let attempt = reference(&server).with_password(Zeroizing::new(PASSWORD.to_owned()));
    let refused = soon(client.engine.connect(attempt)).await;
    assert!(matches!(refused, Err(ConnectError::PasswordParameters(_))));
    // No proof was made, and nobody signed in.
    assert!(server.no_peer());
}
