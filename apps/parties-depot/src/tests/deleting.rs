//! Deleting a feature.

use parties_update::Channel;
use serde_json::json;

use crate::copies::MAX_DELETED;
use crate::delete::{BATCH, BATCHES};
use crate::record::{ChannelRecord, Life, channel_key};
use crate::testing::{
    ACCESS_KEY, Call, NOW, Trial, access_claims, access_token, delete_headers, finish,
    github_claims, github_token, package, token,
};

/// Everything a client or a person may ask of a channel with 2.0.1.
fn paths(channel: &str) -> [String; 4] {
    let file = package("2.0.1", "windows-x86_64");
    ["manifest", "releases.json", "latest/windows-x86_64", &file]
        .map(|name| format!("/client/{channel}/{name}"))
}

/// Puts so many files into a channel, past Depot.
fn fill(trial: &Trial, channel: &str, count: usize) {
    for number in 0..count {
        trial
            .world
            .place(&format!("files/{channel}/0/names/f{number:05}"), b"{}", "");
    }
}

#[test]
fn a_feature_goes_whole_and_the_others_stay() {
    let trial = Trial::new();
    for name in ["mixer", "mixer-2", "tabs", "stable"] {
        trial.release(name, "2.0.1", 1, 100);
    }
    fill(&trial, "mixer", BATCH as usize * 2 + 7);
    trial.world.purged.borrow_mut().clear();
    let done = trial.delete("mixer");
    assert_eq!((done.status, done.text()), (200, "it is deleted\n"));
    assert_eq!(done.header("Cache-Control"), "private, no-store");
    for path in paths("mixer") {
        let got = trial.get(&path);
        assert_eq!(got.status, 410, "{path}");
        assert_eq!(
            got.header("Cache-Control"),
            "public, max-age=60, must-revalidate"
        );
    }
    assert_eq!(trial.world.keys("files/mixer/"), Vec::<String>::new());
    assert!(!trial.world.copies.borrow().contains_key("manifest/mixer"));
    assert!(
        trial
            .world
            .purged
            .borrow()
            .contains(&"/client/mixer/".to_owned())
    );
    let list = trial.get("/client/features");
    assert!(!list.text().contains("mixer "), "{}", list.text());
    for name in ["mixer-2", "tabs", "stable"] {
        for path in paths(name) {
            assert!(matches!(trial.get(&path).status, 200 | 302), "{path}");
        }
    }
    // Nobody finds out who did it.
    let lines = trial.world.lines.borrow().join("\n");
    assert!(lines.contains("mixer") && !lines.contains('@'), "{lines}");
}

#[test]
fn one_that_was_interrupted_is_finished_by_the_next() {
    let trial = Trial::new();
    trial.release("mixer", "2.0.1", 1, 100);
    fill(&trial, "mixer", BATCH as usize * BATCHES);
    let first = trial.delete("mixer");
    assert_eq!(first.status, 202, "{first:?}");
    let is_gone = |trial: &Trial| {
        for path in paths("mixer") {
            assert_eq!(trial.get(&path).status, 410, "{path}");
        }
    };
    is_gone(&trial);
    assert!(!trial.world.keys("files/mixer/").is_empty());
    // Nothing comes into it meanwhile.
    let name = package("2.0.2", "windows-x86_64");
    assert_eq!(trial.upload("mixer", &name, b"x").status, 409);
    assert_eq!(trial.delete("mixer").status, 200);
    is_gone(&trial);
    assert_eq!(trial.world.keys("files/mixer/"), Vec::<String>::new());
    // Whatever fails, and whenever: it is gone from the mark on, and the next
    // try finishes it.
    for call in [
        Call::Read,
        Call::Write,
        Call::List,
        Call::Remove,
        Call::RemoveCopy,
        Call::Purge,
    ] {
        for after in 0..12 {
            let trial = Trial::new();
            trial.release("mixer", "2.0.1", 1, 100);
            trial.world.fails.replace(vec![(call, after)]);
            let failed = trial.delete("mixer");
            assert!(
                matches!(failed.status, 200 | 503),
                "{call:?} {after}: {failed:?}"
            );
            trial.world.fails.take();
            assert_eq!(trial.delete("mixer").status, 200);
            is_gone(&trial);
            assert_eq!(trial.world.keys("files/mixer/"), Vec::<String>::new());
        }
    }
}

