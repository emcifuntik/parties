//! Typed requests (`docs/architecture/03-protocol-v2.md` sections 5.1, 5.4
//! and 7).
//!
//! A request is its message of the schema: `v2::JoinVoice`,
//! `v2::CreateChannel`, and so on. [`Request`] gives each one its row of the
//! request table ([`RequestKind`]: name, area, rate class, kind of stream)
//! and the type of its result, so that
//! [`Engine::request`](crate::Engine::request) returns a channel for
//! `CreateChannel` and nothing for `LeaveVoice`. [`BulkRequest`] does the
//! same for the requests that travel on a stream of their own and return a
//! page; they go through [`Engine::fetch`](crate::Engine::fetch).
//!
//! | Area | Requests with a type here |
//! |---|---|
//! | Session | All six |
//! | Voice | All eight |
//! | Moderation | All ten |
//! | Structure | All seven |
//! | Roles | All six |
//! | Server | All five |
//! | Chat | All ten |
//! | Bulk | All eight |
//!
//! Every request of the protocol has a type here. The chat has calls of
//! its own on top of them ([`SessionHandle`](crate::SessionHandle)): they
//! check what is sent against the rules of the protocol first, keep the
//! chat windows current, and return the errors of the chat. The requests
//! of the chat as they are here go to the server unchecked, like every
//! other request, and the server checks them.
//!
//! A status other than OK is a [`RequestError`]; the mapping is
//! [`RequestError::from_status`].

use parties_proto::request::RequestKind;
use parties_proto::v2::{self, client_frame::Body, response::Payload};

use crate::error::RequestError;

mod sealed {
    /// Only this crate says which messages are requests.
    pub trait Sealed {}
}

/// A request of the control stream: one message, one response.
pub trait Request: sealed::Sealed + Send + 'static {
    /// What the request returns when the server carried it out.
    type Response: Send + 'static;

    /// The row of the request in the table of `parties-proto`: its name,
    /// its area, its rate class.
    const KIND: RequestKind;

    /// The request as the body of a frame.
    fn into_body(self) -> Body;

    /// Reads the typed result out of a response whose status is OK.
    ///
    /// # Errors
    ///
    /// [`RequestError::MalformedResponse`] when the response does not hold
    /// the result of this request.
    fn result(payload: Option<Payload>) -> Result<Self::Response, RequestError>;
}

/// A request that travels on a bulk stream of its own and returns a page.
pub trait BulkRequest: sealed::Sealed + Send + 'static {
    /// The page the request returns, put together from its frames.
    type Page: Send + 'static;

    /// The row of the request in the table of `parties-proto`.
    const KIND: RequestKind;

    /// The request as the body of a frame.
    fn into_body(self) -> Body;

    /// Reads the page out of the collected result.
    ///
    /// # Errors
    ///
    /// [`RequestError::MalformedResponse`] when the result is not the page
    /// of this request.
    fn page(payload: Option<Payload>) -> Result<Self::Page, RequestError>;
}

macro_rules! request {
    // A request without a typed result.
    ($kind:ident) => {
        request!(@impl $kind, (), |_payload| Ok(()));
    };
    // A request whose result message is the result.
    ($kind:ident => $result:ty) => {
        request!(@impl $kind, $result, |payload| match payload {
            Some(Payload::$kind(result)) => Ok(result),
            _ => Err(RequestError::MalformedResponse),
        });
    };
    // A request whose result message has nothing but optional fields: a
    // response without it reads as the empty result.
    ($kind:ident => $result:ty, or default) => {
        request!(@impl $kind, $result, |payload| match payload {
            Some(Payload::$kind(result)) => Ok(result),
            None => Ok(<$result>::default()),
            Some(_) => Err(RequestError::MalformedResponse),
        });
    };
    // A request whose result message wraps the object it returns.
    ($kind:ident => $result:ty, in $field:ident) => {
        request!(@impl $kind, $result, |payload| match payload {
            Some(Payload::$kind(result)) => {
                result.$field.ok_or(RequestError::MalformedResponse)
            }
            _ => Err(RequestError::MalformedResponse),
        });
    };
    (@impl $kind:ident, $result:ty, $read:expr) => {
        impl sealed::Sealed for v2::$kind {}

        impl Request for v2::$kind {
            type Response = $result;
            const KIND: RequestKind = RequestKind::$kind;

            fn into_body(self) -> Body {
                Body::$kind(self)
            }

            fn result(payload: Option<Payload>) -> Result<Self::Response, RequestError> {
                let read: fn(Option<Payload>) -> Result<$result, RequestError> = $read;
                read(payload)
            }
        }
    };
}

