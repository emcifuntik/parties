//! A run of the release workflow brings a file.
//!
//! # Why a published file is never replaced, whoever comes at the same time
//!
//! The bytes of an upload go under a key of their own that nobody writes
//! again. What a name stands for is said by its [`FileRecord`], and that is
//! only ever written on the condition that it is still the one that was
//! read. A publication turns the records of its packages into published ones
//! under the same condition, before it writes the manifest
//! ([`crate::publish`]). So of an upload and a publication that both read
//! the old record only one can write it:
//!
//! | First | Then |
//! |---|---|
//! | The upload | The publication finds another record than the one it checked, checks again, and names the file as another one than its manifest speaks of |
//! | The publication | The upload is refused, and its bytes go |
//!
//! The bytes a record stood for are removed only by the upload that took
//! their place, so they are never ones of a published record.

use parties_update::{Channel, hex};

use crate::answer::{Answer, Keep, Refusal};
use crate::record::{ChannelRecord, FileRecord, Folder, Life};
use crate::world::{Stored, Trouble, When, World};
use crate::{Depot, Headers, Outcome, ReadChannel, SHA256_HEADER};

/// The largest file that is taken, in bytes. Cloudflare takes a body of at
/// most 100 MB on every plan but the largest.
pub const MAX_UPLOAD_LEN: u64 = 95_000_000;

impl<W: World> Depot<'_, W> {
    /// Takes a file into a channel. The token, the length and the digest are
    /// judged before anything of the body is read.
    pub(crate) async fn upload(
        &self,
        channel: &Channel,
        name: &str,
        headers: &Headers,
        body: W::Upload,
    ) -> Outcome<W> {
        let rules = self.needs(&self.config.github)?;
        let token = headers
            .authorization
            .as_deref()
            .and_then(|value| value.strip_prefix("Bearer "))
            .ok_or_else(|| Refusal::unknown_sender("an upload needs the token of a run"))?;
        let run = self.admit(token, rules).await?;
        let size = match headers.length() {
            None => return Err(Refusal::length_required()),
            Some(0) => return Err(Refusal::bad("the file is empty")),
            Some(size) if size > MAX_UPLOAD_LEN => {
                return Err(Refusal::too_large(MAX_UPLOAD_LEN));
            }
            Some(size) => size,
        };
        let named = headers.sha256.as_deref().unwrap_or_default();
        let sha256: [u8; 32] = hex::decode(named)
            .ok_or_else(|| Refusal::bad(format!("{SHA256_HEADER} names no SHA-256")))?;

        let before = self.read_channel(channel).await?;
        self.check_room(channel, before.as_ref()).await?;
        let folder = match &before {
            None => ChannelRecord::new().folder(channel),
            Some(read) => read.record.folder(channel),
        };
        let read = self.read_file(&folder, name).await?;
        if let Some((file, _)) = &read
            && file.published
        {
            if (file.size, &*file.sha256) != (size, named) {
                return Err(already_published(name));
            }
            return Ok(Answer::text(200, Keep::Never, "it is there already"));
        }

        let bytes = folder.bytes_key(name, &self.world.new_name()?);
        if self.world.store(&bytes, body, &sha256).await? == Stored::OtherDigest {
            let text = format!("the file has another digest than {SHA256_HEADER} says");
            return Err(Refusal::bad(text));
        }
        let file = FileRecord {
            sha256: named.to_owned(),
            size,
            commit: run.commit,
            run: run.number,
            published: false,
            bytes,
        };
        let when = match &read {
            None => When::New,
            Some((_, etag)) => When::Unchanged(etag.clone()),
        };
        let text = self.write_out(&file)?;
        let key = folder.file_key(name);
        if !self.world.write(&key, text.as_bytes(), "", &when).await? {
            // Nobody knows of them. When they stay, nothing is wrong.
            let _ = self.world.remove(&[file.bytes]).await;
            let text = format!("{name} was changed at the same time: try again");
            return Err(Refusal::conflict(text));
        }
        let is_new = read.is_none();
        if let Some((old, _)) = read {
            let _ = self.world.remove(&[old.bytes]).await;
        }
        if !self.make_channel(channel, &folder).await? {
            // Nobody finds them there any more.
            let _ = self.world.remove(&[key, file.bytes]).await;
            return Err(being_deleted(channel));
        }
        let status = if is_new { 201 } else { 200 };
        Ok(Answer::text(status, Keep::Never, "it is there"))
    }

    /// Whether a file may come into the channel now.
    async fn check_room(
        &self,
        channel: &Channel,
        read: Option<&ReadChannel>,
    ) -> Result<(), Refusal> {
        match read.map(|read| read.record.life) {
            Some(Life::Live) => Ok(()),
            Some(Life::Deleting) => Err(being_deleted(channel)),
            None if !channel.is_feature() => Ok(()),
            None | Some(Life::Deleted) => {
                let has_room = self.has_room_for_a_feature().await?;
                has_room.then_some(()).ok_or_else(|| {
                    Refusal::conflict("there are as many features as there may be: delete one")
                })
            }
        }
    }

    /// The first file makes the channel. A channel that was deleted stays
    /// so until something is published there. `false` when it was deleted
    /// since the file went into `folder`.
    async fn make_channel(&self, channel: &Channel, folder: &Folder) -> Result<bool, Trouble> {
        let mut now = self.read_channel(channel).await?;
        if now.is_none() {
            let record = ChannelRecord::new();
            if self.write_channel(channel, &record, &When::New).await? {
                return Ok(true);
            }
            // Another file of the release made it, or more has happened.
            now = self.read_channel(channel).await?;
        }
        Ok(now.is_some_and(|now| {
            now.record.life != Life::Deleting && now.record.folder(channel) == *folder
        }))
    }
}

/// The answer to whoever writes into a channel that is being deleted.
pub(crate) fn being_deleted(channel: &Channel) -> Refusal {
    let text = format!("{channel} is being deleted: finish that first, and try again");
    Refusal::conflict(text)
}

fn already_published(name: &str) -> Refusal {
    Refusal::conflict(format!(
        "{name} was published with other bytes, and a published file is never replaced"
    ))
}
