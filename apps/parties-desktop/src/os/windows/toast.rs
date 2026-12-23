//! Notifications on Windows: toasts.
//!
//! A toast is shown under an application identifier. A client on the
//! default data directory registers its own
//! ([`super::registry::register_notification_name`]); any other client
//! (a trial with `--data-dir`) writes nothing into the registry and shows
//! its toasts under the identifier of PowerShell, which every Windows has.
//! Such a toast says "Windows PowerShell" above the text: wrong, but only
//! a trial sees it.
//!
//! The toast is silent: the client plays its own sounds.

use tauri_winrt_notification::{Duration, Toast};

use parties_update::desktop::APP_USER_MODEL_ID;

use super::registry::register_notification_name;
use crate::services::{Notification, Notifier, ServiceError};

/// The toasts of the current user.
#[derive(Clone, Debug)]
pub struct ToastNotifier {
    app_id: String,
}

impl ToastNotifier {
    /// The notifier of a client. With `may_register` the client gives its
    /// notifications their name; without, or when the registry refuses, it
    /// borrows PowerShell's.
    #[must_use]
    pub fn new(may_register: bool) -> Self {
        let registered = may_register
            && match register_notification_name() {
                Ok(()) => true,
                Err(error) => {
                    tracing::warn!(%error, "the name of the notifications could not be registered");
                    false
                }
            };
        Self {
            app_id: if registered {
                APP_USER_MODEL_ID.to_owned()
            } else {
                Toast::POWERSHELL_APP_ID.to_owned()
            },
        }
    }
}

impl Notifier for ToastNotifier {
    fn notify(&self, notification: &Notification) -> Result<(), ServiceError> {
        Toast::new(&self.app_id)
            .title(&notification.title)
            .text1(&notification.body)
            .duration(Duration::Short)
            .sound(None)
            .show()
            .map_err(ServiceError::failed)
    }
}
