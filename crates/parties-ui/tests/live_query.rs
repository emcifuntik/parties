//! The server query behind the window, end to end: Home's cards say how
//! the saved parties are while Home is looked at, and the join dialog asks
//! about the address it holds.
//!
//! Against the real server in process, and against a scripted peer that
//! answers late, with another key, or not at all. No window opens, and
//! nothing leaves the loopback interface.

#![cfg(feature = "live")]

mod live_support;

use core::time::Duration;
use std::sync::{Arc, Mutex, OnceLock};

use live_support::query::{QueryPeer, info};
use live_support::real::RealServer;
use live_support::{Live, POLL, Setup, config, key, soon};
use parties_core::{
    Connect, Engine, EngineConfig, HeadlessPlatform, QueryPolicy, ServerRef, SessionId,
};
use parties_identity::{Host, PublicKey};
use parties_proto::v2;
use parties_store::{
    IdentitySecret, MemoryKeystore, NewKey, NewParty, PartyAddress, Store, Timestamp,
};
use parties_transport::handshake::client::ClientInfo;
use parties_ui::live::LiveOptions;
use parties_ui::live::limits::LOOKUP_STILL;
use parties_ui::model::{JoinServer, PartyLink, ShellState, View};
use parties_ui::{Command, ShellModel};
use tokio::time::Instant;

/// How often a saved party is asked in these tests. The real server
/// answers one address twice a second, so not more often than that.
const PERIOD: Duration = Duration::from_millis(700);

/// How long a query waits in these tests.
const TIMEOUT: Duration = Duration::from_millis(400);

/// How long an answer is held in these tests: three periods.
const LIFETIME: Duration = Duration::from_millis(2100);

/// The times of the engine's defaults, shortened for a test.
fn quick() -> EngineConfig {
    EngineConfig {
        queries: QueryPolicy {
            period: PERIOD,
            backoff_max: Duration::from_millis(2800),
            timeout: TIMEOUT,
            resolve_timeout: Duration::from_secs(2),
            answer_lifetime: LIFETIME,
            silence_lifetime: Duration::from_millis(5600),
            ..QueryPolicy::DEFAULT
        },
        ..config()
    }
}

/// Where a server on the loopback interface is reached, as the client
/// database writes it.
fn address_of(at: core::net::SocketAddr) -> PartyAddress {
    let host = Host::from_ip(at.ip()).expect("a loopback address");
    PartyAddress::new(host, at.port()).expect("a port")
}

/// A window whose client database holds one party, saved in an earlier
/// run: at `address`, pinned to `pin`, called "Night Shift".
async fn window_with_saved(address: PartyAddress, pin: PublicKey) -> Live {
    Live::with(Setup {
        prepare: Box::new(move |store| {
            let mut party = NewParty::new(address, "Night Shift");
            party.server_key = Some(pin);
            store
                .add_party(&party, Timestamp::from_unix_millis(1_760_000_000_000))
                .expect("the party is saved");
        }),
        config: quick(),
        ..Setup::default()
    })
    .await
}

/// The owner of a new server, as an engine without a window: it claims the
/// server and makes it tell its numbers. While it lives, one session is
/// signed in.
async fn owner_of(server: &RealServer) -> (Engine, SessionId) {
    let keystore = Arc::new(MemoryKeystore::new());
    let mut store = Store::open_in_memory().expect("a database in memory");
    let phrase = parties_identity::PhraseV2::from_entropy(&[77; 16]).expect("a phrase");
    let secret = IdentitySecret::from_phrase(phrase.into()).expect("a secret");
    store
        .add_key(
            &*keystore,
            NewKey::Device {
                secret: &secret,
                label: "This device",
            },
            Timestamp::from_unix_millis(1_760_000_000_000),
        )
        .expect("the identity is stored");
    let platform = HeadlessPlatform::new(
        keystore,
        ClientInfo {
            name: "parties-ui tests".to_owned(),
            version: "0".to_owned(),
            platform: "test".to_owned(),
        },
    );
    let engine = Engine::with_config(Arc::new(platform), store, config()).expect("a runtime");
    let reference = ServerRef::link(&server.link(None))
        .expect("a link")
        .with_display_name("Owner")
        .with_owner_claim(server.claim_token());
    let session = match soon(engine.connect(reference))
        .await
        .expect("the claim admits")
    {
        Connect::Connected(session) => session,
        Connect::TrustNeeded(_) => panic!("a link vouches for the key"),
    };
    let revision = engine
        .session(session)
        .expect("the session")
        .state()
        .settings
        .revision;
    soon(engine.request(
        session,
        v2::UpdateServerSettings {
            base_revision: revision,
            query_visibility: Some(v2::QueryVisibility::Full as i32),
            ..v2::UpdateServerSettings::default()
        },
    ))
    .await
    .expect("the owner sets what the query tells");
    (engine, session)
}

