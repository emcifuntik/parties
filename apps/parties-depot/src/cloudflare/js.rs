//! Calls of the platform that the `worker` crate has no function for.

use core::panic::AssertUnwindSafe;

use js_sys::futures::{JsFuture, future_to_promise};
use js_sys::{Array, Function, JSON, Object, Promise, Reflect, Uint8Array};
use wasm_bindgen::{JsCast as _, JsValue};
use worker::{Error, Response, Result, console_log, web_sys};

use crate::world::RsaKey;

/// How the tokens are signed.
const RS256: &str = "RSASSA-PKCS1-v1_5";

/// An object with these fields.
fn object(fields: &[(&str, JsValue)]) -> Result<JsValue> {
    let object = Object::new();
    for (name, value) in fields {
        Reflect::set(&object, &JsValue::from_str(name), value)?;
    }
    Ok(object.into())
}

/// Calls a method that returns a promise, and waits for that.
async fn call(on: &JsValue, method: &str, arguments: &[JsValue]) -> Result<JsValue> {
    let function: Function = Reflect::get(on, &method.into())?
        .dyn_into()
        .map_err(|_| Error::RustError(format!("there is no {method}")))?;
    let list: Array = arguments.iter().cloned().collect();
    let promise: Promise = function.apply(on, &list)?.dyn_into()?;
    Ok(JsFuture::from(promise).await?)
}

/// Does all of `work` and returns its answer. The platform stops what a
/// request does when its client goes away, unless it was told to wait for it
/// (`waitUntil`): then for at most half a minute more.
pub async fn to_its_end(
    context: &JsValue,
    work: impl Future<Output = Result<Response>> + 'static,
) -> Result<Response> {
    let promise = future_to_promise(AssertUnwindSafe(async move {
        let response = web_sys::Response::from(work.await?);
        Ok(response.into())
    }));
    let wait_until: Function = Reflect::get(context, &"waitUntil".into())?.dyn_into()?;
    wait_until.call1(context, &promise)?;
    let response = JsFuture::from(promise).await?;
    Ok(response.dyn_into::<web_sys::Response>()?.into())
}

/// The WebCrypto of the platform.
fn crypto() -> Result<JsValue> {
    Ok(Reflect::get(&js_sys::global(), &"crypto".into())?)
}

/// A random name nobody has had before.
pub fn new_name() -> Result<String> {
    let crypto = crypto()?;
    let random: Function = Reflect::get(&crypto, &"randomUUID".into())?.dyn_into()?;
    let name = random.call0(&crypto)?.as_string();
    name.ok_or_else(|| Error::RustError("no name".to_owned()))
}

fn bytes(of: &[u8]) -> JsValue {
    Uint8Array::from(of).into()
}

/// Puts the body of a request into a bucket of R2, on the condition that it
/// has this digest. The bytes go from the one to the other by themselves:
/// they would cost processor time and memory here.
pub async fn put_body(
    bucket: &JsValue,
    key: &str,
    request: &worker::Request,
    sha256: &[u8; 32],
) -> Result<()> {
    let body = request.inner().body().map_or(JsValue::NULL, JsValue::from);
    let options = object(&[("sha256", bytes(sha256))])?;
    call(bucket, "put", &[key.into(), body, options]).await?;
    Ok(())
}

/// Takes every answer whose path starts with one of `paths` out of the cache
/// in front of the Worker. Without a cache there is nothing to do.
pub async fn purge(context: &JsValue, paths: &[String]) -> Result<()> {
    let cache = Reflect::get(context, &"cache".into())?;
    if cache.is_undefined() {
        console_log!("there is no cache in front of this Worker");
        return Ok(());
    }
    let list: Array = paths.iter().map(|path| JsValue::from_str(path)).collect();
    let answer = call(
        &cache,
        "purge",
        &[object(&[("pathPrefixes", list.into())])?],
    )
    .await?;
    if Reflect::get(&answer, &"success".into())?.as_bool() == Some(true) {
        return Ok(());
    }
    let errors = Reflect::get(&answer, &"errors".into())?;
    let text = JSON::stringify(&errors).map(String::from)?;
    Err(Error::RustError(text))
}

/// Whether `signature` is one of `key` over `message`.
pub async fn verify(key: &RsaKey, message: &[u8], signature: &[u8]) -> Result<bool> {
    let subtle = Reflect::get(&crypto()?, &"subtle".into())?;
    let jwk = object(&[
        ("kty", "RSA".into()),
        ("alg", "RS256".into()),
        ("n", key.n.as_str().into()),
        ("e", key.e.as_str().into()),
    ])?;
    let algorithm = object(&[("name", RS256.into()), ("hash", "SHA-256".into())])?;
    let usages = Array::of1(&"verify".into()).into();
    let arguments = ["jwk".into(), jwk, algorithm, false.into(), usages];
    let key = call(&subtle, "importKey", &arguments).await?;
    let arguments = [RS256.into(), key, bytes(signature), bytes(message)];
    Ok(call(&subtle, "verify", &arguments).await?.as_bool() == Some(true))
}
