//! The notes under the user's own streams, as the window shows them.

use std::sync::Arc;

use parties_core::video::SendStats;
use parties_core::{KeepingUp, SentStream, Share, ShareCeiling};

use super::super::super::source::Sources;
use super::super::super::testing::{JONAS, ME, NOW, data, in_lobby, one_party, share, stream};
use super::super::super::view::{StreamOnShow, ViewState};
use super::super::project;
use super::*;
use crate::model::{PartyId, View};

/// The window on the party with the id 1.
fn on_party() -> ViewState {
    let mut view = ViewState::new(true, "Mila");
    view.front = Some(1);
    view.view = View::Party(PartyId(1));
    view
}

/// The user shares a screen on track 7; `sent` is the share's row of
/// the statistics, and `ceiling` what refusals left of its bitrate and
/// its frame rate.
fn sharing(sent: Option<SentStream>, ceiling: Option<(u32, u32)>) -> Sources {
    let mut sources = one_party();
    in_lobby(
        data(&mut sources),
        vec![(VideoKind::Screen, 7)],
        vec![stream(5, JONAS, VideoKind::Screen)],
    );
    let party = data(&mut sources);
    let configured = party
        .shares
        .get(VideoKind::Screen)
        .expect("the share")
        .applied;
    party.video.diagnostics = Arc::new(VideoDiagnostics {
        sent: sent.into_iter().collect(),
        ceilings: ceiling
            .map(|(bitrate_bps, fps)| ShareCeiling {
                kind: VideoKind::Screen,
                configured,
                bitrate_bps,
                fps,
                refusals: 1,
            })
            .into_iter()
            .collect(),
        ..VideoDiagnostics::default()
    });
    sources
}

/// The share's row of the statistics: captured at `captured`, sent
/// `height` pixels high.
fn sent(captured: (u32, u32), height: u32) -> SentStream {
    SentStream {
        track_id: 7,
        kind: VideoKind::Screen,
        stats: SendStats {
            height,
            ..SendStats::default()
        },
        captured: Some(captured),
    }
}

/// The notes of the streams of the room, by who shares.
fn notes(sources: &Sources) -> Vec<(u64, String)> {
    project(sources, &on_party(), NOW).voice_rooms[0]
        .streams
        .iter()
        .map(|stream| (stream.owner.0, stream.note.clone()))
        .collect()
}

#[test]
fn a_share_the_server_refused_frames_of_says_what_it_is_held_to() {
    // The testing share is set to 60 frames a second and 2 Mbit/s, and
    // its roles leave both.
    let configured = share(VideoKind::Screen, 7).0.applied;
    let (full_rate, full_fps) = (configured.bitrate_bps, configured.fps);
    assert_eq!((full_rate, full_fps), (2_000_000, 60));

    // The bitrate came down to seven tenths.
    let lowered = sharing(None, Some((1_400_000, full_fps)));
    assert_eq!(
        notes(&lowered),
        [
            (
                ME,
                "Sent at up to 1.4 Mbps: the server refused a higher bitrate".to_owned()
            ),
            // Somebody else's stream says nothing: only who shares is
            // told.
            (JONAS, String::new()),
        ]
    );
    // The frame rate.
    let slower = sharing(None, Some((full_rate, 42)));
    assert_eq!(
        notes(&slower)[0].1,
        "Sent at up to 42 fps: the server refused a higher frame rate"
    );
    // Both.
    let both = sharing(None, Some((640_000, 21)));
    assert_eq!(
        notes(&both)[0].1,
        "Sent at up to 640 kbps and 21 fps: the server refused more"
    );
    // The ceiling is back where it was set: the line is gone.
    let lifted = sharing(None, Some((full_rate, full_fps)));
    assert_eq!(notes(&lifted)[0].1, "");
    // And a share nothing was refused of never had one.
    assert_eq!(notes(&sharing(None, None))[0].1, "");
}

