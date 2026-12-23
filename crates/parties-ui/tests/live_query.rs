//! The server query behind the window, end to end: Home's cards say how
//! the saved parties are while Home is looked at, and the join dialog asks
//! about the party of the join code it holds.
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
use parties_identity::{Host, JoinLink, PublicKey};
use parties_proto::v2;
use parties_store::{
    IdentitySecret, MemoryKeystore, NewKey, NewParty, PartyAddress, Store, Timestamp,
};
use parties_transport::handshake::client::ClientInfo;
use parties_ui::live::LiveOptions;
use parties_ui::live::limits::LOOKUP_STILL;
use parties_ui::model::{JoinHolds, JoinServer, PartyLink, ShellState, View};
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
    let secret = IdentitySecret::from_phrase(phrase);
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
    let reference = ServerRef::link(&server.code_with(server.claim.clone()))
        .expect("a join code")
        .with_display_name("Owner");
    let session = match soon(engine.connect(reference))
        .await
        .expect("the first join code admits")
    {
        Connect::Connected(session) => session,
        Connect::TrustNeeded(_) => panic!("a join code vouches for the key"),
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

/// Types `text` into the field of the join dialog, as the toolkit does:
/// the field is written, and no command says so.
fn type_code(live: &Live, text: &str) {
    live.model.join_code_dialog_signal().set(text.to_owned());
}

/// A join code without a secret of the party at `at` with the key `key`.
fn code_of(at: core::net::SocketAddr, key: PublicKey) -> String {
    let address = address_of(at);
    JoinLink::new(address.host().clone(), at.port(), None, key)
        .expect("a join code")
        .to_code()
        .to_string()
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

    // The server stops right after an answer: the card's answer runs out a
    // lifetime after it. Times are measured from that answer, not from a
    // moment the engine may have been late for on a busy machine.
    let answered = server.server.probe().queries_answered;
    soon(async {
        while server.server.probe().queries_answered == answered {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    let last_answer = Instant::now();
    server.shutdown().await;
    // One query without an answer does not turn the card off: it is
    // online as long as the answer lives.
    tokio::time::sleep(PERIOD + TIMEOUT).await;
    assert!(
        link_of(&live.state()).is_online() || last_answer.elapsed() >= LIFETIME,
        "off {:?} after the last answer",
        last_answer.elapsed()
    );
    let state = live
        .until("the party not answering", |state| {
            matches!(link_of(state), PartyLink::Offline { .. })
        })
        .await;
    // Not before the answer could have run out: the first query without
    // an answer (a period and a timeout after the last answer) did not do
    // it. How soon after the lifetime it goes is the schedule's, and is
    // checked on its own clock (`parties-core`, `query::schedule`); here a
    // busy machine may only make it later.
    let after = last_answer.elapsed();
    assert!(
        after >= LIFETIME - PERIOD && after > PERIOD + TIMEOUT,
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

    // A join code of the saved party, with the key the client pinned, in
    // the join dialog: the answer of another key is not shown there
    // either. The line says only that a server answers.
    live.dispatch(Command::ShowView(View::Settings));
    tokio::time::sleep(PERIOD).await;
    live.dispatch(Command::JoinWithCode);
    type_code(&live, &code_of(server.address, pinned));
    live.until("that a server answers", |state| {
        line(state) == Some(&JoinServer::Answers)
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

/// What a server says by default: its name, and no count.
fn parties_found() -> JoinServer {
    JoinServer::Found {
        name: "Parties".to_owned(),
        online: None,
        needs_code: false,
    }
}

/// A join code names the party's key by a hash, and the answer of a party
/// names the key that signed it: when that key has the hash of the code,
/// the dialog shows the party's name, also for a party that is not saved.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_join_dialog_goes_from_looking_to_an_answer_for_a_typed_code() {
    let server = RealServer::start(213);
    let (lines, options) = Lines::options();
    let live = Live::with(Setup {
        config: quick(),
        options,
        ..Setup::default()
    })
    .await;
    lines.follow(&live);
    live.dispatch(Command::JoinWithCode);
    assert_eq!(line(&live.state()), Some(&JoinServer::Unknown));

    // The user types the code, a few characters at a time. No part of it
    // is a code: the check at its end does not fit.
    let typed = server.link(None).to_code().to_string();
    let started = Instant::now();
    let mut end = 0;
    while end < typed.len() {
        end = (end + 4).min(typed.len());
        type_code(&live, &typed[..end]);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let typing = started.elapsed();
    // Nothing is asked while the field is typed into, nor right after.
    tokio::time::sleep(LOOKUP_STILL / 2).await;
    assert_eq!(asked(&server), 0, "a query was sent while the user typed");
    assert_eq!(line(&live.state()), Some(&JoinServer::Unknown));
    // What the code holds is told all the same: it is read from the text.
    assert_eq!(
        live.state().join.map(|dialog| dialog.holds),
        Some(JoinHolds::Party {
            address: server.address.to_string(),
            admits: false,
        })
    );

    // Once the field has been still for a moment: looking, then an
    // answer.
    let state = live
        .until("an answer", |state| line(state) == Some(&parties_found()))
        .await;
    assert!(started.elapsed() >= typing + LOOKUP_STILL - Duration::from_millis(50));
    // The party told its name, signed by the key the code names.
    assert_eq!(
        lines.seen(),
        [JoinServer::Unknown, JoinServer::Looking, parties_found()]
    );
    // One query for the whole code: none for a keystroke.
    assert_eq!(asked(&server), 1);
    // The text of the field is the user's: the turns left it alone.
    assert_eq!(live.model.join_code_dialog_signal().get_untracked(), typed);

    // Nothing was made of that answer: no party was saved, nothing was
    // pinned, no notice is shown.
    let parties = live.store(|store| store.parties()).await.expect("readable");
    assert!(parties.is_empty());
    assert!(state.toasts.is_empty());
    // "Join" asks nobody about a key: the code names it. This code only
    // says where the party is, and the party lets no stranger in.
    live.dispatch(Command::ContinueJoin);
    let state = live
        .until("that the code does not admit", |state| {
            state
                .join
                .as_ref()
                .is_some_and(|dialog| dialog.error.is_some())
        })
        .await;
    assert_eq!(state.trust, None);
    assert_eq!(
        state.join.and_then(|dialog| dialog.error),
        Some("This party needs a join code that admits you.".to_owned())
    );
    live.dispatch(Command::CancelJoin);

    // Typing on takes the line away until the new text has been asked
    // about, and what is no code asks nothing.
    tokio::time::sleep(PERIOD).await;
    live.dispatch(Command::JoinWithCode);
    type_code(&live, &typed);
    live.until("an answer again", |state| {
        line(state) == Some(&parties_found())
    })
    .await;
    // A character typed and taken back, while the window does something
    // else in between: the line was taken away for the other text, and it
    // comes back for the code, which is asked about anew.
    tokio::time::sleep(PERIOD).await;
    let before = asked(&server);
    type_code(&live, &format!("{typed}0"));
    live.dispatch(Command::DismissToast(0));
    assert_eq!(line(&live.state()), Some(&JoinServer::Unknown));
    type_code(&live, &typed);
    live.until("an answer once more", |state| {
        line(state) == Some(&parties_found())
    })
    .await;
    assert_eq!(asked(&server), before + 1);
    let before = asked(&server);
    type_code(&live, &format!("{typed} and more"));
    live.until("no line for what is no code", |state| {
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
async fn the_join_dialog_says_when_nobody_answers_at_the_address_of_a_code() {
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
    live.dispatch(Command::JoinWithCode);
    type_code(&live, &code_of(mute.address, mute.public_key()));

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

    // An address is no join code: the field asks nothing about it, and
    // the line stays as it is when nothing is known.
    type_code(&live, &mute.address.to_string());
    live.until("no line", |state| line(state) == Some(&JoinServer::Unknown))
        .await;
    assert!(mute.asked_within(LOOKUP_STILL + PERIOD).await.is_none());

    live.core.stop().await;
}

/// The code of a party the client has saved: its pin is a whole key, and
/// the answer that key signed is shown with the party's name.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_join_dialog_names_a_saved_party_whose_pin_signed_the_answer() {
    let server = RealServer::start(217);
    let (lines, options) = Lines::options();
    let live = Live::with(Setup {
        prepare: Box::new({
            let address = address_of(server.address);
            let pin = server.key.public_key();
            move |store| {
                let mut party = NewParty::new(address, "Night Shift");
                party.server_key = Some(pin);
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
    // Away from Home, so that only the dialog asks.
    live.dispatch(Command::ShowView(View::Settings));
    tokio::time::sleep(PERIOD).await;
    live.dispatch(Command::JoinWithCode);
    type_code(&live, &server.link(None).to_code());
    // By default a party tells its name and no more.
    let found = JoinServer::Found {
        name: "Parties".to_owned(),
        online: None,
        needs_code: false,
    };
    live.until("the party found", |state| line(state) == Some(&found))
        .await;
    assert!(
        !lines.seen().contains(&JoinServer::Answers),
        "{:?}",
        lines.seen()
    );

    live.core.stop().await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pasted_link_says_what_it_holds_at_once_and_its_key_is_checked_by_join() {
    let server = RealServer::start(214);
    let live = Live::with(Setup {
        config: quick(),
        ..Setup::default()
    })
    .await;
    // As a paste does: the dialog opens, and the link is in its field.
    // Nothing is pressed.
    live.dispatch(Command::JoinWithCode);
    let link = server
        .link(Some("7KQ2M-9X01T"))
        .to_uri()
        .as_str()
        .to_owned();
    let pasted = Instant::now();
    type_code(&live, &link);
    let holds = JoinHolds::Party {
        address: server.address.to_string(),
        admits: true,
    };
    let state = live
        .until("what the link holds", |state| {
            state
                .join
                .as_ref()
                .is_some_and(|dialog| dialog.holds == holds)
        })
        .await;
    // At once: the line does not wait for the field to be still, and
    // nothing was sent for it.
    assert!(
        pasted.elapsed() < LOOKUP_STILL / 2,
        "the dialog said what the link holds after {:?}",
        pasted.elapsed()
    );
    assert_eq!(asked(&server), 0);
    let dialog = state.join.expect("the dialog");
    assert_eq!(dialog.code, link, "the link stays in its field");
    assert_eq!(dialog.error, None);

    // The link names the party's key by a hash, and the answer names the
    // key that signed it: it has the hash, and the party's name is shown.
    live.until("an answer", |state| line(state) == Some(&parties_found()))
        .await;

    // A link whose key is not the key of whoever answers there reads as
    // well as the true one. The answer is of another key: the line says
    // only that a server answers, and nothing it said.
    tokio::time::sleep(PERIOD).await;
    let forged = format!(
        "parties://{}/j/4XR2P-K7QMD#h={}",
        server.address,
        parties_identity::KeyHash::of(&key(98).public_key())
    );
    type_code(&live, &forged);
    let state = live
        .until("an answer at the address of the forged link", |state| {
            line(state) == Some(&JoinServer::Answers)
                && state
                    .join
                    .as_ref()
                    .is_some_and(|dialog| dialog.code == forged)
        })
        .await;
    assert_eq!(
        state.join.map(|dialog| dialog.holds),
        Some(holds),
        "the forged link reads as well as the true one: only the key tells them apart"
    );
    // "Join" is where the key is checked: the handshake refuses the
    // server before anything is sent to it, and the dialog says that it
    // is the key. Nobody is asked to trust another one.
    live.dispatch(Command::ContinueJoin);
    let state = live
        .until("that the server has another key", |state| {
            state
                .join
                .as_ref()
                .is_some_and(|dialog| dialog.error.is_some())
        })
        .await;
    assert_eq!(
        state.join.and_then(|dialog| dialog.error).as_deref(),
        Some(
            "The server at this address has another key than this join code names. Nothing was sent to it."
        )
    );
    assert_eq!(state.trust, None);
    let parties = live.store(|store| store.parties()).await.expect("readable");
    assert!(parties.is_empty(), "nothing was saved or pinned");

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
    let code = code_of(peer.address, peer.public_key());
    live.dispatch(Command::JoinWithCode);
    type_code(&live, &code);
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
    live.dispatch(Command::JoinWithCode);
    assert_eq!(line(&live.state()), Some(&JoinServer::Unknown));
    type_code(&live, &code);
    live.until("the party being asked again", |state| {
        line(state) == Some(&JoinServer::Looking)
    })
    .await;
    // Asked again, and answered this time, signed by the key the code
    // names.
    let again = peer.asked().await;
    peer.answer(&again, &info("Friday Night", 3)).await;
    let found = JoinServer::Found {
        name: "Friday Night".to_owned(),
        online: Some(3),
        needs_code: false,
    };
    live.until("an answer", |state| line(state) == Some(&found))
        .await;

    // A query that is under way does not keep the core from stopping.
    let mute = QueryPeer::bind(2).await;
    type_code(&live, &code_of(mute.address, mute.public_key()));
    mute.asked().await;
    let stopping = Instant::now();
    soon(live.core.stop()).await;
    assert!(stopping.elapsed() < Duration::from_secs(5));
}

/// A link that was opened outside the window (the shell says so) is not
/// asked about: its host is its author's choice, and nothing is sent there
/// until the user acts. What the link holds is told all the same, since
/// that is read from its text, and what the user then writes into the
/// field is asked about as usual.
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
    live.dispatch(Command::JoinWithCode);
    type_code(&live, &link);
    live.core.link_from_outside(&link);
    live.until("what the link holds", |state| {
        state.join.as_ref().is_some_and(|dialog| {
            dialog.holds
                == JoinHolds::Party {
                    address: server.address.to_string(),
                    admits: true,
                }
        })
    })
    .await;

    // Well past the moment a typed code would have been asked about: the
    // server heard nothing, and the line says that nothing was sent.
    tokio::time::sleep(LOOKUP_STILL * 3).await;
    assert_eq!(asked(&server), 0, "a link from outside was asked about");
    assert_eq!(line(&live.state()), Some(&JoinServer::NotAsked));

    // The user changes the field: that code is theirs to ask about.
    type_code(&live, &server.link(None).to_code());
    live.until("the party the user typed", |state| {
        line(state) == Some(&parties_found())
    })
    .await;
    assert!(asked(&server) >= 1);
}
