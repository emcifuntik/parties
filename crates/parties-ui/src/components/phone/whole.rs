//! The pages that have the window for themselves, with no strip and no tabs:
//! those by which somebody gets into the application and into a party, and the
//! one a picture is adjusted on.
//!
//! Each is there while the state asks for it. They lie over the page the user
//! was on, which stays as it is, and "back" leaves the one that is seen.

use lurq::{app::ctx::Ctx, node::Element};

use super::{
    first_start::{Name, WriteDown},
    joining::Join,
    navigation::Navigation,
    party_key::{CheckKey, KeyChanged},
    phrase::Restore,
    picture::Adjust,
};
use crate::{
    commands::Command,
    model::{Onboarding, TrustKind},
    view_model::ShellModel,
};

/// Such a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Whole {
    /// The key of a party this phone keeps none of.
    CheckKey,
    /// A party shows another key than the kept one, or a join code names
    /// another.
    KeyChanged,
    Join,
    /// A picture is adjusted.
    Picture,
    /// The first start: what the user is called.
    Name,
    /// The first start: the recovery phrase of the key that was made.
    WriteDown,
    /// The first start: the recovery phrase of a key the user has. Whether
    /// there is a page under it.
    Restore {
        leads_back: bool,
    },
}

impl Whole {
    /// The page the state asks for. A render that asks follows it, and not
    /// what is typed there.
    ///
    /// Until somebody has a key there is no party: what is asked about one
    /// waits. A question about a key is over the join code it came from.
    pub(super) fn of(model: &ShellModel) -> Option<Self> {
        let first_start = model.onboarding_step();
        if model.crop_shown() {
            return Some(Self::Picture);
        }
        if let Some(step) = first_start {
            return Some(match step {
                Onboarding::Create(_) => Self::Name,
                Onboarding::Backup(_) => Self::WriteDown,
                Onboarding::Restore(restore) => Self::Restore {
                    leads_back: restore.missing.is_none(),
                },
            });
        }
        match model.trust() {
            Some(trust) if matches!(trust.kind, TrustKind::FirstContact { .. }) => {
                Some(Self::CheckKey)
            }
            Some(_) => Some(Self::KeyChanged),
            None => model.join_shown().then_some(Self::Join),
        }
    }

    /// What tells one page from another.
    pub(super) const fn key(self) -> &'static str {
        match self {
            Self::CheckKey => "phone-check-key",
            Self::KeyChanged => "phone-key-changed",
            Self::Join => "phone-join-page",
            Self::Picture => "phone-picture",
            Self::Name => "phone-first-start",
            Self::WriteDown => "phone-write-down",
            Self::Restore { .. } => "phone-restore",
        }
    }

    /// Whether the button that leads back stands on it.
    pub(super) const fn leads_back(self) -> bool {
        match self {
            Self::CheckKey | Self::KeyChanged | Self::Join | Self::Picture => true,
            Self::Name | Self::WriteDown => false,
            Self::Restore { leads_back } => leads_back,
        }
    }

    /// Does what "back" does on it. Whether it is the page's: from a page that
    /// has nothing before it the system leads out of the application.
    pub(super) fn leave(self, model: &ShellModel) -> bool {
        let command = match self {
            Self::CheckKey | Self::KeyChanged => Command::CancelTrust,
            Self::Join => Command::CancelJoin,
            Self::Picture => Command::CancelCrop,
            Self::Restore { leads_back: true } => Command::BackToCreate,
            Self::Name | Self::Restore { leads_back: false } => return false,
            // The words are shown this once, and nothing takes them away but
            // the page's own button.
            Self::WriteDown => return true,
        };
        model.dispatch(command);
        true
    }

    pub(super) fn mount(self, ctx: &mut Ctx, navigation: &Navigation) -> Element {
        let (key, props) = (self.key(), navigation.clone());
        match self {
            Self::CheckKey => ctx.mount_keyed::<CheckKey>(key, props),
            Self::KeyChanged => ctx.mount_keyed::<KeyChanged>(key, props),
            Self::Join => ctx.mount_keyed::<Join>(key, props),
            Self::Picture => ctx.mount_keyed::<Adjust>(key, props),
            Self::Name => ctx.mount_keyed::<Name>(key, props),
            Self::WriteDown => ctx.mount_keyed::<WriteDown>(key, props),
            Self::Restore { .. } => ctx.mount_keyed::<Restore>(key, props),
        }
    }
}
