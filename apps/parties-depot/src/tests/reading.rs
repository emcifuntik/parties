//! The feed.

use parties_update::features::{self, MAX_FEATURES};
use parties_update::{Channel, Manifest, SignedAt};
use serde_json::{Value, json};

use crate::record::{ChannelRecord, Life, MAX_RELEASES, channel_key};
use crate::testing::{
    Call, KV_LAG, Trial, access_claims, access_token, finish, manifest, package, packages, secret,
};
use crate::{Headers, SHA256_HEADER};

const EMPTY_LIST: &str = "PARTIES-FEATURES 1\n";

#[test]
fn an_empty_depot_answers_plainly() {
    let trial = Trial::new();
    let list = trial.get("/client/features");
    assert_eq!((list.status, list.text()), (200, EMPTY_LIST));
    for path in [
        "/client/stable/manifest",
        "/client/mixer/manifest",
        "/client/mixer/releases.json",
        "/client/mixer/latest/windows-x86_64",
        "/client/mixer/Parties-2.0.1-macos-arm64.dmg",
        "/client/nothing",
        "/favicon.ico",
    ] {
        let got = trial.get(path);
        assert_eq!((got.status, got.text()), (404, "not found\n"), "{path}");
        assert_eq!(
            got.header("Cache-Control"),
            "public, max-age=60, must-revalidate"
        );
    }
    assert_eq!(trial.get("/").status, 200);
}

#[test]
fn every_answer_says_how_long_it_is_kept() {
    let trial = Trial::new();
    trial.release("mixer", "2.0.1", 1, 100);
    trial.upload("mixer", &package("2.0.2", "macos-arm64"), b"not published");
    for (path, status, kept) in [
        (
            "/client/features",
            200,
            "public, max-age=900, must-revalidate",
        ),
        (
            "/client/mixer/manifest",
            200,
            "public, max-age=900, must-revalidate",
        ),
        (
            "/client/mixer/releases.json",
            200,
            "public, max-age=900, must-revalidate",
        ),
        (
            "/client/mixer/latest/windows-x86_64",
            302,
            "public, max-age=900, must-revalidate",
        ),
        (
            "/client/mixer/Parties-2.0.1-windows-x86_64-setup.exe",
            200,
            "public, max-age=86400, must-revalidate",
        ),
        (
            "/client/mixer/Parties-2.0.2-macos-arm64.dmg",
            200,
            "no-store",
        ),
        (
            "/client/mixer/Parties-2.0.3-macos-arm64.dmg",
            404,
            "public, max-age=60, must-revalidate",
        ),
    ] {
        let got = trial.get(path);
        assert_eq!(got.status, status, "{path}");
        assert_eq!(got.header("Cache-Control"), kept, "{path}");
        assert_eq!(got.header("X-Content-Type-Options"), "nosniff", "{path}");
        assert_eq!(got.header("Set-Cookie"), "", "{path}");
        assert_ne!(got.header("Content-Type"), "", "{path}");
    }
}

#[test]
fn a_file_comes_with_its_length_and_its_digest() {
    let trial = Trial::new();
    let release = trial.release("stable", "2.0.1", 1, 100);
    let path = format!("/client/stable/{}", release.packages[0].name);
    let got = trial.get(&path);
    assert_eq!(got.text(), "stable 2.0.1");
    let digest = parties_update::hex::encode(&release.packages[0].sha256);
    assert_eq!(got.header(SHA256_HEADER), digest);
    assert_eq!(got.header("ETag"), format!("\"{digest}\""));
    assert_eq!(got.header("Content-Length"), "12");
    trial.world.calls.borrow_mut().clear();
    let head = finish(trial.send("HEAD", &path, Headers::default(), &[]));
    assert_eq!((head.status, head.body.len()), (200, 0));
    assert_eq!(head.header("Content-Length"), "12");
    assert!(!trial.world.calls.borrow().contains(&Call::Open));
}

