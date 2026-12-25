//! What stands in where a system lacks a service, or one is switched off.

use std::path::Path;

use parties_audio::sounds::Cue;

use crate::services::{Autostart, CueSink, LinkHandler, Notification, Notifier, ServiceError};
use crate::updates::{Installer, MayEnd, StartError, Update};

/// Cues that are not played: `--audio none`.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoCues;

impl CueSink for NoCues {
    fn play(&self, _cue: Cue, _volume: f32) {}
}

/// Notifications that are not shown: `--no-notifications`.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoNotifications;

impl Notifier for NoNotifications {
    fn notify(&self, _notification: &Notification) -> Result<(), ServiceError> {
        Ok(())
    }
}

/// A service this system has no implementation of yet.
#[derive(Clone, Copy, Debug, Default)]
pub struct Unsupported;

impl Autostart for Unsupported {
    fn is_enabled(&self) -> Result<bool, ServiceError> {
        Err(ServiceError::Unsupported)
    }

    fn set_enabled(&self, _enabled: bool) -> Result<(), ServiceError> {
        Err(ServiceError::Unsupported)
    }
}

impl LinkHandler for Unsupported {
    fn register(&self) -> Result<(), ServiceError> {
        Err(ServiceError::Unsupported)
    }
}

impl Installer for Unsupported {
    fn is_signed_by(&self, _file: &std::fs::File, _path: &Path, _publisher: &str) -> bool {
        false
    }

    fn start(&self, _update: &Update<'_>, _may_end: MayEnd<'_>) -> Result<(), StartError> {
        Err(ServiceError::Unsupported.into())
    }
}

impl Notifier for Unsupported {
    fn notify(&self, _notification: &Notification) -> Result<(), ServiceError> {
        Err(ServiceError::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_system_lacks_says_so() {
        assert_eq!(Unsupported.is_enabled(), Err(ServiceError::Unsupported));
        assert_eq!(
            Unsupported.set_enabled(true),
            Err(ServiceError::Unsupported)
        );
        assert_eq!(Unsupported.register(), Err(ServiceError::Unsupported));
        let notification = Notification {
            title: String::new(),
            body: String::new(),
        };
        assert_eq!(
            Notifier::notify(&Unsupported, &notification),
            Err(ServiceError::Unsupported)
        );
    }
}