#[test]
fn the_name_can_be_used_again() {
    let trial = Trial::new();
    let old = trial.release("mixer", "2.0.1", 10, 100);
    assert_eq!(trial.delete("mixer").status, 200);
    // An upload alone does not end the mark: there is no manifest yet.
    let name = package("2.0.1", "windows-x86_64");
    assert_eq!(trial.upload("mixer", &name, b"mixer 2.0.1").status, 201);
    for path in paths("mixer") {
        assert_eq!(trial.get(&path).status, 410, "{path}");
    }
    // What was signed before the feature was deleted does not come back.
    assert_eq!(trial.publish(&old).status, 409);
    trial.release("mixer", "2.0.1", 11, 100);
    for path in paths("mixer") {
        assert!(matches!(trial.get(&path).status, 200 | 302), "{path}");
    }
    assert!(
        trial
            .get("/client/features")
            .text()
            .contains("feature mixer 2.0.1 ")
    );
}

#[test]
fn stable_and_beta_are_not_deleted() {
    let trial = Trial::new();
    for name in ["stable", "beta"] {
        trial.release(name, "2.0.1", 1, 100);
        let before = trial.world.everything();
        let refused = trial.delete(name);
        assert_eq!(refused.status, 403, "{refused:?}");
        assert_eq!(trial.world.everything(), before);
    }
    assert_eq!(trial.delete("nothing").status, 404);
    assert_eq!(trial.get("/client/nothing/manifest").status, 404);
}

#[test]
fn only_a_person_on_the_page_deletes() {
    let trial = Trial::new();
    trial.release("mixer", "2.0.1", 1, 100);
    let before = trial.world.everything();
    let with = |change: &dyn Fn(&mut crate::Headers)| {
        let mut headers = delete_headers();
        change(&mut headers);
        finish(trial.send("DELETE", "/admin/channels/mixer", headers, &[])).status
    };
    let claim = |name: &str, value: serde_json::Value| {
        let mut claims = access_claims();
        claims[name] = value;
        Some(access_token(&claims))
    };
    let mut without_end = access_claims();
    without_end
        .as_object_mut()
        .expect("an object")
        .remove("exp");
    let header = json!({"alg": "RS256", "kid": ACCESS_KEY});
    for (what, access, status) in [
        ("nobody", None, 401),
        ("a run", Some(github_token(&github_claims())), 403),
        (
            "another key",
            Some(token(&header, &access_claims(), "github")),
            403,
        ),
        (
            "another team",
            claim("iss", json!("https://other.example.org")),
            403,
        ),
        ("another application", claim("aud", json!(["other"])), 403),
        ("an old one", claim("exp", json!(NOW - 3600)), 403),
        ("one without an end", Some(access_token(&without_end)), 403),
    ] {
        assert_eq!(
            with(&|headers| headers.access.clone_from(&access)),
            status,
            "{what}"
        );
    }
    // The browser of somebody who may, on a page of somebody else.
    let origin = |origin: Option<&str>| {
        let origin = origin.map(str::to_owned);
        with(&|headers| headers.origin.clone_from(&origin))
    };
    assert_eq!(origin(None), 403);
    assert_eq!(origin(Some("null")), 403);
    assert_eq!(origin(Some("https://evil.example.org")), 403);
    assert_eq!(origin(Some("https://depot.example.org.evil.org")), 403);
    for site in ["cross-site", "same-site", "none"] {
        assert_eq!(
            with(&|headers| headers.fetch_site = Some(site.to_owned())),
            403,
            "{site}"
        );
    }
    assert_eq!(trial.world.everything(), before);
    assert_eq!(with(&|headers| headers.fetch_site = None), 200);
}

#[test]
fn there_are_only_so_many_marks() {
    let trial = Trial::new();
    trial.release("mixer", "2.0.1", 1, 100);
    trial.release("tabs", "2.0.1", 1, 100);
    let mark = ChannelRecord::new().mark(Life::Deleted);
    let text = serde_json::to_vec(&mark).expect("JSON");
    let summary = serde_json::to_string(&mark.summary()).expect("JSON");
    for number in 1..MAX_DELETED {
        let channel = Channel::parse(&format!("d{number}")).expect("a channel");
        trial.world.place(&channel_key(&channel), &text, &summary);
    }
    assert_eq!(trial.delete("mixer").status, 200);
    let refused = trial.delete("tabs");
    assert_eq!(refused.status, 409, "{refused:?}");
    assert_eq!(trial.get("/client/tabs/manifest").status, 200);
    // One that is deleted already needs no new mark.
    assert_eq!(trial.delete("mixer").status, 200);
}
