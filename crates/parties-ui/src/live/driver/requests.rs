//! The requests a session makes for the window.

use parties_core::{Engine, RequestError};

use super::super::effect::{Answer, Ask, PartyRequest};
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
            PartyRequest::UpdateServerSettings(request) => engine
                .request(session, (**request).clone())
                .await
                .map(|settings| Answer::Saved(settings.revision)),
            PartyRequest::CreateJoinCode(request) => engine
                .request(session, request.clone())
                .await
                .map(Answer::JoinCode),
            PartyRequest::RevokeJoinCode(request) => done!(request),
            PartyRequest::FetchServerStats(request) => {
                engine.request(session, *request).await.map(Answer::Stats)
            }
        }
    }
}
