use serde_json::json;

use super::*;
use crate::rules::{AccessRules, GithubRules, Rules as _};
use crate::testing::{
    ACCESS_KEY, COMMIT, GITHUB_KEY, NOW, access_claims, config, github_claims, token,
};

fn github() -> GithubRules {
    config().github.expect("rules")
}

fn access() -> AccessRules {
    config().access.expect("rules")
}

/// What the rules of `check` say about `claims`.
fn judged(
    claims: &Value,
    check: impl Fn(&Claims) -> Result<(), TokenError>,
) -> Result<(), TokenError> {
    let text = token(&json!({"alg": "RS256", "kid": "k"}), claims, "k");
    check(&Token::read(&text).expect("a token").claims)
}

fn by_github(claims: &Value) -> Result<(), TokenError> {
    judged(claims, |claims| github().check(claims, NOW).map(|_| ()))
}

fn by_access(claims: &Value) -> Result<(), TokenError> {
    judged(claims, |claims| access().check(claims, NOW))
}

#[test]
fn every_claim_of_a_run_has_to_fit() {
    assert_eq!(by_github(&github_claims()), Ok(()));
    let on = |branch: &str| {
        let mut claims = github_claims();
        claims["ref"] = json!(branch);
        claims["workflow_ref"] = json!(format!(
            "octo/parties/.github/workflows/release.yml@{branch}"
        ));
        claims
    };
    assert_eq!(by_github(&on("refs/heads/next")), Ok(()));
    for branch in [
        "refs/heads/other",
        "refs/heads/main2",
        "refs/heads/",
        "refs/tags/main",
        "refs/pull/7/merge",
        "main",
        "",
    ] {
        assert_eq!(
            by_github(&on(branch)),
            Err(TokenError::Claim("ref")),
            "{branch}"
        );
    }
    let bad = [
        ("iss", json!("https://team.example.org")),
        ("aud", json!("https://depot.example.org/")),
        ("aud", json!("https://github.com/octo")),
        ("aud", json!([])),
        ("aud", json!({"a": "https://depot.example.org"})),
        ("exp", json!(NOW - CLOCK_SKEW)),
        ("exp", json!("1900000000")),
        ("exp", json!(-1)),
        ("nbf", json!(NOW + CLOCK_SKEW + 1)),
        // The name of the repository, taken by somebody else.
        ("repository_id", json!("75")),
        ("repository_id", json!(74)),
        ("repository", json!("somebody/parties")),
        ("repository", json!("octo/parties-fork")),
        ("event_name", json!("push")),
        ("event_name", json!("pull_request")),
        ("event_name", json!("pull_request_target")),
        ("event_name", json!("workflow_run")),
        ("environment", json!("Release")),
        ("environment", json!("test")),
        (
            "workflow_ref",
            json!("octo/parties/.github/workflows/ci.yml@refs/heads/main"),
        ),
        // The right file, from a branch it does not run on.
        (
            "workflow_ref",
            json!("octo/parties/.github/workflows/release.yml@refs/heads/next"),
        ),
        (
            "workflow_ref",
            json!("somebody/parties/.github/workflows/release.yml@refs/heads/main"),
        ),
        ("sha", json!("main")),
        ("sha", json!("<b>3456789abcdef0123456789abcdef01234567")),
        ("run_number", json!("")),
        ("run_number", json!("12a")),
        ("run_number", json!(12)),
    ];
    for (name, value) in bad {
        let mut claims = github_claims();
        claims[name] = value.clone();
        assert_eq!(
            by_github(&claims),
            Err(TokenError::Claim(name)),
            "{name}={value}"
        );
    }
    for name in [
        "iss",
        "aud",
        "exp",
        "nbf",
        "repository_id",
        "repository",
        "event_name",
        "environment",
        "ref",
        "workflow_ref",
        "sha",
        "run_number",
    ] {
        let mut claims = github_claims();
        claims.as_object_mut().expect("an object").remove(name);
        assert_eq!(
            by_github(&claims),
            Err(TokenError::Claim(name)),
            "without {name}"
        );
    }
    assert_eq!(by_github(&access_claims()), Err(TokenError::Claim("iss")));
}

