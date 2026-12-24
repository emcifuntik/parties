//! The request catalogue as a table
//! (`docs/architecture/03-protocol-v2.md` sections 5.1, 5.4 and 9): every
//! request with its area, its number in the envelope, the stream it travels
//! on and its rate class.
//!
//! [`RequestKind::of`] matches every member of `ClientFrame.body`, so a
//! request added to the schema does not compile until it has a row here,
//! and with it a rate class.
//!
//! ```
//! use parties_proto::limits::RateClass;
//! use parties_proto::request::{Area, RequestKind};
//! use parties_proto::stream::StreamType;
//! use parties_proto::v2::{FetchHistory, client_frame::Body};
//!
//! let body = Body::FetchHistory(FetchHistory { channel_id: 9, ..Default::default() });
//! let kind = RequestKind::of(&body);
//! assert_eq!(kind.name(), "FetchHistory");
//! assert_eq!(kind.area(), Area::Bulk);
//! assert_eq!(kind.field_number(), 224);
//! assert_eq!(kind.stream_type(), StreamType::Bulk);
//! assert_eq!(kind.rate_class(), RateClass::Pages);
//! ```

use crate::limits::{LIGHT_PICTURE_FETCH, RateClass};
use crate::stream::StreamType;
use crate::v2::AuditTarget;
use crate::v2::client_frame::Body;

/// The areas of the request catalogue (section 5.4). Each owns a range of
/// field numbers in the three `oneof`s of the envelope (section 5.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Area {
    /// The member's own profile, presence, link and keys.
    Session,
    /// Voice channels, tracks and subscriptions.
    Voice,
    /// Messages, reactions, pins, read markers, typing, uploads.
    Chat,
    /// Kick, ban, timeout, nicknames, voice moderation.
    Moderation,
    /// Channels, categories and overwrites.
    Structure,
    /// Roles and who has them.
    Roles,
    /// Settings, join codes, ownership, statistics.
    Server,
    /// The requests that travel on a stream of their own.
    Bulk,
}

impl Area {
    /// Every area, in ascending order of its field numbers.
    pub const ALL: [Self; 8] = [
        Self::Session,
        Self::Voice,
        Self::Chat,
        Self::Moderation,
        Self::Structure,
        Self::Roles,
        Self::Server,
        Self::Bulk,
    ];

    /// The first and the last field number of the area in the envelope.
    #[must_use]
    pub const fn field_numbers(self) -> (u32, u32) {
        match self {
            Self::Session => (16, 31),
            Self::Voice => (32, 63),
            Self::Chat => (64, 95),
            Self::Moderation => (96, 127),
            Self::Structure => (128, 159),
            Self::Roles => (160, 191),
            Self::Server => (192, 223),
            Self::Bulk => (224, 255),
        }
    }

    /// The area a field number of the envelope belongs to; `None` for the
    /// numbers the envelope keeps for itself and for those above 255.
    #[must_use]
    pub const fn of_field_number(number: u32) -> Option<Self> {
        Some(match number {
            16..=31 => Self::Session,
            32..=63 => Self::Voice,
            64..=95 => Self::Chat,
            96..=127 => Self::Moderation,
            128..=159 => Self::Structure,
            160..=191 => Self::Roles,
            192..=223 => Self::Server,
            224..=255 => Self::Bulk,
            _ => return None,
        })
    }
}

/// The rate class a request counts against (section 9), on both sides of
/// the connection: that of its kind, but for the reads whose content makes
/// them expensive.
#[must_use]
pub fn rate_class(body: &Body) -> RateClass {
    let heavy = match body {
        // Every name of the directory is compared with the query. Members
        // asked for by their ids are looked up, whatever else is named.
        Body::ListMembers(list) => list.user_ids.is_empty() && !list.query.is_empty(),
        // The log has an index for the member who acted and for one
        // target, and none for an action or for a kind of target in the
        // order of time.
        Body::FetchAuditLog(log) => {
            let kind_only = |target: &AuditTarget| target.kind != 0 && target.id == 0;
            log.action != 0 || log.target.as_ref().is_some_and(kind_only)
        }
        Body::FetchPicture(fetch) => fetch.sha512.len() > LIGHT_PICTURE_FETCH,
        _ => false,
    };
    if heavy {
        RateClass::HeavyPages
    } else {
        RequestKind::of(body).rate_class()
    }
}

