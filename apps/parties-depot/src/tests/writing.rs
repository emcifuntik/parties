//! Uploads and publications.

use parties_update::SignedAt;
use parties_update::manifest::MAX_MANIFEST_LEN;
use serde_json::json;

use crate::Headers;
use crate::record::MAX_RELEASES;
use crate::testing::{
    ACCESS_KEY, Call, GITHUB_KEY, NOW, Steps, Trial, access_claims, access_token, finish,
    github_claims, github_token, manifest, package, packages, secret, secret_of, token,
    upload_headers,
};
use crate::token::{ASK_AGAIN_AFTER, KEYS_KEPT};
use crate::upload::MAX_UPLOAD_LEN;

const WINDOWS: &str = "windows-x86_64";

/// The address of the package of 2.0.1 in `mixer`.
fn address() -> String {
    format!("/client/mixer/{}", package("2.0.1", WINDOWS))
}

/// Uploads with `change`d headers.
fn upload_with(trial: &Trial, change: impl FnOnce(&mut Headers)) -> crate::testing::Got {
    let mut headers = upload_headers(b"good");
    change(&mut headers);
    finish(trial.send("PUT", &address(), headers, b"good"))
}

#[test]
fn an_upload_is_there_and_keeps_where_it_came_from() {
    let trial = Trial::new();
    let name = package("2.0.1", WINDOWS);
    assert_eq!(trial.upload("mixer", &name, b"good").status, 201);
    assert_eq!(trial.get(&address()).text(), "good");
    let record = finish(crate::world::Shelf::read(
        &trial.world,
        &format!("files/mixer/0/names/{name}"),
    ));
    let record = record.expect("read").expect("there").bytes;
    let record: serde_json::Value = serde_json::from_slice(&record).expect("JSON");
    assert_eq!(record["commit"], crate::testing::COMMIT);
    assert_eq!(record["run"], "12");
    assert_eq!(record["published"], false);
    // The bill of materials and the digests go with it.
    for name in [
        "parties-2.0.1-x86_64-pc-windows-msvc.cdx.json",
        "SHA256SUMS-windows-x86_64",
    ] {
        assert_eq!(trial.upload("mixer", name, b"more").status, 201, "{name}");
    }
}

#[test]
fn who_may_not_upload_is_refused_before_the_body_is_read() {
    let trial = Trial::new();
    let with_claim = |name: &str, value: serde_json::Value| {
        let mut claims = github_claims();
        claims[name] = value;
        Some(format!("Bearer {}", github_token(&claims)))
    };
    let header = json!({"alg": "RS256", "kid": GITHUB_KEY});
    let bearer = |token: String| Some(format!("Bearer {token}"));
    let good = github_token(&github_claims());
    for (what, authorization, status) in [
        ("nobody", None, 401),
        ("no bearer", Some(good.clone()), 401),
        ("nothing", Some("Bearer ".to_owned()), 403),
        ("garbage", Some("Bearer a.b.c".to_owned()), 403),
        (
            "another key",
            bearer(token(&header, &github_claims(), ACCESS_KEY)),
            403,
        ),
        (
            "a changed claim",
            {
                let other = github_token(&json!({"iss": "x"}));
                let claims = good.split('.').nth(1).expect("claims");
                let parts: Vec<&str> = other.split('.').collect();
                Some(format!("Bearer {}.{claims}.{}", parts[0], parts[2]))
            },
            403,
        ),
        (
            "alg none",
            bearer(token(
                &json!({"alg": "none", "kid": GITHUB_KEY}),
                &github_claims(),
                GITHUB_KEY,
            )),
            403,
        ),
        (
            "a key nobody has",
            bearer(token(
                &json!({"alg": "RS256", "kid": "x"}),
                &github_claims(),
                GITHUB_KEY,
            )),
            403,
        ),
        ("Access", bearer(access_token(&access_claims())), 403),
        ("an old one", with_claim("exp", json!(NOW - 3600)), 403),
        (
            "another repository",
            with_claim("repository_id", json!("75")),
            403,
        ),
        (
            "a pull request",
            with_claim("event_name", json!("pull_request")),
            403,
        ),
        (
            "a job of another file",
            with_claim(
                "job_workflow_ref",
                json!("other/parties/x.yml@refs/heads/main"),
            ),
            403,
        ),
        (
            "a job of no file",
            with_claim("job_workflow_ref", json!(null)),
            403,
        ),
        (
            "a machine of somebody",
            with_claim("runner_environment", json!("self-hosted")),
            403,
        ),
        (
            "no environment",
            with_claim("environment", json!(null)),
            403,
        ),
    ] {
        trial.world.calls.borrow_mut().clear();
        let got = upload_with(&trial, |headers| headers.authorization = authorization);
        assert_eq!(got.status, status, "{what}: {got:?}");
        assert_eq!(got.header("Cache-Control"), "no-store", "{what}");
        let calls = trial.world.calls.borrow();
        let is_judge = |call: &Call| matches!(call, Call::Keys | Call::Verify);
        assert!(calls.iter().all(is_judge), "{what}: {calls:?}");
    }
    assert_eq!(trial.world.everything(), []);
    // The token of Access in its own header is no permission either.
    let got = upload_with(&trial, |headers| {
        headers.access = headers.authorization.take();
    });
    assert_eq!(got.status, 401);
}

