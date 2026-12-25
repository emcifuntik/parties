//! The first voice room, with which iOS asks whether the client may show
//! notifications ([`NoticeQuestion`] says when).
//!
//! It is the display of the call too, which the client has to have: that is how
//! it hears of a room. It shows nothing yet. That is CallKit's
//! (`docs/architecture/18-ios-client.md` section 4, step 8).

use std::sync::{Arc, Mutex, PoisonError};

use block2::RcBlock;
use objc2::rc::autoreleasepool;
use objc2::runtime::Bool;
use objc2_foundation::NSError;
use objc2_user_notifications::{UNAuthorizationOptions, UNUserNotificationCenter};
use parties_audio::device::ios::microphone_is_answered;
use parties_phone::call::CallNotice;
use parties_phone::call_watch::CallDisplay;

use super::notifications::{Notice, on_notice};
use crate::permission::NoticeQuestion;

/// Hears of the rooms, of the microphone and of the application, on whatever
/// thread each is told.
#[derive(Default)]
pub(super) struct FirstRoom(Mutex<NoticeQuestion>);

impl FirstRoom {
    /// One that listens to the application from now on. Made once.
    pub(super) fn awaited() -> Arc<Self> {
        let this = Arc::new(Self::default());
        on_notice(Notice::Active, {
            let this = Arc::clone(&this);
            move |_| this.hears(NoticeQuestion::came_to_the_front)
        });
        on_notice(Notice::Leaves, {
            let this = Arc::clone(&this);
            move |_| {
                this.hears(|question| {
                    question.left_the_front();
                    false
                });
            }
        });
        this
    }

    /// The user answered for the microphone, and that question is gone.
    pub(super) fn microphone_answered(&self) {
        self.hears(NoticeQuestion::microphone_answered);
    }

    /// Asks if `what` says so. iOS is asked without the lock.
    fn hears(&self, what: impl FnOnce(&mut NoticeQuestion) -> bool) {
        let asks = what(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner));
        if asks {
            ask();
        }
    }
}

impl CallDisplay for FirstRoom {
    fn show(&self, notice: Option<&CallNotice>) {
        let is_answered = notice.is_some() && microphone_is_answered();
        self.hears(|question| {
            if notice.is_some() {
                question.room_entered(is_answered)
            } else {
                question.room_left();
                false
            }
        });
    }
}

/// Has iOS ask the user, unless they have answered in an earlier run: then it
/// answers for them. The centre may be asked from any thread.
fn ask() {
    let answered = RcBlock::new(|allowed: Bool, _: *mut NSError| {
        tracing::info!(allowed = allowed.as_bool(), "notifications");
    });
    autoreleasepool(|_| {
        UNUserNotificationCenter::currentNotificationCenter()
            .requestAuthorizationWithOptions_completionHandler(
                UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
                &answered,
            );
    });
}
