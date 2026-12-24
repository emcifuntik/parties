//! Music, behind the window: the "Music" row asks what to share, "Share
//! music" sends it into the room, the other member hears it and turns it
//! down or off for themselves, and the same row stops it.
//!
//! Nothing here opens a sound device or captures what a machine plays:
//! the one who shares has a synthetic capture, a tone of 440 Hz on the
//! left, and the one who listens has virtual speakers that record what
//! they are handed. The window is the view model without a window, and
//! the server is the real one in process.

#![cfg(feature = "live")]

mod live_support;

use core::time::Duration;
use std::sync::Arc;

use live_support::sound::{HEARD, SILENT, amplitude};
use live_support::video::{Stage, client, own_room, stream_of};
use live_support::{Live, POLL, Setup, soon};
use parties_audio::device::virtual_device::VirtualBackend;
use parties_core::video::{OpenedSource, SourceError, VideoSources, WindowTarget};
use parties_core::{ShareSource as EngineSource, ShareTargets, VideoHost};
use parties_encdec::{Codec, CodecSet};
use parties_ui::Command;
use parties_ui::model::{MusicHeard, StreamSource, ToastKind, UserId};
use parties_video::Codecs;
use parties_video::stream_audio::{StreamAudioScope, SyntheticStreamAudio};

/// The tone of the left channel of the synthetic capture.
const HZ: f64 = 440.0;

/// The tests measure what virtual speakers were handed over time: one at
/// a time, so that one does not take the processor from another.
static ALONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A machine on which one application has a window, and nothing to
/// share as a picture.
struct Radio;

/// The process of the application.
const RADIO_PROCESS: u32 = 4_100;

impl VideoSources for Radio {
    fn targets(&self) -> ShareTargets {
        ShareTargets {
            windows: vec![WindowTarget {
                id: 31,
                title: "Night programme".to_owned(),
                process_name: Some("Radio.exe".to_owned()),
                process_id: RADIO_PROCESS,
            }],
            ..ShareTargets::default()
        }
    }

    fn open(&self, _source: &EngineSource) -> Result<OpenedSource, SourceError> {
        Err(SourceError::Unavailable(
            "no picture is shared in this test",
        ))
    }
}

/// Mila on the machine with the radio and a synthetic capture of sound,
/// Jonas with speakers that record, both in the voice room of a server.
async fn stage(seed: u8) -> (Stage, SyntheticStreamAudio, VirtualBackend) {
    let sound = SyntheticStreamAudio::default();
    let mila = Live::with(Setup {
        identity: Some(seed.wrapping_add(1)),
        name: "Mila",
        video: Some(
            VideoHost::new(
                Codecs::software(),
                CodecSet::of(Codec::Av1).with(Codec::H264),
                Radio,
            )
            .with_stream_audio(Arc::new(sound.clone())),
        ),
        ..Setup::default()
    })
    .await;
    let speakers = VirtualBackend::null();
    speakers.record_playback(true);
    let jonas = Live::with(Setup {
        identity: Some(seed.wrapping_add(2)),
        name: "Jonas",
        audio: Some(speakers.clone()),
        ..Setup::default()
    })
    .await;
    (Stage::with(seed, mila, jonas).await, sound, speakers)
}

/// What the speakers are handed during `time`, from now.
async fn listen(speakers: &VirtualBackend, time: Duration) -> Vec<f32> {
    let _ = speakers.take_played();
    tokio::time::sleep(time).await;
    speakers.take_played()
}

