//! Which happening has a sound, and how loud it plays.

use parties_audio::sounds::Cue;
use parties_ui::model::{AppSettings, AppSwitch};

use super::Happening;

/// Which sounds of what others do the App settings ask for: the card
/// "Sounds".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SoundFor {
    /// "Mentions".
    pub mentions: bool,
    /// "Someone joins or leaves your room".
    pub room: bool,
    /// "A stream started".
    pub streams: bool,
    /// "Do not disturb": no sound of what others do.
    pub do_not_disturb: bool,
}

impl From<&AppSettings> for SoundFor {
    fn from(app: &AppSettings) -> Self {
        Self {
            mentions: app.is_on(AppSwitch::SoundMentions),
            room: app.is_on(AppSwitch::SoundRoom),
            streams: app.is_on(AppSwitch::SoundStreams),
            do_not_disturb: app.do_not_disturb,
        }
    }
}

/// The cue of a happening; `None` for one that makes no sound, or whose
/// sound the settings turned off.
#[must_use]
pub const fn cue(happening: &Happening, wanted: SoundFor) -> Option<Cue> {
    let others = !wanted.do_not_disturb;
    Some(match happening {
        Happening::Connected => Cue::ServerConnected,
        Happening::Disconnected => Cue::ServerDisconnected,
        Happening::JoinedRoom => Cue::JoinChannel,
        Happening::LeftRoom => Cue::LeaveChannel,
        Happening::OthersJoined { .. } if others && wanted.room => Cue::UserJoined,
        Happening::OthersLeft if others && wanted.room => Cue::UserLeft,
        Happening::Muted(true) => Cue::Mute,
        Happening::Muted(false) => Cue::Unmute,
        Happening::Deafened(true) => Cue::Deafen,
        Happening::Deafened(false) => Cue::Undeafen,
        Happening::ShareLive => Cue::ShareLive,
        Happening::StreamsStarted { .. } if others && wanted.streams => Cue::StreamStarted,
        Happening::Mentioned { .. } if others && wanted.mentions => Cue::Mentioned,
        // A share that lags has no sound.
        Happening::OthersJoined { .. }
        | Happening::OthersLeft
        | Happening::StreamsStarted { .. }
        | Happening::Mentioned { .. }
        | Happening::ShareBehind { .. } => return None,
    })
}

/// The volume cues play at, as a slider position from 0 to 2, from the
/// volume of the sounds in percent; `None` when the sounds are off or the
/// volume is 0, which plays nothing.
#[must_use]
pub fn cue_volume(sounds: bool, percent: i32) -> Option<f32> {
    let most = i32::from(*parties_store::settings::VOLUME_RANGE.end());
    let percent = percent.clamp(0, most);
    (sounds && percent > 0).then(|| percent as f32 / 100.0)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use parties_audio::sounds::{CuePlayer, SoundBank};

    use super::*;

    #[test]
    fn what_the_user_does_has_its_sound_whatever_the_switches_say() {
        // No sound of others is wanted, twice over.
        let nothing_of_others = SoundFor {
            do_not_disturb: true,
            ..SoundFor::default()
        };
        for (happening, sound) in [
            (Happening::Connected, Cue::ServerConnected),
            (Happening::Disconnected, Cue::ServerDisconnected),
            (Happening::JoinedRoom, Cue::JoinChannel),
            (Happening::LeftRoom, Cue::LeaveChannel),
            (Happening::Muted(true), Cue::Mute),
            (Happening::Muted(false), Cue::Unmute),
            (Happening::Deafened(true), Cue::Deafen),
            (Happening::Deafened(false), Cue::Undeafen),
            (Happening::ShareLive, Cue::ShareLive),
        ] {
            assert_eq!(cue(&happening, nothing_of_others), Some(sound));
        }
    }

    #[test]
    fn the_users_own_share_is_heard_while_a_stream_of_others_starts() {
        let bank = Arc::new(SoundBank::embedded().expect("the cues"));
        let wanted = SoundFor {
            streams: true,
            ..SoundFor::default()
        };
        let of_others = Happening::StreamsStarted {
            session: 1,
            party: "Night Shift".to_owned(),
            room: "Lobby".to_owned(),
            names: vec!["Mila".to_owned()],
        };
        let of_others = cue(&of_others, wanted).expect("it has a sound");
        let own = cue(&Happening::ShareLive, wanted).expect("it has a sound");
        assert_eq!(bank.samples(own), bank.samples(of_others), "the same sound");
        for (first, second) in [(of_others, own), (own, of_others)] {
            let mut player = CuePlayer::new(Arc::clone(&bank));
            assert!(player.play(first));
            // Half a second later the first still sounds.
            player.mix_into(&mut vec![0.0; 24_000], 1);
            assert!(!player.is_idle());
            assert!(player.play(second), "{second:?} over {first:?}");
        }
    }

    #[test]
    fn the_volume_of_the_settings_is_the_volume_of_the_cues() {
        assert_eq!(cue_volume(true, 0), None);
        assert_eq!(cue_volume(true, 100), Some(1.0));
        assert_eq!(cue_volume(true, 50), Some(0.5));
        assert_eq!(cue_volume(true, 200), Some(2.0));
        assert_eq!(cue_volume(true, 9000), Some(2.0), "never above the range");
        assert_eq!(cue_volume(true, -5), None);
        // The sound "Off": nothing plays, at any volume.
        assert_eq!(cue_volume(false, 100), None);
    }
}
