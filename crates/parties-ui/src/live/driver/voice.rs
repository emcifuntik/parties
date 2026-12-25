//! What the user asks of their own voice: the room it is in, mute and deafen.

use std::sync::Arc;

use parties_core::{Engine, RequestError, SessionHandle};

use super::super::effect::{JoinEnd, Outcome, RoomJoin};
use super::super::source::SessionKey;
use super::Shared;
use crate::{msg, view_model::ShellModel};

impl Shared {
    /// Asks for a voice room, and says when that ended, whatever became of it:
    /// the user is on the way until then. The session takes the microphone by
    /// itself once the server has confirmed the join.
    pub(super) async fn join_room(
        self: &Arc<Self>,
        model: &ShellModel,
        engine: &Engine,
        join: RoomJoin,
    ) -> Outcome {
        // The room is told what this client can decode, so that those who
        // share there pick a codec it can show.
        let codecs = engine.video().decode_codecs();
        let result = match Self::session(engine, join.session) {
            Some(session) => session.join_voice(join.channel, &codecs).await,
            // It was given up meanwhile, and the room with it.
            None => Ok(()),
        };
        // The window has them in the room before it hears that they arrived.
        self.refresh_sessions(model);
        Outcome::JoinVoice(JoinEnd {
            number: join.number,
            result,
        })
    }

    pub(super) async fn leave_room(engine: &Engine, session: SessionKey) -> Option<Outcome> {
        let result = Self::session(engine, session)?.leave_voice().await;
        refused(msg::failed_leave_room(), result)
    }

    pub(super) async fn set_muted(
        engine: &Engine,
        session: SessionKey,
        muted: bool,
    ) -> Option<Outcome> {
        let result = Self::session(engine, session)?.set_muted(muted).await;
        let failed = if muted {
            msg::failed_mute_you()
        } else {
            msg::failed_unmute_you()
        };
        refused(failed, result)
    }

    pub(super) async fn set_deafened(
        engine: &Engine,
        session: SessionKey,
        deafened: bool,
    ) -> Option<Outcome> {
        let result = Self::session(engine, session)?.set_deafened(deafened).await;
        let failed = if deafened {
            msg::failed_deafen_you()
        } else {
            msg::failed_undeafen_you()
        };
        refused(failed, result)
    }

    fn session(engine: &Engine, key: SessionKey) -> Option<SessionHandle> {
        engine.session(Self::session_id(engine, key)?)
    }
}

/// What to say of a request that ended.
fn refused(failed: &str, result: Result<(), RequestError>) -> Option<Outcome> {
    result.err().map(|error| Outcome::VoiceRefused {
        failed: failed.to_owned(),
        error,
    })
}