#[test]
fn keys_are_fetched_once() {
    let trial = Trial::new();
    let fetched = || trial.world.count(Call::Keys);
    let unknown = || {
        let header = json!({"alg": "RS256", "kid": "new"});
        let mut claims = github_claims();
        claims["exp"] = json!(NOW + 100_000);
        let token = token(&header, &claims, "new");
        upload_with(&trial, |headers| {
            headers.authorization = Some(format!("Bearer {token}"))
        })
    };
    assert_eq!(upload_with(&trial, |_| {}).status, 201);
    assert_eq!(upload_with(&trial, |_| {}).status, 200);
    assert_eq!(fetched(), 1);
    for _ in 0..5 {
        assert_eq!(unknown().status, 403);
    }
    assert_eq!(fetched(), 1);
    trial.world.now.set(ASK_AGAIN_AFTER);
    for _ in 0..5 {
        assert_eq!(unknown().status, 403);
    }
    assert_eq!(fetched(), 2);
    // An issuer that does not answer is a failure of today, not a refusal.
    trial.world.now.set(KEYS_KEPT + ASK_AGAIN_AFTER);
    trial.world.fails.replace(vec![(Call::Keys, 0)]);
    for _ in 0..5 {
        assert_eq!(unknown().status, 503);
    }
    assert_eq!(fetched(), 3);
}

#[test]
fn requests_at_the_same_time_ask_the_issuer_once() {
    for name in [GITHUB_KEY, "new"] {
        let trial = Trial::new();
        let header = json!({"alg": "RS256", "kid": name});
        let sent = |file: usize| {
            let name = package(&format!("2.0.{file}"), WINDOWS);
            let mut headers = upload_headers(b"good");
            let token = token(&header, &github_claims(), GITHUB_KEY);
            headers.authorization = Some(format!("Bearer {token}"));
            let path = format!("/client/mixer/{name}");
            let trial = &trial;
            Steps::of(async move { trial.send("PUT", &path, headers, b"good").await.status })
        };
        let mut uploads: Vec<_> = (0..8).map(sent).collect();
        for _ in 0..200 {
            for upload in &mut uploads {
                upload.go();
            }
        }
        let expected = if name == GITHUB_KEY { 201 } else { 403 };
        for upload in uploads {
            assert_eq!(upload.finish(), expected);
        }
        assert_eq!(trial.world.count(Call::Keys), 1);
    }
}

