//! The page for managing channels.

use serde_json::json;

use crate::Headers;
use crate::record::Life;
use crate::testing::{
    ADDRESS, COMMIT, Call, Got, Trial, access_claims, access_token, delete_headers, finish,
    github_claims, github_token, package,
};

fn page(trial: &Trial) -> Got {
    let headers = Headers {
        access: Some(access_token(&access_claims())),
        ..Headers::default()
    };
    let got = finish(trial.send("GET", "/admin", headers, &[]));
    assert_eq!(got.status, 200, "{got:?}");
    got
}

/// The part of the page about the channel shown as `name`.
fn row<'p>(page: &'p Got, name: &str) -> &'p str {
    let start = format!("<h3>{name}<");
    let rows = page.text().split("<li>").skip(1);
    let mut rows = rows.map(|row| row.split("</li>").next().unwrap_or_default());
    rows.find(|row| row.contains(&start))
        .unwrap_or_else(|| panic!("no row of {name}"))
}

#[test]
fn nothing_of_it_is_open_or_kept() {
    let trial = Trial::new();
    trial.release("mixer", "2.0.1", 1, 100);
    let mut other = access_claims();
    other["aud"] = json!(["other"]);
    let cases = [
        ("GET", "/admin", None, 401),
        ("GET", "/admin", Some(github_token(&github_claims())), 403),
        ("GET", "/admin", Some(access_token(&other)), 403),
        ("HEAD", "/admin", None, 401),
        ("POST", "/admin", None, 405),
        ("GET", "/admin/", None, 404),
        ("GET", "/admin/channels", None, 404),
        ("GET", "/admin/channels/mixer", None, 405),
        ("DELETE", "/admin/channels/mixer", None, 401),
        ("DELETE", "/admin/channels/MIXER", None, 404),
        ("HEAD", "/admin", Some(access_token(&access_claims())), 200),
    ];
    for (method, path, access, status) in cases {
        let headers = Headers {
            access,
            ..Headers::default()
        };
        let got = finish(trial.send(method, path, headers, &[]));
        assert_eq!(got.status, status, "{method} {path}");
        assert_eq!(
            got.header("Cache-Control"),
            "private, no-store",
            "{method} {path}"
        );
        assert!(status == 200 || !got.body.windows(5).any(|word| word == b"mixer"));
    }
    let done = finish(trial.send("DELETE", "/admin/channels/mixer", delete_headers(), &[]));
    assert_eq!(done.header("Cache-Control"), "private, no-store");
    // Only what is below it.
    let other = trial.get("/administration");
    assert_eq!(
        other.header("Cache-Control"),
        "public, max-age=60, must-revalidate"
    );
}

#[test]
fn nothing_else_can_use_the_page() {
    let trial = Trial::new();
    let got = page(&trial);
    let policy = got.header("Content-Security-Policy");
    assert!(policy.starts_with("default-src 'none'; "), "{policy}");
    assert!(policy.contains("frame-ancestors 'none'") && !policy.contains("unsafe"));
    assert_eq!(got.header("X-Frame-Options"), "DENY");
    assert_eq!(got.header("Content-Type"), "text/html; charset=utf-8");
    // Only what has the number of this answer runs, and it is another one
    // each time.
    let nonce = |got: &Got| {
        let policy = got.header("Content-Security-Policy");
        let rest = policy.split("'nonce-").nth(1).expect("a number");
        rest.split('\'').next().expect("its end").to_owned()
    };
    let number = nonce(&got);
    let text = got.text();
    assert_eq!(text.matches("<script").count(), 1);
    assert_eq!(text.matches("<style").count(), 1);
    assert_eq!(text.matches(&format!("nonce=\"{number}\"")).count(), 2);
    assert_ne!(nonce(&page(&trial)), number);
    // Nothing comes from elsewhere, and nothing is styled or run in place.
    for word in ["src=", " style=", "@import", "url(", " onclick"] {
        assert!(!text.contains(word), "{word}");
    }
}

