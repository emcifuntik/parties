//! Search: what it costs, that it delays nobody, and that the permissions
//! of the moment of the answer decide what it returns.

mod common;
mod wire;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::{Client, Harness, Login, OWNER_SEED, config};
use parties_perm::{ChannelId, Permissions};
use parties_proto::limits::RateClass;
use parties_proto::v2::{self, StatusCode, client_frame::Body, response::Payload};
use parties_server::Storage;
use parties_server::net::limits::SEARCH_TIME;
use parties_server::storage::Searcher;
use wire::{Raw, soon};

/// A directory of its own, removed when the test ends.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("parties-search-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("a temporary directory");
        Self(path)
    }

    fn database(&self) -> PathBuf {
        self.0.join("parties.db")
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A world over a file, with its owner signed in and `count` messages in
/// "general" whose text is the SQL expression `text` over the number `n`.
fn world_with(path: &Path, count: u32, text: &str) -> (Harness, Client) {
    let open = || {
        let mut storage = Storage::open(path).expect("the database opens");
        if !storage.pending_migrations().expect("readable").is_empty() {
            storage.migrate().expect("migrates");
        }
        Harness::over(storage, config())
    };
    let channel = {
        let mut harness = open();
        harness.join(OWNER_SEED, "Owner");
        harness.channel("general")
    };
    fill(path, channel, count, text);
    let mut harness = open();
    let owner = harness
        .login(OWNER_SEED, &Login::named("Owner"))
        .expect("the owner signs in");
    (harness, owner)
}

fn fill(path: &Path, channel: ChannelId, count: u32, text: &str) {
    let connection = rusqlite::Connection::open(path).expect("a second connection");
    connection
        .execute(
            &format!(
                "WITH RECURSIVE c(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM c WHERE n < ?1) \
                 INSERT INTO messages (id, channel_id, author_id, text) \
                 SELECT n, ?2, NULL, {text} FROM c"
            ),
            rusqlite::params![count, i64::try_from(channel.0).expect("an id")],
        )
        .expect("the messages are written");
}

fn query(words: &str) -> Body {
    Body::SearchMessages(v2::SearchMessages {
        query: words.to_owned(),
        ..v2::SearchMessages::default()
    })
}

/// A search in two steps, as the network part runs it: `between` happens
/// while the search is on its way.
fn search_around(
    harness: &mut Harness,
    searcher: &mut Searcher,
    client: Client,
    request: v2::SearchMessages,
    between: impl FnOnce(&mut Harness),
) -> v2::Response {
    let frame = v2::ClientFrame {
        request_id: 7,
        body: Some(Body::SearchMessages(request)),
        ..v2::ClientFrame::default()
    };
    let begun = harness
        .world
        .begin_search(client.session, frame, harness.now);
    harness.absorb(begun.outcome);
    let ticket = begun.ticket.expect("the search begins");
    let found = searcher.search(ticket.query(), || false);
    between(harness);
    let handled = harness.world.finish_search(ticket, found, harness.now);
    harness.absorb(handled.outcome);
    assert_eq!(handled.frames.len(), 1);
    handled.frames.into_iter().next().expect("a frame")
}

fn texts(response: &v2::Response) -> Vec<&str> {
    match &response.payload {
        Some(Payload::SearchMessages(page)) => page
            .messages
            .iter()
            .map(|message| message.text.as_str())
            .collect(),
        other => panic!("a page: {other:?}, {:?}", response.status),
    }
}

/// What a member may read when the search is answered decides, not what
/// they could read when they asked.
#[test]
fn the_permissions_of_the_moment_of_the_answer_decide() {
    let dir = Dir::new("rights");
    let mut storage = Storage::open(&dir.database()).expect("the database opens");
    storage.migrate().expect("migrates");
    let mut h = Harness::over(storage, config());
    let owner = h.join(OWNER_SEED, "Owner");
    let revision = h.world.durable().settings.revision;
    h.ok(
        owner,
        Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision: revision,
            join_policy: Some(v2::JoinPolicy::Open as i32),
            ..Default::default()
        }),
    );
    let ada = h.join(2, "Ada");
    let general = h.channel("general");
    let side = h.create_channel(owner, v2::ChannelKind::Text, "side", None);
    let everyone = h.everyone();
    h.send(owner, general, "word in general");
    let gone = h.send(owner, general, "word that goes");
    h.send(owner, side, "word aside");
    let mut searcher = h
        .world
        .searcher()
        .expect("the file opens")
        .expect("a file has a searcher");
    let words = |channel: u64| v2::SearchMessages {
        query: "word".to_owned(),
        channel_id: channel,
        ..Default::default()
    };

    let all = search_around(&mut h, &mut searcher, ada, words(0), |_| {});
    assert_eq!(
        texts(&all),
        ["word aside", "word that goes", "word in general"]
    );

    // One channel is lost and one message deleted while the search runs.
    let some = search_around(&mut h, &mut searcher, ada, words(0), |h| {
        h.overwrite_role(
            owner,
            side,
            everyone,
            Permissions::EMPTY,
            Permissions::READ_MESSAGE_HISTORY,
        );
        h.ok(
            owner,
            Body::DeleteMessage(v2::DeleteMessage {
                message_id: gone.id,
            }),
        );
    });
    assert_eq!(texts(&some), ["word in general"]);

    // The channel the search named is lost: the answer is a refusal, the
    // one a new search of that channel gets.
    let refused = search_around(&mut h, &mut searcher, ada, words(general.0), |h| {
        h.overwrite_role(
            owner,
            general,
            everyone,
            Permissions::EMPTY,
            Permissions::VIEW_CHANNEL,
        );
    });
    assert_eq!(refused.payload, None);
    let again = h.bulk(ada, Body::SearchMessages(words(general.0)));
    assert_eq!(common::code(&refused), common::code(&again));
    assert_ne!(common::code(&refused), StatusCode::Ok);

    // The member is gone altogether.
    let side_words = search_around(&mut h, &mut searcher, ada, words(0), |h| {
        h.ok(
            owner,
            Body::KickMember(v2::KickMember {
                user_id: ada.user.0,
            }),
        );
    });
    assert_eq!(side_words.payload, None);
    assert_ne!(common::code(&side_words), StatusCode::Ok);
}

