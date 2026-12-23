//! The keys of the cache on disk, and the three things done with them:
//! naming a file, sealing it, and opening it
//! (`docs/architecture/08-client-design.md` section 6.4).
//!
//! Pure: nothing here touches a file, a clock or a source of random
//! numbers. The nonce of a file is an argument.
//!
//! # The keys
//!
//! A server gives every member that signs in the same 32 random bytes,
//! its *cache key* (`Ready.picture_cache_key`,
//! `docs/architecture/03-protocol-v2.md` section 5.3). The client holds it
//! in memory only ([`CacheSecret`]) and derives two keys from it, each for
//! one use:
//!
//! ```text
//! seal key = HKDF-SHA256(ikm = cache key, salt = server identity key,
//!                        info = "parties/picture-cache/seal/v1", 32 bytes)
//! name key = HKDF-SHA256(ikm = cache key, salt = server identity key,
//!                        info = "parties/picture-cache/name/v1", 32 bytes)
//! ```
//!
//! and a third value that is no key and no secret, the *mark* of the
//! folder:
//!
//! ```text
//! mark     = HKDF-SHA256(ikm = cache key, salt = server identity key,
//!                        info = "parties/picture-cache/check/v1", 32 bytes)
//! ```
//!
//! It is written into the folder of the server next to the files. A
//! session whose keys give another mark knows that the folder was filled
//! with another cache key, whose files it could neither find nor open: it
//! removes them instead of leaving them to take room. A server keeps its
//! identity key and its cache key in one database (decision D-38), so a
//! folder that holds such files was damaged or filled by hand. The mark tells
//! nothing of the two keys: the outputs of HKDF for different labels are
//! independent.
//!
//! # The folder of a server
//!
//! Stable and not secret, so that the files of a server can be counted
//! and removed in a run that does not have its key:
//!
//! ```text
//! folder = SHA-256("parties/picture-cache/folder/v1" || 0x00
//!                  || server identity key)[..16]
//! ```
//!
//! # A file
//!
//! ```text
//! name = HMAC-SHA256(name key, SHA-512 of the content)
//! file = nonce (12 bytes) || AES-256-GCM(seal key, nonce,
//!                                        aad = folder || name, content)
//!        (the ciphertext, then the tag of 16 bytes)
//! ```
//!
//! The name does not tell which picture a file is to somebody who does
//! not have the key, and the same picture has another name in the folder
//! of every server. The name is authenticated with the content, so a
//! file that was moved to the name of another one does not open. The
//! nonce is random; with at most some ten thousand files a key two files
//! never share one in practice (the bound for random nonces of 96 bits is
//! 2^32 files a key).
//!
//! The cipher, the derivation and the keyed hash are those of `ring`,
//! which the transport's TLS already uses.

use core::sync::atomic::{AtomicBool, Ordering};

use parties_identity::{PublicKey, Zeroizing};
use parties_proto::limits::PICTURE_CACHE_KEY_LEN;
use parties_proto::v2::Ready;
use ring::{aead, hkdf, hmac};
use sha2::{Digest, Sha256};

use crate::pictures::PictureHash;

/// The label of the key that seals files.
pub(crate) const SEAL_LABEL: &[u8] = b"parties/picture-cache/seal/v1";

/// The label of the key that names files.
pub(crate) const NAME_LABEL: &[u8] = b"parties/picture-cache/name/v1";

/// The label of the mark of a folder: which cache key filled it.
pub(crate) const CHECK_LABEL: &[u8] = b"parties/picture-cache/check/v1";

/// The bytes of the mark of a folder.
pub(crate) const CHECK_LEN: usize = 32;

/// The label of the folder of a server.
pub(crate) const FOLDER_LABEL: &[u8] = b"parties/picture-cache/folder/v1";

/// The bytes of the name of a server's folder.
pub(crate) const FOLDER_LEN: usize = 16;

/// The bytes of the name of a file.
pub(crate) const NAME_LEN: usize = 32;

