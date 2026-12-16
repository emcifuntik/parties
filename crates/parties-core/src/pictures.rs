//! Profile pictures
//! (`docs/rust-rewrite/13-profiles-access-and-hardware-keys.md` section 3).
//!
//! A picture is addressed by its SHA-512 everywhere: a member record
//! carries the hash, and a client that holds the bytes of that hash shows
//! them without asking. The engine keeps one cache for all its sessions,
//! so the same picture on five servers is fetched once.
//!
//! - **Asking.** [`SessionHandle::picture_of`](crate::SessionHandle::picture_of)
//!   answers at once: the bytes, "not yet", or "none". "Not yet" has
//!   started a fetch; when it ends the session publishes
//!   [`Change::Picture`](crate::Change::Picture) with the hash, and the
//!   next question is answered with the bytes.
//! - **Fetching.** Hashes that are asked for are fetched together, sixteen
//!   to a request, and each once however many members use it.
//! - **Checking.** What a server sends for a hash is taken only when it is
//!   at most 128 KiB, has that hash, is the JPEG or PNG it claims to be,
//!   and is no larger than 256 by 256 pixels. Anything else is refused and
//!   counted, and the hash is not asked for again for a while.
//! - **The user's own picture** comes from the caller cropped and encoded.
//!   The engine checks its size, its format and its dimensions before it
//!   stores it in the client database and tells the servers
//!   ([`Engine::set_picture`](crate::Engine::set_picture)).
//!
//! The cache here is in memory. Behind it is the cache on disk of the
//! engine ([`crate::cache`]), when the host gave it a folder: a picture
//! memory does not hold is looked for there, in the folder of the
//! session's server and with the key that server gave at sign-in, before
//! the server is asked, and a picture a server sent is written there
//! once it passed the checks. What the disk hands out has the hash it was
//! asked for by and is checked like a picture of a server otherwise
//! ([`from_kept`]). The client database has a place for the user's own
//! picture and none for those of others.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use parties_proto::bytes::Bytes;
use parties_proto::limits::{MAX_PICTURE_LEN, PICTURE_HASH_LEN, PICTURE_SIDE_PIXELS};
use parties_proto::v2::PictureFormat;
use sha2::{Digest, Sha512};
use thiserror::Error;
use tokio::runtime::Handle;
use tokio::time::Instant;

use crate::cache::DiskCache;
use crate::cache::seal::ServerKeys;
use crate::engine::SessionId;
use crate::error::RequestError;
use crate::transfer::TransferError;
use crate::transfer::inline::InlineStore;

/// The SHA-512 of a picture: its name everywhere. An attachment that is
/// shown in place ([`crate::transfer::inline`]) is named the same way.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PictureHash([u8; PICTURE_HASH_LEN]);

impl PictureHash {
    /// The hash a member record carries; `None` for an empty one (no
    /// picture) and for one of another length.
    #[must_use]
    pub fn from_slice(bytes: &[u8]) -> Option<Self> {
        <[u8; PICTURE_HASH_LEN]>::try_from(bytes).ok().map(Self)
    }

    /// The hash of these bytes.
    #[must_use]
    pub fn of(bytes: &[u8]) -> Self {
        Self(Sha512::digest(bytes).into())
    }

    /// The 64 bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; PICTURE_HASH_LEN] {
        &self.0
    }
}

impl core::fmt::Debug for PictureHash {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("PictureHash(")?;
        for byte in &self.0[..6] {
            write!(f, "{byte:02x}")?;
        }
        f.write_str("..)")
    }
}

/// A profile picture: the file as its owner made it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    /// JPEG or PNG, as the content says.
    pub format: PictureFormat,
    /// The file: at most 128 KiB, at most 256 by 256 pixels. Decoding it
    /// is the caller's.
    pub bytes: Bytes,
}

