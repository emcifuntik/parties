//! What Depot needs of the platform: storage, copies, the cache, keys, the
//! time. The Worker has it from Cloudflare (`cloudflare`), the tests have it
//! in memory, where two requests can be made to run into each other.

use core::future::Future;

/// The platform failed. What it said is in its log already.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trouble;

/// The condition of a write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum When {
    /// Nothing is there.
    New,
    /// What is there is still what was read with this ETag.
    Unchanged(String),
}

/// A small object as it was read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Small {
    /// All of it.
    pub bytes: Vec<u8>,
    /// Which state of the object this is.
    pub etag: String,
}

/// Where an upload got to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stored {
    /// It is there, with the digest that was named.
    Whole,
    /// The bytes have another digest. Nothing is there.
    OtherDigest,
}

/// What a list says about an object beside its key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Detail {
    /// Its size.
    Size,
    /// The summary as well. R2 then puts fewer objects into a part.
    Summary,
}

/// An object in a list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    /// Its key.
    pub key: String,
    /// Its size, in bytes.
    pub size: u64,
    /// The summary it was written with, where [`Detail::Summary`] is wanted.
    pub summary: Option<String>,
}

/// A part of a list, in the order of the keys.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Page {
    /// The objects.
    pub objects: Vec<Listed>,
    /// Where the next part starts. `None` when this was the last.
    pub next: Option<String>,
}

/// The most objects one list has, and the most one removal takes: what R2
/// allows.
pub const MAX_LISTED: u32 = 1000;

/// The truth: R2. What one request wrote, every later one reads.
pub trait Shelf {
    /// The body of a request.
    type Upload;
    /// A file on its way out.
    type File;

    /// Reads a small object.
    fn read(&self, key: &str) -> impl Future<Output = Result<Option<Small>, Trouble>>;

    /// Writes a small object with a summary for the list, and returns its
    /// ETag. `None` when the condition does not hold; nothing was written
    /// then.
    fn write(
        &self,
        key: &str,
        bytes: &[u8],
        summary: &str,
        when: &When,
    ) -> impl Future<Output = Result<Option<String>, Trouble>>;

    /// Stores the body of a request under a new key.
    fn store(
        &self,
        key: &str,
        body: Self::Upload,
        sha256: &[u8; 32],
    ) -> impl Future<Output = Result<Stored, Trouble>>;

    /// The size of an object.
    fn size(&self, key: &str) -> impl Future<Output = Result<Option<u64>, Trouble>>;

    /// Opens an object to send it out.
    fn open(&self, key: &str) -> impl Future<Output = Result<Option<Self::File>, Trouble>>;

    /// Lists at most `limit` objects whose keys start with `prefix`.
    fn list(
        &self,
        prefix: &str,
        from: Option<&str>,
        limit: u32,
        detail: Detail,
    ) -> impl Future<Output = Result<Page, Trouble>>;

    /// Removes objects, at most [`MAX_LISTED`]. One that is not there is
    /// removed as well.
    fn remove(&self, keys: &[String]) -> impl Future<Output = Result<(), Trouble>>;
}

/// The copies for when the shelf does not answer: KV. Another place on the
/// network may read the copy before the last one for a while.
pub trait Copies {
    /// Reads a copy.
    fn copy(&self, key: &str) -> impl Future<Output = Result<Option<Vec<u8>>, Trouble>>;

    /// Writes a copy.
    fn put_copy(&self, key: &str, bytes: &[u8]) -> impl Future<Output = Result<(), Trouble>>;

    /// Removes a copy.
    fn remove_copy(&self, key: &str) -> impl Future<Output = Result<(), Trouble>>;
}

/// The public half of an RSA key, as a JWK has it: in base64url.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RsaKey {
    /// The modulus.
    pub n: String,
    /// The exponent.
    pub e: String,
}

/// Everything else.
pub trait Outside {
    /// The seconds since 1970.
    fn now(&self) -> u64;

    /// A name nobody has had before: letters, digits and hyphens.
    fn new_name(&self) -> Result<String, Trouble>;

    /// Takes every answer out of the cache whose path starts with one of
    /// `paths`. `false` when it did not work.
    fn purge(&self, paths: &[String]) -> impl Future<Output = bool>;

    /// Fetches the keys of an issuer of tokens.
    fn fetch_keys(&self, address: &str) -> impl Future<Output = Result<Vec<u8>, Trouble>>;

    /// Waits a tenth of a second.
    fn pause(&self) -> impl Future<Output = ()>;

    /// Whether `signature` is one of RSASSA-PKCS1-v1_5 with SHA-256 over
    /// `message`.
    fn verify(
        &self,
        key: &RsaKey,
        message: &[u8],
        signature: &[u8],
    ) -> impl Future<Output = Result<bool, Trouble>>;

    /// Writes a line for the operator.
    fn log(&self, line: &str);
}

/// All of it.
pub trait World: Shelf + Copies + Outside {
    /// Reads the body of a request that is known to be short.
    fn whole(&self, body: Self::Upload) -> impl Future<Output = Result<Vec<u8>, Trouble>>;
}
