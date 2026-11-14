//! The user's profile picture
//! (`docs/rust-rewrite/13-profiles-access-and-hardware-keys.md` section 3).
//!
//! The picture lives on the client. What is stored is the normalised file
//! (256 by 256 pixels, JPEG or PNG, at most 128 KiB) and its SHA-512, which
//! is what the client sends on every connection; a server asks for the bytes
//! only when it does not hold that hash yet.
//!
//! Normalising (cropping, scaling, encoding) needs an image decoder and is
//! done before the picture gets here. The store checks what it can check
//! without one: the size, and that the file starts as a JPEG or a PNG does.
//! The type is taken from the content, never from the caller. When a picture
//! is read back, its hash is computed again and compared, so a damaged file
//! is an error and not a picture that servers would refuse.

use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha512};

use crate::db::Store;
use crate::error::StoreError;
use crate::limits::{MAX_PICTURE_LEN, PICTURE_HASH_LEN};
use crate::time::Timestamp;

/// The file type of a profile picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PictureType {
    /// JPEG.
    Jpeg,
    /// PNG.
    Png,
}

impl PictureType {
    /// The type of a file, from the bytes it starts with.
    #[must_use]
    pub fn sniff(bytes: &[u8]) -> Option<Self> {
        const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF];
        const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        if bytes.starts_with(JPEG) {
            Some(Self::Jpeg)
        } else if bytes.starts_with(PNG) {
            Some(Self::Png)
        } else {
            None
        }
    }

    /// The media type: `image/jpeg` or `image/png`.
    #[must_use]
    pub const fn media_type(self) -> &'static str {
        match self {
            Self::Jpeg => "image/jpeg",
            Self::Png => "image/png",
        }
    }

    const fn number(self) -> u8 {
        match self {
            Self::Jpeg => 1,
            Self::Png => 2,
        }
    }

    const fn from_number(number: i64) -> Option<Self> {
        match number {
            1 => Some(Self::Jpeg),
            2 => Some(Self::Png),
            _ => None,
        }
    }
}

/// What is known about the stored picture without its bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PictureInfo {
    /// The SHA-512 of the file: `picture_sha512` of the handshake.
    pub sha512: [u8; PICTURE_HASH_LEN],
    /// The size of the file, in bytes.
    pub len: usize,
    /// The file type.
    pub picture_type: PictureType,
    /// When the picture was set.
    pub updated_at: Timestamp,
}

/// The stored picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfilePicture {
    /// Hash, size, type and time.
    pub info: PictureInfo,
    /// The file.
    pub bytes: Vec<u8>,
}

const BAD_PICTURE: StoreError = StoreError::Corrupt {
    what: "a profile picture",
};

fn sha512(bytes: &[u8]) -> [u8; PICTURE_HASH_LEN] {
    Sha512::digest(bytes).into()
}

fn info(
    sha512: Vec<u8>,
    len: i64,
    picture_type: i64,
    updated_at: i64,
) -> Result<PictureInfo, StoreError> {
    let len = usize::try_from(len)
        .ok()
        .filter(|len| (1..=MAX_PICTURE_LEN).contains(len))
        .ok_or(BAD_PICTURE)?;
    Ok(PictureInfo {
        sha512: sha512.try_into().map_err(|_| BAD_PICTURE)?,
        len,
        picture_type: PictureType::from_number(picture_type).ok_or(BAD_PICTURE)?,
        updated_at: Timestamp::from_unix_millis(updated_at),
    })
}

impl Store {
    /// Stores the normalised picture file, replacing the one before it, and
    /// returns its hash.
    ///
    /// # Errors
    ///
    /// [`StoreError::Value`] for an empty file, one over
    /// [`MAX_PICTURE_LEN`], or one that is neither a JPEG nor a PNG.
    pub fn set_profile_picture(
        &mut self,
        bytes: &[u8],
        now: Timestamp,
    ) -> Result<PictureInfo, StoreError> {
        const REFUSED: StoreError = StoreError::Value {
            field: "profile picture",
        };
        if !(1..=MAX_PICTURE_LEN).contains(&bytes.len()) {
            return Err(REFUSED);
        }
        let picture_type = PictureType::sniff(bytes).ok_or(REFUSED)?;
        let info = PictureInfo {
            sha512: sha512(bytes),
            len: bytes.len(),
            picture_type,
            updated_at: now,
        };
        self.conn.execute(
            "INSERT INTO profile_picture (id, bytes, sha512, media_type, updated_at) \
             VALUES (1, ?1, ?2, ?3, ?4) \
             ON CONFLICT (id) DO UPDATE SET bytes = excluded.bytes, sha512 = excluded.sha512, \
                 media_type = excluded.media_type, updated_at = excluded.updated_at",
            params![
                bytes,
                info.sha512.as_slice(),
                picture_type.number(),
                now.unix_millis()
            ],
        )?;
        Ok(info)
    }

    /// Hash, size and type of the picture, without reading the file; `None`
    /// when the user has no picture. This is what a connection needs.
    ///
    /// # Errors
    ///
    /// [`StoreError::Corrupt`] if the row does not hold what this crate
    /// writes.
    pub fn profile_picture_info(&self) -> Result<Option<PictureInfo>, StoreError> {
        self.conn
            .query_row(
                "SELECT sha512, length(bytes), media_type, updated_at \
                 FROM profile_picture WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?
            .map(|(sha512, len, picture_type, updated_at)| {
                info(sha512, len, picture_type, updated_at)
            })
            .transpose()
    }

    /// The picture with its bytes; `None` when the user has no picture.
    ///
    /// # Errors
    ///
    /// [`StoreError::Corrupt`] if the row does not hold what this crate
    /// writes, or if the file no longer has the stored hash or type.
    pub fn profile_picture(&self) -> Result<Option<ProfilePicture>, StoreError> {
        let Some(info) = self.profile_picture_info()? else {
            return Ok(None);
        };
        let bytes: Vec<u8> = self.conn.query_row(
            "SELECT bytes FROM profile_picture WHERE id = 1",
            [],
            |row| row.get(0),
        )?;
        let intact = bytes.len() == info.len
            && sha512(&bytes) == info.sha512
            && PictureType::sniff(&bytes) == Some(info.picture_type);
        if !intact {
            return Err(BAD_PICTURE);
        }
        Ok(Some(ProfilePicture { info, bytes }))
    }

    /// Goes back to having no picture. Returns whether there was one.
    ///
    /// # Errors
    ///
    /// [`StoreError::Database`].
    pub fn remove_profile_picture(&mut self) -> Result<bool, StoreError> {
        let removed = self
            .conn
            .execute("DELETE FROM profile_picture WHERE id = 1", [])?;
        Ok(removed > 0)
    }
}