/// The bytes of the nonce a file starts with.
pub(crate) const NONCE_LEN: usize = aead::NONCE_LEN;

/// The bytes of the tag a file ends with.
pub(crate) const TAG_LEN: usize = 16;

/// How much longer a file is than its content.
pub(crate) const SEAL_OVERHEAD: u64 = (NONCE_LEN + TAG_LEN) as u64;

/// Lowercase hexadecimal digits.
pub(crate) fn hex(bytes: &[u8]) -> String {
    use core::fmt::Write as _;
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        // Writing to a string does not fail.
        let _ = write!(text, "{byte:02x}");
    }
    text
}

/// The bytes `text` states: `None` for anything but `2 * N` lowercase
/// hexadecimal digits.
pub(crate) fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != N * 2 {
        return None;
    }
    let mut bytes = [0_u8; N];
    for (byte, pair) in bytes.iter_mut().zip(text.as_bytes().chunks_exact(2)) {
        let digit = |character: u8| match character {
            b'0'..=b'9' => Some(character - b'0'),
            b'a'..=b'f' => Some(character - b'a' + 10),
            _ => None,
        };
        *byte = digit(pair[0])? << 4 | digit(pair[1])?;
    }
    Some(bytes)
}

/// The folder of a server under the folder of the cache. Not a secret: it
/// follows from the server's identity key, which the list of parties
/// holds as well.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct ServerFolder(pub(crate) [u8; FOLDER_LEN]);

impl ServerFolder {
    /// The folder of the server with this identity key.
    pub(crate) fn of(server: &PublicKey) -> Self {
        let digest = Sha256::new()
            .chain_update(FOLDER_LABEL)
            .chain_update([0])
            .chain_update(server.as_bytes())
            .finalize();
        let mut folder = [0; FOLDER_LEN];
        folder.copy_from_slice(&digest[..FOLDER_LEN]);
        Self(folder)
    }

    /// Its name on disk: 32 lowercase hexadecimal digits.
    pub(crate) fn name(&self) -> String {
        hex(&self.0)
    }

    /// The folder a name on disk states.
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        unhex(name).map(Self)
    }
}

impl core::fmt::Debug for ServerFolder {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "ServerFolder({}..)", hex(&self.0[..4]))
    }
}

/// The name of a file within the folder of its server. Not a secret, and
/// of no use without the key it was made with.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct FileName(pub(crate) [u8; NAME_LEN]);

impl FileName {
    /// The name on disk: 64 lowercase hexadecimal digits.
    pub(crate) fn name(&self) -> String {
        hex(&self.0)
    }

    /// The name a name on disk states.
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        unhex(name).map(Self)
    }
}

impl core::fmt::Debug for FileName {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "FileName({}..)", hex(&self.0[..4]))
    }
}

/// A file of the cache: whose it is, and its name there. What the index
/// counts and the folder holds; neither says which picture it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Entry {
    /// The folder of the server the file came from.
    pub server: ServerFolder,
    /// The name of the file in that folder.
    pub name: FileName,
}

impl Entry {
    /// What a file is sealed with besides its content: where it is.
    fn bound(&self) -> [u8; FOLDER_LEN + NAME_LEN] {
        let mut bound = [0; FOLDER_LEN + NAME_LEN];
        bound[..FOLDER_LEN].copy_from_slice(&self.server.0);
        bound[FOLDER_LEN..].copy_from_slice(&self.name.0);
        bound
    }
}

/// The cache key of a server, as the server gave it at sign-in. Held in
/// memory only, never written anywhere, wiped when dropped, and not shown
/// by `Debug`.
pub(crate) struct CacheSecret(Zeroizing<[u8; PICTURE_CACHE_KEY_LEN]>);