#[test]
fn a_failure_is_never_taken_for_the_end_of_a_feature() {
    let trial = Trial::new();
    trial.release("mixer", "2.0.1", 1, 100);
    let file = "/client/mixer/Parties-2.0.1-windows-x86_64-setup.exe";
    let paths = [
        "/client/mixer/manifest",
        "/client/mixer/releases.json",
        "/client/mixer/latest/windows-x86_64",
        file,
        "/client/features",
    ];
    // KV alone does not answer: R2 does.
    trial
        .world
        .fails
        .replace(vec![(Call::Copy, 0), (Call::PutCopy, 0)]);
    for path in paths {
        assert!(matches!(trial.get(path).status, 200 | 302), "{path}");
    }
    // Neither answers.
    for call in [Call::Read, Call::List, Call::Open] {
        trial.world.fails.replace(vec![(Call::Copy, 0), (call, 0)]);
        for path in paths {
            let got = trial.get(path);
            assert!(matches!(got.status, 200 | 302 | 503), "{path}: {got:?}");
            if got.status == 503 {
                assert_eq!(got.header("Cache-Control"), "no-store");
            }
        }
    }
    // The bytes are lost, or a record is broken.
    trial.world.fails.take();
    let bytes = trial.world.keys("files/mixer/0/bytes/");
    finish(crate::world::Shelf::remove(&trial.world, &bytes)).expect("removed");
    assert_eq!(trial.get(file).status, 404);
    trial.world.copies.borrow_mut().clear();
    trial.world.now.set(KV_LAG);
    trial.world.place("channels/mixer", b"{", "{");
    for path in &paths[..4] {
        assert_eq!(trial.get(path).status, 503, "{path}");
    }
    let list = trial.get("/client/features");
    assert_eq!((list.status, list.text()), (200, EMPTY_LIST));
}

#[test]
fn without_a_configuration_reading_goes_on() {
    let mut trial = Trial::new();
    let release = trial.release("mixer", "2.0.1", 1, 100);
    trial.config = crate::config::Config::read(|_| None);
    assert_eq!(trial.get("/client/mixer/manifest").status, 200);
    assert_eq!(trial.get("/client/features").status, 200);
    let before = trial.world.everything();
    assert_eq!(
        trial
            .upload("mixer", &release.packages[0].name, b"x")
            .status,
        503
    );
    assert_eq!(trial.publish(&release).status, 503);
    assert_eq!(trial.delete("mixer").status, 503);
    assert_eq!(trial.world.everything(), before);
    let lines = trial.world.lines.borrow().join("\n");
    for name in ["GITHUB_BRANCHES", "RELEASE_KEY", "ACCESS_TEAM"] {
        assert!(lines.contains(name), "{name} in {lines}");
    }
}

#[test]
fn odd_requests_ask_nobody() {
    let trial = Trial::new();
    trial.release("mixer", "2.0.1", 1, 100);
    trial.world.calls.borrow_mut().clear();
    let long = format!("/client/mixer/{}", "a".repeat(100_000));
    for path in [
        "/client/../client/mixer/manifest",
        "/client/mixer%2fmanifest",
        "/client/MIXER/manifest",
        "/client/mixer/setup.exe",
        "/client/mixer/latest/a/b",
        "/.git/config",
        &long,
    ] {
        assert_eq!(trial.get(path).status, 404, "{path:.60}");
    }
    assert_eq!(*trial.world.calls.borrow(), []);
    // A name that could be there costs a few reads and nothing dearer.
    for path in [
        "/client/other/manifest",
        "/client/mixer/Parties-9.9.9-macos-arm64.dmg",
        "/client/other/Parties-9.9.9-macos-arm64.dmg",
        "/client/mixer/latest/other",
    ] {
        trial.world.calls.borrow_mut().clear();
        assert_eq!(trial.get(path).status, 404, "{path}");
        let calls = trial.world.calls.borrow();
        assert!(calls.len() <= 2, "{path}: {calls:?}");
        assert!(calls.iter().all(|call| *call == Call::Read));
    }
}

