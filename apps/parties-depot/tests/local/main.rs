//! Depot in the local runtime of Cloudflare: the real Worker, R2 and KV on
//! this computer. What needs Cloudflare itself (the cache in front, its
//! purge, real tokens) is not here: `docs/rust-rewrite/17-depot.md`.
//!
//! They need node, `npm ci` in this package, `worker-build` and
//! `wasm-bindgen`, so nobody's own run does them unasked. Without one of these
//! they say how to get it:
//!
//! ```text
//! cargo test -p parties-depot --test local -- --ignored
//! ```
#![cfg(not(target_family = "wasm"))]

mod service;

use std::io::{Read as _, Write as _};
use std::net::TcpStream;

use parties_update::check::{CheckError, Checker, Found};
use parties_update::choice::{Installation, RolloutId};
use parties_update::features;
use parties_update::feed::{Feed as _, FeedFile, read_small};
use parties_update::staging::Staging;
use parties_update::{Channel, Manifest, Version, parse_version};
use serde_json::json;

use service::{Got, access_claims, depot, digest, github_claims, manifest, package, secret};

const PLATFORMS: [&str; 3] = ["windows-x86_64", "macos-arm64", "macos-x86_64"];

fn channel(name: &str) -> Channel {
    Channel::parse(name).expect("a channel")
}

/// Checks for an update as the client does.
fn check(name: &str, platform: &str, staging: &Staging) -> Result<Found, CheckError> {
    let installation = Installation {
        version: Version::new(2, 0, 0),
        build: Channel::Stable,
        data: 1,
        platform: platform.to_owned(),
        rollout: RolloutId([1; 16]),
    };
    let checker = Checker {
        feed: depot(),
        key: &secret().public(),
        staging,
        installation: &installation,
    };
    checker.check(&channel(name), &|_| true)
}

/// Uploads a package for each platform and publishes them.
fn release(name: &str, version: &str, minute: u8) -> Manifest {
    let mut files = Vec::new();
    for platform in PLATFORMS {
        // Larger than one piece of a stream.
        let bytes = format!("{name} {version} {platform} ").repeat(20_000);
        let uploaded = depot().upload(name, &package(version, platform), bytes.as_bytes());
        assert_eq!(uploaded.status, 201, "{uploaded:?}");
        files.push((platform, bytes.into_bytes()));
    }
    let release = manifest(name, version, minute, &files);
    let published = depot().publish(name, &release);
    assert_eq!(published.status, 201, "{published:?}");
    // There is no cache in front of a local Worker: nothing is to be emptied.
    assert!(
        published.text().contains("usually at once"),
        "{published:?}"
    );
    release
}

#[test]
#[ignore = "needs node, npm ci, worker-build and wasm-bindgen"]
fn the_client_finds_verifies_and_downloads_a_release() {
    release("stable", "2.0.1", 1);
    for platform in PLATFORMS {
        let folder = tempfile::tempdir().expect("a directory");
        let staging = Staging::new(folder.path().join("updates"));
        let Ok(Found::Ready(staged)) = check("stable", platform, &staging) else {
            panic!("no update for {platform}");
        };
        assert_eq!(staged.version, parse_version("2.0.1").expect("a version"));
        let bytes = std::fs::read(staged.path()).expect("the package");
        assert!(bytes.starts_with(format!("stable 2.0.1 {platform} ").as_bytes()));
    }
    let latest = depot().get("/client/stable/latest/macos-arm64");
    assert_eq!(latest.status, 302);
    let expected = "/client/stable/Parties-2.0.1-macos-arm64.dmg";
    assert_eq!(latest.header("Location"), expected);
    let list = depot().get("/client/stable/releases.json");
    let list: serde_json::Value = serde_json::from_slice(&list.body).expect("JSON");
    assert_eq!(
        list["releases"][0]["packages"][1]["path"],
        "/client/stable/Parties-2.0.1-macos-x86_64.dmg"
    );
}

