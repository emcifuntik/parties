//! The short notices of the window. Each leaves by itself, but the one about
//! a microphone that is off: that one stays until the microphone is back, the
//! user puts it away or newer ones need its place.

use super::ViewState;
use crate::live::limits::{MICROPHONE_AWAY_AFTER, TOAST_LIFETIME};
use crate::model::{MAX_TOASTS, Toast, ToastKind};
use crate::msg;

/// A notice and the moment it leaves.
#[derive(Clone, Debug, PartialEq)]
pub struct TimedToast {
    pub toast: Toast,
    /// Milliseconds since the Unix epoch.
    pub expires_ms: i64,
}

/// When a notice leaves that does not leave by itself.
const NEVER: i64 = i64::MAX;

/// What the window has said of a microphone that is off while the speakers
/// play. When both stop, the engine tells of one before the other, so this
/// is said only once it has lasted ([`MICROPHONE_AWAY_AFTER`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MicrophoneAway {
    /// It is not off, or the speakers are too.
    #[default]
    No,
    /// It is, and is said at this time, in milliseconds since the Unix
    /// epoch.
    Due(i64),
    /// It was said, in the notice with this id.
    Said(u32),
}

impl ViewState {
    /// Adds a short notice; the oldest one gives way when there are too
    /// many.
    pub fn toast(&mut self, kind: ToastKind, text: impl Into<String>, now_ms: i64) {
        self.toast_until(kind, text, after(now_ms, TOAST_LIFETIME));
    }

    fn toast_until(&mut self, kind: ToastKind, text: impl Into<String>, expires_ms: i64) {
        self.last_toast = self.last_toast.wrapping_add(1);
        self.toasts.push(TimedToast {
            toast: Toast {
                id: self.last_toast,
                kind,
                text: text.into(),
            },
            expires_ms,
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

    /// Whether the microphone alone is off for now. Said once, for as long
    /// as it lasts.
    pub fn microphone_is_away(&mut self, away: bool, now_ms: i64) {
        match self.microphone_away {
            MicrophoneAway::No if away => {
                self.microphone_away = MicrophoneAway::Due(after(now_ms, MICROPHONE_AWAY_AFTER));
            }
            _ if away => {}
            MicrophoneAway::Said(id) => {
                self.toasts.retain(|entry| entry.toast.id != id);
                self.microphone_away = MicrophoneAway::No;
            }
            _ => self.microphone_away = MicrophoneAway::No,
        }
    }

    /// Takes the notices away whose time is up, and adds the one whose time
    /// has come. Returns whether anything changed.
    pub fn expire_toasts(&mut self, now_ms: i64) -> bool {
        let before = self.toasts.len();
        self.toasts.retain(|entry| entry.expires_ms > now_ms);
        let left = self.toasts.len() != before;
        if let MicrophoneAway::Due(at) = self.microphone_away
            && at <= now_ms
        {
            self.toast_until(ToastKind::Failed, msg::microphone_paused(), NEVER);
            self.microphone_away = MicrophoneAway::Said(self.last_toast);
            return true;
        }
        left
    }

    /// When time next changes what is on show: a notice leaves or comes, a
    /// move takes so long that it is said, or no key is seen.
    pub fn next_expiry(&self) -> Option<i64> {
        let due = match self.microphone_away {
            MicrophoneAway::Due(at) => Some(at),
            _ => None,
        };
        self.toasts
            .iter()
            .map(|entry| entry.expires_ms)
            .filter(|&at| at != NEVER)
            .chain(due)
            .chain(self.moving.next_due())
            .chain(self.keys.next_due())
            .min()
    }
}

fn after(now_ms: i64, time: core::time::Duration) -> i64 {
    now_ms.saturating_add(i64::try_from(time.as_millis()).unwrap_or(i64::MAX))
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
