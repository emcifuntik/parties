//! Building the routing table and the address bans from the world's state.
//! The rules are in the documentation of [`crate::routing`].

use std::collections::HashMap;
use std::sync::Arc;

use parties_perm::Permissions;
use parties_proto::ids::SessionId;

use super::access::Perm;
use super::{Session, World};
use crate::routing::{AddressBans, RoutingTable, TrackKind, TrackRoute, VideoLimits};

impl World {
    /// The routing table as it follows from the world's state now, built
    /// from scratch. After every call it routes the same way as
    /// [`World::routing`]; the property tests hold the world to that.
    #[must_use]
    pub fn routing_from_scratch(&self) -> RoutingTable {
        self.compute_routing(self.routing.epoch())
    }

    pub(super) fn compute_routing(&self, epoch: u64) -> RoutingTable {
        let now = self.now;
        let mut tracks = HashMap::with_capacity(self.tracks.len());
        for track in self.tracks.values() {
            let owner = self.sessions.get(&track.session);
            let member = self.d.members.get(&track.user);
            let channel = self.d.channels.get(&track.channel);
            let (Some(owner), Some(member), Some(channel)) = (owner, member, channel) else {
                continue;
            };
            let held =
                Perm::new(&self.d, self.everyone, &self.local, member).in_channel(channel, now);
            let self_muted = owner.seat.as_ref().is_none_or(|seat| seat.self_muted);
            let may_send = match track.kind {
                TrackKind::Voice => {
                    held.contains(Permissions::SPEAK) && !self_muted && !member.server_muted
                }
                TrackKind::AuxAudio => {
                    held.contains(Permissions::USE_AUX_AUDIO) && !member.server_muted
                }
                TrackKind::Screen => held.contains(Permissions::STREAM_SCREEN),
                TrackKind::Camera => held.contains(Permissions::STREAM_CAMERA),
                TrackKind::ScreenAudio => {
                    held.contains(Permissions::STREAM_SCREEN) && !member.server_muted
                }
            };

            let hears = |id: &SessionId| self.sessions.get(id).is_some_and(|s| self.hears(s));
            let recipients: Vec<SessionId> = match track.kind {
                TrackKind::Voice | TrackKind::AuxAudio => self
                    .rooms
                    .get(&track.channel)
                    .into_iter()
                    .flatten()
                    .filter(|id| **id != track.session && hears(id))
                    .copied()
                    .collect(),
                // A subscriber that takes the audio only is sent no frame.
                TrackKind::Screen | TrackKind::Camera => track
                    .subscribers
                    .difference(&track.audio_only)
                    .copied()
                    .collect(),
                TrackKind::ScreenAudio => track
                    .linked
                    .and_then(|screen| self.tracks.get(&screen))
                    .into_iter()
                    .flat_map(|screen| screen.subscribers.iter())
                    .filter(|id| hears(id))
                    .copied()
                    .collect(),
            };
            let video = track.kind.is_video().then(|| {
                let limits = self.limits_in_channel(track.user, track.channel);
                VideoLimits {
                    max_bitrate_kbps: limits.max_video_bitrate,
                    max_frame_rate: limits.max_video_fps,
                    max_height: limits.max_video_height,
                    codec: track.codec,
                    width: track.width,
                    height: track.height,
                }
            });
            tracks.insert(
                track.id,
                TrackRoute {
                    owner: track.session,
                    owner_user: track.user,
                    channel: track.channel,
                    kind: track.kind,
                    may_send,
                    recipients: Arc::from(recipients),
                    video,
                },
            );
        }
        RoutingTable::new(epoch, self.d.settings.speaker_limit, tracks)
    }

    /// Whether a session receives audio: it is neither self-deafened nor
    /// server-deafened.
    fn hears(&self, session: &Session) -> bool {
        let self_deafened = session.seat.as_ref().is_none_or(|seat| seat.self_deafened);
        let server_deafened = self
            .d
            .members
            .get(&session.user)
            .is_none_or(|member| member.server_deafened);
        !self_deafened && !server_deafened
    }

    pub(super) fn compute_address_bans(&self) -> AddressBans {
        AddressBans::new(
            self.d
                .bans
                .values()
                .flat_map(|ban| ban.ranges().map(|range| (range, ban.expires_at)))
                .collect(),
        )
    }
}
