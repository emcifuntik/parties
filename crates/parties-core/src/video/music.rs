//! Music shared into a voice room: what an application or the whole
//! computer plays, sent as a track of its own next to the voice
//! (`docs/architecture/03-protocol-v2.md` section 6.2: an auxiliary audio
//! track; `docs/architecture/08-client-design.md` section 5.7).
//!
//! | | The voice | Music | The sound of a shared screen |
//! |---|---|---|---|
//! | Track kind | `VOICE` | `AUX_AUDIO` | `SCREEN_AUDIO`, linked to the screen |
//! | Taken from | The microphone | What an application plays, or the system ([`MusicSource`]) | What the shared window or screen plays |
//! | Permission | `Speak` | `UseAuxAudio` | `StreamScreen` |
//! | Who hears it | The room | The room | Who watches the stream |
//! | Encoded as | Mono, 40 kbit/s, voice | Stereo, [`MUSIC_BITRATE_BPS`] or what the roles leave ([`music_bitrate`]), music | Stereo, 96 kbit/s, music |
//! | Listener's volume and mute | Per member | Per member, apart from the voice ([`AudioControl::set_music_volume`](crate::AudioControl::set_music_volume)) | Per member, apart from both |
//! | The microphone's mute | Stops it | Leaves it | Leaves it |
//! | A server mute | Stops it | Stops it | Stops it |
//!
//! Music belongs to its room and to its connection, like every share: it
//! ends when the session leaves the room or loses the connection, and a
//! reconnect does not bring it back ([`MusicEnd`]). The user starts it
//! again.
//!
//! What is captured never holds what this client plays itself (the voices
//! and the music of the others): the capture of the system leaves the
//! client's own process out (`parties_video::stream_audio`).

use parties_perm::{LimitKind, RoleLimits};
use parties_video::stream_audio::StreamAudioScope;

use super::ShareTargets;
use crate::video::sound::STREAM_BITRATE_BPS;

/// The bitrate of music, in bits a second, where the limits of the
/// member's roles allow it: 96 kbit/s in stereo, what the sound of a
/// shared screen is sent at. The default limit is 128 kbit/s.
pub const MUSIC_BITRATE_BPS: u32 = STREAM_BITRATE_BPS;

/// The lowest bitrate music is sent at, in bits a second. Under 16 kbit/s
/// Opus has left its music modes, and what arrives is not what was
/// shared: a limit below this leaves nothing to share
/// ([`VideoError::Limit`](super::VideoError::Limit)).
pub const MIN_MUSIC_BITRATE_BPS: u32 = 16_000;

/// The most applications a list of what can be shared as music names
/// ([`music_targets`]).
pub const MAX_MUSIC_TARGETS: usize = 64;

/// What music is taken from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MusicSource {
    /// Everything the computer plays, except what this client plays.
    System,
    /// What one application plays: a process and the processes it
    /// started.
    Application {
        /// The process, as a window of it names it
        /// ([`WindowTarget::process_id`](super::WindowTarget::process_id)).
        process_id: u32,
    },
}

impl MusicSource {
    /// What the capture is asked for.
    pub(crate) const fn scope(self) -> StreamAudioScope {
        match self {
            Self::System => StreamAudioScope::System,
            Self::Application { process_id } => StreamAudioScope::ProcessTree { process_id },
        }
    }
}

/// One row of a list of what can be shared as music.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MusicTarget {
    /// What to share.
    pub source: MusicSource,
    /// The name of the application: the file name of its program without
    /// the ending, or the title of its first window where that could not
    /// be read. Empty for [`MusicSource::System`], which a caller names
    /// itself.
    pub name: String,
    /// A window of the application, for its icon
    /// ([`Thumbnails::icon`](super::Thumbnails::icon)); `None` for the
    /// system.
    pub window: Option<u64>,
}

/// What can be shared as music, from what can be shared as a picture: the
/// system first, then one row for each application that has a window, in
/// the order of the windows (front to back). At most
/// [`MAX_MUSIC_TARGETS`] applications.
///
/// An application without a window (a player in the notification area)
/// is not listed: the system's sound holds it.
#[must_use]
pub fn music_targets(targets: &ShareTargets) -> Vec<MusicTarget> {
    let mut list = vec![MusicTarget {
        source: MusicSource::System,
        name: String::new(),
        window: None,
    }];
    for window in &targets.windows {
        if list.len() > MAX_MUSIC_TARGETS {
            break;
        }
        let source = MusicSource::Application {
            process_id: window.process_id,
        };
        if list.iter().any(|listed| listed.source == source) {
            continue;
        }
        let program = window
            .process_name
            .as_deref()
            .map(|name| name.strip_suffix(".exe").unwrap_or(name))
            .filter(|name| !name.is_empty());
        list.push(MusicTarget {
            source,
            name: program.unwrap_or(&window.title).to_owned(),
            window: Some(window.id),
        });
    }
    list
}

