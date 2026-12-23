//! A signed token (RFC 7519) and the keys of whoever signs them.
//!
//! GitHub's token of a workflow run and the one of Cloudflare Access are
//! read by this one piece of code; what they have to say is two sets of
//! rules ([`crate::rules`]). Only RS256 is taken, whatever a token says.
//!
//! The claims are judged before the signature is: a token that would be
//! refused anyway costs no key and no arithmetic. Nothing is done on the
//! word of a claim until the signature held as well.

use std::cell::RefCell;
use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use serde_json::Value;

use crate::world::RsaKey;

/// The longest token that is read, in bytes. GitHub's have about 2000.
pub const MAX_TOKEN_LEN: usize = 8 * 1024;

/// How far the clocks may be apart, in seconds.
pub const CLOCK_SKEW: u64 = 60;

/// The longest list of keys that is read, in bytes.
pub const MAX_KEYS_LEN: usize = 64 * 1024;

/// The most keys of one issuer.
const MAX_KEYS: usize = 32;

/// How long keys are used before they are fetched again, in seconds.
pub const KEYS_KEPT: u64 = 60 * 60;

/// How long nobody is asked again, whatever key a token names, in seconds.
pub const ASK_AGAIN_AFTER: u64 = 60;

/// The shortest modulus, in base64url: 2048 bits.
const MIN_MODULUS_LEN: usize = 342;

/// What is wrong with a token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenError {
    /// It is not one.
    Malformed,
    /// It is signed in another way than RS256.
    Algorithm,
    /// This claim is missing or says something else than it must.
    Claim(&'static str),
    /// Its issuer has no key of that name.
    UnknownKey,
    /// The key did not sign it.
    Signature,
}

impl core::fmt::Display for TokenError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Malformed => f.write_str("the token is malformed"),
            Self::Algorithm => f.write_str("the token is not signed with RS256"),
            Self::Claim(name) => write!(f, "the token does not fit: {name}"),
            Self::UnknownKey => f.write_str("nobody knows the key of the token"),
            Self::Signature => f.write_str("the signature of the token is wrong"),
        }
    }
}

#[derive(Deserialize)]
struct Header {
    alg: String,
    kid: String,
    /// Something a reader has to understand. This one understands nothing
    /// of the kind.
    crit: Option<Value>,
}

/// A token that was taken apart. Nothing of it is believed yet.
#[derive(Debug)]
pub struct Token<'t> {
    /// The name of the key that is said to have signed it.
    pub key_name: String,
    /// What it says.
    pub claims: Claims,
    /// What is signed.
    pub message: &'t [u8],
    /// The signature.
    pub signature: Vec<u8>,
}

impl<'t> Token<'t> {
    /// Takes a token apart.
    ///
    /// # Errors
    ///
    /// [`TokenError::Malformed`] and [`TokenError::Algorithm`].
    pub fn read(text: &'t str) -> Result<Self, TokenError> {
        if text.len() > MAX_TOKEN_LEN {
            return Err(TokenError::Malformed);
        }
        let (message, signature) = text.rsplit_once('.').ok_or(TokenError::Malformed)?;
        let (header, claims) = message.split_once('.').ok_or(TokenError::Malformed)?;
        // A fourth part is in one of these, and no letter of base64url.
        let part = |text: &str| {
            URL_SAFE_NO_PAD
                .decode(text)
                .map_err(|_| TokenError::Malformed)
        };
        let header: Header =
            serde_json::from_slice(&part(header)?).map_err(|_| TokenError::Malformed)?;
        if header.alg != "RS256" {
            return Err(TokenError::Algorithm);
        }
        if header.crit.is_some() {
            return Err(TokenError::Malformed);
        }
        Ok(Self {
            key_name: header.kid,
            claims: serde_json::from_slice(&part(claims)?)
                .map(Claims)
                .map_err(|_| TokenError::Malformed)?,
            message: message.as_bytes(),
            signature: part(signature)?,
        })
    }
}

/// What a token says.
#[derive(Clone, Debug)]
pub struct Claims(serde_json::Map<String, Value>);

impl Claims {
    /// The text of a claim.
    ///
    /// # Errors
    ///
    /// [`TokenError::Claim`] when there is none.
    pub fn text(&self, name: &'static str) -> Result<&str, TokenError> {
        self.0
            .get(name)
            .and_then(Value::as_str)
            .ok_or(TokenError::Claim(name))
    }

    /// Checks that a claim is this text and no other.
    ///
    /// # Errors
    ///
    /// [`TokenError::Claim`].
    pub fn must_be(&self, name: &'static str, expected: &str) -> Result<(), TokenError> {
        let is_it = self.text(name)? == expected;
        is_it.then_some(()).ok_or(TokenError::Claim(name))
    }

    /// Checks that a claim is this text where there is one.
    ///
    /// # Errors
    ///
    /// [`TokenError::Claim`].
    pub fn may_be(&self, name: &'static str, expected: &str) -> Result<(), TokenError> {
        if self.0.contains_key(name) {
            return self.must_be(name, expected);
        }
        Ok(())
    }

