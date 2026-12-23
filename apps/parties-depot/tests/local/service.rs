//! Depot running locally, and what stands in for GitHub, for Cloudflare
//! Access and for the release command.

use std::io::{BufRead, BufReader, Read, Write as _};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parties_update::feed::{Feed, FeedError, FeedFile};
use parties_update::release_files::package_name;
use parties_update::{Channel, Manifest, Package, ReleaseSecret, SignedAt, hex, parse_version};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use ureq::http::{HeaderMap, Request};

/// The one all the tests share: each has channels of its own.
static DEPOT: LazyLock<Depot> = LazyLock::new(Depot::start);

pub fn depot() -> &'static Depot {
    &DEPOT
}

/// Depot, and the program it runs in.
pub struct Depot {
    /// `http://127.0.0.1:<port>`.
    pub address: String,
    issuers: String,
    agent: ureq::Agent,
    /// The program ends when its input does, so when the tests do.
    signer: Mutex<(ChildStdin, BufReader<ChildStdout>)>,
    _program: Child,
}

/// What came back.
#[derive(Debug)]
pub struct Got {
    pub status: u16,
    headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Got {
    pub fn text(&self) -> &str {
        core::str::from_utf8(&self.body).expect("text")
    }

    pub fn header(&self, name: &str) -> &str {
        let value = self.headers.get(name);
        value.map_or("", |value| value.to_str().expect("ASCII"))
    }
}

impl Depot {
    fn start() -> Self {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR"));
        let storage = Path::new(env!("CARGO_TARGET_TMPDIR")).join("depot");
        if storage.exists() {
            std::fs::remove_dir_all(&storage).expect("what the tests left before");
        }
        let mut program = Command::new("node")
            .arg("tests/local/service.mjs")
            .arg(&storage)
            .current_dir(folder)
            .env("RELEASE_KEY", secret().public().to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("node, from https://nodejs.org, has to be on PATH");
        let input = program.stdin.take().expect("its input");
        let mut output = BufReader::new(program.stdout.take().expect("its output"));
        let ready = next(&mut output);
        if let Some(tools) = ready["missing"].as_array() {
            let tools: Vec<&str> = tools.iter().filter_map(Value::as_str).collect();
            panic!("these tests need more tools:\n  {}", tools.join("\n  "));
        }
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(60)))
            .build();
        Self {
            address: ready["address"].as_str().expect("the address").to_owned(),
            issuers: ready["issuers"].as_str().expect("the issuers").to_owned(),
            agent: agent.into(),
            signer: Mutex::new((input, output)),
            _program: program,
        }
    }

    pub fn send(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, String)],
        body: Option<&[u8]>,
    ) -> Got {
        let mut request = Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.address));
        for (name, value) in headers {
            request = request.header(*name, value);
        }
        let answer = match body {
            Some(body) => self.agent.run(request.body(body).expect("a request")),
            None => self.agent.run(request.body(()).expect("a request")),
        };
        let mut answer = answer.expect("an answer");
        Got {
            status: answer.status().as_u16(),
            headers: answer.headers().clone(),
            body: answer.body_mut().read_to_vec().expect("the body"),
        }
    }

    pub fn get(&self, path: &str) -> Got {
        self.send("GET", path, &[], None)
    }

    /// Uploads a file as a run of the workflow, with its digest.
    pub fn upload(&self, channel: &str, name: &str, bytes: &[u8]) -> Got {
        self.upload_as(channel, name, bytes, &digest(bytes))
    }

    pub fn upload_as(&self, channel: &str, name: &str, bytes: &[u8], sha256: &str) -> Got {
        let token = self.token("github", &github_claims());
        let headers = [
            ("Authorization", format!("Bearer {token}")),
            ("Parties-Sha256", sha256.to_owned()),
        ];
        let path = format!("/client/{channel}/{name}");
        self.send("PUT", &path, &headers, Some(bytes))
    }

    pub fn publish(&self, channel: &str, manifest: &Manifest) -> Got {
        let sealed = manifest.seal(&secret()).expect("sealed");
        let path = format!("/client/{channel}/manifest");
        self.send("PUT", &path, &[], Some(&sealed))
    }

    /// Asks to delete a channel, from a page of `origin`.
    pub fn delete(&self, channel: &str, token: Option<&str>, origin: &str) -> Got {
        let mut headers = vec![("Origin", origin.to_owned())];
        headers.extend(token.map(|token| ("Cf-Access-Jwt-Assertion", token.to_owned())));
        let path = format!("/admin/channels/{channel}");
        self.send("DELETE", &path, &headers, None)
    }

    /// A token of `issuer`: `github` or `access`.
    pub fn token(&self, issuer: &str, claims: &Value) -> String {
        self.token_named(issuer, issuer, claims)
    }

    /// A token that says it is signed by the key `named`, and is by `key`.
    pub fn token_named(&self, named: &str, key: &str, claims: &Value) -> String {
        let mut claims = claims.clone();
        claims["iss"] = json!(self.issuers);
        if named == "github" {
            claims["aud"] = json!(self.address);
        }
        let header = json!({"alg": "RS256", "kid": named, "typ": "JWT"});
        let line = json!({"key": key, "header": header, "claims": claims});
        let mut signer = self.signer.lock().expect("the signer");
        writeln!(signer.0, "{line}").expect("asked");
        let token = &next(&mut signer.1)["token"];
        token.as_str().expect("a token").to_owned()
    }
}