/// Tokens are counted as the index counts them, repeated words are not, and
/// a query over the bound is refused as one the client can correct.
#[test]
fn a_query_is_bounded_by_its_tokens() {
    let (mut h, owner) = Harness::open();
    let general = h.channel("general");
    h.send(owner, general, "The well-known fox");
    let mut found = |words: &str| {
        let response = h.bulk(owner, query(words));
        match &response.payload {
            Some(Payload::SearchMessages(page)) => Ok(page.messages.len()),
            _ => Err(common::code(&response)),
        }
    };
    assert_eq!(found(&"fox ".repeat(60)), Ok(1));
    assert_eq!(found("well-known FOX"), Ok(1));
    assert_eq!(found("known-well"), Ok(0));
    assert_eq!(found(&["a"; 16].join("-")), Ok(0));
    assert_eq!(found(&["a"; 17].join("-")), Err(StatusCode::Invalid));
    let many: Vec<String> = (0..17).map(|n| format!("w{n}")).collect();
    assert_eq!(found(&many.join(" ")), Err(StatusCode::Invalid));
}

/// A search that gets nowhere ends at its time, and until then the world
/// goes on answering everybody else.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_long_search_ends_in_time_and_delays_nobody() {
    let dir = wire::TempDir::new("search-long");
    let path = dir.path().join("parties.db");
    let general = {
        let world = wire::open_world(dir.path(), &wire::key(200));
        let channels = &world.durable().channels;
        let general = channels.values().find(|channel| channel.name == "general");
        general.expect("a channel").id
    };
    // Every message holds both words, and none the phrase.
    fill(
        &path,
        general,
        10_000,
        "'b ' || replace(hex(zeroblob(1000)), '0', 'a ')",
    );
    let server = wire::start(dir.path(), wire::test_limits());
    let mut owner = wire::claim(&server, 1).await;
    let searching = wire::sign_in(&server, 1, None).await.expect("a session");
    let started = Instant::now();
    let search = tokio::spawn(async move {
        let mut searching = searching;
        let frames = searching
            .bulk(query(&format!("{}a-b", "a-".repeat(14))))
            .await;
        (frames, started.elapsed(), searching)
    });
    let mut answered = 0;
    let mut slowest = Duration::ZERO;
    while !search.is_finished() {
        let asked = Instant::now();
        owner
            .ok(Body::AckRead(v2::AckRead {
                channel_id: general.0,
                message_id: 1,
            }))
            .await;
        slowest = slowest.max(asked.elapsed());
        answered += 1;
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let (frames, took, _searching) = soon(search).await.expect("no panic");
    let status = frames[0].status.as_ref().expect("a refusal");
    assert_eq!(status.code, StatusCode::LimitExceeded as i32);
    assert!(took >= Duration::from_millis(900), "it ran: {took:?}");
    assert!(took < Duration::from_secs(5), "it ended: {took:?}");
    assert!(answered >= 3, "answered {answered} meanwhile");
    assert!(
        slowest < Duration::from_millis(700),
        "somebody else waited {slowest:?}"
    );
    soon(server.server.shutdown()).await.expect("stopped");
}

