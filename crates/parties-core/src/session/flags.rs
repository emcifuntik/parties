//! The mute and deafen flags of the user. They are the user's own and not a
//! server's: every session has the same, and tells its server.

use parties_proto::v2::{self, client_frame::Body};

use super::task::SessionTask;
use super::wire::{Answer, Flags, FlagsUndo, Live};
use super::{Command, Reply, SessionHandle};
use crate::error::RequestError;
use crate::state::Change;

impl SessionHandle {
    /// Mutes or unmutes the user. The flag is the user's, not that of a
    /// server: every session has the same, the one whose room the user is in
    /// and the one they are on the way to. It is kept while the user is in
    /// no voice channel and across reconnects, and a server is told whenever
    /// its session is in one.
    ///
    /// The flag takes effect at once: the microphone stops, or starts,
    /// before the server has answered.
    ///
    /// # Errors
    ///
    /// As [`SessionHandle::request`], when the server was told. When it
    /// refused, or the request could not be sent, the flag is back to
    /// what it was: the user and the server agree again. A connection
    /// that is lost before the answer leaves the flag set; the rejoin
    /// carries it.
    pub async fn set_muted(&self, muted: bool) -> Result<(), RequestError> {
        self.ask(|reply| Command::VoiceFlags {
            muted: Some(muted),
            deafened: None,
            reply,
        })
        .await
    }

    /// Deafens or undeafens the user; see [`SessionHandle::set_muted`]. A
    /// deafened user hears nothing and sends nothing.
    ///
    /// # Errors
    ///
    /// As [`SessionHandle::set_muted`].
    pub async fn set_deafened(&self, deafened: bool) -> Result<(), RequestError> {
        self.ask(|reply| Command::VoiceFlags {
            muted: None,
            deafened: Some(deafened),
            reply,
        })
        .await
    }
}

impl SessionTask {
    /// The user mutes or deafens themselves, or undoes it.
    pub(super) fn change_flags(
        &mut self,
        live: &mut Live,
        muted: Option<bool>,
        deafened: Option<bool>,
        reply: Reply<()>,
    ) {
        self.follow_flags(live);
        let voice = &self.state.voice;
        let undo = FlagsUndo {
            muted: muted.map(|wanted| (voice.muted, wanted)),
            deafened: deafened.map(|wanted| (voice.deafened, wanted)),
        };
        // The user hears the effect at once: the voice follows the flags at
        // the end of this round, and does not wait for the server.
        self.say_flags(muted, deafened);
        // In a voice channel the server is told. On the way into one it is
        // when the join is answered.
        if self.state.voice.channel_id.is_some() {
            let flags = Body::SetVoiceState(v2::SetVoiceState {
                self_muted: muted,
                self_deafened: deafened,
            });
            self.send(live, flags, String::new(), Answer::Flags { reply, undo });
        } else {
            // The state says so before the caller hears.
            self.publish();
            let _ = reply.send(Ok(()));
        }
    }

    /// Sets flags of the user, here and in every other session.
    pub(super) fn say_flags(&mut self, muted: Option<bool>, deafened: Option<bool>) {
        self.shared.set_flags(muted, deafened);
        self.set_flags(muted, deafened);
    }

    /// Takes the mute and deafen flags from the engine: the user may have
    /// pressed them on another session. The server of the room the user is
    /// in is told; one they are on the way to hears it with the join.
    pub(super) fn follow_flags(&mut self, live: &mut Live) {
        let flags = Flags::from(&**self.engine.borrow());
        if flags == Flags::from(&self.state.voice) {
            return;
        }
        self.set_flags(Some(flags.muted), Some(flags.deafened));
        if self.state.voice.channel_id.is_some() {
            let told = Body::SetVoiceState(v2::SetVoiceState {
                self_muted: Some(flags.muted),
                self_deafened: Some(flags.deafened),
            });
            self.send(live, told, String::new(), Answer::Quiet);
        }
    }

    /// Puts the flags back that a refused request had changed. A flag
    /// that was changed again meanwhile is left alone.
    pub(super) fn undo_flags(&mut self, undo: FlagsUndo) {
        let voice = &self.state.voice;
        let restore = |current: bool, change: Option<(bool, bool)>| match change {
            Some((before, wanted)) if current == wanted => Some(before),
            _ => None,
        };
        let muted = restore(voice.muted, undo.muted);
        let deafened = restore(voice.deafened, undo.deafened);
        self.say_flags(muted, deafened);
    }

    pub(super) fn set_flags(&mut self, muted: Option<bool>, deafened: Option<bool>) {
        let voice = &mut self.state.voice;
        let before = (voice.muted, voice.deafened);
        voice.muted = muted.unwrap_or(voice.muted);
        voice.deafened = deafened.unwrap_or(voice.deafened);
        if before != (voice.muted, voice.deafened) {
            self.batch.push(Change::Voice);
        }
    }
}