#[test]
fn a_file_names_its_length_and_its_digest() {
    let trial = Trial::new();
    let length = |text: &str| Some(text.to_owned());
    for (content_length, status) in [
        (None, 411),
        (length(""), 411),
        (length("+4"), 411),
        (length("0x4"), 411),
        (length("99999999999999999999999"), 411),
        (length("0"), 400),
        (length(&(MAX_UPLOAD_LEN + 1).to_string()), 413),
    ] {
        trial.world.calls.borrow_mut().clear();
        let what = format!("{content_length:?}");
        let got = upload_with(&trial, |headers| headers.content_length = content_length);
        assert_eq!(got.status, status, "{what}");
        assert!(!trial.world.calls.borrow().contains(&Call::Store), "{what}");
    }
    for sha256 in [
        None,
        length(""),
        length("abc"),
        length(&"A".repeat(64)),
        length(&"0".repeat(64)),
    ] {
        let what = format!("{sha256:?}");
        let got = upload_with(&trial, |headers| headers.sha256 = sha256);
        assert_eq!(got.status, 400, "{what}");
    }
    assert_eq!(trial.world.everything(), []);
}

#[test]
fn a_published_file_is_never_replaced() {
    let trial = Trial::new();
    let name = package("2.0.1", WINDOWS);
    // One that was not published is, and nothing is left of it.
    assert_eq!(trial.upload("mixer", &name, b"first").status, 201);
    assert_eq!(trial.upload("mixer", &name, b"second").status, 200);
    assert_eq!(trial.get(&address()).text(), "second");
    assert_eq!(trial.world.keys("files/mixer/0/bytes/").len(), 1);
    let release = manifest(
        "mixer",
        "2.0.1",
        1,
        100,
        packages("2.0.1", &[(WINDOWS, b"second")]),
    );
    assert_eq!(trial.publish(&release).status, 201);
    let before = trial.world.everything();
    let refused = trial.upload("mixer", &name, b"third");
    assert_eq!(refused.status, 409, "{refused:?}");
    assert_eq!(trial.upload("mixer", &name, b"second").status, 200);
    assert_eq!(trial.world.everything(), before);
    assert_eq!(trial.get(&address()).text(), "second");
    // Also after the release was replaced by the next one.
    trial.release("mixer", "2.0.2", 2, 100);
    assert_eq!(trial.upload("mixer", &name, b"third").status, 409);
    // The same name in another channel is another file.
    assert_eq!(trial.upload("tabs", &name, b"third").status, 201);
}

#[test]
fn an_upload_that_fails_leaves_the_file_from_before() {
    let trial = Trial::new();
    let name = package("2.0.1", WINDOWS);
    assert_eq!(trial.upload("mixer", &name, b"first").status, 201);
    let before = trial.world.everything();
    for call in [Call::Read, Call::Store] {
        trial.world.fails.replace(vec![(call, 0)]);
        assert_eq!(trial.upload("mixer", &name, b"second").status, 503);
        assert_eq!(trial.world.everything(), before);
    }
    trial.world.fails.replace(vec![(Call::Write, 0)]);
    assert_eq!(trial.upload("mixer", &name, b"second").status, 503);
    assert_eq!(trial.get(&address()).text(), "first");
}

#[test]
fn a_publication_that_ended_half_way_freezes_nothing() {
    let trial = Trial::new();
    let name = package("2.0.1", WINDOWS);
    let release = |minute, bytes: &[u8]| {
        let packages = packages("2.0.1", &[(WINDOWS, bytes)]);
        manifest("mixer", "2.0.1", minute, 100, packages)
    };
    trial.upload("mixer", &name, b"first");
    // The file is claimed, and the channel is not written.
    trial.world.fails.replace(vec![(Call::Write, 1)]);
    assert_eq!(trial.publish(&release(1, b"first")).status, 503);
    trial.world.fails.take();
    assert_eq!(trial.get("/client/mixer/manifest").status, 404);
    let kept = trial.get(&address());
    assert_eq!(
        (kept.status, kept.header("Cache-Control")),
        (200, "no-store")
    );
    // Another build of the version takes its place.
    assert_eq!(trial.upload("mixer", &name, b"other").status, 200);
    assert_eq!(trial.publish(&release(1, b"first")).status, 409);
    assert_eq!(trial.publish(&release(2, b"other")).status, 201);
    assert_eq!(trial.get(&address()).text(), "other");
    assert_eq!(trial.upload("mixer", &name, b"third").status, 409);
}

