//! The music of a session: what an application or the system plays, sent
//! into the voice room as an auxiliary audio track
//! ([`crate::video::music`]).
//!
//! ```text
//! Off ── share_music ─▶ Starting ── the capture runs ─▶ Publishing ── the server gave a track ─▶ Live
//!  ▲                       │                               │                                      │
//!  └───── stop_music, the room or the connection ended, the server ended the track, ──────────────┘
//!         the capture ended, the limit of the roles fell under what is sent
//! ```
//!
//! It is the machine of a share's sound ([`super`], "The sound of a
//! share") with three differences: nothing is linked to it (it is its own
//! row of the room, not the sound of a picture), a caller waits for it
//! ([`VideoControl::share_music`](crate::VideoControl::share_music)
//! returns when it is live or says why it is not), and it ends with a
//! reason of its own ([`MusicEnd`]).
//!
//! The capture is started on the blocking pool with the jobs of the
//! shares, the packets leave through the queue and the gate the sound of
//! the shares leaves through ([`SessionTask::video_sound_send`]), and a
//! server mute stops them there.
//!
//! # A track the server ended
//!
//! The server ends the tracks of a session before it says that the
//! session left its room. So when the track of the music is gone and the
//! session did not ask to leave, the music stops at once and its reason
//! waits: a leave within
//! [`LEAVE_CAUSE_GRACE`] makes it [`MusicEnd::LeftRoom`], and without one
//! the server took the track ([`MusicEnd::Unpublished`]).

use std::sync::Arc;

use parties_proto::v2::{self, Response, TrackKind, client_frame::Body, response::Payload};
use parties_video::stream_audio::{StreamAudioCapture, StreamAudioError};
use tokio::time::Instant;

use super::{Captured, JobDone, VideoReply, start_capture};
use crate::error::RequestError;
use crate::limits::{
    GIVE_BACK_RETRY_MAX, GIVE_BACK_RETRY_MIN, LEAVE_CAUSE_GRACE, MAX_GIVE_BACK_ATTEMPTS,
};
use crate::session::task::{Answer, Live, SessionTask};
use crate::state::Change;
use crate::video::music::{Music, MusicEnd, MusicPhase, MusicSource, music_bitrate};
use crate::video::sound::{SoundFormat, SoundSender};
use crate::video::{SoundProblem, VideoError};

/// Where the music stands.
enum State {
    /// None.
    Off,
    /// The capture is being started on the blocking pool.
    Starting { attempt: u64 },
    /// The capture runs and the server is asked for the track.
    Publishing {
        attempt: u64,
        captured: Captured,
        /// How often the server said to ask later.
        tries: u8,
    },
    /// Packets flow.
    Live {
        track: u32,
        /// Whether the mirror has listed the track: one that is listed
        /// and then is not was ended by the server.
        listed: bool,
        capture: Box<dyn StreamAudioCapture>,
        sender: SoundSender,
    },
}

/// The music of a session.
pub(super) struct MusicSlot {
    state: State,
    /// What is shared and at which bitrate, while the state is not
    /// [`State::Off`].
    wanted: Option<(MusicSource, u32)>,
    /// The caller that waits for the music to be live.
    reply: Option<VideoReply>,
    /// The attempts, counted: an answer of an attempt that was given up
    /// is told from the answer of the current one.
    attempts: u64,
    /// The request for the track that leaves at the end of the round.
    request: Option<(u64, Body)>,
    /// The request for the track the server said to send later, and when.
    retry: Option<(Instant, u64, Body)>,
    /// The server ended the track and nothing says why yet: until when a
    /// leave of the room explains it.
    unexplained: Option<Instant>,
    /// When the music went live, for the log.
    live_since: Option<Instant>,
}

impl MusicSlot {
    pub(super) const fn new() -> Self {
        Self {
            state: State::Off,
            wanted: None,
            reply: None,
            attempts: 0,
            request: None,
            retry: None,
            unexplained: None,
            live_since: None,
        }
    }

    /// Whether the clock of the session's video has something to do for
    /// the music: it runs, a request waits for its time, or the end of
    /// its track waits for its reason.
    pub(super) const fn busy(&self) -> bool {
        !matches!(self.state, State::Off) || self.retry.is_some() || self.unexplained.is_some()
    }

    /// Whether packets of `track` are the music's and may leave.
    pub(super) const fn sends(&self, track: u32) -> bool {
        matches!(self.state, State::Live { track: live, .. } if live == track)
    }

