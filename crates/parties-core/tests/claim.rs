//! The ownership claim of a new server, against the real server
//! (`docs/rust-rewrite/07-server-management.md` section 2;
//! `docs/rust-rewrite/12-decisions.md`, D-27 and Q22).
//!
//! A new server has no owner and admits nobody without a join code, so
//! nobody could create one. It prints a claim token at its first start;
//! the bearer of it is admitted once, as the owner.

mod support;

use parties_core::{Connect, ConnectError, OwnerClaimToken, ServerRef, SessionId};
use parties_transport::Refusal;
use support::real::RealServer;
use support::{Client, soon};

/// Connects with a claim token and returns what the engine made of it.
async fn claim(
    client: &Client,
    server: &RealServer,
    token: OwnerClaimToken,
) -> Result<SessionId, ConnectError> {
    let reference = ServerRef::link(&server.link(None))
        .expect("a link")
        .with_display_name("Mila")
        .with_owner_claim(token);
    // The token is a secret: it is not in what a log would print.
    let printed = format!("{reference:?}");
    assert!(!printed.contains("claim") && !printed.contains("Claim"));
    match soon(client.engine.connect(reference)).await? {
        Connect::Connected(session) => Ok(session),
        Connect::TrustNeeded(_) => panic!("a link vouches for the key"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_claim_token_admits_its_bearer_once_as_the_owner() {
    let server = RealServer::start(200);

    // A wrong token is refused as a wrong join code is.
    let stranger = Client::new(8);
    let wrong = claim(&stranger, &server, OwnerClaimToken::new([0; 32])).await;
    assert!(matches!(
        wrong,
        Err(ConnectError::Refused {
            refusal: Refusal::JoinRequired,
            ..
        })
    ));
    assert!(stranger.engine.sessions().is_empty());

    // The bearer of the token is admitted, and owns the server.
    let owner = Client::new(9);
    let session = claim(&owner, &server, server.claim_token())
        .await
        .expect("the claim admits");
    let state = owner.state(session);
    assert_ne!(state.user_id, 0);
    assert_eq!(state.owner_id, state.user_id, "the bearer owns the server");

    // Spent: the same token admits nobody else, and nothing is left behind
    // of the attempt.
    let second = Client::new(10);
    let again = claim(&second, &server, server.claim_token()).await;
    assert!(matches!(
        again,
        Err(ConnectError::Refused {
            refusal: Refusal::JoinRequired,
            ..
        })
    ));
    assert!(second.engine.sessions().is_empty());
    let parties = second
        .store(|store| store.parties().map(|parties| parties.len()))
        .await;
    assert_eq!(parties.ok(), Some(0), "a refused claim leaves no party");

    // The token was for one connect: the client database of the owner
    // holds the party and its pin, and no credential. The owner comes
    // back without one.
    assert!(owner.engine.disconnect(session).await);
    let back = match soon(
        owner
            .engine
            .connect(ServerRef::link(&server.link(None)).expect("a link")),
    )
    .await
    .expect("a member needs no credential")
    {
        Connect::Connected(session) => session,
        Connect::TrustNeeded(_) => panic!("the key is pinned"),
    };
    let state = owner.state(back);
    assert_eq!(state.owner_id, state.user_id);

    drop(owner);
    drop(second);
    drop(stranger);
    server.shutdown().await;
}
