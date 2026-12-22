//! The notifications of macOS (`UNUserNotificationCenter`).
//!
//! The system gives them to a bundle only: asked by a bare executable, its
//! center ends the process, so it is not asked then. Before the first one
//! the system asks the user whether the client may show any; the answer is
//! the user's to change in the system's settings. A click on a notification
//! brings the client to the front, which the system does by itself.

use std::sync::atomic::{AtomicU64, Ordering};

use block2::RcBlock;
use objc2::runtime::Bool;
use objc2_foundation::{NSError, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotificationRequest,
    UNUserNotificationCenter,
};

use super::app;
use crate::services::{Notification, Notifier, ServiceError};

/// The notifications of the system. Without a sound of their own: the
/// client plays its cues.
#[derive(Debug, Default)]
pub struct SystemNotifier {
    /// Counts the notifications: one with the identifier of another would
    /// take its place.
    shown: AtomicU64,
}

impl Notifier for SystemNotifier {
    fn notify(&self, notification: &Notification) -> Result<(), ServiceError> {
        if !app::is_bundled() {
            return Err(ServiceError::Unsupported);
        }
        let number = self.shown.fetch_add(1, Ordering::Relaxed);
        let name = NSString::from_str(&format!("parties-{}-{number}", std::process::id()));
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(&notification.title));
        content.setBody(&NSString::from_str(&notification.body));
        let request =
            UNNotificationRequest::requestWithIdentifier_content_trigger(&name, &content, None);

        let center = UNUserNotificationCenter::currentNotificationCenter();
        // Asks the user once; afterwards the system answers for them. The
        // first notification waits for the answer.
        let allowed = RcBlock::new(move |allowed: Bool, _error: *mut NSError| {
            if allowed.as_bool() {
                UNUserNotificationCenter::currentNotificationCenter()
                    .addNotificationRequest_withCompletionHandler(&request, None);
            } else {
                tracing::debug!("the user lets the client show no notifications");
            }
        });
        center.requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert,
            &allowed,
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_that_is_no_bundle_shows_none() {
        let notification = Notification {
            title: "Parties".to_owned(),
            body: "Mila joined Lobby".to_owned(),
        };
        assert_eq!(
            SystemNotifier::default().notify(&notification),
            Err(ServiceError::Unsupported)
        );
    }
}
