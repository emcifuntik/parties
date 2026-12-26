//! The short notices on show, and when they leave.

use super::ViewState;
use crate::live::limits::TOAST_LIFETIME;
use crate::model::{MAX_TOASTS, Toast, ToastKind};

/// A notice and the moment it leaves.
#[derive(Clone, Debug, PartialEq)]
pub struct TimedToast {
    pub toast: Toast,
    /// Milliseconds since the Unix epoch.
    pub expires_ms: i64,
}

impl ViewState {
    /// Adds a short notice; the oldest one gives way when there are too
    /// many.
    pub fn toast(&mut self, kind: ToastKind, text: impl Into<String>, now_ms: i64) {
        self.last_toast = self.last_toast.wrapping_add(1);
        let lifetime = i64::try_from(TOAST_LIFETIME.as_millis()).unwrap_or(i64::MAX);
        self.toasts.push(TimedToast {
            toast: Toast {
                id: self.last_toast,
                kind,
                text: text.into(),
            },
            expires_ms: now_ms.saturating_add(lifetime),
        });
        if self.toasts.len() > MAX_TOASTS {
            self.toasts.remove(0);
        }
    }

    /// "Join code copied".
    pub fn done(&mut self, text: impl Into<String>, now_ms: i64) {
        self.toast(ToastKind::Done, text, now_ms);
    }

    /// "Could not reach night.example.org".
    pub fn failed(&mut self, text: impl Into<String>, now_ms: i64) {
        self.toast(ToastKind::Failed, text, now_ms);
    }

    /// Takes the notices away whose time is up. Returns whether one left.
    pub fn expire_toasts(&mut self, now_ms: i64) -> bool {
        let before = self.toasts.len();
        self.toasts.retain(|entry| entry.expires_ms > now_ms);
        self.toasts.len() != before
    }

    /// When time next changes what is on show: a notice leaves, a move
    /// takes so long that it is said, or no key is seen.
    pub fn next_expiry(&self) -> Option<i64> {
        let notices = self.toasts.iter().map(|entry| entry.expires_ms);
        let waits = self.moving.next_due().into_iter();
        notices.chain(waits.chain(self.keys.next_due())).min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_oldest_notice_gives_way() {
        let mut view = ViewState::new(true, "Mila");
        for n in 0..5 {
            view.done(format!("notice {n}"), 1000);
        }
        let shown: Vec<_> = view.toasts.iter().map(|entry| entry.toast.id).collect();
        assert_eq!(shown, [3, 4, 5]);
    }

    #[test]
    fn a_notice_leaves_when_its_time_is_up() {
        let mut view = ViewState::new(true, "Mila");
        view.done("first", 1000);
        view.failed("second", 3000);
        let first = view.next_expiry().expect("a notice is on show");
        assert!(!view.expire_toasts(first - 1));
        assert!(view.expire_toasts(first));
        assert_eq!(view.toasts.len(), 1);
        assert_eq!(view.toasts[0].toast.text, "second");
    }
}