#[test]
fn a_share_scaled_under_the_height_of_the_roles_says_so() {
    // The roles of the testing share allow 1080 pixels. A screen of
    // 2160 goes out at 1080.
    let scaled = sharing(Some(sent((3840, 2160), 1080)), None);
    assert_eq!(
        notes(&scaled),
        [
            (ME, "Sent at 1080p: the limit of your roles".to_owned()),
            (JONAS, String::new()),
        ]
    );
    // A screen of 1080 goes out as it is.
    let whole = sharing(Some(sent((1920, 1080), 1080)), None);
    assert_eq!(notes(&whole)[0].1, "");
    // Before the first picture and before the encoder nothing is known.
    let mut early = sent((3840, 2160), 0);
    assert_eq!(notes(&sharing(Some(early), None))[0].1, "");
    early.captured = None;
    early.stats.height = 1080;
    assert_eq!(notes(&sharing(Some(early), None))[0].1, "");

    // Refused as well: the refusal is said, and when its ceiling is
    // lifted the limit of the roles is what is left to say.
    let held = sharing(Some(sent((3840, 2160), 1080)), Some((1_400_000, 60)));
    assert_eq!(
        notes(&held)[0].1,
        "Sent at up to 1.4 Mbps: the server refused a higher bitrate"
    );
    let lifted = sharing(Some(sent((3840, 2160), 1080)), Some((2_000_000, 60)));
    assert_eq!(
        notes(&lifted)[0].1,
        "Sent at 1080p: the limit of your roles"
    );
}

#[test]
fn the_note_is_on_the_stream_on_show_as_on_its_tile() {
    let sources = sharing(Some(sent((3840, 2160), 1080)), None);
    let mut view = on_party();
    view.stream = Some(StreamOnShow {
        diagnostics: true,
        ..StreamOnShow::new(ME, VideoKind::Screen)
    });
    let state = project(&sources, &view, NOW);
    assert!(
        state
            .stream_view
            .is_some_and(|shown| shown.diagnostics_open)
    );
    // The card reads the note of the stream it is about.
    let own = state.voice_rooms[0]
        .streams
        .iter()
        .find(|stream| stream.owner.0 == ME)
        .expect("the user's stream");
    assert_eq!(own.note, "Sent at 1080p: the limit of your roles");
}

#[test]
fn what_the_notes_are_made_from_changes_only_when_a_note_could() {
    let basis = |sources: &Sources| {
        let mut sources = sources.clone();
        note_basis(&data(&mut sources).video.diagnostics)
    };
    // Nothing shared: nothing to follow.
    assert!(note_basis(&VideoDiagnostics::default()).is_empty());

    let plain = sharing(Some(sent((1920, 1080), 1080)), None);
    // Numbers that move with every sample do not change it.
    let mut busy = sent((1920, 1080), 1080);
    busy.stats.fps_sent = 59.2;
    busy.stats.frames_sent = 12_345;
    assert_eq!(basis(&plain), basis(&sharing(Some(busy), None)));
    // A ceiling that is where it was set is no ceiling.
    assert_eq!(
        basis(&plain),
        basis(&sharing(
            Some(sent((1920, 1080), 1080)),
            Some((2_000_000, 60))
        ))
    );

    // What a note is made from does: the size that is captured, the
    // height that is sent, a ceiling that came down, and each step it
    // rises by.
    let others = [
        sharing(Some(sent((3840, 2160), 1080)), None),
        sharing(Some(sent((1920, 1080), 720)), None),
        sharing(Some(sent((1920, 1080), 1080)), Some((1_400_000, 60))),
        sharing(Some(sent((1920, 1080), 1080)), Some((1_650_000, 60))),
        sharing(Some(sent((1920, 1080), 1080)), Some((2_000_000, 42))),
        // A ceiling without the share's row: the pipeline is there,
        // its track not yet.
        sharing(None, Some((1_400_000, 60))),
    ];
    let mut seen = vec![basis(&plain)];
    for other in &others {
        let basis = basis(other);
        assert!(!seen.contains(&basis), "{basis:?}");
        seen.push(basis);
    }
}

/// The same share, with something else on the computer in its way.
fn falling_behind(mut sources: Sources) -> Sources {
    let party = data(&mut sources);
    party.shares = party
        .shares
        .values()
        .map(|share| {
            let share = Share {
                keeping_up: KeepingUp {
                    behind: true,
                    notices: 1,
                },
                ..Share::clone(share)
            };
            (share.kind, share)
        })
        .collect();
    sources
}

#[test]
fn a_share_that_falls_behind_says_so_before_what_else_holds_it() {
    const BEHIND: &str = "Your computer can't keep up: viewers see this lag";
    assert_eq!(
        notes(&falling_behind(sharing(None, None))),
        [
            (ME, BEHIND.to_owned()),
            // Who only watches is not told: they can do nothing.
            (JONAS, String::new()),
        ]
    );
    let refused = sharing(Some(sent((3840, 2160), 1080)), Some((1_400_000, 60)));
    assert_eq!(notes(&falling_behind(refused.clone()))[0].1, BEHIND);
    // When it is over, the line is that of the server again.
    assert_eq!(
        notes(&refused)[0].1,
        "Sent at up to 1.4 Mbps: the server refused a higher bitrate"
    );
}