macro_rules! bulk_request {
    ($kind:ident => $page:ty) => {
        impl sealed::Sealed for v2::$kind {}

        impl BulkRequest for v2::$kind {
            type Page = $page;
            const KIND: RequestKind = RequestKind::$kind;

            fn into_body(self) -> Body {
                Body::$kind(self)
            }

            fn page(payload: Option<Payload>) -> Result<Self::Page, RequestError> {
                match payload {
                    Some(Payload::$kind(page)) => Ok(page),
                    _ => Err(RequestError::MalformedResponse),
                }
            }
        }
    };
}

// Session.
request!(UpdateProfile => v2::UpdateProfileResult, or default);
request!(SetPresence);
request!(LinkReport => v2::LinkReportResult);
request!(ListKeys => v2::ListKeysResult, or default);
request!(LinkKey);
request!(UnlinkKey);
request!(LeaveServer);

// Voice.
request!(JoinVoice);
request!(LeaveVoice);
request!(SetVoiceState);
request!(PublishTrack => v2::Track, in track);
request!(UpdateTrack);
request!(UnpublishTrack);
request!(Subscribe);
request!(Unsubscribe);

// Moderation.
request!(KickMember);
request!(BanMember => v2::Ban, in ban);
request!(UnbanMember);
request!(TimeoutMember);
request!(SetNickname);
request!(ServerMute);
request!(ServerDeafen);
request!(MoveMember);
request!(DisconnectMember);
request!(RemovePicture);

// Structure.
request!(CreateChannel => v2::Channel, in channel);
request!(UpdateChannel => v2::Channel, in channel);
request!(DeleteChannel);
request!(ReorderChannels);
request!(SetOverwrite => v2::Channel, in channel);
request!(DeleteOverwrite => v2::Channel, in channel);
request!(SyncChannelPermissions => v2::Channel, in channel);

// Roles.
request!(CreateRole => v2::Role, in role);
request!(UpdateRole => v2::Role, in role);
request!(DeleteRole);
request!(ReorderRoles);
request!(AssignRole);
request!(RevokeRole);

// Server.
request!(UpdateServerSettings => v2::ServerSettings, in settings);
request!(CreateJoinCode => v2::CreateJoinCodeResult);
request!(RevokeJoinCode);
request!(FetchServerStats => v2::FetchServerStatsResult);

// Chat.
request!(SendMessage => v2::Message, in message);
request!(EditMessage => v2::Message, in message);
request!(DeleteMessage);
request!(AddReaction);
request!(RemoveReaction);
request!(PinMessage);
request!(UnpinMessage);
request!(AckRead);
request!(Typing);
request!(BeginUpload => v2::BeginUploadResult);

// Bulk.
bulk_request!(FetchHistory => v2::HistoryPage);
bulk_request!(SearchMessages => v2::SearchPage);
bulk_request!(FetchPins => v2::PinsPage);
bulk_request!(FetchPicture => v2::PicturePage);
bulk_request!(FetchTrackPreview => v2::TrackPreviewPage);
bulk_request!(ListMembers => v2::MemberPage);
bulk_request!(ListBans => v2::BanPage);
bulk_request!(ListJoinCodes => v2::JoinCodePage);
bulk_request!(FetchAuditLog => v2::AuditPage);

