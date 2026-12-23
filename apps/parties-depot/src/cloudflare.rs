//! The platform: a Worker of Cloudflare. It hands a request to
//! [`Depot`] and does what that asks for; it decides nothing.

mod js;

use core::fmt::Display;
use core::time::Duration;
use std::rc::Rc;

use worker::kv::KvStore;
use worker::wasm_bindgen::JsValue;
use worker::{
    Bucket, Conditional, Context, Date, Delay, Env, Fetch, Method, Request, RequestInit,
    RequestRedirect, Response, ResponseBody, ResponseBuilder, Result, console_error, console_log,
    event,
};

use crate::answer::{Answer, Body};
use crate::config::Config;
use crate::token::KeyMemory;
use crate::world::{
    Copies, Detail, Listed, Outside, Page, RsaKey, Shelf, Small, Stored, Trouble, When, World,
};
use crate::{Depot, Headers, SHA256_HEADER, route};

/// The binding of the bucket.
const BUCKET: &str = "SHELF";
/// The binding of the copies.
const COPIES: &str = "COPIES";
/// The field of an object of R2 that holds the summary.
const SUMMARY: &str = "summary";

/// How long a place on the network keeps a copy it read, in seconds: the
/// least there can be.
const COPY_CACHE: u64 = 30;
/// One key of R2 and of KV can be written once in a second.
const AGAIN_AFTER: Duration = Duration::from_millis(1100);
/// A pause: [`Outside::pause`].
const PAUSE: Duration = Duration::from_millis(100);

/// What R2 says about bytes with another digest.
const OTHER_DIGEST: &str = "(10037)";

thread_local! {
    /// The keys of GitHub and of Access, for as long as this instance runs.
    static KEYS: Rc<KeyMemory> = Rc::default();
}

#[event(fetch)]
async fn fetch(request: Request, env: Env, context: Context) -> Result<Response> {
    let config = Config::read(|name| env.var(name).ok().map(|value| value.to_string()));
    let platform = JsValue::from(context.as_ref());
    let world = Cloudflare {
        bucket: env.bucket(BUCKET)?,
        copies: env.kv(COPIES)?,
        context,
    };
    let header = |name| request.headers().get(name).ok().flatten();
    let headers = Headers {
        authorization: header("Authorization"),
        content_length: header("Content-Length"),
        sha256: header(SHA256_HEADER),
        access: header("Cf-Access-Jwt-Assertion"),
        origin: header("Origin"),
        fetch_site: header("Sec-Fetch-Site"),
        upgrade: header("Upgrade"),
    };
    let (method, path) = (request.method(), request.path());
    let has_query = request.inner().url().contains('?');
    let is_finished_anyway = route::is_finished_anyway(method.as_ref(), &path);
    let work = async move {
        let keys = KEYS.with(Rc::clone);
        let depot = Depot {
            world: &world,
            config: &config,
            keys: &keys,
        };
        let answer = depot.answer(crate::Request {
            method: method.as_ref(),
            path: &path,
            has_query,
            headers,
            body: request,
        });
        respond(answer.await)
    };
    if is_finished_anyway {
        js::to_its_end(&platform, work).await
    } else {
        work.await
    }
}

fn respond(answer: Answer<ResponseBody>) -> Result<Response> {
    let mut builder = ResponseBuilder::new().with_status(answer.status);
    for (name, value) in &answer.headers {
        builder = builder.with_header(name, value)?;
    }
    Ok(match answer.body {
        Body::Empty => builder.empty(),
        Body::Bytes(bytes) => builder.fixed(bytes),
        Body::File(file) => builder.body(file),
    })
}

/// Writes what the platform said into the log.
fn trouble<E: Display>(what: &str) -> impl Fn(E) -> Trouble {
    move |error| {
        console_error!("{what}: {error}");
        Trouble
    }
}

/// Does something once more when it fails, after as long as a key has to
/// rest between two writes.
async fn patiently<T, E>(
    act: impl AsyncFn() -> core::result::Result<T, E>,
) -> core::result::Result<T, E> {
    match act().await {
        Ok(value) => Ok(value),
        Err(_) => {
            Delay::from(AGAIN_AFTER).await;
            act().await
        }
    }
}

struct Cloudflare {
    bucket: Bucket,
    copies: KvStore,
    context: Context,
}

impl Shelf for Cloudflare {
    type Upload = Request;
    type File = ResponseBody;

    async fn read(&self, key: &str) -> core::result::Result<Option<Small>, Trouble> {
        let failed = trouble("R2 did not read");
        let object = self.bucket.get(key).execute().await.map_err(&failed)?;
        let Some(object) = object else {
            return Ok(None);
        };
        let Some(body) = object.body() else {
            return Err(failed(worker::Error::RustError("no body".to_owned())));
        };
        Ok(Some(Small {
            bytes: body.bytes().await.map_err(&failed)?,
            etag: object.etag(),
        }))
    }

    async fn write(
        &self,
        key: &str,
        bytes: &[u8],
        summary: &str,
        when: &When,
    ) -> core::result::Result<Option<String>, Trouble> {
        let condition = match when {
            When::New => Conditional {
                etag_does_not_match: Some("*".to_owned()),
                ..Conditional::default()
            },
            When::Unchanged(etag) => Conditional {
                etag_matches: Some(etag.clone()),
                ..Conditional::default()
            },
        };
        let written = patiently(async || {
            self.bucket
                .put(key, bytes.to_vec())
                .only_if(condition.clone())
                .custom_metadata([(SUMMARY.to_owned(), summary.to_owned())])
                .execute()
                .await
        });
        let written = written.await.map_err(trouble("R2 did not write"))?;
        Ok(written.map(|object| object.etag()))
    }

