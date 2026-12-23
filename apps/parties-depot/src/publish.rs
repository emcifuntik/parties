//! Whoever has the release key brings a manifest.
//!
//! The signature is the permission: Depot asks nobody who they are. What is
//! left to check is that clients find what the manifest speaks of, and that
//! it is newer than the one that is there.
//!
//! # Two at the same time
//!
//! The record of the channel is written on the condition that it is still
//! the one that was read. Whoever loses reads again and is judged again, so
//! the manifest that was signed later stands, whichever came first.
//!
//! # The same manifest again
//!
//! A manifest is public, so anybody can bring the one that is there. That
//! costs one read and changes nothing. What still has to follow the
//! publication is in the channel's record ([`Owed`]), and only a run of the
//! release workflow, with the token of an upload, has it done once more.

use parties_update::manifest::{MAX_MANIFEST_LEN, ManifestError};
use parties_update::{Channel, Manifest, Package, hex};

use crate::answer::{Answer, Keep, Refusal};
use crate::record::{ChannelRecord, FileRecord, Folder, Life, Owed};
use crate::rules::Run;
use crate::upload::being_deleted;
use crate::world::{Trouble, When, World};
use crate::{Depot, Headers, Outcome};

/// How often a manifest is judged again because the channel changed.
const ATTEMPTS: usize = 4;

/// A file a manifest names, as it was checked.
struct Checked {
    name: String,
    file: FileRecord,
    etag: String,
}

/// What a manifest is against the one that is there.
enum Standing {
    /// It is that one.
    Same,
    /// It comes after it.
    Newer,
}