/// Waits until the speakers play the tone, or until they do not.
async fn plays(speakers: &VirtualBackend, wanted: bool) {
    soon(async {
        loop {
            let level = amplitude(&listen(speakers, Duration::from_millis(300)).await, HZ);
            if (wanted && level > HEARD) || (!wanted && level < SILENT) {
                return;
            }
        }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn music_is_chosen_shared_heard_turned_down_and_stopped() {
    let _alone = ALONE.lock().await;
    let (stage, sound, speakers) = stage(141).await;
    let (mila, jonas) = (&stage.mila, &stage.jonas);
    let mila_id = mila.state().me.user;
    let music = |state: &parties_ui::model::ShellState| {
        stream_of(state, mila_id, StreamSource::Music).is_some()
    };

    // ----- The row asks what to share: the computer, or the radio -----
    mila.dispatch(Command::ChooseShare(StreamSource::Music));
    let state = mila
        .until("what plays sound", |state| {
            state
                .music_menu
                .as_ref()
                .is_some_and(|menu| !menu.looking && menu.sources.len() == 2)
        })
        .await;
    let menu = state.music_menu.clone().expect("the menu");
    assert_eq!(
        menu.sources
            .iter()
            .map(|source| (source.name.as_str(), source.system))
            .collect::<Vec<_>>(),
        [("Everything this computer plays", true), ("Radio", false)]
    );
    assert_eq!(menu.chosen().map(|source| source.system), Some(true));
    // Nothing is captured, and nothing plays, before "Share music".
    assert_eq!(sound.started(), 0);
    assert!(!state.me.streams.music && !music(&state));

    // ----- The radio is chosen and shared -----
    mila.dispatch(Command::SelectMusicSource(menu.sources[1].id));
    mila.dispatch(Command::StartMusic);
    let state = mila
        .until("her music in the room", |state| {
            state.me.streams.music && music(state)
        })
        .await;
    assert_eq!(state.music_menu, None);
    assert!(state.toasts.is_empty(), "{:?}", state.toasts);
    // Her own music is not played back to her: nothing to turn down.
    assert!(state.music_heard.is_empty());
    assert_eq!(
        sound.last_scope(),
        Some(StreamAudioScope::ProcessTree {
            process_id: RADIO_PROCESS
        })
    );
    assert_eq!((sound.started(), sound.running()), (1, 1));

    // ----- Jonas sees it in the room and hears it -----
    let seen = jonas.until("the music of Mila", music).await;
    assert_eq!(seen.music_heard, [MusicHeard::untouched(mila_id)]);
    assert!(!seen.me.streams.music);
    plays(&speakers, true).await;
    let full = amplitude(&listen(&speakers, Duration::from_millis(600)).await, HZ);
    assert!(full > HEARD, "as it was sent: {full}");

    // ----- He turns it down, then off, then on again: for himself -----
    jonas.dispatch(Command::SetMusicVolume(mila_id, 50));
    jonas
        .until("the music at half", |state| {
            state.music_heard.first().map(|heard| heard.volume) == Some(50)
        })
        .await;
    // Quieter, and still there.
    soon(async {
        loop {
            let level = amplitude(&listen(&speakers, Duration::from_millis(300)).await, HZ);
            if level > SILENT && level < full * 0.6 {
                return;
            }
        }
    })
    .await;
    jonas.dispatch(Command::SetMusicMuted(mila_id, true));
    jonas
        .until("the music muted for him", |state| {
            state.music_heard.first().is_some_and(|heard| heard.muted)
        })
        .await;
    plays(&speakers, false).await;
    // It still plays for the room: Mila is told nothing of it.
    assert!(music(&jonas.state()) && mila.state().me.streams.music);
    assert_eq!(sound.running(), 1);
    jonas.dispatch(Command::SetMusicMuted(mila_id, false));
    jonas.dispatch(Command::SetMusicVolume(mila_id, 100));
    plays(&speakers, true).await;
    jonas.dispatch(Command::SetMusicVolume(mila_id, 50));
    jonas
        .until("the music at half again", |state| {
            state.music_heard.first().map(|heard| heard.volume) == Some(50)
        })
        .await;
    assert_eq!(
        jonas.state().music_heard,
        [MusicHeard {
            owner: mila_id,
            volume: 50,
            muted: false,
        }]
    );
    // Nobody shares music as Jonas: there is nothing of his to set.
    jonas.dispatch(Command::SetMusicMuted(jonas.state().me.user, true));
    jonas.dispatch(Command::SetMusicVolume(UserId(9_999), 10));
    jonas.settled().await;
    assert_eq!(jonas.state().music_heard.len(), 1);

    // ----- The same row stops it, for both -----
    mila.dispatch(Command::ChooseShare(StreamSource::Music));
    let state = mila
        .until("no music any more", |state| {
            !state.me.streams.music && !music(state)
        })
        .await;
    assert_eq!(state.music_menu, None);
    assert!(state.toasts.is_empty(), "{:?}", state.toasts);
    let state = jonas.until("no music of Mila", |state| !music(state)).await;
    assert!(state.music_heard.is_empty());
    assert!(own_room(&state).is_some_and(|room| room.streams.is_empty()));
    plays(&speakers, false).await;
    soon(async {
        while sound.running() != 0 {
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    assert_eq!(sound.started(), 1);

    // ----- And the row asks again the next time -----
    mila.dispatch(Command::ChooseShare(StreamSource::Music));
    mila.until("the menu again", |state| {
        state
            .music_menu
            .as_ref()
            .is_some_and(|menu| menu.chosen().is_some())
    })
    .await;
    mila.dispatch(Command::CloseMusicMenu);
    mila.until("the menu closed", |state| state.music_menu.is_none())
        .await;
    assert_eq!(sound.started(), 1);
    stage.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_client_that_cannot_capture_sound_says_so_and_shares_nothing() {
    let _alone = ALONE.lock().await;
    // The clients of this stage have no capture of sound at all.
    let mila = client(151, "Mila").await;
    let jonas = client(152, "Jonas").await;
    let stage = Stage::with(150, mila, jonas).await;
    let (mila, jonas) = (&stage.mila, &stage.jonas);
    let mila_id = mila.state().me.user;

    mila.dispatch(Command::ChooseShare(StreamSource::Music));
    mila.until("the computer, which every machine lists", |state| {
        state
            .music_menu
            .as_ref()
            .is_some_and(|menu| menu.chosen().is_some_and(|chosen| chosen.system))
    })
    .await;
    mila.dispatch(Command::StartMusic);
    let state = mila
        .until("why nothing is shared", |state| !state.toasts.is_empty())
        .await;
    assert_eq!(state.toasts.len(), 1);
    assert_eq!(state.toasts[0].kind, ToastKind::Failed);
    assert!(
        state.toasts[0]
            .text
            .contains("This device cannot capture what it plays."),
        "{}",
        state.toasts[0].text
    );
    // Nothing is shared, and the row is ready to ask again.
    let state = mila
        .until("no music of hers", |state| !state.me.streams.music)
        .await;
    assert_eq!(state.music_menu, None);
    assert!(stream_of(&state, mila_id, StreamSource::Music).is_none());
    assert!(stream_of(&jonas.state(), mila_id, StreamSource::Music).is_none());
    stage.stop().await;
}

/// The party tells the tracks of every room a member can see, so the note
/// of who shares music stands under a room the user is not in as well.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn who_shares_music_is_told_to_members_outside_the_room() {
    let _alone = ALONE.lock().await;
    let (stage, _sound, _speakers) = stage(161).await;
    let (mila, jonas) = (&stage.mila, &stage.jonas);
    let mila_id = mila.state().me.user;
    let shares = |state: &parties_ui::model::ShellState| {
        let mut rooms = state.voice_rooms.iter();
        rooms.any(|room| room.shares_music(mila_id))
    };

    jonas.dispatch(Command::LeaveRoom);
    jonas
        .until("Jonas outside the room", |state| state.me.room.is_none())
        .await;
    assert!(!shares(&jonas.state()));

    mila.dispatch(Command::ChooseShare(StreamSource::Music));
    mila.until("what plays sound", |state| {
        state
            .music_menu
            .as_ref()
            .is_some_and(|menu| menu.chosen().is_some())
    })
    .await;
    mila.dispatch(Command::StartMusic);
    let told = jonas
        .until("the music of a room he is not in", shares)
        .await;
    // He hears none of it: there is nothing for him to turn down.
    assert!(told.music_heard.is_empty());

    mila.dispatch(Command::ChooseShare(StreamSource::Music));
    jonas
        .until("no music any more", |state| !shares(state))
        .await;
    stage.stop().await;
}