/// The requests that have a type in this module, for the test that holds
/// the module to the request table.
#[cfg(test)]
const TYPED: &[RequestKind] = {
    use v2::{
        AckRead, AddReaction, AssignRole, BanMember, BeginUpload, CreateChannel, CreateJoinCode,
        CreateRole, DeleteChannel, DeleteMessage, DeleteOverwrite, DeleteRole, DisconnectMember,
        EditMessage, FetchAuditLog, FetchHistory, FetchPicture, FetchPins, FetchServerStats,
        FetchTrackPreview, JoinVoice, KickMember, LeaveServer, LeaveVoice, LinkKey, LinkReport,
        ListBans, ListJoinCodes, ListKeys, ListMembers, MoveMember, PinMessage, PublishTrack,
        RemovePicture, RemoveReaction, ReorderChannels, ReorderRoles, RevokeJoinCode, RevokeRole,
        SearchMessages, SendMessage, ServerDeafen, ServerMute, SetNickname, SetOverwrite,
        SetPresence, SetVoiceState, Subscribe, SyncChannelPermissions, TimeoutMember, Typing,
        UnbanMember, UnlinkKey, UnpinMessage, UnpublishTrack, Unsubscribe, UpdateChannel,
        UpdateProfile, UpdateRole, UpdateServerSettings, UpdateTrack,
    };
    &[
        <SendMessage as Request>::KIND,
        <EditMessage as Request>::KIND,
        <DeleteMessage as Request>::KIND,
        <AddReaction as Request>::KIND,
        <RemoveReaction as Request>::KIND,
        <PinMessage as Request>::KIND,
        <UnpinMessage as Request>::KIND,
        <AckRead as Request>::KIND,
        <Typing as Request>::KIND,
        <BeginUpload as Request>::KIND,
        <FetchHistory as BulkRequest>::KIND,
        <SearchMessages as BulkRequest>::KIND,
        <FetchPins as BulkRequest>::KIND,
        <FetchPicture as BulkRequest>::KIND,
        <FetchTrackPreview as BulkRequest>::KIND,
        <UpdateProfile as Request>::KIND,
        <SetPresence as Request>::KIND,
        <LinkReport as Request>::KIND,
        <ListKeys as Request>::KIND,
        <LinkKey as Request>::KIND,
        <UnlinkKey as Request>::KIND,
        <LeaveServer as Request>::KIND,
        <JoinVoice as Request>::KIND,
        <LeaveVoice as Request>::KIND,
        <SetVoiceState as Request>::KIND,
        <PublishTrack as Request>::KIND,
        <UpdateTrack as Request>::KIND,
        <UnpublishTrack as Request>::KIND,
        <Subscribe as Request>::KIND,
        <Unsubscribe as Request>::KIND,
        <KickMember as Request>::KIND,
        <BanMember as Request>::KIND,
        <UnbanMember as Request>::KIND,
        <TimeoutMember as Request>::KIND,
        <SetNickname as Request>::KIND,
        <ServerMute as Request>::KIND,
        <ServerDeafen as Request>::KIND,
        <MoveMember as Request>::KIND,
        <DisconnectMember as Request>::KIND,
        <RemovePicture as Request>::KIND,
        <CreateChannel as Request>::KIND,
        <UpdateChannel as Request>::KIND,
        <DeleteChannel as Request>::KIND,
        <ReorderChannels as Request>::KIND,
        <SetOverwrite as Request>::KIND,
        <DeleteOverwrite as Request>::KIND,
        <SyncChannelPermissions as Request>::KIND,
        <CreateRole as Request>::KIND,
        <UpdateRole as Request>::KIND,
        <DeleteRole as Request>::KIND,
        <ReorderRoles as Request>::KIND,
        <AssignRole as Request>::KIND,
        <RevokeRole as Request>::KIND,
        <UpdateServerSettings as Request>::KIND,
        <CreateJoinCode as Request>::KIND,
        <RevokeJoinCode as Request>::KIND,
        <FetchServerStats as Request>::KIND,
        <ListMembers as BulkRequest>::KIND,
        <ListBans as BulkRequest>::KIND,
        <ListJoinCodes as BulkRequest>::KIND,
        <FetchAuditLog as BulkRequest>::KIND,
    ]
};