    /// The row of the music.
    fn row(&self) -> Option<Music> {
        let (source, bitrate_bps) = self.wanted?;
        let (phase, track_id) = match &self.state {
            State::Off => return None,
            State::Starting { .. } | State::Publishing { .. } => (MusicPhase::Starting, None),
            State::Live { track, .. } => (MusicPhase::Live, Some(*track)),
        };
        Some(Music {
            source,
            phase,
            track_id,
            bitrate_bps,
        })
    }
}

/// The request for the track of the music.
fn publish() -> Body {
    Body::PublishTrack(v2::PublishTrack {
        kind: TrackKind::AuxAudio as i32,
        ..v2::PublishTrack::default()
    })
}

impl SessionTask {
    /// Starts to share music: the capture is started on the blocking
    /// pool. `reply` hears when the music is live, or why it is not.
    pub(super) fn music_share(&mut self, source: MusicSource, reply: VideoReply) {
        let begun = (|| {
            let channel = self.video.channel.ok_or(VideoError::NotInRoom)?;
            if !matches!(self.video.music.state, State::Off) {
                return Err(VideoError::Busy);
            }
            let bitrate = music_bitrate(&self.video_limits(channel)).map_err(VideoError::Limit)?;
            let host = self.shared.video.host();
            if host.stream_audio.is_none() {
                return Err(VideoError::Sound(SoundProblem::NoCapture));
            }
            Ok((bitrate, host))
        })();
        let (bitrate, host) = match begun {
            Ok(begun) => begun,
            Err(error) => {
                self.video.answers.push((reply, Err(error)));
                return;
            }
        };
        let music = &mut self.video.music;
        music.attempts = music.attempts.wrapping_add(1);
        let attempt = music.attempts;
        music.state = State::Starting { attempt };
        music.wanted = Some((source, bitrate));
        music.reply = Some(reply);
        music.unexplained = None;
        let scope = source.scope();
        self.video.jobs.spawn_blocking_on(
            move || {
                let began = std::time::Instant::now();
                let result = start_capture(&host, scope);
                tracing::info!(
                    ?scope,
                    backend = host
                        .stream_audio
                        .as_ref()
                        .map_or("none", |provider| provider.backend()),
                    started = result.is_ok(),
                    took_ms = began.elapsed().as_millis() as u64,
                    "the capture of the music to share was asked for"
                );
                JobDone::Music { attempt, result }
            },
            &self.shared.runtime,
        );
    }

    /// The capture of the music started, or did not. With a capture the
    /// server is asked for the track.
    pub(super) fn music_captured(
        &mut self,
        attempt: u64,
        result: Result<Captured, StreamAudioError>,
    ) {
        let connected = self.video.link.is_some();
        let music = &mut self.video.music;
        let current = matches!(music.state, State::Starting { attempt: at } if at == attempt);
        if !current || !connected {
            // The music was stopped, or its room or its connection ended,
            // while the capture started: what started is nobody's.
            if let Ok(captured) = result {
                self.video_retire(captured);
            }
            return;
        }
        match result {
            Ok(captured) => {
                music.state = State::Publishing {
                    attempt,
                    captured,
                    tries: 0,
                };
                // A job ends where the wire is not at hand: the request
                // leaves at the end of the round.
                music.request = Some((attempt, publish()));
            }
            Err(error) => {
                self.music_failed(VideoError::Sound(SoundProblem::Capture(error)));
            }
        }
    }

    /// The job that started the capture did not come back.
    pub(super) fn music_job_lost(&mut self) {
        if matches!(self.video.music.state, State::Starting { .. }) {
            self.music_failed(VideoError::Sound(SoundProblem::Capture(
                StreamAudioError::Failed("the capture did not start".into()),
            )));
        }
    }

    /// The music did not start: its caller hears why, and nothing is
    /// left of it.
    fn music_failed(&mut self, error: VideoError) {
        tracing::warn!(session = self.id.get(), %error, "music cannot be shared");
        let music = &mut self.video.music;
        music.state = State::Off;
        music.wanted = None;
        music.request = None;
        music.retry = None;
        if let Some(reply) = music.reply.take() {
            self.video.answers.push((reply, Err(error)));
        }
        self.video.stale = true;
    }

