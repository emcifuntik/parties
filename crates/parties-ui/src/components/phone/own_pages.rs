//! The pages of the user's own tab over "You": what each is called, the sign
//! of the row that leads to it, and which page of the settings it is for the
//! state.
//!
//! The rest of the settings has no page on a phone: there are no shortcuts to
//! press, the phone sends no camera and no screen yet, and what starts and
//! updates an application is the system's.

use crate::{components::icon::Icon, model::SettingsPage, msg};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OwnPage {
    NameAndPicture,
    Voice,
    Keys,
    Notifications,
    Appearance,
    Storage,
    About,
}

impl OwnPage {
    pub(super) const ALL: [Self; 7] = [
        Self::NameAndPicture,
        Self::Voice,
        Self::Keys,
        Self::Notifications,
        Self::Appearance,
        Self::Storage,
        Self::About,
    ];

    pub(super) fn title(self) -> &'static str {
        match self {
            Self::NameAndPicture => msg::phone_name_and_picture(),
            Self::Voice => msg::settings_page_voice(),
            Self::Keys => msg::settings_page_keys(),
            Self::Notifications => msg::phone_notifications(),
            Self::Appearance => msg::settings_page_appearance(),
            Self::Storage => msg::settings_page_storage(),
            Self::About => msg::phone_about(),
        }
    }

    pub(super) const fn sign(self) -> Icon {
        match self {
            Self::NameAndPicture => Icon::Edit,
            Self::Voice => Icon::Mic,
            Self::Keys => Icon::Key,
            Self::Notifications => Icon::Bell,
            Self::Appearance => Icon::Palette,
            Self::Storage => Icon::Storage,
            Self::About => Icon::Info,
        }
    }

    /// Where the page is in the history of its tab, which also names it in ids.
    pub(super) const fn path(self) -> &'static str {
        match self {
            Self::NameAndPicture => "/name",
            Self::Voice => "/voice",
            Self::Keys => "/keys",
            Self::Notifications => "/notifications",
            Self::Appearance => "/appearance",
            Self::Storage => "/storage",
            Self::About => "/about",
        }
    }

    /// The page of the settings the state is told of. It has none that is
    /// about the application: it is told of the one that asks for nothing.
    pub(super) const fn settings_page(self) -> SettingsPage {
        match self {
            Self::NameAndPicture | Self::About => SettingsPage::Profile,
            Self::Voice => SettingsPage::VoiceAndAudio,
            Self::Keys => SettingsPage::Keys,
            Self::Notifications => SettingsPage::AppAndNotifications,
            Self::Appearance => SettingsPage::Appearance,
            Self::Storage => SettingsPage::Storage,
        }
    }
}
