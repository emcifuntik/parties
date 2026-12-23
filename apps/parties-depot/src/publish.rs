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

use parties_update::manifest::{MAX_MANIFEST_LEN, ManifestError};
use parties_update::{Channel, Manifest, Package, hex};

use crate::answer::{Answer, Keep, Refusal};
use crate::copies::changed_by_a_release;
use crate::record::{ChannelRecord, FileRecord, Folder, Life};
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
            let (before, when) = match read {
                None => (ChannelRecord::new(), When::New),
                Some(read) => (read.record, When::Unchanged(read.etag)),
            };
            if before.life == Life::Deleting {
                return Err(being_deleted(channel));
            }
            if matches!(standing(&before, &manifest, &text)?, Standing::Same) {
                // Whoever asks twice may do so because something of the rest
                // did not work.
                return Ok(self.tell(channel, 200, "it is published already").await);
            }
            let folder = before.folder(channel);
            let checked = self.check_packages(&folder, &manifest.packages).await?;
            let run = run_of(&checked);
            if !self.fix_files(&folder, checked).await? {
                continue;
            }
            let after = before.published(&manifest, &text, &run);
            if self.write_channel(channel, &after, &when).await? {
                return Ok(self.tell(channel, 201, "it is published").await);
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

    /// Makes the checked files ones that never change again. `false` when
    /// one of them was replaced since: it has to be checked again.
    async fn fix_files(&self, folder: &Folder, checked: Vec<Checked>) -> Result<bool, Trouble> {
        for Checked { name, file, etag } in checked {
            if file.published {
                continue;
            }
            let published = FileRecord {
                published: true,
                ..file
            };
            let text = self.write_out(&published)?;
            let key = folder.file_key(&name);
            let when = When::Unchanged(etag);
            if !self.world.write(&key, text.as_bytes(), "", &when).await? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Makes the copies anew and empties the cache, and says how far that
    /// got. The release stands whatever comes of it.
    async fn tell(&self, channel: &Channel, status: u16, text: &str) -> Answer<W::File> {
        let is_copied = self.renew_manifest(channel).await;
        let is_listed = !channel.is_feature() || self.renew_features().await;
        let is_purged = self.world.purge(&changed_by_a_release(channel)).await;
        let text = if !(is_copied && is_listed) {
            format!("{text}; the copies could not be renewed: some clients see it an hour later")
        } else if !is_purged {
            format!("{text}; the cache could not be emptied: it takes up to 15 minutes")
        } else {
            text.to_owned()
        };
        Answer::text(status, Keep::Never, &text)
    }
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