/// The feed as the client reads it, but without TLS: the client's own takes
/// nothing but `https`.
impl Feed for Depot {
    fn open(&self, file: FeedFile<'_>) -> Result<Box<dyn Read + Send>, FeedError> {
        let path = file.path().ok_or(FeedError::Name)?;
        let answer = self.agent.get(format!("{}/client/{path}", self.address));
        let answer = answer
            .call()
            .map_err(|error| FeedError::Unreachable(error.to_string()))?;
        match answer.status().as_u16() {
            200 => Ok(Box::new(answer.into_body().into_reader())),
            status => Err(FeedError::Status(status)),
        }
    }
}

/// The next line the program writes.
fn next(output: &mut impl BufRead) -> Value {
    let mut line = String::new();
    output.read_line(&mut line).expect("a line");
    assert!(
        !line.is_empty(),
        "node ended: why is in what it wrote above"
    );
    serde_json::from_str(&line).expect("a line of JSON")
}

fn now() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.expect("a clock").as_secs()
}

pub fn github_claims() -> Value {
    json!({
        "exp": now() + 300, "nbf": now() - 10, "repository": "octo/parties",
        "repository_id": "74", "event_name": "workflow_dispatch", "environment": "release",
        "ref": "refs/heads/main", "sha": "0123456789abcdef0123456789abcdef01234567",
        "run_number": "12",
        "workflow_ref": "octo/parties/.github/workflows/release.yml@refs/heads/main",
    })
}

pub fn access_claims() -> Value {
    json!({"aud": ["depot"], "exp": now() + 300, "nbf": now() - 10})
}

/// The release key of the tests.
pub fn secret() -> ReleaseSecret {
    let digits = "07".repeat(32);
    ReleaseSecret::from_file(&format!("PARTIES-RELEASE-KEY 1\n{digits}\n")).expect("a key")
}

pub fn digest(bytes: &[u8]) -> String {
    hex::encode(&Sha256::digest(bytes))
}

pub fn package(version: &str, platform: &str) -> String {
    let version = parse_version(version).expect("a version");
    package_name(&version, platform).expect("a platform")
}

/// A manifest signed at `minute` past ten.
pub fn manifest(channel: &str, version: &str, minute: u8, files: &[(&str, Vec<u8>)]) -> Manifest {
    let mut packages: Vec<Package> = files
        .iter()
        .map(|(platform, bytes)| Package {
            platform: (*platform).to_owned(),
            size: bytes.len() as u64,
            sha256: Sha256::digest(bytes).into(),
            name: package(version, platform),
        })
        .collect();
    packages.sort_by(|one, other| one.platform.cmp(&other.platform));
    Manifest {
        channel: Channel::parse(channel).expect("a channel"),
        signed: SignedAt::parse(&format!("2026-12-22T10:{minute:02}:00Z")).expect("a moment"),
        version: parse_version(version).expect("a version"),
        data: 1,
        rollout: 100,
        packages,
    }
}