#[test]
fn latest_goes_back_when_a_release_is_taken_back() {
    let trial = Trial::new();
    let location = || {
        let got = trial.get("/client/stable/latest/windows-x86_64");
        (got.status, got.header("Location").to_owned())
    };
    let leads_to = |of| {
        (
            302,
            format!("/client/stable/{}", package(of, "windows-x86_64")),
        )
    };
    let mut first = trial.release("stable", "2.0.1", 1, 100);
    assert_eq!(location(), leads_to("2.0.1"));
    let mut release = trial.release("stable", "2.0.2", 2, 10);
    assert_eq!(location(), leads_to("2.0.2"));
    assert_eq!(trial.get("/client/stable/latest/macos-arm64").status, 404);
    // Taken back: its manifest is served, and says that nobody gets it.
    release.rollout = 0;
    release.signed = SignedAt::parse("2026-12-22T11:00:00Z").expect("a moment");
    assert_eq!(trial.publish(&release).status, 201);
    assert_eq!(location(), leads_to("2.0.1"));
    let served = trial.get("/client/stable/manifest");
    let served = Manifest::open(&served.body, &secret().public()).expect("a manifest");
    assert_eq!(
        (served.version.to_string(), served.rollout),
        ("2.0.2".to_owned(), 0)
    );
    // Nothing is left when that one is taken back as well.
    first.rollout = 0;
    first.signed = SignedAt::parse("2026-12-22T12:00:00Z").expect("a moment");
    assert_eq!(trial.publish(&first).status, 201);
    assert_eq!(location().0, 404);
}

#[test]
fn the_releases_are_listed_in_a_written_form() {
    let trial = Trial::new();
    let files: &[(&str, &[u8])] = &[("macos-arm64", b"mac"), ("windows-x86_64", b"windows")];
    for (platform, bytes) in files {
        trial.upload("beta", &package("2.1.0-beta.1", platform), bytes);
    }
    let release = manifest(
        "beta",
        "2.1.0-beta.1",
        1,
        25,
        packages("2.1.0-beta.1", files),
    );
    assert_eq!(trial.publish(&release).status, 201);
    let got = trial.get("/client/beta/releases.json");
    let digest = |at: usize| parties_update::hex::encode(&release.packages[at].sha256);
    let package = |at: usize, name: &str, platform: &str, size: u64| {
        json!({
            "platform": platform, "name": name, "size": size, "sha256": digest(at),
            "path": format!("/client/beta/{name}"),
        })
    };
    let expected = json!({"form": 1, "channel": "beta", "releases": [{
        "version": "2.1.0-beta.1", "signed": "2026-12-22T10:01:00Z", "rollout": 25,
        "commit": crate::testing::COMMIT,
        "packages": [
            package(0, "Parties-2.1.0-beta.1-macos-arm64.dmg", "macos-arm64", 3),
            package(1, "Parties-2.1.0-beta.1-windows-x86_64-setup.exe", "windows-x86_64", 7),
        ],
    }]});
    let list: Value = serde_json::from_slice(&got.body).expect("JSON");
    assert_eq!(list, expected);
    assert_eq!(got.header("Content-Type"), "application/json");
}

#[test]
fn the_releases_are_bounded_and_each_is_listed_once() {
    let trial = Trial::new();
    let count = u8::try_from(MAX_RELEASES + 5).expect("few");
    for number in 0..count {
        trial.release("beta", &format!("2.0.{number}"), number, 100);
    }
    // The share of the last one is raised: it is still one release.
    let mut last = trial.release("beta", &format!("2.0.{count}"), count, 10);
    last.rollout = 50;
    last.signed = SignedAt::parse("2026-12-22T11:00:00Z").expect("a moment");
    assert_eq!(trial.publish(&last).status, 201);
    let list: Value =
        serde_json::from_slice(&trial.get("/client/beta/releases.json").body).expect("JSON");
    let releases = list["releases"].as_array().expect("a list");
    assert_eq!(releases.len(), MAX_RELEASES);
    for (at, release) in releases.iter().enumerate() {
        assert_eq!(
            release["version"],
            format!("2.0.{}", usize::from(count) - at)
        );
    }
    assert_eq!(releases[0]["rollout"], 50);
    // What is not listed any more is there still.
    assert_eq!(
        trial
            .get(&format!(
                "/client/beta/{}",
                package("2.0.0", "windows-x86_64")
            ))
            .status,
        200
    );
}