/// What the engine has for the picture of a member.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PictureLookup {
    /// The member has no picture, or the mirror does not hold the member.
    None,
    /// The picture.
    Ready(Picture),
    /// Not yet: it is being fetched, and
    /// [`Change::Picture`](crate::Change::Picture) says when it is there.
    Pending,
    /// The server does not hold the picture, or sent something that is not
    /// it. It is asked for again after
    /// [`PICTURE_RETRY_AFTER`](crate::limits::PICTURE_RETRY_AFTER).
    Unavailable,
}

/// Why a picture is not taken as the user's, or was not taken by a server.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum PictureError {
    /// The file is empty.
    #[error("the picture is empty")]
    Empty,
    /// The file is larger than a picture may be.
    #[error("{len} bytes are more than the {max} a picture may have")]
    TooLarge {
        /// The length of the file.
        len: usize,
        /// The limit.
        max: usize,
    },
    /// The file is neither a JPEG nor a PNG.
    #[error("the picture is neither a JPEG nor a PNG")]
    Format,
    /// The picture is not 256 by 256 pixels.
    #[error("the picture is {width} by {height} pixels, not 256 by 256")]
    Dimensions {
        /// The width of the picture.
        width: u32,
        /// Its height.
        height: u32,
    },
    /// The client database did not take the picture.
    #[error("the picture could not be stored")]
    Store,
    /// A server refused the new profile.
    #[error(transparent)]
    Request(#[from] RequestError),
    /// Sending the picture to a server failed.
    #[error("the picture was not uploaded: {0}")]
    Upload(TransferError),
}

/// What became of a change of the user's picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PictureUpdate {
    /// The hash of the new picture; `None` when the picture was removed.
    pub hash: Option<PictureHash>,
    /// The sessions that were connected, and how each server took the
    /// change. A session that was not connected presents the picture when
    /// it next signs in.
    pub sessions: Vec<(SessionId, Result<(), PictureError>)>,
}

fn be16(bytes: &[u8], at: usize) -> Option<u32> {
    let pair = bytes.get(at..at.checked_add(2)?)?;
    Some(u32::from(u16::from_be_bytes([pair[0], pair[1]])))
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    let four = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes([four[0], four[1], four[2], four[3]]))
}

/// The size in pixels a PNG states in its header.
fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if !bytes.starts_with(SIGNATURE) || bytes.get(12..16)? != b"IHDR" {
        return None;
    }
    Some((be32(bytes, 16)?, be32(bytes, 20)?))
}

/// The size in pixels a JPEG states in its frame header.
fn jpeg_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if !bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return None;
    }
    let mut at = 2;
    // Every step moves forward by at least one byte, so this ends.
    loop {
        if *bytes.get(at)? != 0xFF {
            return None;
        }
        let marker = *bytes.get(at + 1)?;
        match marker {
            // Fill bytes before a marker.
            0xFF => at += 1,
            // Markers without a segment.
            0x01 | 0xD0..=0xD8 => at += 2,
            // The end of the image, or the start of the scan: no frame
            // header came.
            0xD9 | 0xDA => return None,
            // A frame header: precision, height, width.
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                return Some((be16(bytes, at + 7)?, be16(bytes, at + 5)?));
            }
            _ => {
                let len = be16(bytes, at + 2)? as usize;
                if len < 2 {
                    return None;
                }
                at = at.checked_add(2 + len)?;
            }
        }
    }
}

/// The format of a picture file and the size in pixels it states, read
/// from its header without decoding it. `None` for a file that is neither
/// a JPEG nor a PNG, or whose header is cut short.
pub(crate) fn inspect(bytes: &[u8]) -> Option<(PictureFormat, u32, u32)> {
    if let Some((width, height)) = png_size(bytes) {
        return Some((PictureFormat::Png, width, height));
    }
    jpeg_size(bytes).map(|(width, height)| (PictureFormat::Jpeg, width, height))
}