#[test]
fn a_run_says_what_it_works_on() {
    let text = token(&json!({"alg": "RS256", "kid": "k"}), &github_claims(), "k");
    let run = github().check(&Token::read(&text).expect("a token").claims, NOW);
    let run = run.expect("a run");
    assert_eq!((&*run.commit, &*run.number), (COMMIT, "12"));
}

#[test]
fn every_claim_of_access_has_to_fit() {
    assert_eq!(by_access(&access_claims()), Ok(()));
    for (name, value) in [
        ("iss", json!("https://other.example.org")),
        ("iss", json!("https://team.example.org/")),
        ("aud", json!(["other"])),
        ("aud", json!([["depot"]])),
        ("aud", json!("")),
        ("exp", json!(NOW - CLOCK_SKEW)),
        ("nbf", json!(NOW + CLOCK_SKEW + 1)),
    ] {
        let mut claims = access_claims();
        claims[name] = value.clone();
        assert_eq!(
            by_access(&claims),
            Err(TokenError::Claim(name)),
            "{name}={value}"
        );
        claims.as_object_mut().expect("an object").remove(name);
        assert_eq!(
            by_access(&claims),
            Err(TokenError::Claim(name)),
            "without {name}"
        );
    }
    assert_eq!(by_access(&github_claims()), Err(TokenError::Claim("iss")));
}

#[test]
fn only_rs256_is_a_signature() {
    for alg in ["none", "None", "HS256", "RS512", "ES256", "rs256", ""] {
        let text = token(&json!({"alg": alg, "kid": "k"}), &github_claims(), "k");
        assert_eq!(
            Token::read(&text).err(),
            Some(TokenError::Algorithm),
            "{alg}"
        );
    }
}