macro_rules! requests {
    ($( $area:ident { $( $kind:ident = $number:literal, $class:ident; )+ } )+) => {
        /// A request of the catalogue (section 5.4): a member of
        /// `ClientFrame.body`.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum RequestKind {
            $($(
                #[doc = concat!("`", stringify!($kind), "`, field ", stringify!($number), ".")]
                $kind,
            )+)+
        }

        impl RequestKind {
            /// Every request, in ascending order of its field number.
            pub const ALL: &'static [Self] = &[$($(Self::$kind,)+)+];

            /// The kind of a request.
            #[must_use]
            pub const fn of(body: &Body) -> Self {
                match body {
                    $($(Body::$kind(_) => Self::$kind,)+)+
                }
            }

            /// The name the design document uses, for example
            /// `"SendMessage"`.
            #[must_use]
            pub const fn name(self) -> &'static str {
                match self {
                    $($(Self::$kind => stringify!($kind),)+)+
                }
            }

            /// The number of the request in `ClientFrame.body`, and of its
            /// typed result in `Response.payload` when it has one.
            #[must_use]
            pub const fn field_number(self) -> u32 {
                match self {
                    $($(Self::$kind => $number,)+)+
                }
            }

            /// The area the request belongs to.
            #[must_use]
            pub const fn area(self) -> Area {
                match self {
                    $($(Self::$kind => Area::$area,)+)+
                }
            }

            /// The rate class the request counts against (section 9),
            /// unless what it asks for makes it a heavier one:
            /// [`rate_class`] says which one it is.
            #[must_use]
            pub const fn rate_class(self) -> RateClass {
                match self {
                    $($(Self::$kind => RateClass::$class,)+)+
                }
            }

            /// The request with this number in `ClientFrame.body`.
            #[must_use]
            pub const fn from_field_number(number: u32) -> Option<Self> {
                match number {
                    $($($number => Some(Self::$kind),)+)+
                    _ => None,
                }
            }
        }
    };
}

// The rate classes (section 9):
//
// - `Presence`: small changes of the member's own state, which may come
//   often.
// - `Join`: entering and leaving voice, starting and stopping a track.
// - `ChatSend`: what puts something into a chat.
// - `Pages`: reads. `HeavyPages` has no row: what makes a read a heavy one
//   is in what it asks for (`rate_class`).
// - `Search`: the full-text search.
// - `Admin`: every change to the server, to a channel, to a role or to a
//   member, the member's own profile and keys included, and the removal of
//   messages and pins.
requests! {
    Session {
        UpdateProfile = 16, Admin;
        SetPresence = 17, Presence;
        LinkReport = 18, Presence;
        ListKeys = 19, Pages;
        LinkKey = 20, Admin;
        UnlinkKey = 21, Admin;
        LeaveServer = 22, Admin;
    }
    Voice {
        JoinVoice = 32, Join;
        LeaveVoice = 33, Join;
        SetVoiceState = 34, Presence;
        PublishTrack = 35, Join;
        UpdateTrack = 36, Presence;
        UnpublishTrack = 37, Join;
        Subscribe = 38, Presence;
        Unsubscribe = 39, Presence;
    }
    Chat {
        SendMessage = 64, ChatSend;
        EditMessage = 65, ChatSend;
        DeleteMessage = 66, Admin;
        AddReaction = 67, ChatSend;
        RemoveReaction = 68, ChatSend;
        PinMessage = 69, Admin;
        UnpinMessage = 70, Admin;
        AckRead = 71, Presence;
        Typing = 72, Presence;
        BeginUpload = 73, ChatSend;
    }
    Moderation {
        KickMember = 96, Admin;
        BanMember = 97, Admin;
        UnbanMember = 98, Admin;
        TimeoutMember = 99, Admin;
        SetNickname = 100, Admin;
        ServerMute = 101, Admin;
        ServerDeafen = 102, Admin;
        MoveMember = 103, Admin;
        DisconnectMember = 104, Admin;
        RemovePicture = 105, Admin;
    }
    Structure {
        CreateChannel = 128, Admin;
        UpdateChannel = 129, Admin;
        DeleteChannel = 130, Admin;
        ReorderChannels = 131, Admin;
        SetOverwrite = 132, Admin;
        DeleteOverwrite = 133, Admin;
        SyncChannelPermissions = 134, Admin;
    }
    Roles {
        CreateRole = 160, Admin;
        UpdateRole = 161, Admin;
        DeleteRole = 162, Admin;
        ReorderRoles = 163, Admin;
        AssignRole = 164, Admin;
        RevokeRole = 165, Admin;
    }
    Server {
        UpdateServerSettings = 192, Admin;
        CreateJoinCode = 193, Admin;
        RevokeJoinCode = 194, Admin;
        FetchServerStats = 196, Pages;
    }
    Bulk {
        FetchHistory = 224, Pages;
        SearchMessages = 225, Search;
        FetchPins = 226, Pages;
        ListMembers = 227, Pages;
        ListBans = 228, Pages;
        ListJoinCodes = 229, Pages;
        FetchAuditLog = 230, Pages;
        FetchPicture = 231, Pages;
        FetchTrackPreview = 232, Pages;
    }
}

impl RequestKind {
    /// The kind of stream the request travels on: [`StreamType::Bulk`] for
    /// the requests of the area Bulk, each on a stream of its own, and
    /// [`StreamType::Control`] for every other one (section 7). A request
    /// on the other kind of stream gets the status `INVALID`.
    #[must_use]
    pub const fn stream_type(self) -> StreamType {
        match self.area() {
            Area::Bulk => StreamType::Bulk,
            _ => StreamType::Control,
        }
    }

    /// Whether the request is a bulk request.
    #[must_use]
    pub const fn is_bulk(self) -> bool {
        matches!(self.area(), Area::Bulk)
    }
}