/// Checks a file the caller gives as the user's picture: 1 byte to
/// 128 KiB, a JPEG or a PNG, 256 by 256 pixels. Returns its format.
///
/// # Errors
///
/// The [`PictureError`] of the first rule the file breaks.
pub(crate) fn check_own(bytes: &[u8]) -> Result<PictureFormat, PictureError> {
    if bytes.is_empty() {
        return Err(PictureError::Empty);
    }
    if bytes.len() > MAX_PICTURE_LEN {
        return Err(PictureError::TooLarge {
            len: bytes.len(),
            max: MAX_PICTURE_LEN,
        });
    }
    let (format, width, height) = inspect(bytes).ok_or(PictureError::Format)?;
    if (width, height) != (PICTURE_SIDE_PIXELS, PICTURE_SIDE_PIXELS) {
        return Err(PictureError::Dimensions { width, height });
    }
    Ok(format)
}

/// Checks what a server sent as the picture with the hash `wanted`: the
/// size, the hash, the format it claims against the content, and that it
/// states no more than 256 by 256 pixels.
pub(crate) fn check_fetched(wanted: &PictureHash, format: PictureFormat, bytes: &[u8]) -> bool {
    if bytes.is_empty() || bytes.len() > MAX_PICTURE_LEN || PictureHash::of(bytes) != *wanted {
        return false;
    }
    inspect(bytes).is_some_and(|(found, width, height)| {
        found == format
            && (1..=PICTURE_SIDE_PIXELS).contains(&width)
            && (1..=PICTURE_SIDE_PIXELS).contains(&height)
    })
}

/// The picture that bytes of the cache on disk are, when they are one:
/// a JPEG or a PNG of at most 128 KiB that states no more than 256 by 256
/// pixels. The bytes have the hash they were asked for by; the cache
/// checked that.
pub(crate) fn from_kept(bytes: Bytes) -> Option<Picture> {
    if bytes.is_empty() || bytes.len() > MAX_PICTURE_LEN {
        return None;
    }
    let (format, width, height) = inspect(&bytes)?;
    let fits =
        (1..=PICTURE_SIDE_PIXELS).contains(&width) && (1..=PICTURE_SIDE_PIXELS).contains(&height);
    fits.then_some(Picture { format, bytes })
}

struct Cached {
    picture: Picture,
    /// When the picture was last asked for, on the cache's own counter.
    used: u64,
}

/// Pictures by hash, least recently used first out. Pure: a map with two
/// bounds.
pub(crate) struct PictureCache {
    rows: BTreeMap<PictureHash, Cached>,
    /// The bytes of all pictures held.
    bytes: usize,
    clock: u64,
    max_bytes: usize,
    max_rows: usize,
    /// Hashes no server had the picture of, and when to ask again.
    missing: BTreeMap<PictureHash, Instant>,
    max_missing: usize,
}

impl PictureCache {
    pub(crate) fn new(max_bytes: usize, max_rows: usize, max_missing: usize) -> Self {
        Self {
            rows: BTreeMap::new(),
            bytes: 0,
            clock: 0,
            max_bytes,
            max_rows: max_rows.max(1),
            missing: BTreeMap::new(),
            max_missing: max_missing.max(1),
        }
    }

    /// The picture with this hash. Asking keeps it in the cache longer.
    pub(crate) fn get(&mut self, hash: &PictureHash) -> Option<Picture> {
        self.clock += 1;
        let row = self.rows.get_mut(hash)?;
        row.used = self.clock;
        Some(row.picture.clone())
    }

    /// Whether the cache holds the picture, without touching it.
    pub(crate) fn contains(&self, hash: &PictureHash) -> bool {
        self.rows.contains_key(hash)
    }

