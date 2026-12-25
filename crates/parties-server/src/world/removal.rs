//! What the end of a membership takes with it: the parts a kick, a ban and
//! leaving share.
//!
//! The account goes for good, with its keys, its roles and the overwrites
//! that name it. What the member wrote stays, and so does the name they went
//! by, under the id everything they left behind goes on naming
//! (`docs/architecture/13-profiles-access-and-hardware-keys.md` section 2).

use parties_perm::{ChannelId, Timestamp};
use parties_proto::codes::CloseCode;
use parties_proto::ids::AttachmentId;
use parties_proto::v2;

use super::World;
use crate::model::{ChannelState, MemberState, PictureHash};
use crate::storage::{StorageError, Tx};

/// What removing a member takes with it.
pub(super) struct Removal {
    pub(super) member: MemberState,
    /// When the membership ended.
    at: Timestamp,
    /// The channels that carried an overwrite for the member, without it.
    channels: Vec<ChannelState>,
    /// The member's picture, when nobody else uses it.
    picture: Option<PictureHash>,
    /// The member's uploads that no message names.
    uploads: Vec<AttachmentId>,
}

impl World {
    /// What removing `member` takes with it, whoever removes them.
    pub(super) fn removal_of(&self, member: MemberState) -> Removal {
        let user = member.id;
        let target = parties_perm::OverwriteTarget::Member(user);
        let channels = self
            .d
            .channels
            .values()
            .filter(|channel| channel.overwrite_for(target).is_some())
            .cloned()
            .map(|mut channel| {
                channel
                    .overwrites
                    .retain(|overwrite| overwrite.target() != target);
                channel.revision += 1;
                channel
            })
            .collect();
        let picture = member
            .picture
            .filter(|picture| !self.picture_in_use(picture, user));
        let uploads = self
            .d
            .uploads
            .values()
            .filter(|upload| upload.uploader == user)
            .map(|upload| upload.id)
            .collect();
        Removal {
            member,
            at: self.now,
            channels,
            picture,
            uploads,
        }
    }

    pub(super) fn write_removal(tx: &Tx<'_>, removal: &Removal) -> Result<(), StorageError> {
        for channel in &removal.channels {
            tx.put_channel(channel)?;
        }
        tx.delete_member(&removal.member, removal.at)?;
        for upload in &removal.uploads {
            tx.delete_attachment(*upload)?;
        }
        if let Some(picture) = &removal.picture {
            tx.delete_picture(picture)?;
        }
        Ok(())
    }

    /// Carries a removal out in memory, after the database has taken it:
    /// the member's sessions are told and closed, everyone else learns
    /// that the member left.
    pub(super) fn apply_removal(
        &mut self,
        removal: Removal,
        kind: v2::RemovalKind,
        reason: &str,
        ban_expires_at: Option<Timestamp>,
    ) {
        let user = removal.member.id;
        self.emit_removed(user, kind, reason, ban_expires_at);
        self.d.members.remove(&user);
        for key in &removal.member.keys {
            self.keys.remove(&key.key);
        }
        if let Some(picture) = removal.picture {
            self.d.pictures.remove(&picture);
        }
        for upload in removal.uploads {
            self.d.uploads.remove(&upload);
            self.carried.remove(&upload);
            self.removed_attachments.push(upload);
        }
        let code = match kind {
            v2::RemovalKind::Banned => CloseCode::Banned,
            v2::RemovalKind::Kicked | v2::RemovalKind::Left | v2::RemovalKind::Unspecified => {
                CloseCode::Kicked
            }
        };
        for session in self.sessions_of(user) {
            self.close_session(session, code);
        }
        self.online.remove(&user);
        let touched: Vec<ChannelId> = removal.channels.iter().map(|channel| channel.id).collect();
        for channel in removal.channels {
            self.d.channels.insert(channel.id, channel);
        }
        self.emit_channels_updated(&touched);
        self.emit_member_left(user);
        self.deadline = None;
    }
}