/// How many queries reached the server, answered or not.
fn asked(server: &RealServer) -> u64 {
    let probe = server.server.probe();
    probe.queries_answered + probe.queries_refused + probe.queries_dropped
}

fn link_of(state: &ShellState) -> &PartyLink {
    &state.home.parties[0].link
}

fn line(state: &ShellState) -> Option<&JoinServer> {
    state.join.as_ref().map(|dialog| &dialog.server)
}

/// Every line the join dialog showed, turn by turn: a window that is only
/// looked at now and then would miss a line that was on show for a moment.
struct Lines {
    model: Arc<OnceLock<ShellModel>>,
    seen: Arc<Mutex<Vec<JoinServer>>>,
}

impl Lines {
    /// The options of a core whose every turn is looked at.
    fn options() -> (Self, LiveOptions) {
        let model: Arc<OnceLock<ShellModel>> = Arc::default();
        let seen: Arc<Mutex<Vec<JoinServer>>> = Arc::default();
        let options = LiveOptions {
            wake: Some({
                let model = Arc::clone(&model);
                let seen = Arc::clone(&seen);
                Arc::new(move || {
                    let Some(model) = model.get() else {
                        return;
                    };
                    if let Some(dialog) = model.join_dialog() {
                        let mut seen = seen.lock().expect("the lines");
                        if seen.last() != Some(&dialog.server) {
                            seen.push(dialog.server);
                        }
                    }
                })
            }),
            ..LiveOptions::default()
        };
        (Self { model, seen }, options)
    }

    fn follow(&self, live: &Live) {
        assert!(self.model.set(live.model.clone()).is_ok());
    }

    fn seen(&self) -> Vec<JoinServer> {
        self.seen.lock().expect("the lines").clone()
    }
}

