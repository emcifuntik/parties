//! A platform in memory, and requests to a Depot on it.
//!
//! Every call of the platform waits once before it does anything, so that a
//! test can let two requests run into each other in any order.

use core::cell::{Cell, RefCell};
use core::future::Future;
use core::pin::{Pin, pin};
use core::task::{Context, Poll, Waker};
use std::collections::BTreeMap;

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
use crate::world::{
    Copies, Listed, Outside, Page, RsaKey, Shelf, Small, Stored, Trouble, When, World,
};
use crate::{Depot, Headers, Request};

pub const NOW: u64 = 1_800_000_000;
pub const ADDRESS: &str = "https://depot.example.org";
pub const ISSUER: &str = "https://issuer.example.org";
pub const TEAM: &str = "https://team.example.org";
pub const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

#[derive(Clone)]
struct Object {
    bytes: Vec<u8>,
    summary: String,
    etag: String,
}

/// What a call of the platform was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Call {
    Read,
    Write,
    Store,
    Size,
    Open,
    List,
    Remove,
    Copy,
    PutCopy,
    RemoveCopy,
    Purge,
    Keys,
    Verify,
    Whole,
}

#[derive(Default)]
pub struct Memory {
    objects: RefCell<BTreeMap<String, Object>>,
    pub copies: RefCell<BTreeMap<String, Vec<u8>>>,
    pub purged: RefCell<Vec<String>>,
    pub lines: RefCell<Vec<String>>,
    pub calls: RefCell<Vec<Call>>,
    /// Which calls fail from now on, and after how many that work.
    pub fails: RefCell<Vec<(Call, usize)>>,
    pub now: Cell<u64>,
    counter: Cell<u64>,
}

/// Lets the other request go on once.
async fn turn() {
    let mut waited = false;
    core::future::poll_fn(|_| {
        if waited {
            return Poll::Ready(());
        }
        waited = true;
        Poll::Pending
    })
    .await;
}

impl Memory {
    async fn called(&self, call: Call) -> Result<(), Trouble> {
        turn().await;
        self.calls.borrow_mut().push(call);
        for (failing, left) in self.fails.borrow_mut().iter_mut() {
            if *failing == call {
                if *left == 0 {
                    return Err(Trouble);
                }
                *left -= 1;
            }
        }
        Ok(())
    }

    fn next(&self) -> u64 {
        self.counter.set(self.counter.get() + 1);
        self.counter.get()
    }

    /// The keys of everything in R2 that starts with `prefix`.
    pub fn keys(&self, prefix: &str) -> Vec<String> {
        let objects = self.objects.borrow();
        let keys = objects.keys().filter(|key| key.starts_with(prefix));
        keys.cloned().collect()
    }

    /// Everything in R2, to compare.
    pub fn everything(&self) -> Vec<(String, Vec<u8>)> {
        let objects = self.objects.borrow();
        let all = objects.iter();
        all.map(|(key, object)| (key.clone(), object.bytes.clone()))
            .collect()
    }

    /// Puts an object there, past Depot.
    pub fn place(&self, key: &str, bytes: &[u8], summary: &str) {
        let object = Object {
            bytes: bytes.to_vec(),
            summary: summary.to_owned(),
            etag: format!("etag-{}", self.next()),
        };
        self.objects.borrow_mut().insert(key.to_owned(), object);
    }
}

impl Shelf for Memory {
    type Upload = Vec<u8>;
    type File = Vec<u8>;

    async fn read(&self, key: &str) -> Result<Option<Small>, Trouble> {
        self.called(Call::Read).await?;
        let objects = self.objects.borrow();
        Ok(objects.get(key).map(|object| Small {
            bytes: object.bytes.clone(),
            etag: object.etag.clone(),
        }))
    }

    async fn write(
        &self,
        key: &str,
        bytes: &[u8],
        summary: &str,
        when: &When,
    ) -> Result<bool, Trouble> {
        self.called(Call::Write).await?;
        let etag = self
            .objects
            .borrow()
            .get(key)
            .map(|object| object.etag.clone());
        let holds = match when {
            When::New => etag.is_none(),
            When::Unchanged(read) => etag.as_ref() == Some(read),
        };
        if holds {
            self.place(key, bytes, summary);
        }
        Ok(holds)
    }

    async fn store(&self, key: &str, body: Vec<u8>, sha256: &[u8; 32]) -> Result<Stored, Trouble> {
        self.called(Call::Store).await?;
        if Sha256::digest(&body)[..] != sha256[..] {
            return Ok(Stored::OtherDigest);
        }
        assert!(self.keys(key).is_empty(), "a new name was had before");
        self.place(key, &body, "");
        Ok(Stored::Whole)
    }

    async fn size(&self, key: &str) -> Result<Option<u64>, Trouble> {
        self.called(Call::Size).await?;
        let objects = self.objects.borrow();
        Ok(objects.get(key).map(|object| object.bytes.len() as u64))
    }

    async fn open(&self, key: &str) -> Result<Option<Vec<u8>>, Trouble> {
        self.called(Call::Open).await?;
        let objects = self.objects.borrow();
        Ok(objects.get(key).map(|object| object.bytes.clone()))
    }