    /// The server answered the `PublishTrack` of the music.
    pub(in crate::session) fn music_published(
        &mut self,
        attempt: u64,
        result: Result<Response, RequestError>,
    ) {
        self.video.stale = true;
        let track = match &result {
            Ok(Response {
                payload: Some(Payload::PublishTrack(published)),
                ..
            }) => published.track.as_ref().map(|track| track.id),
            Ok(_) | Err(_) => None,
        };
        let music = &mut self.video.music;
        let (captured, tries) = match core::mem::replace(&mut music.state, State::Off) {
            State::Publishing {
                attempt: at,
                captured,
                tries,
            } if at == attempt => (captured, tries),
            other => {
                // The answer to an attempt that was given up: its track,
                // if it got one, goes back.
                music.state = other;
                if let Some(track_id) = track {
                    self.video
                        .tell(Body::UnpublishTrack(v2::UnpublishTrack { track_id }));
                }
                return;
            }
        };
        let Some(track) = track else {
            // Asked too soon, as when music is stopped and started again
            // at once: asked again later, not given up.
            let wait = match &result {
                Err(RequestError::RateLimited { retry_after, .. }) => {
                    Some((*retry_after).clamp(GIVE_BACK_RETRY_MIN, GIVE_BACK_RETRY_MAX))
                }
                Err(RequestError::Busy) => Some(GIVE_BACK_RETRY_MIN),
                Ok(_) | Err(_) => None,
            };
            if let Some(wait) = wait
                && tries < MAX_GIVE_BACK_ATTEMPTS
            {
                music.state = State::Publishing {
                    attempt,
                    captured,
                    tries: tries + 1,
                };
                music.retry = Some((Instant::now() + wait, attempt, publish()));
                return;
            }
            self.video_retire(captured);
            self.music_failed(match result {
                Err(error) => VideoError::Request(error),
                Ok(_) => VideoError::Sound(SoundProblem::Refused),
            });
            return;
        };
        let Some((source, bitrate_bps)) = music.wanted else {
            // Unreachable: a state that is not off has what it shares.
            self.video_retire(captured);
            return;
        };
        let Captured {
            capture,
            source: queue,
        } = captured;
        match SoundSender::start(
            track,
            queue,
            SoundFormat::music(bitrate_bps),
            self.video.sound_tx.clone(),
            Arc::clone(&self.video.counters.sound),
        ) {
            Ok(sender) => {
                tracing::info!(
                    session = self.id.get(),
                    track,
                    ?source,
                    rate_hz = parties_video::stream_audio::STREAM_AUDIO_RATE,
                    channels = parties_video::stream_audio::STREAM_AUDIO_CHANNELS,
                    bitrate_bps,
                    frame_ms = crate::video::sound::STREAM_FRAME_MS,
                    server_muted = self.state.me.server_muted,
                    "music is shared into the room"
                );
                let music = &mut self.video.music;
                music.state = State::Live {
                    track,
                    listed: false,
                    capture,
                    sender,
                };
                music.live_since = Some(Instant::now());
                if let Some(reply) = music.reply.take() {
                    self.video.answers.push((reply, Ok(())));
                }
            }
            Err(error) => {
                self.video_retire(capture);
                self.video
                    .tell(Body::UnpublishTrack(v2::UnpublishTrack { track_id: track }));
                self.music_failed(VideoError::Sound(SoundProblem::Encoder(error)));
            }
        }
    }

    /// The user stops the music.
    pub(super) fn music_stop(&mut self) -> Result<(), VideoError> {
        if matches!(self.video.music.state, State::Off) {
            return Err(VideoError::NotSharing);
        }
        self.music_end(None, true);
        Ok(())
    }