#[test]
fn a_file_stays_published_when_its_release_is_not_listed_any_more() {
    let trial = Trial::new();
    let count = u8::try_from(MAX_RELEASES).expect("few");
    for number in 0..=count {
        trial.release("beta", &format!("2.0.{number}"), number, 100);
    }
    for (number, is_listed) in [(0, false), (1, true)] {
        let name = package(&format!("2.0.{number}"), WINDOWS);
        let list = trial.get("/client/beta/releases.json");
        assert_eq!(list.text().contains(&name), is_listed);
        let got = trial.get(&format!("/client/beta/{name}"));
        assert_eq!(
            got.header("Cache-Control"),
            "public, max-age=86400, must-revalidate"
        );
        let refused = trial.upload("beta", &name, b"other");
        assert_eq!(refused.status, 409, "{refused:?}");
    }
}

#[test]
fn a_manifest_that_does_not_fit_changes_nothing() {
    let trial = Trial::new();
    let release = trial.release("mixer", "2.0.1", 10, 100);
    trial.upload("mixer", &package("2.0.2", WINDOWS), b"good");
    let next = manifest(
        "mixer",
        "2.0.2",
        11,
        100,
        packages("2.0.2", &[(WINDOWS, b"good")]),
    );
    let before = trial.world.everything();
    let sealed = next.seal(&secret()).expect("sealed");
    let put = |name: &str, bytes: &[u8]| finish(trial.putting(name, bytes));
    let other_key = secret_of(8);
    let changed = [&sealed[..], b"x"].concat();
    let bytes_of = |bytes: &[u8]| {
        let mut other = next.clone();
        other.packages = packages("2.0.2", &[(WINDOWS, bytes)]);
        other.seal(&secret()).expect("sealed")
    };
    let mut same_moment = next.clone();
    same_moment.signed = release.signed;
    let mut older = next.clone();
    older.signed = SignedAt::parse("2026-12-22T10:09:59Z").expect("a moment");
    let mut missing = next.clone();
    missing.packages = packages("2.0.2", &[("macos-arm64", b"m"), (WINDOWS, b"good")]);
    let cases = [
        (
            "another key",
            "mixer",
            next.seal(&other_key).expect("sealed"),
            403,
            "not signed by the release key",
        ),
        (
            "a changed text",
            "mixer",
            changed,
            403,
            "not signed by the release key",
        ),
        (
            "no manifest",
            "mixer",
            b"hello".to_vec(),
            400,
            "not an update manifest",
        ),
        ("empty", "mixer", Vec::new(), 400, "not an update manifest"),
        (
            "another channel",
            "tabs",
            sealed.clone(),
            400,
            "one for mixer",
        ),
        (
            "too long",
            "mixer",
            vec![b' '; MAX_MANIFEST_LEN as usize + 1],
            413,
            "longer than",
        ),
        (
            "other bytes",
            "mixer",
            bytes_of(b"evil"),
            409,
            "setup.exe has other bytes",
        ),
        (
            "another size",
            "mixer",
            bytes_of(b"goods"),
            409,
            "setup.exe has other bytes",
        ),
        (
            "a missing one",
            "mixer",
            missing.seal(&secret()).expect("sealed"),
            409,
            "macos-arm64.dmg is not there",
        ),
        (
            "the same moment",
            "mixer",
            same_moment.seal(&secret()).expect("sealed"),
            409,
            "another manifest",
        ),
        (
            "an older one",
            "mixer",
            older.seal(&secret()).expect("sealed"),
            409,
            "the newest one at",
        ),
    ];
    let mut texts = Vec::new();
    for (what, name, bytes, status, says) in cases {
        let got = put(name, &bytes);
        assert_eq!(got.status, status, "{what}: {got:?}");
        assert!(got.text().contains(says), "{what}: {}", got.text());
        assert_eq!(got.header("Cache-Control"), "no-store");
        assert_eq!(trial.world.everything(), before, "{what}");
        texts.push(got.text().to_owned());
    }
    let without_length =
        finish(trial.send("PUT", "/client/mixer/manifest", Headers::default(), &sealed));
    assert_eq!(without_length.status, 411);
    assert_eq!(put("mixer", &sealed).status, 201);
}