    async fn list(&self, prefix: &str, from: Option<&str>, limit: u32) -> Result<Page, Trouble> {
        self.called(Call::List).await?;
        assert!(limit <= crate::world::MAX_LISTED);
        let objects = self.objects.borrow();
        let mut rest = objects
            .iter()
            .filter(|(key, _)| key.starts_with(prefix))
            .filter(|(key, _)| from.is_none_or(|from| key.as_str() >= from));
        let listed = |(key, object): (&String, &Object)| Listed {
            key: key.clone(),
            size: object.bytes.len() as u64,
            summary: Some(object.summary.clone()),
        };
        Ok(Page {
            objects: rest.by_ref().take(limit as usize).map(listed).collect(),
            next: rest.next().map(|(key, _)| key.clone()),
        })
    }

    async fn remove(&self, keys: &[String]) -> Result<(), Trouble> {
        self.called(Call::Remove).await?;
        assert!(keys.len() <= crate::world::MAX_LISTED as usize);
        for key in keys {
            self.objects.borrow_mut().remove(key);
        }
        Ok(())
    }
}

impl Copies for Memory {
    async fn copy(&self, key: &str) -> Result<Option<Vec<u8>>, Trouble> {
        self.called(Call::Copy).await?;
        Ok(self.copies.borrow().get(key).cloned())
    }

    async fn put_copy(&self, key: &str, bytes: &[u8]) -> Result<(), Trouble> {
        self.called(Call::PutCopy).await?;
        self.copies
            .borrow_mut()
            .insert(key.to_owned(), bytes.to_vec());
        Ok(())
    }

    async fn remove_copy(&self, key: &str) -> Result<(), Trouble> {
        self.called(Call::RemoveCopy).await?;
        self.copies.borrow_mut().remove(key);
        Ok(())
    }
}

/// A key of the tests by its name. Its "signature" is a digest with it.
fn key(name: &str) -> RsaKey {
    RsaKey {
        n: name.repeat(400).chars().take(400).collect(),
        e: "AQAB".to_owned(),
    }
}

fn sign_with(key: &RsaKey, message: &[u8]) -> Vec<u8> {
    Sha256::digest([key.n.as_bytes(), message].concat()).to_vec()
}

/// The names of the keys GitHub and Access have here.
pub const GITHUB_KEY: &str = "github";
pub const ACCESS_KEY: &str = "access";

impl Outside for Memory {
    fn now(&self) -> u64 {
        NOW + self.now.get()
    }

    fn new_name(&self) -> Result<String, Trouble> {
        Ok(format!("n{}", self.next()))
    }

    async fn purge(&self, paths: &[String]) -> bool {
        if self.called(Call::Purge).await.is_err() {
            return false;
        }
        self.purged.borrow_mut().extend_from_slice(paths);
        true
    }

    async fn fetch_keys(&self, address: &str) -> Result<Vec<u8>, Trouble> {
        self.called(Call::Keys).await?;
        let name = match address {
            "https://issuer.example.org/.well-known/jwks" => GITHUB_KEY,
            "https://team.example.org/cdn-cgi/access/certs" => ACCESS_KEY,
            other => panic!("nobody has keys at {other}"),
        };
        let RsaKey { n, e } = key(name);
        let list = json!({"keys": [{"kid": name, "kty": "RSA", "alg": "RS256", "n": n, "e": e}]});
        Ok(list.to_string().into_bytes())
    }

    async fn verify(&self, key: &RsaKey, message: &[u8], sig: &[u8]) -> Result<bool, Trouble> {
        self.called(Call::Verify).await?;
        Ok(sign_with(key, message) == sig)
    }

    fn log(&self, line: &str) {
        self.lines.borrow_mut().push(line.to_owned());
    }
}

impl World for Memory {
    async fn whole(&self, body: Vec<u8>) -> Result<Vec<u8>, Trouble> {
        self.called(Call::Whole).await?;
        Ok(body)
    }
}

/// Runs a future to its end.
pub fn finish<T>(future: impl Future<Output = T>) -> T {
    let mut future = pin!(future);
    let mut context = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(value) = future.as_mut().poll(&mut context) {
            return value;
        }
    }
}

/// Runs two futures: `first_goes(step)` says which of them goes on.
pub fn interleave<A, B>(
    one: impl Future<Output = A>,
    other: impl Future<Output = B>,
    first_goes: impl Fn(usize) -> bool,
) -> (A, B) {
    fn go<T>(future: Pin<&mut impl Future<Output = T>>, value: &mut Option<T>) {
        if value.is_none()
            && let Poll::Ready(ready) = future.poll(&mut Context::from_waker(Waker::noop()))
        {
            *value = Some(ready);
        }
    }
    let (mut one, mut other) = (pin!(one), pin!(other));
    let (mut a, mut b) = (None, None);
    for step in 0.. {
        if (first_goes(step) || b.is_some()) && a.is_none() {
            go(one.as_mut(), &mut a);
        } else {
            go(other.as_mut(), &mut b);
        }
        if a.is_some() && b.is_some() {
            break;
        }
    }
    (a.expect("done"), b.expect("done"))
}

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
    let signature = sign_with(&key(key_name), message.as_bytes());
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
#[derive(Debug, PartialEq, Eq)]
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

    pub async fn uploading(&self, name: &str, file: &str, bytes: &[u8]) -> Got {
        let path = format!("/client/{name}/{file}");
        self.send("PUT", &path, upload_headers(bytes), bytes).await
    }

    pub fn upload(&self, name: &str, file: &str, bytes: &[u8]) -> Got {
        finish(self.uploading(name, file, bytes))
    }

    pub async fn putting(&self, name: &str, manifest: &[u8]) -> Got {
        let headers = Headers {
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
