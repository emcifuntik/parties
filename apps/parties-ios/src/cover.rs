//! When the window is covered. iOS takes a picture of an application that
//! leaves the screen, for the list of those that ran, and keeps it. An
//! application is told before, and a secret in the window is covered then.
//!
//! A screenshot is another matter: iOS lets no application forbid one, and
//! tells of it only afterwards. Nothing here keeps a recovery phrase out of a
//! picture the user takes of it.

use parties_phone::secrets::Secrecy;
use parties_ui::theme::{LightId, Tokens};

/// Whether something opaque lies over the window.
#[derive(Debug)]
pub struct Cover {
    secrecy: Secrecy,
    /// Between "the application takes no input any more" and "it does again".
    away: bool,
}

impl Cover {
    /// Over a window without a secret, in front.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            secrecy: Secrecy {
                no_pictures: false,
                not_in_recents: false,
            },
            away: false,
        }
    }

    /// The window has this secret from now on.
    pub const fn keep(&mut self, secrecy: Secrecy) {
        self.secrecy = secrecy;
    }

    /// The application takes no input any more: it may be on its way out.
    pub const fn leaves(&mut self) {
        self.away = true;
    }

    /// It is in front again.
    pub const fn returns(&mut self) {
        self.away = false;
    }

    /// Whether the window is covered now: for a recovery phrase and for a join
    /// code. The picture for the list is the only one that can be spoiled.
    #[must_use]
    pub const fn covers(&self) -> bool {
        self.away && (self.secrecy.no_pictures || self.secrecy.not_in_recents)
    }
}

/// What covers it: the colour of the window before anything is drawn in it,
/// as red, green and blue. The launch screen has the same one
/// (`res/Assets.xcassets`).
#[must_use]
pub fn ground() -> [u8; 3] {
    let base = Tokens::for_light(LightId::default()).backdrop.base;
    [base.r(), base.g(), base.b()]
}

impl Default for Cover {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHRASE: Secrecy = Secrecy {
        no_pictures: true,
        not_in_recents: false,
    };
    const JOIN_CODE: Secrecy = Secrecy {
        no_pictures: false,
        not_in_recents: true,
    };
    const NOTHING: Secrecy = Secrecy {
        no_pictures: false,
        not_in_recents: false,
    };

    #[test]
    fn a_secret_is_covered_from_the_way_out_until_the_window_takes_input_again() {
        for secret in [PHRASE, JOIN_CODE] {
            let mut cover = Cover::new();
            cover.keep(secret);
            assert!(!cover.covers(), "the user reads it");
            cover.leaves();
            assert!(cover.covers());
            cover.returns();
            assert!(!cover.covers());
        }
    }

    #[test]
    fn a_window_without_a_secret_is_never_covered() {
        let mut cover = Cover::new();
        cover.leaves();
        assert!(!cover.covers());
    }

    #[test]
    fn a_secret_that_comes_or_goes_on_the_way_out_counts_at_once() {
        let mut cover = Cover::new();
        cover.leaves();
        cover.keep(PHRASE);
        assert!(cover.covers());
        cover.keep(NOTHING);
        assert!(!cover.covers());
    }
}