#[test]
fn a_channel_says_what_it_is() {
    let trial = Trial::new();
    trial.release("mixer", "2.0.1", 1, 100);
    trial.release("mixer", "2.0.2", 2, 10);
    trial.upload("mixer", "SHA256SUMS-windows-x86_64", b"digests");
    let got = page(&trial);
    let shown = row(&got, "mixer");
    for part in [
        "<span class=\"version\">2.0.2</span>",
        "22 Dec 2026",
        "10 % of clients",
        "2 versions",
        // 2 packages of 11 bytes and 7 bytes of digests.
        "3 files · 0.1 kB",
        &format!("href=\"https://github.com/octo/parties/commit/{COMMIT}\""),
        &format!(
            "href=\"/client/mixer/{}\"",
            package("2.0.2", "windows-x86_64")
        ),
        "data-name=\"mixer\"",
        "data-holds=\"3 files, 0.1 kB\"",
        "data-goes=\"false\"",
    ] {
        assert!(shown.contains(part), "{part} in {shown}");
    }
    // The link leads to the package.
    let path = format!("/client/mixer/{}", package("2.0.2", "windows-x86_64"));
    assert_eq!(trial.get(&path).status, 200);
}

#[test]
fn stable_and_beta_are_always_there_and_have_no_button() {
    let trial = Trial::new();
    let empty = page(&trial);
    for name in ["Stable", "Beta"] {
        assert!(row(&empty, name).contains("Nothing published yet"));
    }
    assert!(empty.text().contains("No features"));
    trial.release("stable", "2.0.1", 1, 100);
    let got = page(&trial);
    assert!(row(&got, "Stable").contains("2.0.1"));
    for name in ["Stable", "Beta"] {
        assert!(!row(&got, name).contains("<button"), "{name}");
    }
}

#[test]
fn every_state_of_a_feature_is_said() {
    let trial = Trial::new();
    trial.upload("draft", &package("2.0.1", "macos-arm64"), b"draft");
    trial.release("back", "2.0.1", 2, 0);
    trial.release("late", "2.0.1", 9, 100);
    trial.release("gone", "2.0.1", 5, 100);
    trial.release("half", "2.0.1", 1, 100);
    assert_eq!(trial.delete("gone").status, 200);
    trial.world.fails.replace(vec![(Call::Remove, 0)]);
    assert_eq!(trial.delete("half").status, 503);
    trial.world.fails.take();
    let got = page(&trial);
    assert!(row(&got, "draft").contains("Nothing published yet"));
    assert!(row(&got, "draft").contains(">Delete</button>"));
    assert!(row(&got, "back").contains("taken back"));
    let half = row(&got, "half");
    assert!(
        half.contains("half deleted") && half.contains(">Finish</button>"),
        "{half}"
    );
    assert!(half.contains("data-goes=\"true\""));
    assert!(!half.contains("/client/half/"), "nothing of it is served");
    // One whose files are gone and that is still in the cache.
    trial.world.fails.replace(vec![(Call::Purge, 1)]);
    assert_eq!(trial.delete("late").status, 503);
    trial.world.fails.take();
    let late = page(&trial);
    assert!(row(&late, "late").contains(">Finish</button>"));
    assert!(row(&late, "late").contains("data-holds=\"the old answers in the cache\""));
    let place = |name: &str| late.text().find(&format!("data-name=\"{name}\""));
    assert!(place("late").is_some() && place("late") < place("back"));
    assert_eq!(trial.delete("late").status, 200);
    assert!(!page(&trial).text().contains("data-name=\"late\""));
    // The deleted one is a name in a quiet line, and nothing to press.
    let text = got.text();
    assert!(text.contains("Deleted before: 1</summary><p>gone</p>"));
    assert!(!text.contains("data-name=\"gone\""));
    // What needs somebody first, then the newest.
    let at = |name: &str| text.find(&format!("data-name=\"{name}\"")).expect(name);
    assert!(at("half") < at("late") && at("late") < at("back") && at("back") < at("draft"));
    // Files that came under a deleted name can be deleted as well.
    trial.upload("gone", &package("2.0.2", "macos-arm64"), b"again");
    assert!(row(&page(&trial), "gone").contains("Nothing published yet"));
}