#[test]
#[ignore = "needs node, npm ci, worker-build and wasm-bindgen"]
fn a_deleted_feature_sends_its_clients_back() {
    release("tabs", "2.1.0", 1);
    release("mixer", "2.1.0", 1);
    let listed = || {
        let list = features::fetch(depot()).expect("a list");
        list.iter()
            .map(|one| one.name.to_string())
            .collect::<Vec<_>>()
    };
    let names = listed();
    assert!(names.contains(&"tabs".to_owned()) && names.contains(&"mixer".to_owned()));

    let origin = depot().address.clone();
    let person = depot().token("access", &access_claims());
    let run = depot().token("github", &github_claims());
    assert_eq!(depot().delete("tabs", None, &origin).status, 401);
    assert_eq!(depot().delete("tabs", Some(&run), &origin).status, 403);
    assert_eq!(
        depot()
            .delete("tabs", Some(&person), "https://example.org")
            .status,
        403
    );
    assert_eq!(depot().delete("stable", Some(&person), &origin).status, 403);
    assert_eq!(depot().get("/client/tabs/manifest").status, 200);

    let done = depot().delete("tabs", Some(&person), &origin);
    assert_eq!(done.status, 200, "{done:?}");
    for path in [
        "manifest",
        "releases.json",
        "latest/macos-arm64",
        "Parties-2.1.0-macos-arm64.dmg",
    ] {
        let got = depot().get(&format!("/client/tabs/{path}"));
        assert_eq!(got.status, 410, "{path}");
    }
    let folder = tempfile::tempdir().expect("a directory");
    let staging = Staging::new(folder.path().join("updates"));
    let gone = check("tabs", "macos-arm64", &staging);
    assert!(matches!(gone, Err(CheckError::FeatureGone(_))), "{gone:?}");
    assert!(matches!(
        check("mixer", "macos-arm64", &staging),
        Ok(Found::Ready(_))
    ));
    let names = listed();
    assert!(!names.contains(&"tabs".to_owned()) && names.contains(&"mixer".to_owned()));

    // The name is used again.
    release("tabs", "2.2.0", 2);
    assert!(matches!(
        check("tabs", "macos-arm64", &staging),
        Ok(Found::Ready(_))
    ));
}

#[test]
#[ignore = "needs node, npm ci, worker-build and wasm-bindgen"]
fn only_a_run_of_the_workflow_uploads() {
    let name = package("2.0.1", "windows-x86_64");
    let path = format!("/client/uploads/{name}");
    let put = |token: Option<String>| {
        let mut headers = vec![("Parties-Sha256", digest(b"good"))];
        headers.extend(token.map(|token| ("Authorization", format!("Bearer {token}"))));
        depot().send("PUT", &path, &headers, Some(b"good")).status
    };
    let with = |claim: &str, value: &str| {
        let mut claims = github_claims();
        claims[claim] = json!(value);
        Some(depot().token("github", &claims))
    };
    assert_eq!(put(None), 401);
    assert_eq!(put(Some("a.b.c".to_owned())), 403);
    assert_eq!(put(Some(depot().token("access", &access_claims()))), 403);
    // Signed by somebody else, in the name of the key of GitHub.
    let forged = depot().token_named("github", "stranger", &github_claims());
    assert_eq!(put(Some(forged)), 403);
    assert_eq!(put(with("repository_id", "75")), 403);
    assert_eq!(put(with("event_name", "pull_request")), 403);
    assert_eq!(put(with("ref", "refs/tags/main")), 403);
    assert_eq!(depot().get(&path).status, 404);
    assert_eq!(put(Some(depot().token("github", &github_claims()))), 201);
    assert_eq!(depot().get(&path).header("Cache-Control"), "no-store");
}

