//! A person who came through Cloudflare Access deletes a feature.
//!
//! The mark goes first, and from then on everything in the folder of the
//! feature is answered with "gone": its clients go back to `stable` or
//! `beta`. Then the copies go, then the files in batches. A request does a
//! bounded number of batches; whatever is left, because there was too much
//! or because something failed, is done by the next request for the same
//! feature. The mark stays until something is published there again.

use parties_update::Channel;

use crate::answer::{Answer, Keep, Refusal};
use crate::record::{Folder, Life};
use crate::world::{Trouble, When, World};
use crate::{Depot, Headers, Outcome, ReadChannel};

/// The most objects that are removed at once.
pub const BATCH: u32 = 250;
/// The most batches of one request.
pub const BATCHES: usize = 4;
/// How often the mark is set again because the channel changed.
const ATTEMPTS: usize = 4;

impl<W: World> Depot<'_, W> {
    /// Deletes a feature: 200 when it is done, 202 when the same request has
    /// to come again for the rest.
    pub(crate) async fn delete(&self, channel: &Channel, headers: &Headers) -> Outcome<W> {
        let rules = self.needs(&self.config.access)?;
        let token = headers
            .access
            .as_deref()
            .ok_or_else(|| Refusal::unknown_sender("this is behind Cloudflare Access"))?;
        self.admit(token, rules).await?;
        // The browser adds what lets a person in to every request, also to
        // one that another page makes.
        let is_from_here = headers.origin.as_deref() == Some(&*rules.origin)
            && headers
                .fetch_site
                .as_deref()
                .is_none_or(|site| site == "same-origin");
        if !is_from_here {
            return Err(Refusal::forbidden(
                "the request does not come from the page of Depot",
            ));
        }
        if !channel.is_feature() {
            let text = format!("{channel} is not deleted: every client would lose its updates");
            return Err(Refusal::forbidden(text));
        }
        let marked = self.set_mark(channel).await?;
        let is_withdrawn = self.withdraw(channel).await;
        let folder = marked.record.folder(channel);
        if !self.remove_files(&folder).await? {
            let text = "a part of the files is still there: ask again";
            return Ok(Answer::text(202, Keep::Never, text));
        }
        // Another request may have come to the same end: then it is written.
        let done = marked.record.mark(Life::Deleted);
        self.write_channel(channel, &done, &When::Unchanged(marked.etag))
            .await?;
        self.world
            .log(&format!("the feature {channel} was deleted"));
        // Once more: a file that was on its way out when the mark was set
        // may have got into the cache since.
        let is_purged = self.world.purge(&everything_of(channel)).await;
        let text = if is_withdrawn && is_purged {
            "it is deleted"
        } else {
            "it is deleted; the copies or the cache could not be emptied: some clients see it later"
        };
        Ok(Answer::text(200, Keep::Never, text))
    }

    /// Writes that the channel is being deleted. Returns that record.
    async fn set_mark(&self, channel: &Channel) -> Result<ReadChannel, Refusal> {
        for _ in 0..ATTEMPTS {
            let read = self.read_channel(channel).await?;
            let Some(ReadChannel { record, etag }) = read else {
                return Err(Refusal::not_found());
            };
            if record.life == Life::Deleting {
                return Ok(ReadChannel { record, etag });
            }
            if record.life == Life::Live && !self.has_room_for_a_mark().await? {
                return Err(Refusal::conflict(
                    "there are as many names of deleted features as there may be: remove some by hand",
                ));
            }
            let mark = record.mark(Life::Deleting);
            self.write_channel(channel, &mark, &When::Unchanged(etag))
                .await?;
        }
        Err(Refusal::conflict(
            "the feature was changed at the same time: try again",
        ))
    }

    /// Takes the feature out of the copies and out of the cache.
    async fn withdraw(&self, channel: &Channel) -> bool {
        let is_unread = self.renew_manifest(channel).await;
        let is_unlisted = self.renew_features().await;
        let is_purged = self.world.purge(&everything_of(channel)).await;
        is_unread && is_unlisted && is_purged
    }

    /// Removes files in batches. `false` when there may be more.
    async fn remove_files(&self, folder: &Folder) -> Result<bool, Trouble> {
        for _ in 0..BATCHES {
            let page = self.world.list(&folder.all(), None, BATCH).await?;
            let keys = page.objects.into_iter().map(|one| one.key);
            // Not what came after another request finished this deletion.
            let keys: Vec<String> = keys.filter(|key| folder.reaches(key)).collect();
            if !keys.is_empty() {
                self.world.remove(&keys).await?;
            }
            if page.next.is_none() {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// The paths of everything a client may have read of a channel.
fn everything_of(channel: &Channel) -> Vec<String> {
    vec![format!("/client/{channel}/"), "/client/features".to_owned()]
}
