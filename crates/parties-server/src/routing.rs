//! The routing table: what media forwarding reads instead of the world
//! (`docs/rust-rewrite/02-target-architecture.md` section 5,
//! `docs/rust-rewrite/06-server-design.md` section 5.3).
//!
//! A [`RoutingTable`] is immutable. The world builds a new one whenever a
//! change affects it and hands it out as an `Arc`; the network part swaps
//! the pointer its forwarders load. A forwarder looks a track up, checks
//! that the packet comes from the session that owns it and that the owner
//! may send, and sends to the recipients. It takes no lock and never asks
//! the permission engine: permissions, mutes and timeouts are already in
//! [`TrackRoute::may_send`].
//!
//! | Track | May send when | Recipients |
//! |---|---|---|
//! | Voice | The owner holds `Speak` in the channel, is not self-muted and not server-muted | Every other session in the channel that is not deafened |
//! | Auxiliary audio | The owner holds `UseAuxAudio` and is not server-muted | As for voice |
//! | Screen, camera | The owner holds `StreamScreen` or `StreamCamera` | The sessions subscribed to the track, except those that take its audio only |
//! | Screen audio | The owner holds `StreamScreen` and is not server-muted | The subscribers of the screen track it belongs to that are not deafened, whether or not they take its frames |
//!
//! A timed-out member holds none of these permissions, so nothing of theirs
//! is forwarded. "Deafened" is self-deafened or server-deafened. The owner
//! is never among the recipients of their own track.
//!
//! [`AddressBans`] is the same idea for the accept loop: the address bans
//! as an immutable value, so that a banned address is known before any
//! state exists for it.

use core::net::IpAddr;
use std::collections::HashMap;
use std::sync::Arc;

use parties_perm::{ChannelId, Timestamp, UserId};
use parties_proto::ids::{SessionId, TrackId};
use parties_proto::v2;

use crate::model::{IpRange, address_can_be_banned};

/// What a track carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TrackKind {
    /// A member's microphone.
    Voice,
    /// Auxiliary audio: soundboard, music, application audio.
    AuxAudio,
    /// A screen or window share.
    Screen,
    /// The audio of a screen share.
    ScreenAudio,
    /// A camera.
    Camera,
}

impl TrackKind {
    /// The kind as the wire names it.
    #[must_use]
    pub const fn to_wire(self) -> v2::TrackKind {
        match self {
            Self::Voice => v2::TrackKind::Voice,
            Self::AuxAudio => v2::TrackKind::AuxAudio,
            Self::Screen => v2::TrackKind::Screen,
            Self::ScreenAudio => v2::TrackKind::ScreenAudio,
            Self::Camera => v2::TrackKind::Camera,
        }
    }

    /// Reads a kind from a message. `None` for the unspecified value and
    /// for one this version does not know.
    #[must_use]
    pub fn from_wire(value: i32) -> Option<Self> {
        match v2::TrackKind::try_from(value).ok()? {
            v2::TrackKind::Voice => Some(Self::Voice),
            v2::TrackKind::AuxAudio => Some(Self::AuxAudio),
            v2::TrackKind::Screen => Some(Self::Screen),
            v2::TrackKind::ScreenAudio => Some(Self::ScreenAudio),
            v2::TrackKind::Camera => Some(Self::Camera),
            v2::TrackKind::Unspecified => None,
        }
    }

    /// Whether the track carries video frames, on streams of their own.
    /// The other kinds carry audio in datagrams.
    #[must_use]
    pub const fn is_video(self) -> bool {
        matches!(self, Self::Screen | Self::Camera)
    }
}

/// The route of one published track.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackRoute {
    /// The session that publishes the track. Media for the track is
    /// accepted from this session only.
    pub owner: SessionId,
    /// The member that session belongs to.
    pub owner_user: UserId,
    /// The voice channel the track is published in.
    pub channel: ChannelId,
    /// What the track carries.
    pub kind: TrackKind,
    /// Whether media of the track is forwarded at all: permissions, mutes
    /// and timeouts are already applied.
    pub may_send: bool,
    /// The sessions that receive the track, in ascending order.
    pub recipients: Arc<[SessionId]>,
    /// For a video track, what its frames may be: the owner's role limits
    /// in the channel and what the track announced. `None` for audio.
    pub video: Option<VideoLimits>,
}

/// What the frames of one video track may be. A limit of `u32::MAX` is no
/// limit; so is an announced value of 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoLimits {
    /// The role's `max_video_bitrate`, in kbit/s.
    pub max_bitrate_kbps: u32,
    /// The role's `max_video_fps`.
    pub max_frame_rate: u32,
    /// The role's `max_video_height`.
    pub max_height: u32,
    /// The codec the track announced, as the wire numbers it.
    pub codec: i32,
    /// The width the track announced, in pixels.
    pub width: u32,
    /// The height the track announced, in pixels.
    pub height: u32,
}

impl VideoLimits {
    /// No limit at all.
    pub const NONE: Self = Self {
        max_bitrate_kbps: u32::MAX,
        max_frame_rate: u32::MAX,
        max_height: u32::MAX,
        codec: 0,
        width: 0,
        height: 0,
    };
}

/// The routes of every published track, as of one instant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoutingTable {
    epoch: u64,
    speaker_limit: u32,
    tracks: HashMap<TrackId, TrackRoute>,
}

impl RoutingTable {
    /// A table without tracks.
    #[must_use]
    pub fn empty(speaker_limit: u32) -> Self {
        Self {
            epoch: 0,
            speaker_limit,
            tracks: HashMap::new(),
        }
    }