#[test]
fn garbage_is_no_token() {
    let good = token(&json!({"alg": "RS256", "kid": "k"}), &github_claims(), "k");
    assert!(Token::read(&good).is_ok());
    let parts: Vec<&str> = good.split('.').collect();
    let part = |text: &str| URL_SAFE_NO_PAD.encode(text);
    let header = |text: &str| format!("{}.{}.{}", part(text), parts[1], parts[2]);
    let deep = format!("{}{}", "[".repeat(3000), "]".repeat(3000));
    for text in [
        String::new(),
        ".".to_owned(),
        "..".to_owned(),
        "...".to_owned(),
        good.replace('.', ""),
        format!("{good}.{}", parts[2]),
        format!("{}.{}", parts[0], parts[1]),
        format!("{good}="),
        format!(" {good}"),
        good.replace('.', "\u{e9}."),
        header("{}"),
        header("[]"),
        header("null"),
        header(r#"{"alg":"RS256"}"#),
        header(r#"{"alg":"RS256","kid":7}"#),
        header(r#"{"alg":"none","alg":"RS256","kid":"k"}"#),
        // Something a reader has to understand.
        header(r#"{"alg":"RS256","kid":"k","crit":["b64"],"b64":false}"#),
        format!("{}.{}.{}", parts[0], part("[1]"), parts[2]),
        format!("{}.{}.{}", parts[0], part(&deep), parts[2]),
        format!("{}.{}.{}", parts[0], "A".repeat(MAX_TOKEN_LEN), parts[2]),
    ] {
        assert_eq!(
            Token::read(&text).err(),
            Some(TokenError::Malformed),
            "{text:.60}"
        );
    }
    for length in 0..good.len() {
        // A cut signature is still a text; the key says what it is worth.
        if let Ok(token) = Token::read(&good[..length]) {
            assert!(token.signature.len() < 32);
        }
    }
}

fn list(kid: &str, kty: &str, alg: &str, digits: usize) -> Value {
    json!({"kid": kid, "kty": kty, "alg": alg, "use": "sig", "n": "A".repeat(digits), "e": "AQAB"})
}

#[test]
fn the_keys_of_an_issuer_are_read() {
    let keys = json!({"keys": [
        list("good", "RSA", "RS256", 342),
        list("short", "RSA", "RS256", 171),
        list("other", "RSA", "PS256", 342),
        json!({"kid": "curve", "kty": "EC", "crv": "P-256", "x": "", "y": ""}),
        json!("no key"),
        json!({"kid": "plain", "kty": "RSA", "n": "A".repeat(400), "e": "AQAB"}),
    ], "public_certs": []});
    let read = read_keys(keys.to_string().as_bytes()).expect("a list");
    assert_eq!(read.keys().collect::<Vec<_>>(), ["good", "plain"]);
    for file in ["", "[]", "{}", r#"{"keys":{}}"#, "<html>", "\u{0}"] {
        assert_eq!(read_keys(file.as_bytes()), None, "{file}");
    }
    let many: Vec<Value> = (0..1000)
        .map(|at| list(&at.to_string(), "RSA", "RS256", 342))
        .collect();
    assert_eq!(
        read_keys(json!({"keys": many}).to_string().as_bytes()),
        None
    );
    let some = json!({"keys": &many[..100]}).to_string();
    assert_eq!(read_keys(some.as_bytes()).expect("a list").len(), MAX_KEYS);
}

#[test]
fn the_issuer_is_asked_rarely() {
    let memory = KeyMemory::default();
    let keys = |names: &[&str]| {
        let key = RsaKey {
            n: "n".to_owned(),
            e: "e".to_owned(),
        };
        Some(
            names
                .iter()
                .map(|name| ((*name).to_owned(), key.clone()))
                .collect(),
        )
    };
    let look = |name, now| match memory.look("a", name, now) {
        Lookup::Key(_) => "key",
        Lookup::Ask => "ask",
        Lookup::Wait => "wait",
        Lookup::Unknown => "unknown",
        Lookup::NotReached => "not reached",
    };
    assert_eq!(look(GITHUB_KEY, 1000), "ask");
    // One asks at a time, until so long has passed that it was given up.
    assert_eq!(look(GITHUB_KEY, 1000), "wait");
    assert_eq!(look(ACCESS_KEY, 1000 + ASK_AGAIN_AFTER - 1), "wait");
    memory.keep("a", keys(&[GITHUB_KEY]), 1000);
    assert_eq!(look(GITHUB_KEY, 1000), "key");
    // Another issuer has its own.
    assert_eq!(memory.look("b", GITHUB_KEY, 1000), Lookup::Ask);
    // An unknown name asks again once in a while and not each time.
    assert_eq!(look(ACCESS_KEY, 1000 + ASK_AGAIN_AFTER - 1), "unknown");
    assert_eq!(look(ACCESS_KEY, 1000 + ASK_AGAIN_AFTER), "ask");
    assert_eq!(look(ACCESS_KEY, 1000 + 2 * ASK_AGAIN_AFTER), "ask");
    // The issuer does not answer: what is known is used on, until it is old.
    memory.keep("a", None, 1100);
    assert_eq!(look(GITHUB_KEY, 1101), "key");
    assert_eq!(look(ACCESS_KEY, 1101), "not reached");
    assert_eq!(look(GITHUB_KEY, 1000 + KEYS_KEPT - 1), "key");
    assert_eq!(look(GITHUB_KEY, 1000 + KEYS_KEPT), "ask");
    memory.keep("a", None, 1000 + KEYS_KEPT);
    assert_eq!(look(GITHUB_KEY, 1000 + KEYS_KEPT), "not reached");
    // A key that was withdrawn is gone with the next answer.
    memory.keep("a", keys(&[ACCESS_KEY]), 9000);
    assert_eq!(look(GITHUB_KEY, 9000), "unknown");
}
