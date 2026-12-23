//! The platform in memory: R2, KV, the cache in front of Depot, the issuers
//! of tokens.

use core::cell::{Cell, RefCell};
use core::task::Poll;
use std::collections::BTreeMap;

use serde_json::json;
use sha2::{Digest as _, Sha256};

use super::{Got, ISSUER, NOW, TEAM};
use crate::world::{
    Copies, Detail, Listed, Outside, Page, RsaKey, Shelf, Small, Stored, Trouble, When, World,
};

/// How long a place on the network reads the copy before the last one, in
/// seconds: what KV says of itself.
pub const KV_LAG: u64 = 60;

/// The most objects in a part of a list with summaries, as the local runtime
/// has it.
const MAX_SUMMARIES: usize = 100;

/// A copy as it was before it was changed, and when that was.
struct Before {
    copy: Option<Vec<u8>>,
    until: u64,
}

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
    /// What is still read of the copies that were changed a moment ago.
    lagging: RefCell<BTreeMap<String, Before>>,
    /// What the cache has, by its path, and until when it is fresh.
    cached: RefCell<BTreeMap<String, (Got, u64)>>,
    pub purged: RefCell<Vec<String>>,
    pub lines: RefCell<Vec<String>>,
    pub calls: RefCell<Vec<Call>>,
    /// Which calls fail from now on, and after how many that work.
    pub fails: RefCell<Vec<(Call, usize)>>,
    /// After how many writes R2 does one and says that it failed. The
    /// platform tries once more, and then the condition does not hold.
    pub stutters: Cell<Option<usize>>,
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

/// The ETag of an object: a digest of its bytes, as R2 has it. So the same
/// bytes again are the same object.
fn etag_of(bytes: &[u8]) -> String {
    parties_update::hex::encode(&Sha256::digest(bytes))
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

    /// How often something was called.
    pub fn count(&self, call: Call) -> usize {
        let calls = self.calls.borrow();
        calls.iter().filter(|one| **one == call).count()
    }

    /// What the cache has under `path` although its time is over, for when the
    /// Worker fails. `must-revalidate` forbids it.
    pub fn stale(&self, path: &str) -> Option<Got> {
        let cached = self.cached.borrow();
        let (got, _) = cached.get(path)?;
        let is_forbidden = got.header("Cache-Control").contains("must-revalidate");
        (!is_forbidden).then(|| got.clone())
    }

    /// What the cache has under `path`.
    pub fn cached(&self, path: &str) -> Option<Got> {
        let cached = self.cached.borrow();
        let (got, until) = cached.get(path)?;
        (self.now() < *until).then(|| got.clone())
    }

    /// Keeps an answer as the cache does.
    pub fn cache(&self, path: &str, got: &Got) {
        let mut directives = got.header("Cache-Control").split(", ");
        if let Some(kept) = directives.find_map(|one| one.strip_prefix("max-age=")) {
            let until = self.now() + kept.parse::<u64>().expect("seconds");
            let entry = (got.clone(), until);
            self.cached.borrow_mut().insert(path.to_owned(), entry);
        }
    }

    fn changes_copy(&self, key: &str) {
        let copy = self.copies.borrow().get(key).cloned();
        let until = self.now() + KV_LAG;
        let mut lagging = self.lagging.borrow_mut();
        // The oldest one: a place may have read it just now.
        let now = self.now();
        lagging.retain(|_, before| before.until > now);
        let before = Before { copy, until };
        lagging.entry(key.to_owned()).or_insert(before);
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
            etag: etag_of(bytes),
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
    ) -> Result<Option<String>, Trouble> {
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
        if !holds {
            return Ok(None);
        }
        self.place(key, bytes, summary);
        let left = self.stutters.get();
        self.stutters.set(left.and_then(|left| left.checked_sub(1)));
        Ok((left != Some(0)).then(|| etag_of(bytes)))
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

    async fn list(
        &self,
        prefix: &str,
        from: Option<&str>,
        limit: u32,
        detail: Detail,
    ) -> Result<Page, Trouble> {
        self.called(Call::List).await?;
        assert!(limit <= crate::world::MAX_LISTED);
        let has_summaries = detail == Detail::Summary;
        let limit = if has_summaries {
            MAX_SUMMARIES.min(limit as usize)
        } else {
            limit as usize
        };
        let objects = self.objects.borrow();
        let mut rest = objects
            .iter()
            .filter(|(key, _)| key.starts_with(prefix))
            .filter(|(key, _)| from.is_none_or(|from| key.as_str() >= from));
        let listed = |(key, object): (&String, &Object)| Listed {
            key: key.clone(),
            size: object.bytes.len() as u64,
            summary: has_summaries.then(|| object.summary.clone()),
        };
        Ok(Page {
            objects: rest.by_ref().take(limit).map(listed).collect(),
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
        if let Some(before) = self.lagging.borrow().get(key)
            && self.now() < before.until
        {
            return Ok(before.copy.clone());
        }
        Ok(self.copies.borrow().get(key).cloned())
    }

    async fn put_copy(&self, key: &str, bytes: &[u8]) -> Result<(), Trouble> {
        self.called(Call::PutCopy).await?;
        self.changes_copy(key);
        self.copies
            .borrow_mut()
            .insert(key.to_owned(), bytes.to_vec());
        Ok(())
    }

    async fn remove_copy(&self, key: &str) -> Result<(), Trouble> {
        self.called(Call::RemoveCopy).await?;
        self.changes_copy(key);
        self.copies.borrow_mut().remove(key);
        Ok(())
    }
}

/// A key of the tests by its name. Its "signature" is a digest with it.
pub fn key(name: &str) -> RsaKey {
    RsaKey {
        n: name.repeat(400).chars().take(400).collect(),
        e: "AQAB".to_owned(),
    }
}

pub fn sign_with(key: &RsaKey, message: &[u8]) -> Vec<u8> {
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
        let is_kept = |path: &String| !paths.iter().any(|prefix| path.starts_with(prefix));
        self.cached.borrow_mut().retain(|path, _| is_kept(path));
        true
    }

    async fn fetch_keys(&self, address: &str) -> Result<Vec<u8>, Trouble> {
        self.called(Call::Keys).await?;
        let name = if address == format!("{ISSUER}/.well-known/jwks") {
            GITHUB_KEY
        } else {
            assert_eq!(address, format!("{TEAM}/cdn-cgi/access/certs"));
            ACCESS_KEY
        };
        let RsaKey { n, e } = key(name);
        let list = json!({"keys": [{"kid": name, "kty": "RSA", "alg": "RS256", "n": n, "e": e}]});
        Ok(list.to_string().into_bytes())
    }

    async fn pause(&self) {
        turn().await;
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