#[cfg(test)]
mod tests {
    use parties_proto::stream::StreamType;

    use super::*;

    #[test]
    fn every_request_has_a_type() {
        for kind in RequestKind::ALL {
            assert!(TYPED.contains(kind), "{}", kind.name());
        }
        assert_eq!(
            TYPED.len(),
            RequestKind::ALL.len(),
            "a request is listed twice"
        );
    }

    #[test]
    fn a_request_travels_on_the_stream_of_its_trait() {
        assert_eq!(
            <v2::JoinVoice as Request>::KIND.stream_type(),
            StreamType::Control
        );
        assert_eq!(
            <v2::ListJoinCodes as BulkRequest>::KIND.stream_type(),
            StreamType::Bulk
        );
        for kind in TYPED {
            let bulk = matches!(
                kind,
                RequestKind::FetchHistory
                    | RequestKind::SearchMessages
                    | RequestKind::FetchPins
                    | RequestKind::FetchPicture
                    | RequestKind::FetchTrackPreview
                    | RequestKind::ListMembers
                    | RequestKind::ListBans
                    | RequestKind::ListJoinCodes
                    | RequestKind::FetchAuditLog
            );
            assert_eq!(kind.is_bulk(), bulk, "{}", kind.name());
        }
    }

    #[test]
    fn the_body_is_the_one_the_table_names() {
        let body = v2::KickMember { user_id: 9 }.into_body();
        assert_eq!(RequestKind::of(&body), RequestKind::KickMember);
        let body = BulkRequest::into_body(v2::ListBans::default());
        assert_eq!(RequestKind::of(&body), RequestKind::ListBans);
    }

    #[test]
    fn a_result_is_read_from_its_own_payload_only() {
        let channel = v2::Channel {
            id: 5,
            ..v2::Channel::default()
        };
        let payload = Payload::CreateChannel(v2::ChannelResult {
            channel: Some(channel.clone()),
        });
        assert_eq!(
            <v2::CreateChannel as Request>::result(Some(payload.clone())),
            Ok(channel)
        );
        // The result of another request, a result without its object, and
        // no result at all.
        assert_eq!(
            <v2::UpdateChannel as Request>::result(Some(payload)),
            Err(RequestError::MalformedResponse)
        );
        assert_eq!(
            <v2::CreateChannel as Request>::result(Some(Payload::CreateChannel(
                v2::ChannelResult { channel: None }
            ))),
            Err(RequestError::MalformedResponse)
        );
        assert_eq!(
            <v2::CreateChannel as Request>::result(None),
            Err(RequestError::MalformedResponse)
        );
        // A request without a result takes any answer.
        assert_eq!(<v2::LeaveVoice as Request>::result(None), Ok(()));
        // An empty result may be left out.
        assert_eq!(
            <v2::UpdateProfile as Request>::result(None),
            Ok(v2::UpdateProfileResult::default())
        );
        // The message a send returns is inside its result.
        let message = v2::Message {
            id: 9,
            ..v2::Message::default()
        };
        assert_eq!(
            <v2::SendMessage as Request>::result(Some(Payload::SendMessage(v2::MessageResult {
                message: Some(message.clone()),
                former_members: Vec::new(),
            }))),
            Ok(message)
        );
        assert_eq!(
            <v2::SendMessage as Request>::result(Some(Payload::SendMessage(
                v2::MessageResult::default()
            ))),
            Err(RequestError::MalformedResponse)
        );
    }
}
