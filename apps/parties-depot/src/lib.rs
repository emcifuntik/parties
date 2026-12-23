//! Depot: the service the updates of the client come from
//! (`docs/rust-rewrite/17-depot.md`).
//!
//! It is a Worker of Cloudflare in front of R2 and KV, and the feed of
//! `parties_update` ([`parties_update::feed::FeedFile`]) at `/client`.
//! **Nobody has to trust it:** clients go by the signature of the release
//! key, which never comes here, and there is no secret here at all.
//!
//! | Module | What it holds |
//! |---|---|
//! | [`route`] | What a request asks for |
//! | [`read`] | The feed: features, manifests, files, releases |
//! | [`upload`] | A run of the release workflow brings a file |
//! | [`publish`] | Whoever has the release key brings a manifest |
//! | [`admin`] | The page for managing channels |
//! | [`delete`] | A person who came through Cloudflare Access deletes a feature |
//! | [`token`], [`rules`] | The signed tokens of the first and the last |
//! | [`record`] | What is kept in R2 |
//! | [`copies`] | What follows a change: the copies in KV, the cache |
//! | [`config`], [`answer`] | What the operator sets; what is answered |
//! | [`world`] | What is needed of the platform |
//! | `cloudflare` | The platform. Only there in a build for WebAssembly |
//!
//! Everything but the last decides and is tested natively.

pub mod admin;
pub mod answer;
#[cfg(target_family = "wasm")]
mod cloudflare;
pub mod config;
pub mod copies;
pub mod delete;
pub mod publish;
pub mod read;
pub mod record;
pub mod route;
pub mod rules;
#[cfg(test)]
mod testing;
pub mod token;
pub mod upload;
pub mod world;

use answer::{Answer, Body, Keep, Refusal};
use config::{Config, Setting};
use parties_update::Channel;
use record::{ChannelRecord, channel_key};
use route::Route;
use rules::Rules;
use token::{KeyMemory, Lookup, Token, TokenError, read_keys};
use world::{Trouble, When, World};

/// A request.
#[derive(Debug)]
pub struct Request<'r, U> {
    /// The method.
    pub method: &'r str,
    /// The path as it was sent, not decoded.
    pub path: &'r str,
    /// Whether a query came after it.
    pub has_query: bool,
    /// The headers Depot looks at.
    pub headers: Headers,
    /// The body.
    pub body: U,
}

/// The headers Depot looks at.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Headers {
    /// `Authorization`: the token of a run.
    pub authorization: Option<String>,
    /// `Content-Length`.
    pub content_length: Option<String>,
    /// [`SHA256_HEADER`]: the digest of what is uploaded.
    pub sha256: Option<String>,
    /// `Cf-Access-Jwt-Assertion`: the token of Cloudflare Access.
    pub access: Option<String>,
    /// `Origin`: the page a request comes from.
    pub origin: Option<String>,
    /// `Sec-Fetch-Site`: whether that page is of the same address.
    pub fetch_site: Option<String>,
}

impl Headers {
    /// The length of the body.
    fn length(&self) -> Option<u64> {
        let length = self.content_length.as_deref()?;
        let is_number = length.bytes().all(|byte| byte.is_ascii_digit());
        length.parse().ok().filter(|_| is_number)
    }
}

/// The header with the SHA-256 of a file, in hexadecimal: whoever uploads
/// names it, and whoever downloads reads it.
pub const SHA256_HEADER: &str = "Parties-Sha256";

/// How often a request looks whether another one has fetched the keys of an
/// issuer: about five seconds.
const MAX_PAUSES: usize = 50;

/// Depot.
#[derive(Debug)]
pub struct Depot<'a, W> {
    /// The platform.
    pub world: &'a W,
    /// What the operator set.
    pub config: &'a Config,
    /// The keys of the issuers of tokens.
    pub keys: &'a KeyMemory,
}

/// What a request comes to.
pub type Outcome<W> = Result<Answer<<W as world::Shelf>::File>, Refusal>;

/// A channel as it was read.
#[derive(Clone, Debug)]
pub struct ReadChannel {
    /// The record.
    pub record: ChannelRecord,
    /// Its ETag.
    pub etag: String,
}