    /// Checks whom the token is for: `aud` is a text or a list of them.
    ///
    /// # Errors
    ///
    /// [`TokenError::Claim`].
    pub fn must_be_for(&self, audience: &str) -> Result<(), TokenError> {
        let is_it = match self.0.get("aud") {
            Some(Value::String(one)) => one == audience,
            Some(Value::Array(all)) => all.iter().any(|one| one.as_str() == Some(audience)),
            _ => false,
        };
        is_it.then_some(()).ok_or(TokenError::Claim("aud"))
    }

    /// Checks that the token holds at `now`. Both ends have to be named.
    ///
    /// # Errors
    ///
    /// [`TokenError::Claim`].
    pub fn must_hold_at(&self, now: u64) -> Result<(), TokenError> {
        let time = |name| {
            let time = self.0.get(name).and_then(Value::as_u64);
            time.ok_or(TokenError::Claim(name))
        };
        if time("exp")?.saturating_add(CLOCK_SKEW) <= now {
            return Err(TokenError::Claim("exp"));
        }
        if time("nbf")? > now.saturating_add(CLOCK_SKEW) {
            return Err(TokenError::Claim("nbf"));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct KeyList {
    keys: Vec<Value>,
}

#[derive(Deserialize)]
struct Jwk {
    kid: String,
    kty: String,
    alg: Option<String>,
    n: String,
    e: String,
}

/// Reads the keys of an issuer (RFC 7517) by their names. `None` when the
/// file is no list of keys; a key of another kind is left out.
#[must_use]
pub fn read_keys(file: &[u8]) -> Option<BTreeMap<String, RsaKey>> {
    if file.len() > MAX_KEYS_LEN {
        return None;
    }
    let list: KeyList = serde_json::from_slice(file).ok()?;
    let read = |value| {
        let key: Jwk = serde_json::from_value(value).ok()?;
        let is_ours = key.kty == "RSA"
            && key.alg.is_none_or(|alg| alg == "RS256")
            && key.n.len() >= MIN_MODULUS_LEN;
        is_ours.then_some((key.kid, RsaKey { n: key.n, e: key.e }))
    };
    Some(
        list.keys
            .into_iter()
            .filter_map(read)
            .take(MAX_KEYS)
            .collect(),
    )
}

/// Where a key is to be had. Whoever is told [`Lookup::Ask`] is the only one
/// for [`ASK_AGAIN_AFTER`], and has to say what came of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lookup {
    /// Here.
    Key(RsaKey),
    /// From the issuer.
    Ask,
    /// From another request that asks the issuer at this moment.
    Wait,
    /// Nowhere: the issuer was asked a moment ago and does not have it.
    Unknown,
    /// Nowhere now: the issuer was asked a moment ago and did not answer.
    NotReached,
}

/// The keys of one issuer.
#[derive(Clone, Debug, Default)]
struct Kept {
    keys: BTreeMap<String, RsaKey>,
    fetched: u64,
    asked: u64,
    came: Came,
}

/// What came of asking an issuer.
#[derive(Clone, Copy, Debug, Default)]
enum Came {
    /// Nothing yet.
    #[default]
    Nothing,
    /// Its keys.
    Keys,
    /// It did not answer, or not with keys.
    NoKeys,
}

/// The keys that were fetched, by the address they came from. The Worker has
/// one for as long as the platform keeps it running.
#[derive(Debug, Default)]
pub struct KeyMemory(RefCell<BTreeMap<String, Kept>>);

impl KeyMemory {
    /// Looks for the key `name` of the issuer whose keys are at `address`.
    #[must_use]
    pub fn look(&self, address: &str, name: &str, now: u64) -> Lookup {
        let mut memory = self.0.borrow_mut();
        let is_new = !memory.contains_key(address);
        let kept = memory.entry(address.to_owned()).or_default();
        if now < kept.fetched.saturating_add(KEYS_KEPT)
            && let Some(key) = kept.keys.get(name)
        {
            return Lookup::Key(key.clone());
        }
        if is_new || now >= kept.asked.saturating_add(ASK_AGAIN_AFTER) {
            kept.asked = now;
            kept.came = Came::Nothing;
            return Lookup::Ask;
        }
        match kept.came {
            Came::Nothing => Lookup::Wait,
            Came::Keys => Lookup::Unknown,
            Came::NoKeys => Lookup::NotReached,
        }
    }

    /// Keeps what the issuer answered at `now`: `None` when it did not, or
    /// not with keys. The keys from before are used on then.
    pub fn keep(&self, address: &str, keys: Option<BTreeMap<String, RsaKey>>, now: u64) {
        let mut memory = self.0.borrow_mut();
        let kept = memory.entry(address.to_owned()).or_default();
        kept.asked = now;
        kept.came = Came::NoKeys;
        if let Some(keys) = keys {
            kept.came = Came::Keys;
            kept.keys = keys;
            kept.fetched = now;
        }
    }
}

#[cfg(test)]
mod tests;