#[test]
fn markup_is_shown_and_not_run() {
    let trial = Trial::new();
    let mark = "<script>alert(1)</script>\"'";
    let mut record = crate::record::ChannelRecord::new();
    record.life = Life::Live;
    let release = crate::record::ReleaseSummary {
        version: mark.to_owned(),
        signed: mark.to_owned(),
        rollout: 100,
        commit: mark.to_owned(),
        platforms: vec![mark.to_owned(), "macos-arm64".to_owned()],
    };
    let summary = crate::record::Summary {
        life: Life::Live,
        owed: record.owed,
        release: Some(release),
    };
    let summary = serde_json::to_string(&summary).expect("JSON");
    trial.world.place("channels/mixer", b"{}", &summary);
    trial
        .world
        .place(&format!("channels/{mark}"), b"{}", &summary);
    trial
        .world
        .place(&format!("files/{mark}/0/names/{mark}"), b"{}", "");
    let got = page(&trial);
    assert_eq!(got.text().matches("<script").count(), 1);
    assert!(!got.text().contains("alert(1)</script>"));
    assert!(row(&got, "mixer").contains("&lt;script&gt;alert(1)"));
}

#[test]
fn what_it_costs_is_bounded() {
    let trial = Trial::new();
    trial.release("mixer", "2.0.1", 1, 100);
    for number in 0..2500 {
        trial
            .world
            .place(&format!("files/mixer/0/bytes/f/{number}"), &[0; 1000], "");
    }
    page(&trial);
    trial.world.calls.borrow_mut().clear();
    let got = page(&trial);
    assert!(
        row(&got, "mixer").contains("2.6 MB"),
        "{}",
        row(&got, "mixer")
    );
    let calls = trial.world.calls.borrow();
    let lists = calls.iter().filter(|call| **call == Call::List).count();
    assert_eq!(
        lists, 4,
        "one for the channels, three for the files: {calls:?}"
    );
    drop(calls);
    trial.world.fails.replace(vec![(Call::List, 0)]);
    let headers = Headers {
        access: Some(access_token(&access_claims())),
        origin: Some(ADDRESS.to_owned()),
        ..Headers::default()
    };
    assert_eq!(
        finish(trial.send("GET", "/admin", headers, &[])).status,
        503
    );
}

#[test]
fn it_counts_forty_thousand_objects() {
    let trial = Trial::new();
    // With the record of the file and its bytes.
    trial.release("mixer", "2.0.1", 1, 100);
    for number in 2..40_000 {
        let key = format!("files/mixer/0/bytes/f/{number}");
        trial.world.place(&key, &[0; 10], "");
    }
    let note = "too small";
    assert!(!page(&trial).text().contains(note));
    trial.world.place("files/mixer/0/bytes/f/40000", b"", "");
    assert!(page(&trial).text().contains(note));
}

#[test]
fn it_shows_every_channel_there_may_be() {
    let trial = Trial::new();
    trial.release("mixer", "2.0.1", 1, 100);
    let place = |name: String, from: &str| {
        let key = format!("channels/{from}");
        let objects =
            crate::world::Shelf::list(&trial.world, &key, None, 1, crate::world::Detail::Summary);
        let summary = finish(objects).expect("listed").objects.remove(0).summary;
        let summary = summary.expect("a summary");
        trial
            .world
            .place(&format!("channels/{name}"), b"{}", &summary);
    };
    for number in 1..crate::copies::MAX_DELETED {
        place(format!("old-{number:03}"), "mixer");
    }
    let list = trial.get("/client/features");
    assert_eq!(list.text().lines().count(), 201, "at most 200 are listed");
    assert_eq!(page(&trial).text().matches("data-name=\"old-").count(), 499);
}