impl<W: World> Depot<'_, W> {
    /// Publishes a manifest.
    pub(crate) async fn publish(
        &self,
        channel: &Channel,
        headers: &Headers,
        body: W::Upload,
    ) -> Outcome<W> {
        let key = self.needs(&self.config.release_key)?;
        match headers.length() {
            None => return Err(Refusal::length_required()),
            Some(length) if length > MAX_MANIFEST_LEN => {
                return Err(Refusal::too_large(MAX_MANIFEST_LEN));
            }
            Some(_) => {}
        }
        let bytes = self.world.whole(body).await?;
        let manifest = Manifest::open(&bytes, key).map_err(refused)?;
        if manifest.channel != *channel {
            let text = format!("the manifest is one for {}", manifest.channel);
            return Err(Refusal::bad(text));
        }
        let text = String::from_utf8(bytes)
            .map_err(|_| Refusal::bad("the manifest is not written in ASCII"))?;
        for _ in 0..ATTEMPTS {
            let read = self.read_channel(channel).await?;
            let (before, etag) = match read {
                None => (ChannelRecord::new(), None),
                Some(read) => (read.record, Some(read.etag)),
            };
            if before.life == Life::Deleting {
                return Err(being_deleted(channel));
            }
            if let Some(etag) = &etag
                && matches!(standing(&before, &manifest, &text)?, Standing::Same)
            {
                let mut owed = before.owed;
                if !owed.is_nothing() && headers.authorization.is_some() {
                    self.admit_run(headers).await?;
                    owed = self.settle(channel, before, etag.clone()).await;
                }
                return Ok(told(200, "it is published already", owed));
            }
            let folder = before.folder(channel);
            let checked = self.check_packages(&folder, &manifest.packages).await?;
            let run = run_of(&checked);
            let after = before.published(&manifest, &text, &run);
            if !(self.claim(&folder, &before, checked).await?
                && self.keep_what_leaves(&folder, &before, &after).await?)
            {
                continue;
            }
            let when = etag.map_or(When::New, When::Unchanged);
            if let Some(etag) = self.write_channel(channel, &after, &when).await? {
                let owed = self.settle(channel, after, etag).await;
                return Ok(told(201, "it is published", owed));
            }
        }
        Err(Refusal::conflict(
            "the channel was changed at the same time, again and again: try again",
        ))
    }

    /// Checks that every package is there, as the manifest has it.
    async fn check_packages(
        &self,
        folder: &Folder,
        packages: &[Package],
    ) -> Result<Vec<Checked>, Refusal> {
        let mut checked = Vec::new();
        let mut wrong = Vec::new();
        for package in packages {
            let name = &package.name;
            let Some((file, etag)) = self.read_file(folder, name).await? else {
                wrong.push(format!("{name} is not there"));
                continue;
            };
            if file.size != package.size || file.sha256 != hex::encode(&package.sha256) {
                wrong.push(format!("{name} has other bytes"));
            } else if self.world.size(&file.bytes).await? != Some(package.size) {
                // The record says it is, but somebody removed it by hand.
                wrong.push(format!("{name} is not there"));
            } else {
                checked.push(Checked {
                    name: name.clone(),
                    file,
                    etag,
                });
            }
        }
        if wrong.is_empty() {
            Ok(checked)
        } else {
            Err(Refusal::conflict(wrong.join("; ")))
        }
    }

    /// Writes into the records of the checked files that this publication is
    /// about to name them, so that an upload that has read one of them cannot
    /// replace it any more ([`crate::upload`]). `false` when one of them was
    /// changed since: it has to be checked again.
    async fn claim(
        &self,
        folder: &Folder,
        before: &ChannelRecord,
        checked: Vec<Checked>,
    ) -> Result<bool, Trouble> {
        for Checked { name, file, etag } in checked {
            if before.has_published(&name, &file) {
                continue;
            }
            let claimed = FileRecord {
                claimed: Some(self.world.new_name()?),
                ..file
            };
            if !self.write_file(folder, &name, &claimed, etag).await? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The files of a release that is not in the record of the channel any
    /// more say themselves that they are published. They are, so nothing is
    /// wrong when the publication goes no further. `false` as above.
    async fn keep_what_leaves(
        &self,
        folder: &Folder,
        before: &ChannelRecord,
        after: &ChannelRecord,
    ) -> Result<bool, Trouble> {
        for package in before.packages() {
            let name = &package.name;
            if after.names(name) {
                continue;
            }
            let Some((file, etag)) = self.read_file(folder, name).await? else {
                continue;
            };
            let kept = FileRecord {
                published: true,
                ..file
            };
            if !self.write_file(folder, name, &kept, etag).await? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    async fn write_file(
        &self,
        folder: &Folder,
        name: &str,
        file: &FileRecord,
        etag: String,
    ) -> Result<bool, Trouble> {
        let when = When::Unchanged(etag);
        let written = self
            .write_record(&folder.file_key(name), file, "", &when)
            .await?;
        Ok(written.is_some())
    }
}

/// What whoever published reads. The release stands, whatever is still owed.
fn told<F>(status: u16, text: &str, owed: Owed) -> Answer<F> {
    let mut text = text.to_owned();
    text += if owed.cache {
        "; the cache was not emptied, so clients see it after 15 minutes at the latest"
    } else {
        ": clients see it usually at once, and after 15 minutes at the latest"
    };
    if owed.copies {
        text += "; the copy for when R2 fails is still the old one";
    }
    if !owed.is_nothing() {
        text +=
            "; the next try of the release workflow does that, or a manifest that is signed anew";
    }
    Answer::text(status, Keep::Never, &text)
}

/// The run the packages came from: the one of the first, in the order of the
/// platforms. A release has at least one package.
fn run_of(checked: &[Checked]) -> Run {
    let first = checked.first().map(|checked| &checked.file);
    Run {
        commit: first.map(|file| file.commit.clone()).unwrap_or_default(),
        number: first.map(|file| file.run.clone()).unwrap_or_default(),
    }
}

/// What `manifest` is against the newest one there was.
fn standing(before: &ChannelRecord, manifest: &Manifest, text: &str) -> Result<Standing, Refusal> {
    if before.manifest.as_deref() == Some(text) {
        return Ok(Standing::Same);
    }
    let Some(newest) = before.signed() else {
        return Ok(Standing::Newer);
    };
    let signed = manifest.signed;
    if signed > newest {
        Ok(Standing::Newer)
    } else if signed == newest {
        let text = format!("another manifest was signed at {signed}");
        Err(Refusal::conflict(text))
    } else {
        let text = format!("the manifest was signed at {signed}, and the newest one at {newest}");
        Err(Refusal::conflict(text))
    }
}

fn refused(error: ManifestError) -> Refusal {
    match error {
        ManifestError::TooLarge => Refusal::too_large(MAX_MANIFEST_LEN),
        ManifestError::BadSignature => Refusal::forbidden(error.to_string()),
        ManifestError::NotAManifest | ManifestError::Malformed(_) => {
            Refusal::bad(error.to_string())
        }
    }
}