/// The bitrate music is sent at under the limits of the member's roles,
/// in bits a second: [`MUSIC_BITRATE_BPS`], or the limit where that is
/// lower.
///
/// # Errors
///
/// [`LimitKind::MaxAuxAudioBitrate`] when the limit is under
/// [`MIN_MUSIC_BITRATE_BPS`]: nothing is shared then.
pub const fn music_bitrate(limits: &RoleLimits) -> Result<u32, LimitKind> {
    let allowed = limits.max_aux_audio_bitrate.saturating_mul(1_000);
    let bitrate = if allowed < MUSIC_BITRATE_BPS {
        allowed
    } else {
        MUSIC_BITRATE_BPS
    };
    if bitrate < MIN_MUSIC_BITRATE_BPS {
        Err(LimitKind::MaxAuxAudioBitrate)
    } else {
        Ok(bitrate)
    }
}

/// Where the music of the user stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MusicPhase {
    /// The capture is being started, or the server is asked for the
    /// track.
    Starting,
    /// It is captured and sent.
    Live,
}

/// The music the user shares:
/// [`SessionState::music`](crate::SessionState::music), from the moment
/// [`VideoControl::share_music`](super::VideoControl::share_music) is
/// taken until the music ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Music {
    /// What it is taken from.
    pub source: MusicSource,
    /// Where it stands.
    pub phase: MusicPhase,
    /// The track the server gave it: the id of its row in
    /// [`SessionState::tracks`](crate::SessionState::tracks).
    pub track_id: Option<u32>,
    /// The bitrate it is encoded at, in bits a second: what the limits of
    /// the member's roles left when it started ([`music_bitrate`]).
    pub bitrate_bps: u32,
}

/// Why the music of the user ended without the user stopping it
/// ([`Change::MusicEnded`](crate::Change::MusicEnded)).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MusicEnd {
    /// The session left its voice room, or went to another;
    /// [`Change::LeftRoom`](crate::Change::LeftRoom) says why.
    LeftRoom,
    /// The connection ended. A reconnect does not bring the music back.
    Disconnected,
    /// The server ended the track: the member lost the permission to
    /// share music.
    Unpublished,
    /// What was captured is gone: the application was closed, or the
    /// system took the capture away.
    SourceEnded,
    /// The limit of the member's roles on the bitrate of music fell under
    /// [`MIN_MUSIC_BITRATE_BPS`], or under what the music is encoded at.
    Limit(LimitKind),
}

#[cfg(test)]
mod tests {
    use super::super::WindowTarget;
    use super::*;

    fn window(id: u64, title: &str, program: Option<&str>, process_id: u32) -> WindowTarget {
        WindowTarget {
            id,
            title: title.to_owned(),
            process_name: program.map(str::to_owned),
            process_id,
        }
    }

    #[test]
    fn the_system_comes_first_and_each_application_once() {
        let targets = ShareTargets {
            windows: vec![
                window(1, "Song A - Player", Some("player.exe"), 10),
                window(2, "Playlist", Some("player.exe"), 10),
                window(3, "A film", None, 11),
                window(4, "", Some(""), 12),
            ],
            ..ShareTargets::default()
        };
        let list = music_targets(&targets);
        let rows: Vec<(MusicSource, &str, Option<u64>)> = list
            .iter()
            .map(|row| (row.source, row.name.as_str(), row.window))
            .collect();
        assert_eq!(
            rows,
            [
                (MusicSource::System, "", None),
                (
                    MusicSource::Application { process_id: 10 },
                    "player",
                    Some(1)
                ),
                (
                    MusicSource::Application { process_id: 11 },
                    "A film",
                    Some(3)
                ),
                (MusicSource::Application { process_id: 12 }, "", Some(4)),
            ]
        );
    }

    #[test]
    fn the_list_of_applications_is_bounded() {
        let targets = ShareTargets {
            windows: (0..500)
                .map(|n| window(n, "w", Some("a.exe"), n as u32 + 1))
                .collect(),
            ..ShareTargets::default()
        };
        assert_eq!(music_targets(&targets).len(), MAX_MUSIC_TARGETS + 1);
        assert_eq!(music_targets(&ShareTargets::default()).len(), 1);
    }

    #[test]
    fn the_bitrate_is_what_the_roles_leave_and_never_too_little_to_be_music() {
        let limits = |kbps| RoleLimits {
            max_aux_audio_bitrate: kbps,
            ..RoleLimits::NONE
        };
        assert_eq!(music_bitrate(&limits(128)), Ok(96_000));
        assert_eq!(music_bitrate(&limits(96)), Ok(96_000));
        assert_eq!(music_bitrate(&limits(64)), Ok(64_000));
        assert_eq!(music_bitrate(&limits(16)), Ok(16_000));
        assert_eq!(
            music_bitrate(&limits(15)),
            Err(LimitKind::MaxAuxAudioBitrate)
        );
        assert_eq!(
            music_bitrate(&limits(0)),
            Err(LimitKind::MaxAuxAudioBitrate)
        );
        assert_eq!(music_bitrate(&limits(u32::MAX)), Ok(96_000));
    }

    #[test]
    fn a_source_asks_the_capture_for_the_system_or_for_a_process_tree() {
        assert_eq!(MusicSource::System.scope(), StreamAudioScope::System);
        assert_eq!(
            MusicSource::Application { process_id: 7 }.scope(),
            StreamAudioScope::ProcessTree { process_id: 7 }
        );
    }
}