#[test]
#[ignore = "needs node, npm ci, worker-build and wasm-bindgen"]
fn a_published_file_stays_what_it_is() {
    let name = package("2.0.1", "windows-x86_64");
    let path = format!("/client/files/{name}");
    let upload = |bytes: &[u8]| depot().upload("files", &name, bytes).status;
    // Nothing is left of one with another digest than it says.
    let wrong = depot().upload_as("files", &name, b"evil", &digest(b"good"));
    assert_eq!(wrong.status, 400, "{wrong:?}");
    assert_eq!(depot().get(&path).status, 404);
    assert_eq!(upload(b"first"), 201);
    assert_eq!(upload(b"second"), 200);
    assert_eq!(depot().get(&path).body, b"second");
    let release = manifest(
        "files",
        "2.0.1",
        1,
        &[("windows-x86_64", b"second".to_vec())],
    );
    assert_eq!(depot().publish("files", &release).status, 201);
    assert_eq!(upload(b"third"), 409);
    assert_eq!(upload(b"second"), 200);
    let got = depot().get(&path);
    assert_eq!(got.body, b"second");
    assert_eq!(
        got.header("Cache-Control"),
        "public, max-age=86400, must-revalidate"
    );
    assert_eq!(got.header("Parties-Sha256"), digest(b"second"));
    assert_eq!(got.header("ETag"), format!("\"{}\"", digest(b"second")));
    assert_eq!(got.header("Content-Length"), "6");
    let large = vec![0; usize::try_from(parties_depot::upload::MAX_UPLOAD_LEN).expect("fits") + 1];
    assert_eq!(upload(&large), 413);
}

#[test]
#[ignore = "needs node, npm ci, worker-build and wasm-bindgen"]
fn a_manifest_that_does_not_fit_is_refused() {
    let first = release("manifests", "2.0.1", 10);
    let path = "/client/manifests/manifest";
    let sealed = first.seal(&secret()).expect("sealed");
    assert_eq!(depot().get(path).body, sealed);
    let status = |release: &Manifest| depot().publish("manifests", release).status;
    assert_eq!(status(&first), 200);
    let bytes = depot()
        .get(&format!("/client/manifests/{}", first.packages[1].name))
        .body;
    // The packages are there: only when it was signed is wrong.
    let older = manifest("manifests", "2.0.1", 9, &[("macos-x86_64", bytes.clone())]);
    assert_eq!(status(&older), 409);
    let missing = manifest(
        "manifests",
        "2.0.2",
        11,
        &[("windows-x86_64", b"x".to_vec())],
    );
    assert_eq!(status(&missing), 409);
    let other = manifest("elsewhere", "2.0.1", 11, &[("macos-x86_64", bytes)]);
    assert_eq!(status(&other), 400);
    let changed = [&sealed[..], b"\n"].concat();
    assert_eq!(depot().send("PUT", path, &[], Some(&changed)).status, 403);
    let long = vec![b' '; 100_000];
    assert_eq!(depot().send("PUT", path, &[], Some(&long)).status, 413);
    assert_eq!(depot().get(path).body, sealed);
}

/// Sends a request line and headers as they are: a client library would make
/// other ones of them.
fn raw(line: &str, headers: &str) -> String {
    let host = depot().address.trim_start_matches("http://");
    let mut stream = TcpStream::connect(host).expect("connected");
    let request = format!("{line} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n{headers}\r\n");
    stream.write_all(request.as_bytes()).expect("sent");
    let mut answer = String::new();
    stream.read_to_string(&mut answer).expect("an answer");
    answer
}

