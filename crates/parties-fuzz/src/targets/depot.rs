//! What reaches the update service before it knows who sent it.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use parties_depot::config::Config;
use parties_depot::route::{MAX_PATH_LEN, Route, route};
use parties_depot::rules::Rules as _;
use parties_depot::token::{MAX_KEYS_LEN, Token, read_keys};
use parties_update::release_files::is_release_file;

use crate::alloc::bounded;
use crate::{Reached, Shape, Target};

/// The moment it is: within the words `exp` and `nbf` below.
const NOW: u64 = 1_800_000_000;

/// The harnesses of this module.
pub const TARGETS: &[Target] = &[Target {
    name: "depot_request",
    run: depot_request,
    shape: Shape::Text,
    max_len: 4096,
    inputs: 40_000,
    words: &[
        b"GET /client/",
        b"PUT /client/",
        b"DELETE /admin/channels/",
        b"/manifest",
        b"/latest/macos-arm64",
        b"Parties-2.0.1-macos-arm64.dmg",
        b"%2f",
        b"../",
        b"\"iss\":\"https://issuer.example.org\",",
        b"\"exp\":1900000000,",
        b"\"nbf\":1700000000,",
        b"\"alg\":\"RS256\",",
        b"\"kid\":\"k\",",
        b"\"kty\":\"RSA\",",
        b"[[[[",
    ],
}];

fn config() -> Config {
    Config::read(|name| {
        let value = match name {
            "ADDRESS" => "https://depot.example.org",
            "GITHUB_ISSUER" | "ACCESS_TEAM" => "https://issuer.example.org",
            "GITHUB_REPOSITORY" => "octo/parties",
            "GITHUB_REPOSITORY_ID" => "74",
            "GITHUB_WORKFLOW" => ".github/workflows/release.yml",
            "GITHUB_BRANCHES" => "main",
            "ACCESS_AUDIENCE" => "depot",
            _ => return None,
        };
        Some(value.to_owned())
    })
}

/// The first line is a method and a path, the second a token as it arrives,
/// and the rest the claims of one that is put together well, and the keys of
/// an issuer.
fn depot_request(data: &[u8]) -> Reached {
    let Ok(input) = core::str::from_utf8(data) else {
        return Reached::at("not text");
    };
    let mut parts = input.splitn(3, '\n');
    let line = parts.next().unwrap_or_default();
    let token = parts.next().unwrap_or_default();
    let rest = parts.next().unwrap_or_default();

    let (method, path) = line.split_once(' ').unwrap_or(("GET", line));
    let asked = bounded(1024, || route(method, path, false).ok());
    if let Some(asked) = &asked {
        assert!(path.len() <= MAX_PATH_LEN);
        if let Route::File(_, name) | Route::Upload(_, name) = asked {
            assert!(is_release_file(name) && !name.contains(['/', '\\', '%']));
        }
    }
    let asked = asked.as_ref().map(core::mem::discriminant);

    // JSON of single brackets costs many times its length.
    let bound = data.len() * 100 + 4096;
    let arrived = bounded(bound, || Token::read(token).map(|_| ()).err());
    let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256","kid":"k"}"#);
    let made = format!("{header}.{}.AAAA", URL_SAFE_NO_PAD.encode(rest));
    let config = config();
    let judged = bounded(bound, || {
        let claims = Token::read(&made).map(|token| token.claims);
        claims.map(|claims| {
            let run = config.github.as_ref().expect("rules").check(&claims, NOW);
            if let Ok(run) = &run {
                assert_eq!(run.commit.len(), 40);
            }
            let person = config.access.as_ref().expect("rules").check(&claims, NOW);
            (run.err(), person.err())
        })
    });
    let keys = bounded(bound, || read_keys(rest.as_bytes()).map(|keys| keys.len()));
    assert!(keys.is_none() || rest.len() <= MAX_KEYS_LEN);
    Reached::at((asked, format!("{arrived:?} {judged:?}"), keys))
}