    /// Adds a picture. The pictures that were asked for longest ago make
    /// room, until the cache is within its bounds again.
    pub(crate) fn insert(&mut self, hash: PictureHash, picture: Picture) {
        self.clock += 1;
        self.missing.remove(&hash);
        let len = picture.bytes.len();
        if let Some(old) = self.rows.insert(
            hash,
            Cached {
                picture,
                used: self.clock,
            },
        ) {
            self.bytes -= old.picture.bytes.len();
        }
        self.bytes += len;
        while self.rows.len() > self.max_rows || self.bytes > self.max_bytes {
            let oldest = self
                .rows
                .iter()
                .filter(|(held, _)| **held != hash)
                .min_by_key(|(_, row)| row.used)
                .map(|(held, _)| *held);
            let Some(oldest) = oldest else {
                break;
            };
            if let Some(row) = self.rows.remove(&oldest) {
                self.bytes -= row.picture.bytes.len();
            }
        }
    }

    /// Remembers that no picture came for a hash, until `until`.
    pub(crate) fn set_missing(&mut self, hash: PictureHash, until: Instant) {
        if self.missing.len() >= self.max_missing && !self.missing.contains_key(&hash) {
            // The entry that runs out first makes room.
            let first = self
                .missing
                .iter()
                .min_by_key(|(_, until)| **until)
                .map(|(held, _)| *held);
            if let Some(first) = first {
                self.missing.remove(&first);
            }
        }
        self.missing.insert(hash, until);
    }

    /// Whether a hash is known to have no picture right now.
    pub(crate) fn is_missing(&mut self, hash: &PictureHash, now: Instant) -> bool {
        match self.missing.get(hash) {
            Some(until) if *until > now => true,
            Some(_) => {
                self.missing.remove(hash);
                false
            }
            None => false,
        }
    }

    /// How many pictures the cache holds.
    pub(crate) fn len(&self) -> usize {
        self.rows.len()
    }

    /// How many bytes of pictures the cache holds.
    pub(crate) const fn bytes(&self) -> usize {
        self.bytes
    }

    /// Forgets every picture. What no server had is still not asked for
    /// again before its time.
    pub(crate) fn clear(&mut self) {
        self.rows.clear();
        self.bytes = 0;
    }
}

/// The picture cache of an engine, shared by its sessions. The lock guards
/// plain data and is never held across an `await`.
pub(crate) struct PictureStore {
    cache: Mutex<PictureCache>,
    /// The attachments held in memory to be shown in place
    /// ([`crate::transfer::inline`]): beside the profile pictures, because
    /// a session's handle hands out both, and with a budget of their own.
    pub(crate) inline: InlineStore,
    /// The cache on disk behind both, when the host gave the engine a
    /// folder for it. Its calls block: they are made on the blocking pool.
    pub(crate) disk: Option<Arc<DiskCache>>,
}

impl PictureStore {
    pub(crate) fn new(disk: Option<Arc<DiskCache>>) -> Self {
        use crate::limits::{MAX_CACHED_PICTURES, MAX_MISSING_PICTURES, PICTURE_CACHE_BYTES};
        Self {
            cache: Mutex::new(PictureCache::new(
                PICTURE_CACHE_BYTES,
                MAX_CACHED_PICTURES,
                MAX_MISSING_PICTURES,
            )),
            inline: InlineStore::new(),
            disk,
        }
    }

    /// Forgets every picture and every attachment held in memory.
    pub(crate) fn forget(&self) {
        self.with(PictureCache::clear);
        self.inline
            .with(crate::transfer::inline::InlineCache::clear);
    }

    /// Writes bytes a server sent, which passed their checks, to the
    /// cache on disk, sealed with the keys of that server: on the
    /// blocking pool, and nobody waits for it. A write that fails is the
    /// cache's to count; the bytes are in memory all the same.
    pub(crate) fn keep(
        &self,
        runtime: &Handle,
        now: u64,
        keys: &Arc<ServerKeys>,
        files: Vec<(PictureHash, Bytes)>,
    ) {
        let Some(disk) = &self.disk else {
            return;
        };
        if files.is_empty() {
            return;
        }
        let disk = Arc::clone(disk);
        let keys = Arc::clone(keys);
        // Not waited for: a write that the end of the runtime cuts off
        // leaves a file without a name, which the next start removes.
        drop(runtime.spawn_blocking(move || {
            for (hash, bytes) in files {
                if let Err(error) = disk.put(&keys, hash, &bytes, now) {
                    tracing::debug!(%error, "a picture was not kept on disk");
                }
            }
        }));
    }