#[test]
#[ignore = "needs node, npm ci, worker-build and wasm-bindgen"]
fn odd_requests_get_small_plain_answers() {
    release("odd", "2.0.1", 1);
    let long = format!("GET /client/odd/{}", "a".repeat(5000));
    for (line, status) in [
        ("GET /", 200),
        ("GET /client/features", 200),
        ("HEAD /client/odd/manifest", 200),
        ("GET /client/odd/manifest?x=1", 404),
        ("GET /client/ODD/manifest", 404),
        ("GET /client/odd%2fmanifest", 404),
        ("GET /client/%2e%2e/odd/manifest", 404),
        ("GET /client/odd//manifest", 404),
        ("GET /client/odd/manifest/", 404),
        ("GET /server/", 404),
        ("GET /wp-login.php", 404),
        (&long, 404),
        ("POST /client/odd/manifest", 405),
        ("DELETE /client/odd/manifest", 405),
        ("OPTIONS /client/odd/manifest", 405),
    ] {
        let answer = raw(line, "");
        let first = answer.lines().next().unwrap_or_default();
        let expected = format!("HTTP/1.1 {status} ");
        assert!(first.starts_with(&expected), "{line:.80}: {first}");
        let headers = answer.to_ascii_lowercase();
        assert!(
            headers.contains("x-content-type-options: nosniff"),
            "{line:.80}"
        );
        assert!(headers.contains("cache-control: "), "{line:.80}");
        assert!(!headers.contains("set-cookie"), "{line:.80}");
        assert!(answer.len() < 1000, "{line:.80}: {answer}");
    }
    // What would get past the cache of Cloudflare does not get into the
    // storage either, and does not reach the page any less.
    for headers in ["Authorization: Bearer x\r\n", "Upgrade: websocket\r\n"] {
        for (line, status) in [
            ("GET /client/features", 400),
            ("HEAD /client/odd/manifest", 400),
            ("GET /admin", 401),
        ] {
            let answer = raw(line, headers);
            let expected = format!("HTTP/1.1 {status} ");
            assert!(answer.starts_with(&expected), "{line} {headers}: {answer}");
            assert!(answer.to_ascii_lowercase().contains("no-store"), "{line}");
        }
    }
    // No file of the feed is anything else than what it is over the network.
    let stable = channel("odd");
    let read = read_small(depot(), FeedFile::Manifest(&stable), 65_536);
    assert!(read.expect("read").starts_with(b"PARTIES-UPDATE"));
    assert!(
        depot()
            .open(FeedFile::Manifest(&channel("nothing")))
            .is_err()
    );
    let Got { status, .. } = depot().get("/client/nothing/manifest");
    assert_eq!(status, 404);
}

#[test]
#[ignore = "needs node, npm ci, worker-build and wasm-bindgen"]
fn the_page_shows_the_channels_to_whoever_access_let_in() {
    release("page-shown", "2.0.1", 1);
    let shown = |token: Option<String>| {
        let headers: Vec<_> = token
            .map(|token| ("Cf-Access-Jwt-Assertion", token))
            .into_iter()
            .collect();
        depot().send("GET", "/admin", &headers, None)
    };
    let page = shown(Some(depot().token("access", &access_claims())));
    assert_eq!(page.status, 200, "{page:?}");
    assert_eq!(page.header("Content-Type"), "text/html; charset=utf-8");
    assert_eq!(page.header("Cache-Control"), "private, no-store");
    assert!(
        page.header("Content-Security-Policy")
            .starts_with("default-src 'none'")
    );
    let row = page
        .text()
        .split("<li>")
        .find(|row| row.contains("<h3>page-shown<"));
    let row = row.expect("the channel");
    assert!(row.contains("1 version<span> · 3 files · "), "{row}");
    assert!(row.contains("data-name=\"page-shown\""), "{row}");
    // Without a token, with one of a run on GitHub, and with one of somebody
    // who only says to be Access.
    let github = depot().token("github", &github_claims());
    let stranger = depot().token_named("access", "stranger", &access_claims());
    for (token, status) in [(None, 401), (Some(github), 403), (Some(stranger), 403)] {
        let got = shown(token);
        assert_eq!(got.status, status, "{got:?}");
        assert_eq!(got.header("Cache-Control"), "private, no-store");
        assert!(!got.text().contains("page-shown"));
    }
}