    /// Ends the music: its capture and its encoder stop, and a caller
    /// that waited for it hears that it was stopped. With `give_back` its
    /// track is given back; a track that ended with its room or its
    /// connection is gone at the server already. With a `reason` the
    /// readers of the session are told that it ended by itself.
    pub(super) fn music_end(&mut self, reason: Option<MusicEnd>, give_back: bool) {
        let music = &mut self.video.music;
        music.request = None;
        music.retry = None;
        music.wanted = None;
        let lasted = music.live_since.take().map(|since| since.elapsed());
        let ran = match core::mem::replace(&mut music.state, State::Off) {
            State::Off => false,
            State::Starting { .. } => true,
            // The answer finds the attempt gone and gives the track back.
            State::Publishing { captured, .. } => {
                self.video_retire(captured);
                true
            }
            State::Live {
                track,
                mut capture,
                sender,
                ..
            } => {
                capture.stop();
                // Both join a thread when dropped.
                self.video_retire((capture, sender));
                if give_back {
                    self.video
                        .tell(Body::UnpublishTrack(v2::UnpublishTrack { track_id: track }));
                }
                tracing::info!(
                    session = self.id.get(),
                    track,
                    reason = ?reason,
                    lasted_ms = lasted.map_or(0, |lasted| lasted.as_millis() as u64),
                    "music is no longer shared"
                );
                true
            }
        };
        if !ran {
            return;
        }
        if let Some(reply) = self.video.music.reply.take() {
            self.video.answers.push((reply, Err(VideoError::Stopped)));
        }
        if let Some(reason) = reason {
            self.batch.push(Change::MusicEnded { reason });
        }
        self.video.stale = true;
    }

    /// The room or the connection of the session ended, and the music
    /// with it. `disconnected` says which.
    pub(super) fn music_room_ended(&mut self, disconnected: bool) {
        let reason = if disconnected {
            MusicEnd::Disconnected
        } else {
            MusicEnd::LeftRoom
        };
        // A track the server ended a moment ago ended for this.
        if self.video.music.unexplained.take().is_some() {
            self.batch.push(Change::MusicEnded {
                reason: reason.clone(),
            });
        }
        self.music_end(Some(reason), false);
    }

    /// Brings the music in line with the mirror: a track the server
    /// ended, and the limit of the member's roles.
    pub(super) fn music_sync(&mut self, channel: Option<u64>) {
        let leaving = self.departure.own().is_some() || self.video.moving;
        if let State::Live { track, listed, .. } = &mut self.video.music.state {
            if self.state.tracks.contains(*track) {
                *listed = true;
            } else if *listed {
                if leaving {
                    self.music_end(Some(MusicEnd::LeftRoom), false);
                } else {
                    self.music_end(None, false);
                    self.video.music.unexplained = Some(Instant::now() + LEAVE_CAUSE_GRACE);
                }
            }
        }
        self.music_explain();
        // What is sent was allowed when it started: a limit that fell
        // under it ends the music, and the user starts it at what is
        // allowed now.
        if let (Some(channel), Some((_, bitrate))) = (channel, self.video.music.wanted) {
            let allowed = music_bitrate(&self.video_limits(channel));
            if allowed.is_err() || allowed.is_ok_and(|allowed| allowed < bitrate) {
                self.music_end(
                    Some(MusicEnd::Limit(parties_perm::LimitKind::MaxAuxAudioBitrate)),
                    true,
                );
            }
        }
    }

    /// A track the server ended, with no leave of the room since: the
    /// server took it.
    fn music_explain(&mut self) {
        if self
            .video
            .music
            .unexplained
            .is_some_and(|until| Instant::now() >= until)
        {
            self.video.music.unexplained = None;
            self.batch.push(Change::MusicEnded {
                reason: MusicEnd::Unpublished,
            });
            self.video.stale = true;
        }
    }

    /// The clock of the music: a capture that ended by itself, the reason
    /// of a track that ended, and a request whose time has come.
    pub(super) fn music_tick(&mut self) {
        if matches!(&self.video.music.state, State::Live { sender, .. } if sender.is_finished()) {
            self.music_end(Some(MusicEnd::SourceEnded), true);
        }
        self.music_explain();
        let music = &mut self.video.music;
        if let Some((due, attempt, body)) = music.retry.take() {
            let current =
                matches!(music.state, State::Publishing { attempt: at, .. } if at == attempt);
            if !current {
                // The attempt was given up.
            } else if due <= Instant::now() {
                music.request = Some((attempt, body));
            } else {
                music.retry = Some((due, attempt, body));
            }
        }
    }

    /// Sends the request for the track of the music.
    pub(super) fn music_pump(&mut self, live: &mut Live) {
        if let Some((attempt, body)) = self.video.music.request.take() {
            self.send(live, body, String::new(), Answer::Music { attempt });
        }
    }

    /// Brings the row of the music up to date.
    pub(super) fn music_row(&mut self) {
        let row = self.video.music.row();
        if self.state.music.as_deref() != row.as_ref() {
            self.state.music = row.map(Arc::new);
            self.batch.push(Change::Music(self.state.music.clone()));
        }
    }
}
