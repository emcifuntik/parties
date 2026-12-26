//! The requests a session makes for the window.

use parties_core::{Engine, RequestError};
use parties_proto::v2;

use super::super::effect::{Answer, Ask, Page, PartyRequest, Rows};
use super::super::limits::{AUDIT_PAGE, BAN_PAGE, CODE_PAGE, MEMBER_PAGE};
use super::super::source::SessionKey;
use super::Shared;

impl Shared {
    /// Sends a request and reads what the window keeps of its answer.
    pub(super) async fn request(engine: &Engine, ask: &Ask) -> Result<Answer, RequestError> {
        let session = Self::session_id(engine, ask.session).ok_or(RequestError::NoSuchSession)?;
        macro_rules! done {
            ($request:expr) => {
                engine
                    .request(session, $request.clone())
                    .await
                    .map(|_| Answer::Done)
            };
        }
        match &ask.request {
            PartyRequest::SetPresence(request) => done!(request),
            PartyRequest::SetNickname(request) => done!(request),
            PartyRequest::UpdateProfile(request) => done!(request),
            PartyRequest::CreateChannel(request) => engine
                .request(session, request.clone())
                .await
                .map(Answer::Channel),
            PartyRequest::UpdateChannel(request) => done!(request),
            PartyRequest::DeleteChannel(request) => done!(request),
            PartyRequest::SetOverwrite(request) => done!(request),
            PartyRequest::DeleteOverwrite(request) => done!(request),
            PartyRequest::CreateRole(request) => engine
                .request(session, request.clone())
                .await
                .map(Answer::Role),
            PartyRequest::UpdateRole(request) => engine
                .request(session, request.clone())
                .await
                .map(|role| Answer::Saved(role.revision)),
            PartyRequest::DeleteRole(request) => done!(request),
            PartyRequest::RevokeRole(request) => done!(request),
            PartyRequest::AssignRole(request) => done!(request),
            PartyRequest::ReorderRoles(request) => done!(request),
            PartyRequest::ReorderChannels(request) => done!(request),
            PartyRequest::KickMember(request) => done!(request),
            PartyRequest::BanMember(request) => done!(request),
            PartyRequest::UnbanMember(request) => done!(request),
            PartyRequest::ServerMute(request) => done!(request),
            PartyRequest::MoveMember(request) => done!(request),
            PartyRequest::UpdateServerSettings(request) => engine
                .request(session, (**request).clone())
                .await
                .map(|settings| Answer::Saved(settings.revision)),
            PartyRequest::CreateJoinCode(request) => engine
                .request(session, request.clone())
                .await
                .map(|made| Answer::JoinCode(made.into())),
            PartyRequest::RevokeJoinCode(request) => done!(request),
            PartyRequest::FetchServerStats(request) => {
                engine.request(session, *request).await.map(Answer::Stats)
            }
        }
    }

    /// Runs a bulk request.
    pub(super) async fn fetch(
        engine: &Engine,
        session: SessionKey,
        page: Page,
    ) -> Result<Rows, RequestError> {
        let session = Self::session_id(engine, session).ok_or(RequestError::NoSuchSession)?;
        match page {
            Page::Members { after } => engine
                .fetch(
                    session,
                    v2::ListMembers {
                        after_id: after,
                        limit: MEMBER_PAGE,
                        ..v2::ListMembers::default()
                    },
                )
                .await
                .map(|page| Rows::Members { after, page }),
            Page::JoinCodes => engine
                .fetch(
                    session,
                    v2::ListJoinCodes {
                        limit: CODE_PAGE,
                        include_inactive: true,
                        ..v2::ListJoinCodes::default()
                    },
                )
                .await
                .map(Rows::JoinCodes),
            Page::Bans => engine
                .fetch(
                    session,
                    v2::ListBans {
                        limit: BAN_PAGE,
                        ..v2::ListBans::default()
                    },
                )
                .await
                .map(Rows::Bans),
            Page::Audit { before } => engine
                .fetch(
                    session,
                    v2::FetchAuditLog {
                        anchor: (before != 0)
                            .then_some(v2::fetch_audit_log::Anchor::BeforeId(before)),
                        limit: AUDIT_PAGE,
                        ..v2::FetchAuditLog::default()
                    },
                )
                .await
                .map(|page| Rows::Audit { before, page }),
        }
    }
}
