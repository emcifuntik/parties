//! The line under a stream of the user's own that says why it goes out
//! less than it was set.

use parties_core::{ShareKind as VideoKind, ShareSound, SoundProblem, VideoDiagnostics};

use super::super::source::PartyData;
use super::super::text;
use crate::msg;

/// What a share of the user says about going out less than it was set,
/// in one line; empty when nothing holds it.
///
/// The computer of the user may not keep up with the share
/// (`parties_core::KeepingUp`). That is said before all the rest: a
/// stream that lags is worse for viewers than one that is smaller or
/// silent, nobody but the user can end it, and it passes, so the line is
/// soon free again for what else holds.
///
/// Three more things can. The server refused frames of the share for a limit
/// of the member's roles, and the share lowered the ceiling of its
/// bitrate or of its frame rate until the refusals stop
/// (`parties_core::ShareCeiling`): the line names the ceiling that is
/// lower now, and leaves when the ceiling is back where it was set. The
/// share was to have its sound and has none
/// (`parties_core::ShareSound::Unavailable`): it goes on without. Or the
/// picture is higher than the roles allow and is scaled down to their
/// height before it is sent (`Share::height_held_by_roles`). A refusal
/// is the news of the three, and passes: it is said first. Sound that is
/// missing is what a viewer misses most: it is said before the height.
pub(in crate::live) fn share_note(data: &PartyData, kind: VideoKind) -> String {
    let diagnostics = &data.video.diagnostics;
    let share = data.shares.get(kind);
    if share.is_some_and(|share| share.keeping_up.behind) {
        return msg::share_note_behind().to_owned();
    }
    if let Some(ceiling) = diagnostics
        .ceiling(kind)
        .filter(|ceiling| ceiling.held_back())
    {
        let bitrate = ceiling.bitrate_bps < ceiling.configured.bitrate_bps;
        let fps = ceiling.fps < ceiling.configured.fps;
        let sent = text::bitrate(f64::from(ceiling.bitrate_bps));
        return match (bitrate, fps) {
            (true, true) => msg::share_note_both(&sent, ceiling.fps),
            (true, false) => msg::share_note_bitrate(&sent),
            (false, _) => msg::share_note_fps(ceiling.fps),
        };
    }
    // A share that was to have sound and has none says so, for as long as
    // it runs: it is told once, and stands where it can be read.
    if let Some(ShareSound::Unavailable(problem)) = share.map(|share| &share.sound) {
        return sound_note(problem).to_owned();
    }
    let held = share
        .zip(diagnostics.sent(kind))
        .and_then(|(share, sent)| share.height_held_by_roles(sent));
    match held {
        Some(height) => msg::share_note_height(height),
        None => String::new(),
    }
}

/// Why a share goes without its sound, in the window's words.
fn sound_note(problem: &SoundProblem) -> &'static str {
    match problem {
        SoundProblem::NoCapture => msg::share_note_no_capture(),
        SoundProblem::Capture(_) | SoundProblem::Encoder(_) => msg::share_note_capture_failed(),
        SoundProblem::Refused => msg::share_note_refused(),
    }
}

/// What the notes of a session's shares are made from in a sample of its
/// statistics: for each share its ceiling while refusals hold it back,
/// the size that was captured and the height that is sent. The driver
/// takes a turn when this changes, whether or not the statistics are on
/// show: the note stands on the tile of the share.
pub(in crate::live) fn note_basis(sample: &VideoDiagnostics) -> NoteBasis {
    let mut basis: NoteBasis = sample
        .sent
        .iter()
        .map(|sent| (sent.kind, None, sent.captured, sent.stats.height))
        .collect();
    for ceiling in sample.ceilings.iter().filter(|ceiling| ceiling.held_back()) {
        let held = Some((ceiling.bitrate_bps, ceiling.fps));
        match basis.iter_mut().find(|row| row.0 == ceiling.kind) {
            Some(row) => row.1 = held,
            None => basis.push((ceiling.kind, held, None, 0)),
        }
    }
    basis
}

/// See [`note_basis`]: at most one row for each kind of share.
pub(in crate::live) type NoteBasis = Vec<(VideoKind, Option<(u32, u32)>, Option<(u32, u32)>, u32)>;

#[cfg(test)]
mod tests;