#[test]
fn a_feature_is_listed_while_it_has_something_to_offer() {
    let trial = Trial::new();
    let names = || {
        let got = trial.get("/client/features");
        let list = features::read(&got.body).expect("a list");
        let shown = |one: features::Feature| format!("{} {}", one.name, one.version);
        list.into_iter().map(shown).collect::<Vec<_>>()
    };
    // An upload alone is no feature yet; `stable` and `beta` never are.
    trial.upload("tabs", &package("2.0.1", "macos-arm64"), b"tabs");
    trial.release("stable", "2.0.1", 1, 100);
    trial.release("beta", "2.0.2", 1, 100);
    assert_eq!(names(), Vec::<String>::new());
    assert_eq!(trial.get("/client/tabs/manifest").status, 404);
    trial.release("tabs", "2.0.1", 1, 10);
    let mut mixer = trial.release("mixer", "2.1.0", 1, 100);
    assert_eq!(names(), ["mixer 2.1.0", "tabs 2.0.1"]);
    mixer.rollout = 0;
    mixer.signed = SignedAt::parse("2026-12-22T11:00:00Z").expect("a moment");
    assert_eq!(trial.publish(&mixer).status, 201);
    assert_eq!(names(), ["tabs 2.0.1"]);
    // Whoever is on it stays on it.
    assert_eq!(trial.get("/client/mixer/manifest").status, 200);
}

#[test]
fn there_are_only_so_many_features() {
    let trial = Trial::new();
    let mut record = ChannelRecord::new();
    let release = manifest(
        "mixer",
        "2.0.1",
        1,
        100,
        packages("2.0.1", &[("macos-arm64", b"m")]),
    );
    let run = crate::rules::Run {
        commit: "c".to_owned(),
        number: "1".to_owned(),
    };
    record = record.published(&release, "text", &run);
    let place = |name: &str| {
        let channel = Channel::parse(name).expect("a channel");
        let summary = serde_json::to_string(&record.summary()).expect("JSON");
        let text = serde_json::to_vec(&record).expect("JSON");
        trial.world.place(&channel_key(&channel), &text, &summary);
    };
    for number in 1..MAX_FEATURES {
        place(&format!("f{number}"));
    }
    let name = package("2.0.1", "macos-arm64");
    assert_eq!(trial.upload("last", &name, b"m").status, 201);
    let refused = trial.upload("more", &name, b"m");
    assert_eq!(refused.status, 409, "{refused:?}");
    assert_eq!(trial.world.keys("files/more/"), Vec::<String>::new());
    // A channel for everybody is no feature.
    assert_eq!(trial.upload("stable", &name, b"m").status, 201);
    // Two made at the same moment do not break the list.
    for number in 0..5 {
        place(&format!("g{number}"));
    }
    let list = features::read(&trial.get("/client/features").body).expect("a list");
    assert_eq!(list.len(), MAX_FEATURES);
    assert_eq!(record.life, Life::Live);
}

#[test]
fn what_would_pass_the_cache_is_refused_before_anything_is_read() {
    let trial = Trial::new();
    trial.release("mixer", "2.0.1", 1, 100);
    let with = |authorization: Option<&str>, upgrade: Option<&str>| Headers {
        authorization: authorization.map(str::to_owned),
        upgrade: upgrade.map(str::to_owned),
        ..Headers::default()
    };
    let paths = [
        "/",
        "/client/features",
        "/client/mixer/manifest",
        "/client/mixer/releases.json",
        "/client/mixer/latest/windows-x86_64",
        "/client/mixer/Parties-2.0.1-windows-x86_64-setup.exe",
        "/client/tabs/manifest",
    ];
    trial.world.calls.borrow_mut().clear();
    for path in paths {
        for method in ["GET", "HEAD"] {
            for headers in [
                with(Some("Bearer x"), None),
                with(Some(""), None),
                with(None, Some("websocket")),
                with(None, Some("h2c, WebSocket")),
            ] {
                let got = finish(trial.send(method, path, headers, &[]));
                assert_eq!(got.status, 400, "{method} {path}");
                // The next one, without them, does not get this answer.
                assert_eq!(got.header("Cache-Control"), "no-store");
                assert!(got.body.len() < 100);
            }
        }
    }
    assert_eq!(*trial.world.calls.borrow(), []);
    // Another protocol is no way past it.
    let got = finish(trial.send(
        "GET",
        "/client/mixer/manifest",
        with(None, Some("h2c")),
        &[],
    ));
    assert_eq!(got.status, 200);
    // The page is never in a cache.
    for headers in [with(Some("Bearer x"), None), with(None, Some("websocket"))] {
        let headers = Headers {
            access: Some(access_token(&access_claims())),
            ..headers
        };
        assert_eq!(
            finish(trial.send("GET", "/admin", headers, &[])).status,
            200
        );
    }
}
