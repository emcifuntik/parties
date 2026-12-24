//! What a core has counted since its start, for a test or a diagnostics view.

use super::{LiveCore, ThumbnailCounters, video};

impl LiveCore {
    /// What became of the pictures of the streams on show, counted from
    /// the start of the core: how many were copied into a surface of the
    /// window, which is one copy each, how many were handed over as a
    /// texture of the graphics card, and how many could not be drawn.
    /// For a test and for a diagnostics view: a picture that is not on
    /// show is neither.
    #[must_use]
    pub fn picture_counters(&self) -> video::PictureCounters {
        self.shared.picture_counters()
    }

    /// What became of the small pictures of the share dialog, counted
    /// from the start of the core: how many the window was given, how
    /// many rounds over the listed sources ended, and how often the
    /// dialog asked again what there is to share. Nothing of it moves
    /// while the dialog is closed. For a test.
    #[must_use]
    pub fn thumbnail_counters(&self) -> ThumbnailCounters {
        self.shared.thumbnail_counters()
    }

    /// How many samples of the diagnostics the core has taken since it
    /// started. A sample is taken once a second while a diagnostics card
    /// or the overlay is on show, and none otherwise: the count then
    /// stands still, and so do the counts of what the engine samples for
    /// a diagnostics view (`parties_core::DiagnosticsControl`).
    #[must_use]
    pub fn diagnostics_samples(&self) -> u64 {
        self.shared.diagnostics_samples()
    }
}