impl<W: World> Depot<'_, W> {
    /// Answers a request. Never fails, whatever came.
    pub async fn answer(&self, request: Request<'_, W::Upload>) -> Answer<W::File> {
        let is_head = request.method == "HEAD";
        let is_admin = route::is_admin(request.path);
        let mut answer = match self.outcome(request).await {
            Ok(answer) => answer,
            Err(refusal) => refusal.into_answer(),
        };
        if is_head {
            answer.body = Body::Empty;
        }
        if is_admin {
            answer = answer.kept(Keep::Private);
        }
        answer
    }

    async fn outcome(&self, request: Request<'_, W::Upload>) -> Outcome<W> {
        let Request { headers, body, .. } = request;
        match route::route(request.method, request.path, request.has_query)? {
            Route::Root => {
                let text = "Depot: the updates of Parties are here";
                Ok(Answer::text(200, Keep::QuarterHour, text))
            }
            Route::Features => self.features().await,
            Route::Manifest(channel) => self.manifest(&channel).await,
            Route::File(channel, name) => self.file(&channel, name, request.method == "HEAD").await,
            Route::Releases(channel) => self.releases(&channel).await,
            Route::Latest(channel, platform) => self.latest(&channel, platform).await,
            Route::Upload(channel, name) => self.upload(&channel, name, &headers, body).await,
            Route::Publish(channel) => self.publish(&channel, &headers, body).await,
            Route::Admin => self.admin(&headers).await,
            Route::Delete(channel) => self.delete(&channel, &headers).await,
        }
    }

    /// A setting this request needs.
    fn needs<'s, T>(&self, setting: &'s Setting<T>) -> Result<&'s T, Refusal> {
        setting.as_ref().map_err(|unset| {
            let line = format!("the variable {} is missing or malformed", unset.0);
            self.world.log(&line);
            Refusal::unavailable("this Depot is not set up for that")
        })
    }

    /// Reads the record of a channel. `None` when there never was one.
    async fn read_channel(&self, channel: &Channel) -> Result<Option<ReadChannel>, Trouble> {
        let Some(small) = self.world.read(&channel_key(channel)).await? else {
            return Ok(None);
        };
        let record = self.parse(&channel_key(channel), &small.bytes)?;
        Ok(Some(ReadChannel {
            record,
            etag: small.etag,
        }))
    }

    /// Writes the record of a channel, if it is still what was read, and
    /// returns its ETag.
    async fn write_channel(
        &self,
        channel: &Channel,
        record: &ChannelRecord,
        when: &When,
    ) -> Result<Option<String>, Trouble> {
        let text = self.write_out(record)?;
        let summary = self.write_out(&record.summary())?;
        let key = channel_key(channel);
        self.world
            .write(&key, text.as_bytes(), &summary, when)
            .await
    }

    /// Reads a record of our own.
    fn parse<T: serde::de::DeserializeOwned>(&self, key: &str, text: &[u8]) -> Result<T, Trouble> {
        serde_json::from_slice(text).map_err(|error| {
            self.world.log(&format!("{key} is malformed: {error}"));
            Trouble
        })
    }

    fn write_out(&self, value: &impl serde::Serialize) -> Result<String, Trouble> {
        serde_json::to_string(value).map_err(|error| {
            self.world
                .log(&format!("a record cannot be written: {error}"));
            Trouble
        })
    }

    /// Who sent `token`, by `rules`.
    async fn admit<R: Rules>(&self, token: &str, rules: &R) -> Result<R::Sender, Refusal> {
        let refused = |error: TokenError| Refusal::forbidden(error.to_string());
        let token = Token::read(token).map_err(refused)?;
        let now = self.world.now();
        let sender = rules.check(&token.claims, now).map_err(refused)?;
        let address = rules.keys_address();
        let mut pauses = 0;
        let key = loop {
            match self.keys.look(&address, &token.key_name, now) {
                Lookup::Key(key) => break key,
                Lookup::Ask => {
                    let fetched = self.world.fetch_keys(&address).await;
                    let keys = fetched.ok().and_then(|file| read_keys(&file));
                    self.keys.keep(&address, keys, now);
                }
                Lookup::Wait if pauses < MAX_PAUSES => {
                    pauses += 1;
                    self.world.pause().await;
                }
                Lookup::Unknown => return Err(refused(TokenError::UnknownKey)),
                Lookup::Wait | Lookup::NotReached => {
                    let text = "the keys of the issuer of the token could not be read: try again";
                    return Err(Refusal::unavailable(text));
                }
            }
        };
        let world = self.world;
        if !world.verify(&key, token.message, &token.signature).await? {
            return Err(refused(TokenError::Signature));
        }
        Ok(sender)
    }
}

#[cfg(test)]
mod tests;
