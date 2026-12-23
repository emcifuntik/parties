//! A Depot in memory, and requests to it. The platform is [`memory`]; how
//! requests run beside each other is [`running`].

mod memory;
mod running;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use parties_update::release_files::package_name;
use parties_update::{
    Channel, Manifest, Package, ReleaseSecret, SignedAt, Version, hex, parse_version,
};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::answer::{Answer, Body};
use crate::config::Config;
use crate::token::KeyMemory;
use crate::{Depot, Headers, Request};

pub use memory::{ACCESS_KEY, Call, GITHUB_KEY, KV_LAG, Memory};
pub use running::{Steps, finish, interleave};

pub const NOW: u64 = 1_800_000_000;
pub const ADDRESS: &str = "https://depot.example.org";
pub const ISSUER: &str = "https://issuer.example.org";
pub const TEAM: &str = "https://team.example.org";
pub const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

/// The claims of a token of a good run.
pub fn github_claims() -> Value {
    json!({
        "iss": ISSUER, "aud": ADDRESS, "exp": NOW + 300, "nbf": NOW - 10, "iat": NOW,
        "repository": "octo/parties", "repository_id": "74", "event_name": "workflow_dispatch",
        "environment": "release", "ref": "refs/heads/main", "sha": COMMIT, "run_number": "12",
        "workflow_ref": "octo/parties/.github/workflows/release.yml@refs/heads/main",
        "actor": "somebody",
    })
}

/// The claims of a token of Access.
pub fn access_claims() -> Value {
    json!({
        "iss": TEAM, "aud": ["depot"], "exp": NOW + 300, "nbf": NOW - 10,
        "email": "somebody@example.org",
    })
}

/// A token with these claims.
pub fn token(header: &Value, claims: &Value, key_name: &str) -> String {
    let part = |value: &Value| URL_SAFE_NO_PAD.encode(value.to_string());
    let message = format!("{}.{}", part(header), part(claims));
    let signature = memory::sign_with(&memory::key(key_name), message.as_bytes());
    format!("{message}.{}", URL_SAFE_NO_PAD.encode(signature))
}

pub fn github_token(claims: &Value) -> String {
    token(
        &json!({"alg": "RS256", "kid": GITHUB_KEY}),
        claims,
        GITHUB_KEY,
    )
}

pub fn access_token(claims: &Value) -> String {
    token(
        &json!({"alg": "RS256", "kid": ACCESS_KEY}),
        claims,
        ACCESS_KEY,
    )
}

/// The release key of the tests.
pub fn secret() -> ReleaseSecret {
    secret_of(7)
}

/// Another one for every number.
pub fn secret_of(number: u8) -> ReleaseSecret {
    let digits = hex::encode(&[number; 32]);
    ReleaseSecret::from_file(&format!(
        "PARTIES-RELEASE-KEY 1
{digits}
"
    ))
    .expect("a key")
}

pub fn release_key_text() -> String {
    secret().public().to_string()
}

pub fn channel(name: &str) -> Channel {
    Channel::parse(name).expect("a channel")
}

pub fn version(text: &str) -> Version {
    parse_version(text).expect("a version")
}

/// The name of a package.
pub fn package(of: &str, platform: &str) -> String {
    package_name(&version(of), platform).expect("a platform")
}

/// The packages these files make.
pub fn packages(of: &str, files: &[(&str, &[u8])]) -> Vec<Package> {
    let package = |(platform, bytes): &(&str, &[u8])| Package {
        platform: (*platform).to_owned(),
        size: bytes.len() as u64,
        sha256: Sha256::digest(bytes).into(),
        name: package(of, platform),
    };
    files.iter().map(package).collect()
}

/// A manifest, signed on the 22nd of December at `minute` past ten.
pub fn manifest(name: &str, of: &str, minute: u8, rollout: u8, packages: Vec<Package>) -> Manifest {
    let signed = format!("2026-12-22T10:{minute:02}:00Z");
    Manifest {
        channel: channel(name),
        signed: SignedAt::parse(&signed).expect("a moment"),
        version: version(of),
        data: 1,
        rollout,
        packages,
    }
}

pub fn config() -> Config {
    Config::read(|name| {
        let key = release_key_text();
        let value = match name {
            "ADDRESS" => ADDRESS,
            "RELEASE_KEY" => &key,
            "GITHUB_ISSUER" => ISSUER,
            "GITHUB_REPOSITORY" => "octo/parties",
            "GITHUB_REPOSITORY_ID" => "74",
            "GITHUB_WORKFLOW" => ".github/workflows/release.yml",
            "GITHUB_BRANCHES" => "main,next",
            "ACCESS_TEAM" => TEAM,
            "ACCESS_AUDIENCE" => "depot",
            other => panic!("no variable {other}"),
        };
        Some(value.to_owned())
    })
}

/// A Depot in memory.
pub struct Trial {
    pub world: Memory,
    pub config: Config,
    pub keys: KeyMemory,
}