impl CacheSecret {
    /// The key these bytes are: `None` for anything but 32 bytes, which
    /// is what a server that gives no key sends.
    pub(crate) fn from_slice(bytes: &[u8]) -> Option<Self> {
        let mut key = Zeroizing::new([0; PICTURE_CACHE_KEY_LEN]);
        if bytes.len() != key.len() {
            return None;
        }
        key.copy_from_slice(bytes);
        Some(Self(key))
    }

    /// Takes the key out of a state snapshot. The snapshot does not hold
    /// it afterwards, so nothing that keeps or prints the snapshot keeps
    /// or prints the key.
    pub(crate) fn take(ready: &mut Ready) -> Option<Self> {
        let bytes = core::mem::take(&mut ready.picture_cache_key);
        Self::from_slice(&bytes)
    }
}

impl core::fmt::Debug for CacheSecret {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("CacheSecret(..)")
    }
}

/// The keys of one server's files, derived from its cache key, and the
/// folder they belong to. A session holds them for as long as it lives;
/// they are wiped when dropped and not shown by `Debug`.
pub(crate) struct ServerKeys {
    folder: ServerFolder,
    seal: Zeroizing<[u8; 32]>,
    name: Zeroizing<[u8; 32]>,
    /// What the folder holds when these keys filled it. Not a secret.
    check: [u8; CHECK_LEN],
    /// The folder was looked at: it has this mark, or was emptied.
    checked: AtomicBool,
    /// The folder was removed (the member was removed, or left): nothing
    /// is read or written with these keys any more.
    revoked: AtomicBool,
}

impl core::fmt::Debug for ServerKeys {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ServerKeys")
            .field("folder", &self.folder)
            .field("revoked", &self.revoked())
            .finish_non_exhaustive()
    }
}