/// Types `text` into the address field of the join dialog, as the toolkit
/// does: the field is written, and no command says so.
fn type_address(live: &Live, text: &str) {
    live.model.join_address_signal().set(text.to_owned());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn home_shows_a_saved_party_online_with_its_count_while_it_is_looked_at() {
    let server = RealServer::start(210);
    let (owner, _session) = owner_of(&server).await;
    let live = window_with_saved(address_of(server.address), server.key.public_key()).await;

    // Home is on show: the card goes online, with the count the party
    // tells and what it needs of a newcomer.
    let state = live
        .until("the saved party online", |state| {
            matches!(
                link_of(state),
                PartyLink::Reachable {
                    online: Some(1),
                    ..
                }
            )
        })
        .await;
    let card = &state.home.parties[0];
    let PartyLink::Reachable { capacity, .. } = card.link else {
        unreachable!("the card is online");
    };
    assert!(capacity > 0, "the party tells how many it admits");
    assert!(card.locked, "a new server admits by join code");
    // The name is the one on record, not the one the answer carried.
    assert_eq!(card.name, "Night Shift");
    assert!(card.link.is_online() && !card.link.is_connected());

    // Another view: nobody looks at the parties, and nothing is asked.
    live.dispatch(Command::ShowView(View::Settings));
    live.settled().await;
    // A query that was under way ends.
    tokio::time::sleep(TIMEOUT).await;
    let quiet = asked(&server);
    // What was known runs out; it is not kept to be shown again later.
    live.until("the answer has run out", |state| {
        matches!(link_of(state), PartyLink::Offline { .. })
    })
    .await;
    tokio::time::sleep(2 * PERIOD).await;
    assert_eq!(
        asked(&server),
        quiet,
        "nobody looks, and the party was asked"
    );

    // Home again: asked again, online again.
    live.dispatch(Command::ShowView(View::Home));
    live.until("the saved party online again", |state| {
        link_of(state).is_online()
    })
    .await;
    assert!(asked(&server) > quiet);

    // The window leaves the screen, to the tray or minimised: Home is not
    // looked at, whatever view the window is on.
    live.core.set_shown(false);
    tokio::time::sleep(TIMEOUT + 4 * POLL).await;
    let quiet = asked(&server);
    tokio::time::sleep(3 * PERIOD).await;
    assert_eq!(
        asked(&server),
        quiet,
        "a window nobody sees asked the party"
    );
    // Losing the focus alone changes nothing: the window is still seen.
    live.core.set_shown(true);
    live.core.set_attended(false);
    live.until("the party online in a window without the focus", |state| {
        link_of(state).is_online()
    })
    .await;
    assert_eq!(
        server.server.probe().queries_refused,
        0,
        "within the server's rate"
    );

    live.core.stop().await;
    drop(owner);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_that_stops_shows_as_not_answering_once_its_answer_ran_out() {
    let server = RealServer::start(211);
    let live = window_with_saved(address_of(server.address), server.key.public_key()).await;
    // By default a party tells its name and no more: it is online, without
    // a count.
    let state = live
        .until("the saved party online", |state| link_of(state).is_online())
        .await;
    assert!(matches!(
        link_of(&state),
        PartyLink::Reachable {
            online: None,
            capacity: 0,
            ..
        }
    ));
    assert!(!state.home.parties[0].locked, "it did not say");

    let stopped = Instant::now();
    server.shutdown().await;
    // One query without an answer does not turn the card off.
    tokio::time::sleep(PERIOD).await;
    assert!(link_of(&live.state()).is_online());
    let state = live
        .until("the party not answering", |state| {
            matches!(link_of(state), PartyLink::Offline { .. })
        })
        .await;
    let after = stopped.elapsed();
    assert!(
        after >= LIFETIME - PERIOD - TIMEOUT && after <= LIFETIME + PERIOD + TIMEOUT,
        "not answering after {after:?}"
    );
    // The card says when the client was last connected there: never.
    assert_eq!(
        link_of(&state),
        &PartyLink::Offline {
            last_seen: "never".to_owned()
        }
    );
    // No notice, no dialog: a party that does not answer is a card.
    assert!(state.toasts.is_empty());
    assert_eq!(state.prompt, None);
    // It stays that way.
    tokio::time::sleep(2 * PERIOD).await;
    assert!(!link_of(&live.state()).is_online());

    live.core.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_signed_by_another_key_is_not_shown_as_the_partys() {
    // The server at the saved address has another key than the one the
    // client pinned for the party.
    let server = RealServer::start(212);
    let pinned = key(99).public_key();
    let (lines, options) = Lines::options();
    let live = Live::with(Setup {
        prepare: Box::new({
            let address = address_of(server.address);
            move |store| {
                let mut party = NewParty::new(address, "Night Shift");
                party.server_key = Some(pinned);
                store
                    .add_party(&party, Timestamp::from_unix_millis(1_760_000_000_000))
                    .expect("the party is saved");
            }
        }),
        config: quick(),
        options,
        ..Setup::default()
    })
    .await;
    lines.follow(&live);

    // The server answers, and the card never goes online for it: until the
    // answer it is a party that was not heard of, and from then on one at
    // whose address another server answers. Nothing the server said (it
    // would tell its name) is on the card.
    let until = Instant::now() + 3 * PERIOD + TIMEOUT;
    while Instant::now() < until {
        let state = live.state();
        assert!(
            matches!(
                link_of(&state),
                PartyLink::Offline { .. } | PartyLink::OtherServer
            ),
            "an answer of another key was shown as the party's: {:?}",
            link_of(&state)
        );
        assert!(!link_of(&state).is_online());
        assert!(!state.home.parties[0].locked);
        assert_eq!(state.home.parties[0].name, "Night Shift");
        tokio::time::sleep(POLL).await;
    }
    assert!(
        server.server.probe().queries_answered >= 1,
        "the server was asked and did answer"
    );
    // The card says that somebody else is there, and it stays that way
    // while the party is asked.
    let state = live
        .until("that another server answers there", |state| {
            link_of(state) == &PartyLink::OtherServer
        })
        .await;
    assert!(state.toasts.is_empty(), "a card, not a notice");
    assert_eq!(state.trust, None, "and no dialog until the user asks");
    tokio::time::sleep(2 * PERIOD).await;
    assert_eq!(link_of(&live.state()), &PartyLink::OtherServer);

    // The same address typed into the join dialog is the saved party's:
    // the answer of another key is not shown there either.
    live.dispatch(Command::ShowView(View::Settings));
    tokio::time::sleep(PERIOD).await;
    live.dispatch(Command::AddPartyByAddress);
    type_address(&live, &server.address.to_string());
    live.until("that the party does not answer", |state| {
        line(state) == Some(&JoinServer::Unreachable)
    })
    .await;
    assert!(
        !lines
            .seen()
            .iter()
            .any(|line| matches!(line, JoinServer::Found { .. })),
        "{:?}",
        lines.seen()
    );

    live.core.stop().await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_join_dialog_goes_from_looking_to_found_for_a_typed_address() {
    let server = RealServer::start(213);
    let (lines, options) = Lines::options();
    let live = Live::with(Setup {
        config: quick(),
        options,
        ..Setup::default()
    })
    .await;
    lines.follow(&live);
    live.dispatch(Command::AddPartyByAddress);
    assert_eq!(line(&live.state()), Some(&JoinServer::Unknown));

    // The user types the address, a character at a time. Every prefix of
    // it is something a party could be reached at.
    let typed = server.address.to_string();
    let started = Instant::now();
    for end in 1..=typed.len() {
        type_address(&live, &typed[..end]);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let typing = started.elapsed();
    // Nothing is asked while the field is typed into, nor right after.
    tokio::time::sleep(LOOKUP_STILL / 2).await;
    assert_eq!(asked(&server), 0, "a query was sent while the user typed");
    assert_eq!(line(&live.state()), Some(&JoinServer::Unknown));

    // Once the field has been still for a moment: looking, then found.
    let state = live
        .until("the party found", |state| {
            matches!(line(state), Some(JoinServer::Found { .. }))
        })
        .await;
    assert!(started.elapsed() >= typing + LOOKUP_STILL - Duration::from_millis(50));
    // By default a party tells its name and no more.
    assert_eq!(
        line(&state),
        Some(&JoinServer::Found {
            name: "Parties".to_owned(),
            online: None,
            needs_code: false,
            // A typed address: the client has no key to check the answer
            // against, and the dialog says that it is not verified.
            verified: false,
        })
    );
    assert_eq!(
        lines.seen(),
        [
            JoinServer::Unknown,
            JoinServer::Looking,
            JoinServer::Found {
                name: "Parties".to_owned(),
                online: None,
                needs_code: false,
                verified: false,
            }
        ]
    );
    // One query for the whole address: none for a keystroke.
    assert_eq!(asked(&server), 1);
    // The text of the field is the user's: the turns left it alone.
    assert_eq!(live.model.join_address_signal().get_untracked(), typed);

    // Nobody vouches for that answer, and nothing was made of it: no party
    // was saved, nothing was pinned, no notice is shown.
    let parties = live.store(|store| store.parties()).await.expect("readable");
    assert!(parties.is_empty());
    assert!(state.toasts.is_empty());
    // "Continue" asks about the party's key as if no answer had come.
    live.dispatch(Command::ContinueJoin);
    let state = live
        .until("the check of the party's key", |state| {
            state.trust.is_some()
        })
        .await;
    assert_eq!(state.join, None);
    live.dispatch(Command::CancelTrust);

    // Typing on takes the line away until the new text has been asked
    // about, and what is no address asks nothing.
    live.dispatch(Command::AddPartyByAddress);
    type_address(&live, &typed);
    live.until("the party found again", |state| {
        matches!(line(state), Some(JoinServer::Found { .. }))
    })
    .await;
    // A character typed and taken back, while the window does something
    // else in between: the line was taken away for the other text, and it
    // comes back for the address, which is asked about anew.
    let before = asked(&server);
    type_address(&live, &format!("{typed}0"));
    live.dispatch(Command::DismissToast(0));
    assert_eq!(line(&live.state()), Some(&JoinServer::Unknown));
    type_address(&live, &typed);
    live.until("the party found once more", |state| {
        matches!(line(state), Some(JoinServer::Found { .. }))
    })
    .await;
    assert_eq!(asked(&server), before + 1);
    let before = asked(&server);
    type_address(&live, &format!("{typed} and more"));
    live.until("no line for what is no address", |state| {
        line(state) == Some(&JoinServer::Unknown)
    })
    .await;
    tokio::time::sleep(LOOKUP_STILL + PERIOD).await;
    assert_eq!(asked(&server), before);
    assert_eq!(line(&live.state()), Some(&JoinServer::Unknown));

    live.core.stop().await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_join_dialog_says_when_nobody_answers_at_an_address() {
    // Something is at the address and says nothing.
    let mute = QueryPeer::bind(1).await;
    let (lines, options) = Lines::options();
    let live = Live::with(Setup {
        config: quick(),
        options,
        ..Setup::default()
    })
    .await;
    lines.follow(&live);
    live.dispatch(Command::AddPartyByAddress);
    type_address(&live, &mute.address.to_string());

    let state = live
        .until("that nobody answers", |state| {
            line(state) == Some(&JoinServer::Unreachable)
        })
        .await;
    assert_eq!(
        lines.seen(),
        [
            JoinServer::Unknown,
            JoinServer::Looking,
            JoinServer::Unreachable
        ]
    );
    // It is a line of the dialog: no error under the code, no notice, no
    // dialog of its own.
    let dialog = state.join.as_ref().expect("the dialog stays");
    assert_eq!(dialog.error, None);
    assert!(state.toasts.is_empty());
    assert_eq!((state.prompt.clone(), state.trust.clone()), (None, None));
    // One query was sent, with the protocol's padding.
    let query = mute.asked().await;
    assert_eq!(query.datagram.len(), 512);
    assert!(mute.asked_within(PERIOD).await.is_none());

    // A name that is no host anywhere is never looked up: the field asks
    // nothing, and the line stays as it is when nothing is known.
    type_address(&live, "not an address");
    live.until("no line", |state| line(state) == Some(&JoinServer::Unknown))
        .await;

    live.core.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_link_with_a_code_fills_the_code_boxes_as_soon_as_it_is_there() {
    let server = RealServer::start(214);
    let live = Live::with(Setup {
        config: quick(),
        ..Setup::default()
    })
    .await;
    // As the shell does for a link from outside, and as a paste does: the
    // dialog opens, and the link is in its address field. Nothing is
    // pressed.
    live.dispatch(Command::AddPartyByAddress);
    let link = server
        .link(Some("7KQ2M-9X01T"))
        .to_uri()
        .as_str()
        .to_owned();
    let pasted = Instant::now();
    type_address(&live, &link);
    let state = live
        .until("the code of the link in its boxes", |state| {
            state
                .join
                .as_ref()
                .is_some_and(|dialog| dialog.code == "7KQ2M9X01T")
        })
        .await;
    // At once: the boxes do not wait for the field to be still.
    assert!(
        pasted.elapsed() < LOOKUP_STILL / 2,
        "the boxes were filled after {:?}",
        pasted.elapsed()
    );
    // The boxes are an input of the toolkit: it holds the code too.
    assert_eq!(
        live.model.join_code_dialog_signal().get_untracked(),
        "7KQ2M9X01T"
    );
    let dialog = state.join.expect("the dialog");
    assert_eq!(dialog.address, link, "the link stays in its field");
    assert_eq!(dialog.error, None);

    // The link brings the party's key: its answer is verified with it, and
    // the party is found, without the note of an unverified answer.
    live.until(
        "the party of the link",
        |state| matches!(line(state), Some(JoinServer::Found { name, verified: true, .. }) if name == "Parties"),
    )
    .await;

    // What the user types into the boxes afterwards stays.
    live.model.join_code_dialog_signal().set("7KQ2M".to_owned());
    // Any turn takes what the boxes hold.
    live.dispatch(Command::DismissToast(0));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        live.state().join.map(|dialog| dialog.code),
        Some("7KQ2M".to_owned())
    );

    // A link whose key is not the key of whoever answers there: the party
    // the link names does not answer.
    tokio::time::sleep(PERIOD).await;
    let forged = format!(
        "parties://{}/j/4XR2P-K7QMD#k={}",
        server.address,
        key(98).public_key()
    );
    type_address(&live, &forged);
    let state = live
        .until("that the party of the link does not answer", |state| {
            line(state) == Some(&JoinServer::Unreachable)
        })
        .await;
    assert_eq!(
        state.join.map(|dialog| dialog.code),
        Some("4XR2PK7QMD".to_owned()),
        "another link brought another code"
    );

    live.core.stop().await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_of_a_dialog_outlives_it() {
    let peer = QueryPeer::bind(1).await;
    let live = Live::with(Setup {
        config: EngineConfig {
            queries: QueryPolicy {
                // Long enough that a query that was not ended would hold
                // the stop of the core up until the test fails.
                timeout: Duration::from_secs(60),
                ..quick().queries
            },
            ..quick()
        },
        ..Setup::default()
    })
    .await;
    live.dispatch(Command::AddPartyByAddress);
    type_address(&live, &peer.address.to_string());
    live.until("the party being asked", |state| {
        line(state) == Some(&JoinServer::Looking)
    })
    .await;
    let query = peer.asked().await;

    // The dialog closes while the party is asked. Its answer comes after
    // that: nobody is there to take it, and nothing shows it.
    live.dispatch(Command::CancelJoin);
    assert_eq!(live.state().join, None);
    peer.answer(&query, &info("Friday Night", 3)).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let state = live.state();
    assert_eq!(state.join, None);
    assert!(state.toasts.is_empty());

    // A new dialog starts with nothing: not with the line of the old one.
    live.dispatch(Command::AddPartyByAddress);
    assert_eq!(line(&live.state()), Some(&JoinServer::Unknown));
    type_address(&live, &peer.address.to_string());
    live.until("the party being asked again", |state| {
        line(state) == Some(&JoinServer::Looking)
    })
    .await;
    // Asked again, and answered this time.
    let again = peer.asked().await;
    peer.answer(&again, &info("Friday Night", 3)).await;
    live.until("the party found", |state| {
        line(state)
            == Some(&JoinServer::Found {
                name: "Friday Night".to_owned(),
                online: Some(3),
                needs_code: false,
                verified: false,
            })
    })
    .await;

    // A query that is under way does not keep the core from stopping.
    let mute = QueryPeer::bind(2).await;
    type_address(&live, &mute.address.to_string());
    mute.asked().await;
    let stopping = Instant::now();
    soon(live.core.stop()).await;
    assert!(stopping.elapsed() < Duration::from_secs(5));
}

/// A link that was opened outside the window (the shell says so) is not
/// asked about: its host is its author's choice, and nothing is sent there
/// until the user acts. The code of the link is in the boxes all the same,
/// and what the user then writes into the field is asked about as usual.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_link_from_outside_contacts_nobody_until_the_user_acts() {
    let server = RealServer::start(216);
    let live = Live::with(Setup {
        config: quick(),
        ..Setup::default()
    })
    .await;
    let link = server
        .link(Some("7KQ2M-9X01T"))
        .to_uri()
        .as_str()
        .to_owned();
    // As the shell does: the dialog, the link in its field, and the word
    // about where the link came from.
    live.dispatch(Command::AddPartyByAddress);
    type_address(&live, &link);
    live.core.link_from_outside(&link);
    live.until("the code of the link in its boxes", |state| {
        state
            .join
            .as_ref()
            .is_some_and(|dialog| dialog.code == "7KQ2M9X01T")
    })
    .await;

    // Well past the moment a typed address would have been asked about:
    // the server heard nothing, and the line says that nothing was sent.
    tokio::time::sleep(LOOKUP_STILL * 3).await;
    assert_eq!(asked(&server), 0, "a link from outside was asked about");
    assert_eq!(line(&live.state()), Some(&JoinServer::NotAsked));

    // The user changes the field: that address is theirs to ask about.
    let typed = format!("{}", server.address);
    type_address(&live, &typed);
    live.until("the party the user typed", |state| {
        matches!(line(state), Some(JoinServer::Found { .. }))
    })
    .await;
    assert!(asked(&server) >= 1);
}