#[test]
fn a_package_whose_bytes_are_gone_is_not_published() {
    let trial = Trial::new();
    trial.upload("mixer", &package("2.0.1", WINDOWS), b"good");
    let bytes = trial.world.keys("files/mixer/0/bytes/");
    finish(crate::world::Shelf::remove(&trial.world, &bytes)).expect("removed");
    let files = packages("2.0.1", &[(WINDOWS, b"good")]);
    let got = trial.publish(&manifest("mixer", "2.0.1", 1, 100, files));
    assert_eq!(got.status, 409);
    assert!(
        got.text().contains("setup.exe is not there"),
        "{}",
        got.text()
    );
    assert_eq!(trial.get("/client/mixer/manifest").status, 404);
}

#[test]
fn the_share_of_a_release_is_raised_with_a_new_manifest() {
    let trial = Trial::new();
    let mut release = trial.release("stable", "2.0.1", 1, 10);
    release.rollout = 100;
    release.signed = SignedAt::parse("2026-12-22T11:00:00Z").expect("a moment");
    assert_eq!(trial.publish(&release).status, 201);
    assert!(
        trial
            .get("/client/stable/manifest")
            .text()
            .contains("rollout 100\n")
    );
}

/// Every write of a request once done by R2 and reported as failed: whatever
/// the answer is, what was there or what came is whole, and a second try is
/// enough.
#[test]
fn a_write_that_was_done_and_reported_as_failed_harms_nothing() {
    let name = package("2.0.1", WINDOWS);
    let next = manifest(
        "mixer",
        "2.0.1",
        2,
        100,
        packages("2.0.1", &[(WINDOWS, b"second")]),
    );
    for writes in 0..6 {
        // A file in the place of another one that a publication had claimed.
        let trial = Trial::new();
        trial.upload("mixer", &name, b"first");
        let first = packages("2.0.1", &[(WINDOWS, b"first")]);
        trial.world.fails.replace(vec![(Call::Write, 1)]);
        let half = trial.publish(&manifest("mixer", "2.0.1", 1, 100, first));
        assert_eq!(half.status, 503);
        trial.world.fails.take();
        trial.world.stutters.set(Some(writes));
        let uploaded = trial.upload("mixer", &name, b"second");
        assert_eq!(uploaded.status, 200, "{writes}: {uploaded:?}");
        assert_eq!(trial.get(&address()).text(), "second", "{writes}");
        assert_eq!(trial.world.keys("files/mixer/0/bytes/").len(), 1);

        trial.world.stutters.set(Some(writes));
        let published = trial.publish(&next);
        assert_eq!(published.status, 201, "{writes}: {published:?}");
        assert!(published.text().contains("usually at once"), "{writes}");
        assert_eq!(trial.get(&address()).text(), "second", "{writes}");

        trial.world.stutters.set(Some(writes));
        assert_eq!(trial.delete("mixer").status, 200, "{writes}");
        assert_eq!(trial.get(&address()).status, 410, "{writes}");
        assert_eq!(trial.world.keys("files/mixer/"), Vec::<String>::new());
        trial.world.stutters.set(None);
        let page = trial.world.keys("channels/");
        assert_eq!(page, ["channels/mixer"]);
        let mark = finish(crate::world::Shelf::read(&trial.world, "channels/mixer"));
        let mark = mark.expect("read").expect("there").bytes;
        let mark: serde_json::Value = serde_json::from_slice(&mark).expect("JSON");
        assert_eq!(mark["owed"], json!({"copies": false, "cache": false}));
    }
}

#[test]
fn a_new_file_stays_when_nobody_can_say_whether_it_was_written() {
    let trial = Trial::new();
    let name = package("2.0.1", WINDOWS);
    trial.upload("mixer", &name, b"first");
    // The record is written, that is reported as failed, and then R2 does not
    // read either.
    trial.world.stutters.set(Some(0));
    trial.world.fails.replace(vec![(Call::Read, 2)]);
    assert_eq!(trial.upload("mixer", &name, b"second").status, 503);
    trial.world.fails.take();
    trial.world.stutters.set(None);
    assert_eq!(trial.get(&address()).text(), "second");
}