    async fn store(
        &self,
        key: &str,
        body: Request,
        sha256: &[u8; 32],
    ) -> core::result::Result<Stored, Trouble> {
        match js::put_body(self.bucket.as_ref(), key, &body, sha256).await {
            Ok(()) => Ok(Stored::Whole),
            Err(error) if error.to_string().contains(OTHER_DIGEST) => Ok(Stored::OtherDigest),
            Err(error) => Err(trouble("R2 did not store")(error)),
        }
    }

    async fn size(&self, key: &str) -> core::result::Result<Option<u64>, Trouble> {
        let head = self.bucket.head(key).await;
        let head = head.map_err(trouble("R2 did not look"))?;
        Ok(head.map(|object| object.size()))
    }

    async fn open(&self, key: &str) -> core::result::Result<Option<ResponseBody>, Trouble> {
        let failed = trouble("R2 did not open");
        let object = self.bucket.get(key).execute().await.map_err(&failed)?;
        let body = object.as_ref().and_then(worker::Object::body);
        body.map(|body| body.response_body())
            .transpose()
            .map_err(&failed)
    }

    async fn list(
        &self,
        prefix: &str,
        from: Option<&str>,
        limit: u32,
        detail: Detail,
    ) -> core::result::Result<Page, Trouble> {
        let failed = trouble("R2 did not list");
        let has_summaries = detail == Detail::Summary;
        let mut list = self.bucket.list().prefix(prefix).limit(limit);
        if has_summaries {
            list = list.include(vec![worker::Include::CustomMetadata]);
        }
        if let Some(from) = from {
            list = list.cursor(from);
        }
        let list = list.execute().await.map_err(&failed)?;
        let listed = |object: worker::Object| {
            let summary = if has_summaries {
                object.custom_metadata()?.remove(SUMMARY)
            } else {
                None
            };
            Ok(Listed {
                key: object.key(),
                size: object.size(),
                summary,
            })
        };
        let objects: Result<Vec<Listed>> = list.objects().into_iter().map(listed).collect();
        Ok(Page {
            objects: objects.map_err(&failed)?,
            next: list.cursor().filter(|_| list.truncated()),
        })
    }

    async fn remove(&self, keys: &[String]) -> core::result::Result<(), Trouble> {
        let removed = self.bucket.delete_multiple(keys.to_vec()).await;
        removed.map_err(trouble("R2 did not remove"))
    }
}

impl Copies for Cloudflare {
    async fn copy(&self, key: &str) -> core::result::Result<Option<Vec<u8>>, Trouble> {
        let copy = self.copies.get(key).cache_ttl(COPY_CACHE).bytes().await;
        copy.map_err(trouble("KV did not read"))
    }

    async fn put_copy(&self, key: &str, bytes: &[u8]) -> core::result::Result<(), Trouble> {
        let written = patiently(async || {
            let put = self.copies.put_bytes(key, bytes)?;
            put.execute().await
        });
        written.await.map_err(trouble("KV did not write"))
    }

    async fn remove_copy(&self, key: &str) -> core::result::Result<(), Trouble> {
        let removed = patiently(async || self.copies.delete(key).await);
        removed.await.map_err(trouble("KV did not remove"))
    }
}

impl Outside for Cloudflare {
    fn now(&self) -> u64 {
        Date::now().as_millis() / 1000
    }

    fn new_name(&self) -> core::result::Result<String, Trouble> {
        js::new_name().map_err(trouble("there is no random name"))
    }

    async fn purge(&self, paths: &[String]) -> bool {
        let purged = js::purge(self.context.as_ref(), paths).await;
        purged.map_err(trouble("the cache was not emptied")).is_ok()
    }

    async fn fetch_keys(&self, address: &str) -> core::result::Result<Vec<u8>, Trouble> {
        let failed = trouble("the keys of an issuer were not read");
        // A redirect is an answer like any other that is not 200.
        let mut init = RequestInit::new();
        init.with_method(Method::Get)
            .with_redirect(RequestRedirect::Manual);
        let request = Request::new_with_init(address, &init).map_err(&failed)?;
        let mut answer = Fetch::Request(request).send().await.map_err(&failed)?;
        if answer.status_code() != 200 {
            let text = format!("status {}", answer.status_code());
            return Err(failed(worker::Error::RustError(text)));
        }
        answer.bytes().await.map_err(&failed)
    }

    async fn pause(&self) {
        Delay::from(PAUSE).await;
    }

    async fn verify(
        &self,
        key: &RsaKey,
        message: &[u8],
        signature: &[u8],
    ) -> core::result::Result<bool, Trouble> {
        let verified = js::verify(key, message, signature).await;
        verified.map_err(trouble("a signature could not be checked"))
    }

    fn log(&self, line: &str) {
        console_log!("{line}");
    }
}

impl World for Cloudflare {
    async fn whole(&self, mut body: Request) -> core::result::Result<Vec<u8>, Trouble> {
        body.bytes().await.map_err(trouble("a request ended early"))
    }
}