/// The limit on searches is the member's, whatever number of connections
/// they open.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_limit_on_searches_is_the_members() {
    let dir = wire::TempDir::new("search-rate");
    let server = wire::start(dir.path(), wire::test_limits());
    let mut sessions = vec![wire::claim(&server, 1).await];
    for _ in 0..3 {
        sessions.push(wire::sign_in(&server, 1, None).await.expect("a session"));
    }
    let limited = |frames: &[v2::Response]| {
        let status = frames[0].status.as_ref()?;
        assert_eq!(status.code, StatusCode::RateLimited as i32);
        assert!(status.retry_after_ms > 0);
        Some(())
    };
    let started = Instant::now();
    let mut passed = 0;
    for session in &mut sessions {
        for _ in 0..2 {
            let session: &mut Raw = session;
            if limited(&session.bulk(query("word")).await).is_none() {
                passed += 1;
            }
        }
    }
    // The burst, and one more for every interval it took.
    let limit = RateClass::Search.limit();
    let more = started.elapsed().as_millis() / limit.interval().as_millis();
    let burst = usize::try_from(limit.burst).expect("small");
    let allowed = burst + usize::try_from(more).expect("short");
    assert!((burst..=allowed).contains(&passed), "{passed} of {allowed}");
    soon(server.server.shutdown()).await.expect("stopped");
}

/// How long searches take. Run it in release mode:
/// `cargo test --release -p parties-server --test search -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement: it writes a million messages"]
fn search_times() {
    let time_in = |harness: &mut Harness, client: Client, channel: u64, what: &str, words: &str| {
        let mut searcher = harness.world.searcher().expect("opens").expect("a file");
        let frame = v2::ClientFrame {
            body: Some(Body::SearchMessages(v2::SearchMessages {
                query: words.to_owned(),
                channel_id: channel,
                ..Default::default()
            })),
            ..v2::ClientFrame::default()
        };
        let started = Instant::now();
        let begun = harness
            .world
            .begin_search(client.session, frame, harness.now);
        let ticket = begun.ticket.expect("the search begins");
        let on_the_world = started.elapsed();
        let started = Instant::now();
        let found = searcher.search(ticket.query(), move || started.elapsed() >= SEARCH_TIME);
        let on_its_thread = started.elapsed();
        let started = Instant::now();
        let handled = harness.world.finish_search(ticket, found, harness.now);
        let on_the_world = on_the_world + started.elapsed();
        let found = match &handled.frames[0].payload {
            Some(Payload::SearchMessages(page)) => format!("{} messages", page.messages.len()),
            _ => format!("{:?}", handled.frames[0].status),
        };
        eprintln!("{what}: {on_its_thread:?}, on the world's thread {on_the_world:?}; {found}");
    };
    let time = |harness: &mut Harness, client: Client, what: &str, words: &str| {
        time_in(harness, client, 0, what, words);
    };
    {
        let dir = Dir::new("repeated");
        // Messages of one word 2,000 times, after another: the words of the
        // phrases are in every message, the phrases in none.
        let (mut harness, owner) = world_with(
            &dir.database(),
            5_000,
            "'b ' || replace(hex(zeroblob(1000)), '0', 'a ')",
        );
        time(
            &mut harness,
            owner,
            "128 tokens in one word, 5,000 messages of a repeated word",
            &format!("{}b", "a-".repeat(127)),
        );
        time(
            &mut harness,
            owner,
            "16 tokens in one word, the same messages",
            &format!("{}a-b", "a-".repeat(14)),
        );
        time(
            &mut harness,
            owner,
            "the word 128 times, the same messages",
            &format!("{}a", "a-".repeat(127)),
        );
    }
    let dir = Dir::new("million");
    let (mut harness, owner) = world_with(
        &dir.database(),
        1_000_000,
        "'common ' || CASE n % 2 WHEN 0 THEN 'even' ELSE 'odd' END || ' w' || (n % 1000)",
    );
    for (what, words) in [
        ("one common word, 1,000,000 messages", "common"),
        ("two common words that never meet", "even odd"),
        ("a phrase of two words that never meet", "even-odd"),
        (
            "a phrase that is never there, its words always",
            "odd-common",
        ),
        ("a rare word", "w17"),
        ("a word nobody wrote", "nothing"),
    ] {
        time(&mut harness, owner, what, words);
    }
    let quiet = harness.create_channel(owner, v2::ChannelKind::Text, "quiet", None);
    time_in(
        &mut harness,
        owner,
        quiet.0,
        "one common word, in a channel that has no messages",
        "common",
    );
}