    pub(crate) const fn new(
        epoch: u64,
        speaker_limit: u32,
        tracks: HashMap<TrackId, TrackRoute>,
    ) -> Self {
        Self {
            epoch,
            speaker_limit,
            tracks,
        }
    }

    /// Counts the tables the world has published: each one has a greater
    /// epoch than the one before.
    #[must_use]
    pub const fn epoch(&self) -> u64 {
        self.epoch
    }

    /// How many speakers are forwarded at once in a large voice channel; 0
    /// for no limit. A copy of the runtime setting, so that a forwarder
    /// does not need the world for it.
    #[must_use]
    pub const fn speaker_limit(&self) -> u32 {
        self.speaker_limit
    }

    /// The route of a track; `None` when no such track is published.
    #[must_use]
    pub fn track(&self, track: TrackId) -> Option<&TrackRoute> {
        self.tracks.get(&track)
    }

    /// Every track with its route, in no particular order.
    pub fn tracks(&self) -> impl Iterator<Item = (TrackId, &TrackRoute)> {
        self.tracks.iter().map(|(id, route)| (*id, route))
    }

    /// How many tracks are published.
    #[must_use]
    pub fn len(&self) -> usize {
        self.tracks.len()
    }

    /// Whether no track is published.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }

    /// Whether two tables route the same way: everything but the epoch is
    /// equal.
    #[must_use]
    pub fn same_routes(&self, other: &Self) -> bool {
        self.speaker_limit == other.speaker_limit && self.tracks == other.tracks
    }
}

/// The address bans in force, as an immutable value for the accept loop
/// (`docs/rust-rewrite/06-server-design.md` section 3).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AddressBans {
    /// Each banned range with the instant its ban ends, `None` for never.
    ranges: Vec<(IpRange, Option<Timestamp>)>,
}

impl AddressBans {
    pub(crate) const fn new(ranges: Vec<(IpRange, Option<Timestamp>)>) -> Self {
        Self { ranges }
    }

    /// Whether `address` is banned at `now`. `Some` holds the instant the
    /// ban ends, `None` inside for a ban that does not end; when several
    /// bans cover the address, the one that lasts longest is reported. A
    /// loopback address is never banned
    /// ([`crate::model::address_can_be_banned`]).
    #[must_use]
    pub fn banned(&self, address: IpAddr, now: Timestamp) -> Option<Option<Timestamp>> {
        if !address_can_be_banned(address) {
            return None;
        }
        let mut found: Option<Option<Timestamp>> = None;
        for (range, expires_at) in &self.ranges {
            let active = expires_at.is_none_or(|until| now < until);
            if !active || !range.contains(address) {
                continue;
            }
            found = Some(match (found, *expires_at) {
                (Some(Some(known)), Some(until)) => Some(known.max(until)),
                (Some(None), _) | (_, None) => None,
                (None, Some(until)) => Some(until),
            });
        }
        found
    }

    /// How many ranges are banned.
    #[must_use]
    pub fn len(&self) -> usize {
        self.ranges.len()
    }

    /// Whether no range is banned.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_longest_ban_that_covers_an_address_is_reported() {
        let range = |text: &str, prefix| {
            IpRange::new(text.parse().expect("address"), prefix).expect("range")
        };
        let bans = AddressBans::new(vec![
            (range("192.0.2.0", 24), Some(Timestamp(100))),
            (range("192.0.2.7", 32), Some(Timestamp(500))),
            (range("198.51.100.0", 24), None),
        ]);
        let address = |text: &str| text.parse::<IpAddr>().expect("address");
        assert_eq!(
            bans.banned(address("192.0.2.7"), Timestamp(50)),
            Some(Some(Timestamp(500)))
        );
        assert_eq!(
            bans.banned(address("192.0.2.8"), Timestamp(50)),
            Some(Some(Timestamp(100)))
        );
        assert_eq!(bans.banned(address("192.0.2.8"), Timestamp(100)), None);
        assert_eq!(
            bans.banned(address("198.51.100.9"), Timestamp(u64::MAX)),
            Some(None)
        );
        assert_eq!(bans.banned(address("203.0.113.1"), Timestamp(0)), None);
    }

    #[test]
    fn a_loopback_address_is_never_banned() {
        let range = |text: &str, prefix| {
            IpRange::new(text.parse().expect("address"), prefix).expect("range")
        };
        // Whatever is in the table: ranges that hold the loopback
        // addresses, and the ranges of everything, which a database of
        // before the least prefix may still hold.
        let bans = AddressBans::new(vec![
            (range("127.0.0.0", 16), None),
            (range("0.0.0.0", 0), None),
            (range("::", 0), None),
            (range("::1", 128), None),
        ]);
        let address = |text: &str| text.parse::<IpAddr>().expect("address");
        for loopback in ["127.0.0.1", "127.0.200.9", "::1", "::ffff:127.0.0.1"] {
            assert_eq!(
                bans.banned(address(loopback), Timestamp(0)),
                None,
                "{loopback}"
            );
        }
        assert_eq!(bans.banned(address("192.0.2.1"), Timestamp(0)), Some(None));
        assert_eq!(
            bans.banned(address("2001:db8::1"), Timestamp(0)),
            Some(None)
        );
    }

    #[test]
    fn tables_that_differ_only_in_their_epoch_route_the_same_way() {
        let a = RoutingTable::new(1, 8, HashMap::new());
        let b = RoutingTable::new(2, 8, HashMap::new());
        assert!(a.same_routes(&b));
        assert!(!a.same_routes(&RoutingTable::empty(0)));
    }
}