impl ServerKeys {
    /// Derives the keys of the server with the identity key `server` from
    /// the cache key it gave. `None` only if the derivation refuses 32
    /// bytes, which it does not.
    pub(crate) fn derive(secret: &CacheSecret, server: &PublicKey) -> Option<Self> {
        let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, server.as_bytes()).extract(&secret.0[..]);
        let expand = |label: &[u8]| {
            let mut key = Zeroizing::new([0_u8; 32]);
            prk.expand(&[label], hkdf::HKDF_SHA256)
                .and_then(|okm| okm.fill(&mut key[..]))
                .ok()?;
            Some(key)
        };
        Some(Self {
            folder: ServerFolder::of(server),
            seal: expand(SEAL_LABEL)?,
            name: expand(NAME_LABEL)?,
            check: *expand(CHECK_LABEL)?,
            checked: AtomicBool::new(false),
            revoked: AtomicBool::new(false),
        })
    }

    /// The mark of a folder these keys filled.
    pub(crate) const fn check(&self) -> &[u8; CHECK_LEN] {
        &self.check
    }

    /// Whether the folder was compared with the mark already.
    pub(crate) fn checked(&self) -> bool {
        self.checked.load(Ordering::Acquire)
    }

    /// The folder was compared with the mark.
    pub(crate) fn set_checked(&self) {
        self.checked.store(true, Ordering::Release);
    }

    /// The folder of the server.
    pub(crate) const fn folder(&self) -> ServerFolder {
        self.folder
    }

    /// Whether the keys were given up.
    pub(crate) fn revoked(&self) -> bool {
        self.revoked.load(Ordering::Acquire)
    }

    /// Gives the keys up: from now on nothing opens and nothing is
    /// sealed with them.
    pub(crate) fn revoke(&self) {
        self.revoked.store(true, Ordering::Release);
    }

    /// The file the content with this hash is kept in.
    pub(crate) fn entry(&self, hash: &PictureHash) -> Entry {
        let key = hmac::Key::new(hmac::HMAC_SHA256, &self.name[..]);
        let tag = hmac::sign(&key, hash.as_bytes());
        let mut name = [0; NAME_LEN];
        name.copy_from_slice(tag.as_ref());
        Entry {
            server: self.folder,
            name: FileName(name),
        }
    }

    fn cipher(&self) -> Option<aead::LessSafeKey> {
        aead::UnboundKey::new(&aead::AES_256_GCM, &self.seal[..])
            .ok()
            .map(aead::LessSafeKey::new)
    }

    /// Seals `content` as the file `entry`, with a nonce that no other
    /// file of these keys has. `None` only if the cipher refuses, which
    /// it does for content beyond what one nonce may seal (64 GiB) and
    /// for nothing a cache holds.
    pub(crate) fn seal(
        &self,
        entry: &Entry,
        nonce: [u8; NONCE_LEN],
        content: &[u8],
    ) -> Option<Vec<u8>> {
        let mut file = Vec::with_capacity(NONCE_LEN + content.len() + TAG_LEN);
        file.extend_from_slice(&nonce);
        file.extend_from_slice(content);
        let tag = self
            .cipher()?
            .seal_in_place_separate_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(entry.bound()),
                &mut file[NONCE_LEN..],
            )
            .ok()?;
        file.extend_from_slice(tag.as_ref());
        Some(file)
    }

    /// The content of the file `entry`, when `file` is what these keys
    /// sealed under that name. `None` for anything else: another key,
    /// another name, a changed byte, a file cut short.
    pub(crate) fn open(&self, entry: &Entry, mut file: Vec<u8>) -> Option<Vec<u8>> {
        if file.len() < NONCE_LEN + TAG_LEN {
            return None;
        }
        let nonce = aead::Nonce::try_assume_unique_for_key(&file[..NONCE_LEN]).ok()?;
        let len = self
            .cipher()?
            .open_in_place(
                nonce,
                aead::Aad::from(entry.bound()),
                &mut file[NONCE_LEN..],
            )
            .ok()?
            .len();
        // The content is where the ciphertext was; the nonce goes from
        // the front and the tag from the end.
        file.copy_within(NONCE_LEN..NONCE_LEN + len, 0);
        file.truncate(len);
        Some(file)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    // The crates of the same names as the modules of `ring`.
    use ::hkdf::Hkdf;
    use ::hmac::{Hmac, KeyInit, Mac as _};
    use parties_identity::SigningKey;

    use super::*;

    /// The identity key of a server, by a mark.
    pub(crate) fn server(mark: u8) -> PublicKey {
        SigningKey::from_seed(&[mark; 32]).public_key()
    }

    /// The cache key of a server, by a mark.
    pub(crate) fn secret(mark: u8) -> CacheSecret {
        CacheSecret::from_slice(&[mark; PICTURE_CACHE_KEY_LEN]).expect("32 bytes")
    }

    /// The keys of the server `mark` with the cache key of the same mark.
    pub(crate) fn keys(mark: u8) -> ServerKeys {
        ServerKeys::derive(&secret(mark), &server(mark)).expect("derived")
    }

    const NONCE: [u8; NONCE_LEN] = [7; NONCE_LEN];

    #[test]
    fn the_keys_are_what_hkdf_gives_for_the_labels() {
        // Against another implementation of RFC 5869.
        let derived = keys(3);
        let other = Hkdf::<sha2::Sha256>::new(Some(server(3).as_bytes()), &[3; 32]);
        let expand = |label: &[u8]| {
            let mut key = [0_u8; 32];
            other.expand(label, &mut key).expect("32 bytes");
            key
        };
        assert_eq!(*derived.seal, expand(b"parties/picture-cache/seal/v1"));
        assert_eq!(*derived.name, expand(b"parties/picture-cache/name/v1"));
        assert_eq!(derived.check, expand(b"parties/picture-cache/check/v1"));
        assert_ne!(*derived.seal, *derived.name);
        assert!(derived.check != *derived.seal && derived.check != *derived.name);
        // Another cache key, or another server with the same cache key:
        // other keys.
        let other_secret = ServerKeys::derive(&secret(4), &server(3)).expect("derived");
        let other_server = ServerKeys::derive(&secret(3), &server(4)).expect("derived");
        for other in [&other_secret, &other_server] {
            assert_ne!(*other.seal, *derived.seal);
            assert_ne!(*other.name, *derived.name);
            assert_ne!(other.check, derived.check);
        }
    }

    #[test]
    fn a_name_is_the_keyed_hash_of_the_content_hash_and_not_the_hash() {
        let keys = keys(3);
        let hash = PictureHash::of(b"a picture");
        let entry = keys.entry(&hash);
        // Against another implementation of HMAC.
        let mut mac =
            <Hmac<sha2::Sha256> as KeyInit>::new_from_slice(&keys.name[..]).expect("a key");
        mac.update(hash.as_bytes());
        assert_eq!(entry.name.0[..], mac.finalize().into_bytes()[..]);
        assert_eq!(entry.server, ServerFolder::of(&server(3)));
        // The name is no part of the hash, and the hash no part of it.
        let name = entry.name.name();
        assert_eq!(name.len(), 64);
        assert!(!hex(hash.as_bytes()).contains(&name));
        assert_eq!(FileName::from_name(&name), Some(entry.name));
        // The same picture is another file for another server.
        assert_ne!(super::tests::keys(4).entry(&hash).name, entry.name);
        assert_ne!(super::tests::keys(4).entry(&hash).server, entry.server);
        // Another picture, another name.
        assert_ne!(keys.entry(&PictureHash::of(b"another")).name, entry.name);
    }

    #[test]
    fn the_folder_of_a_server_follows_from_its_key_alone() {
        let folder = ServerFolder::of(&server(3));
        let digest = Sha256::new()
            .chain_update(b"parties/picture-cache/folder/v1\0")
            .chain_update(server(3).as_bytes())
            .finalize();
        assert_eq!(folder.0[..], digest[..16]);
        assert_ne!(folder, ServerFolder::of(&server(4)));
        let name = folder.name();
        assert_eq!(name.len(), 32);
        assert_eq!(ServerFolder::from_name(&name), Some(folder));
        // Upper case, another length, another character, a path.
        assert_eq!(ServerFolder::from_name(&name.to_uppercase()), None);
        assert_eq!(ServerFolder::from_name(&name[..30]), None);
        assert_eq!(ServerFolder::from_name(&format!("{}zz", &name[..30])), None);
        assert_eq!(
            ServerFolder::from_name(&format!("../{}", &name[..29])),
            None
        );
        assert_eq!(ServerFolder::from_name(""), None);
    }

    #[test]
    fn a_file_is_the_nonce_the_ciphertext_and_the_tag() {
        let keys = keys(3);
        let content = b"what a picture is made of, more or less".to_vec();
        let entry = keys.entry(&PictureHash::of(&content));
        let file = keys.seal(&entry, NONCE, &content).expect("sealed");
        assert_eq!(file.len(), content.len() + NONCE_LEN + TAG_LEN);
        assert_eq!(file.len() as u64, content.len() as u64 + SEAL_OVERHEAD);
        assert_eq!(file[..NONCE_LEN], NONCE);
        // No run of the content is in the file.
        for window in content.windows(8) {
            assert!(!file.windows(8).any(|run| run == window));
        }
        assert_eq!(keys.open(&entry, file.clone()), Some(content.clone()));
        // Another nonce, another file, the same content.
        let again = keys.seal(&entry, [8; NONCE_LEN], &content).expect("sealed");
        assert_ne!(again[NONCE_LEN..], file[NONCE_LEN..]);
        assert_eq!(keys.open(&entry, again), Some(content));
        // Nothing at all is a file too.
        let empty = keys.seal(&entry, NONCE, &[]).expect("sealed");
        assert_eq!(empty.len(), NONCE_LEN + TAG_LEN);
        assert_eq!(keys.open(&entry, empty), Some(Vec::new()));
    }

    #[test]
    fn nothing_opens_but_what_was_sealed_under_that_name_with_that_key() {
        let keys = keys(3);
        let content = vec![0x5A; 1_000];
        let entry = keys.entry(&PictureHash::of(&content));
        let file = keys.seal(&entry, NONCE, &content).expect("sealed");

        // Another cache key for the same server.
        let wrong = ServerKeys::derive(&secret(4), &server(3)).expect("derived");
        assert_eq!(wrong.open(&entry, file.clone()), None);
        // Moved to the name of another file, or to another server's
        // folder.
        let other = keys.entry(&PictureHash::of(b"another"));
        assert_eq!(keys.open(&other, file.clone()), None);
        let elsewhere = Entry {
            server: ServerFolder::of(&server(4)),
            name: entry.name,
        };
        assert_eq!(keys.open(&elsewhere, file.clone()), None);
        // Any one bit: in the nonce, in the ciphertext, in the tag.
        for at in [0, NONCE_LEN, NONCE_LEN + 500, file.len() - 1] {
            let mut changed = file.clone();
            changed[at] ^= 1;
            assert_eq!(keys.open(&entry, changed), None, "byte {at}");
        }
        // Cut short, anywhere; longer.
        for len in [
            0,
            1,
            NONCE_LEN,
            NONCE_LEN + TAG_LEN - 1,
            500,
            file.len() - 1,
        ] {
            assert_eq!(keys.open(&entry, file[..len].to_vec()), None, "{len}");
        }
        let mut longer = file.clone();
        longer.push(0);
        assert_eq!(keys.open(&entry, longer), None);
        // And the file itself still opens.
        assert_eq!(keys.open(&entry, file), Some(content));
    }

    #[test]
    fn a_key_is_32_bytes_or_none_and_is_taken_out_of_the_snapshot() {
        assert!(CacheSecret::from_slice(&[]).is_none());
        assert!(CacheSecret::from_slice(&[1; 31]).is_none());
        assert!(CacheSecret::from_slice(&[1; 33]).is_none());
        let mut ready = Ready {
            picture_cache_key: vec![0xC3; 32].into(),
            ..Ready::default()
        };
        let secret = CacheSecret::take(&mut ready).expect("a key");
        assert_eq!(*secret.0, [0xC3; 32]);
        assert!(ready.picture_cache_key.is_empty());
        assert!(CacheSecret::take(&mut ready).is_none());
    }

    #[test]
    fn neither_the_key_nor_what_is_derived_from_it_is_shown() {
        let secret = CacheSecret::from_slice(&[0xC3; 32]).expect("32 bytes");
        let keys = ServerKeys::derive(&secret, &server(3)).expect("derived");
        let shown = format!("{secret:?} {keys:?}");
        assert_eq!(
            shown,
            format!(
                "CacheSecret(..) ServerKeys {{ folder: ServerFolder({}..), revoked: false, .. }}",
                &ServerFolder::of(&server(3)).name()[..8]
            )
        );
        for bytes in [&secret.0[..], &keys.seal[..], &keys.name[..]] {
            assert!(!shown.contains(&hex(bytes)));
            assert!(!shown.contains(&hex(&bytes[..4])));
            assert!(!shown.contains(&format!("{bytes:?}")));
            assert!(!shown.contains(&format!("{:?}", &bytes[..4])));
        }
    }

    #[test]
    fn keys_that_were_given_up_say_so() {
        let keys = keys(3);
        assert!(!keys.revoked());
        keys.revoke();
        assert!(keys.revoked());
    }

    #[test]
    fn hexadecimal_is_lowercase_and_exact() {
        assert_eq!(hex(&[0x00, 0xAB, 0x10]), "00ab10");
        assert_eq!(unhex::<3>("00ab10"), Some([0x00, 0xAB, 0x10]));
        assert_eq!(unhex::<3>("00AB10"), None);
        assert_eq!(unhex::<3>("00ab1"), None);
        assert_eq!(unhex::<3>("00ab1g"), None);
        assert_eq!(unhex::<0>(""), Some([]));
    }
}