    /// Runs `work` on the cache.
    pub(crate) fn with<R>(&self, work: impl FnOnce(&mut PictureCache) -> R) -> R {
        work(&mut self.cache.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// How many pictures and how many bytes of them the cache holds.
    pub(crate) fn usage(&self) -> (usize, usize) {
        self.with(|cache| (cache.len(), cache.bytes()))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use core::time::Duration;

    use super::*;

    /// The start of a PNG that states a size, padded to `len` bytes.
    pub(crate) fn png(width: u32, height: u32, len: usize) -> Vec<u8> {
        let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        bytes.extend_from_slice(&13_u32.to_be_bytes());
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.resize(len.max(bytes.len()), 0);
        bytes
    }

    /// The start of a JPEG that states a size.
    fn jpeg(width: u16, height: u16) -> Vec<u8> {
        let mut bytes = vec![0xFF, 0xD8];
        // An application segment of 16 bytes, then the frame header.
        bytes.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x10]);
        bytes.extend_from_slice(&[0; 14]);
        bytes.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x11, 0x08]);
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&[0; 16]);
        bytes
    }

    fn picture(len: usize) -> (PictureHash, Picture) {
        let bytes = png(256, 256, len);
        (
            PictureHash::of(&bytes),
            Picture {
                format: PictureFormat::Png,
                bytes: Bytes::from(bytes),
            },
        )
    }

    #[test]
    fn the_size_is_read_from_the_header() {
        assert_eq!(
            inspect(&png(256, 256, 64)),
            Some((PictureFormat::Png, 256, 256))
        );
        assert_eq!(
            inspect(&jpeg(640, 480)),
            Some((PictureFormat::Jpeg, 640, 480))
        );
        assert_eq!(inspect(b"GIF89a"), None);
        assert_eq!(inspect(&[]), None);
        // Headers that are cut short, and segments that lead nowhere.
        assert_eq!(inspect(&png(256, 256, 64)[..20]), None);
        assert_eq!(inspect(&[0xFF, 0xD8, 0xFF]), None);
        assert_eq!(inspect(&[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x00]), None);
        assert_eq!(inspect(&[0xFF, 0xD8, 0xFF, 0xE0, 0xFF, 0xFF, 0x00]), None);
        assert_eq!(inspect(&[0xFF, 0xD8, 0xFF, 0xDA, 0x00, 0x02]), None);
    }

    #[test]
    fn the_own_picture_is_checked_at_the_limits() {
        assert_eq!(check_own(&[]), Err(PictureError::Empty));
        assert_eq!(
            check_own(&png(256, 256, MAX_PICTURE_LEN)),
            Ok(PictureFormat::Png)
        );
        assert_eq!(
            check_own(&png(256, 256, MAX_PICTURE_LEN + 1)),
            Err(PictureError::TooLarge {
                len: MAX_PICTURE_LEN + 1,
                max: MAX_PICTURE_LEN
            })
        );
        assert_eq!(check_own(b"not a picture"), Err(PictureError::Format));
        assert_eq!(
            check_own(&png(257, 256, 64)),
            Err(PictureError::Dimensions {
                width: 257,
                height: 256
            })
        );
        assert_eq!(check_own(&jpeg(256, 256)), Ok(PictureFormat::Jpeg));
        assert_eq!(
            check_own(&jpeg(128, 128)),
            Err(PictureError::Dimensions {
                width: 128,
                height: 128
            })
        );
    }

    #[test]
    fn a_fetched_picture_must_be_what_was_asked_for() {
        let bytes = png(256, 256, 500);
        let hash = PictureHash::of(&bytes);
        assert!(check_fetched(&hash, PictureFormat::Png, &bytes));
        // Another hash, another format than claimed, too many pixels, too
        // many bytes.
        assert!(!check_fetched(
            &PictureHash::of(b"other"),
            PictureFormat::Png,
            &bytes
        ));
        assert!(!check_fetched(&hash, PictureFormat::Jpeg, &bytes));
        let huge = png(4096, 4096, 500);
        assert!(!check_fetched(
            &PictureHash::of(&huge),
            PictureFormat::Png,
            &huge
        ));
        let long = png(256, 256, MAX_PICTURE_LEN + 1);
        assert!(!check_fetched(
            &PictureHash::of(&long),
            PictureFormat::Png,
            &long
        ));
        // A smaller picture is one.
        let small = png(64, 64, 100);
        assert!(check_fetched(
            &PictureHash::of(&small),
            PictureFormat::Png,
            &small
        ));
    }

    #[test]
    fn the_cache_drops_what_was_asked_for_longest_ago() {
        let mut cache = PictureCache::new(10_000, 3, 4);
        let (a, picture_a) = picture(1_000);
        let (b, picture_b) = picture(1_001);
        let (c, picture_c) = picture(1_002);
        let (d, picture_d) = picture(1_003);
        cache.insert(a, picture_a.clone());
        cache.insert(b, picture_b);
        cache.insert(c, picture_c);
        assert_eq!((cache.len(), cache.bytes()), (3, 3_003));
        // `a` is asked for, so `b` is the oldest when `d` comes.
        assert_eq!(cache.get(&a), Some(picture_a));
        cache.insert(d, picture_d);
        assert_eq!(cache.len(), 3);
        assert!(cache.contains(&a) && !cache.contains(&b) && cache.contains(&c));
        assert_eq!(cache.bytes(), 1_000 + 1_002 + 1_003);

        // The byte bound: one large picture pushes the others out, and
        // stays even when it alone is over the bound.
        let (large, picture_large) = picture(9_500);
        cache.insert(large, picture_large);
        assert_eq!((cache.len(), cache.bytes()), (1, 9_500));
        let (larger, picture_larger) = picture(20_000);
        cache.insert(larger, picture_larger);
        assert_eq!((cache.len(), cache.bytes()), (1, 20_000));

        // The same hash again replaces, and counts once.
        let (again, picture_again) = picture(20_000);
        cache.insert(again, picture_again);
        assert_eq!((cache.len(), cache.bytes()), (1, 20_000));
    }

    #[test]
    fn a_missing_picture_is_asked_for_again_later() {
        let start = Instant::now();
        let mut cache = PictureCache::new(10_000, 3, 2);
        let (a, picture_a) = picture(100);
        let later = start + Duration::from_secs(60);
        cache.set_missing(a, later);
        assert!(cache.is_missing(&a, start));
        assert!(!cache.is_missing(&a, later));
        // Forgotten once it ran out.
        assert!(!cache.is_missing(&a, start));

        // The list is bounded: the entry that runs out first makes room.
        let (b, _) = picture(101);
        let (c, _) = picture(102);
        cache.set_missing(a, start + Duration::from_secs(10));
        cache.set_missing(b, start + Duration::from_secs(20));
        cache.set_missing(c, start + Duration::from_secs(30));
        assert!(!cache.is_missing(&a, start));
        assert!(cache.is_missing(&b, start) && cache.is_missing(&c, start));

        // A picture that arrives is not missing.
        cache.insert(b, picture_a);
        assert!(!cache.is_missing(&b, start));
    }

    #[test]
    fn a_hash_is_64_bytes_or_none() {
        assert!(PictureHash::from_slice(&[]).is_none());
        assert!(PictureHash::from_slice(&[0; 63]).is_none());
        let hash = PictureHash::from_slice(&[0xAB; 64]).unwrap();
        assert_eq!(hash.as_bytes(), &[0xAB; 64]);
        assert_eq!(format!("{hash:?}"), "PictureHash(abababababab..)");
    }
}