/// What a request came to, for a test to compare.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Got {
    pub status: u16,
    pub body: Vec<u8>,
    pub answer: Answer<()>,
}

impl Got {
    pub fn text(&self) -> &str {
        core::str::from_utf8(&self.body).expect("text")
    }

    pub fn header(&self, name: &str) -> &str {
        self.answer.header(name).unwrap_or_default()
    }
}

impl Trial {
    pub fn new() -> Self {
        Self {
            world: Memory::default(),
            config: config(),
            keys: KeyMemory::default(),
        }
    }

    pub async fn send(&self, method: &str, path: &str, headers: Headers, body: &[u8]) -> Got {
        let depot = Depot {
            world: &self.world,
            config: &self.config,
            keys: &self.keys,
        };
        let request = Request {
            method,
            path,
            has_query: false,
            headers,
            body: body.to_vec(),
        };
        let Answer {
            status,
            headers,
            body,
        } = depot.answer(request).await;
        let body = match body {
            Body::Empty => Vec::new(),
            Body::Bytes(bytes) | Body::File(bytes) => bytes,
        };
        Got {
            status,
            body,
            answer: Answer {
                status,
                headers,
                body: Body::Empty,
            },
        }
    }

    pub fn get(&self, path: &str) -> Got {
        finish(self.send("GET", path, Headers::default(), &[]))
    }

    /// Asks through the cache, as everybody does.
    pub async fn visiting(&self, path: &str) -> Got {
        if let Some(got) = self.world.cached(path) {
            return got;
        }
        let got = self.send("GET", path, Headers::default(), &[]).await;
        if got.status >= 500
            && let Some(old) = self.world.stale(path)
        {
            return old;
        }
        self.world.cache(path, &got);
        got
    }

    /// The same at one moment.
    pub fn visit(&self, path: &str) -> Got {
        finish(self.visiting(path))
    }

    pub async fn uploading(&self, name: &str, file: &str, bytes: &[u8]) -> Got {
        let path = format!("/client/{name}/{file}");
        self.send("PUT", &path, upload_headers(bytes), bytes).await
    }

    pub fn upload(&self, name: &str, file: &str, bytes: &[u8]) -> Got {
        finish(self.uploading(name, file, bytes))
    }

    pub async fn putting(&self, name: &str, manifest: &[u8]) -> Got {
        self.putting_as(name, manifest, None).await
    }

    /// Brings a manifest, with a token or without.
    pub async fn putting_as(&self, name: &str, manifest: &[u8], token: Option<String>) -> Got {
        let headers = Headers {
            authorization: token.map(|token| format!("Bearer {token}")),
            content_length: Some(manifest.len().to_string()),
            ..Headers::default()
        };
        let path = format!("/client/{name}/manifest");
        self.send("PUT", &path, headers, manifest).await
    }

    pub async fn publishing(&self, manifest: &Manifest) -> Got {
        let sealed = manifest.seal(&secret()).expect("sealed");
        self.putting(manifest.channel.as_str(), &sealed).await
    }

    pub fn publish(&self, manifest: &Manifest) -> Got {
        finish(self.publishing(manifest))
    }

    /// Publishes as the release workflow does: it says who it is as well.
    pub fn publish_as(&self, manifest: &Manifest, token: String) -> Got {
        let sealed = manifest.seal(&secret()).expect("sealed");
        finish(self.putting_as(manifest.channel.as_str(), &sealed, Some(token)))
    }

    /// Uploads a release with one package and publishes it.
    pub fn release(&self, name: &str, of: &str, minute: u8, rollout: u8) -> Manifest {
        let bytes = format!("{name} {of}").into_bytes();
        let files: &[(&str, &[u8])] = &[("windows-x86_64", &bytes)];
        let uploaded = self.upload(name, &package(of, "windows-x86_64"), &bytes);
        assert!(matches!(uploaded.status, 200 | 201), "{uploaded:?}");
        let manifest = manifest(name, of, minute, rollout, packages(of, files));
        let published = self.publish(&manifest);
        assert_eq!(published.status, 201, "{published:?}");
        manifest
    }

    pub async fn deleting(&self, name: &str) -> Got {
        let path = format!("/admin/channels/{name}");
        self.send("DELETE", &path, delete_headers(), &[]).await
    }

    pub fn delete(&self, name: &str) -> Got {
        finish(self.deleting(name))
    }
}

pub fn upload_headers(bytes: &[u8]) -> Headers {
    Headers {
        authorization: Some(format!("Bearer {}", github_token(&github_claims()))),
        content_length: Some(bytes.len().to_string()),
        sha256: Some(hex::encode(&Sha256::digest(bytes))),
        ..Headers::default()
    }
}

pub fn delete_headers() -> Headers {
    Headers {
        access: Some(access_token(&access_claims())),
        origin: Some(ADDRESS.to_owned()),
        fetch_site: Some("same-origin".to_owned()),
        ..Headers::default()
    }
}
