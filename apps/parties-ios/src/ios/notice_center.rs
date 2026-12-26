//! The notifications of what happens in a party, through
//! `UNUserNotificationCenter`. They are made on the phone: nothing is sent to
//! it for them, and they need no entitlement.
//!
//! By its reference the centre may be used from any thread, and does what it is
//! told one after the other. But what lies there it takes away on a thread of its
//! own, so that a notification shown right after that stays is an assumption. What
//! it calls back may come on any thread.
//!
//! A tap on one opens the application, which iOS does by itself. Without the
//! permission ([`super::first_room`]) iOS shows none and says so to the log.

#![allow(unsafe_code)]

use std::sync::{Mutex, PoisonError};

use block2::{DynBlock, RcBlock};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_foundation::{NSArray, NSError, NSSet, NSString};
use objc2_user_notifications::{
    UNMutableNotificationContent, UNNotification, UNNotificationCategory,
    UNNotificationCategoryOptionNone, UNNotificationInterruptionLevel,
    UNNotificationPresentationOptionNone, UNNotificationPresentationOptions, UNNotificationRequest,
    UNNotificationResponse, UNNotificationSound, UNUserNotificationCenter,
    UNUserNotificationCenterDelegate,
};
use parties_phone::notices::{Notice, NoticeDisplay};
use parties_phone::orders::Attention;
use tokio::sync::watch;

use crate::notices::{Category, Level, Request, categories};

/// The notifications of this phone.
#[derive(Default)]
pub(super) struct PhoneNotices {
    /// What iOS was told of the categories last.
    told: Mutex<Option<[Category; 3]>>,
}

impl PhoneNotices {
    /// Tells iOS of the categories, if they are not in the language that is in
    /// use now.
    fn tell_categories(&self, center: &UNUserNotificationCenter) {
        let now = categories();
        let mut told = self.told.lock().unwrap_or_else(PoisonError::into_inner);
        if told.replace(now) != Some(now) {
            let categories = now.map(|it| category(&it));
            center.setNotificationCategories(&NSSet::from_retained_slice(&categories));
        }
    }
}

impl NoticeDisplay for PhoneNotices {
    fn show(&self, notice: &Notice) {
        let request = Request::of(notice);
        autoreleasepool(|_| {
            let center = UNUserNotificationCenter::currentNotificationCenter();
            self.tell_categories(&center);
            let shown = RcBlock::new(|error: *mut NSError| {
                // SAFETY: by the header an error, or null when there was none.
                if let Some(error) = unsafe { error.as_ref() } {
                    // 1 is a user who allows none.
                    tracing::debug!(code = error.code(), "a notification was not shown");
                }
            });
            center.addNotificationRequest_withCompletionHandler(&asked_for(&request), Some(&shown));
        });
    }

    /// All that lie there are of this kind, and some may be from a process that
    /// is gone.
    fn clear(&self) {
        autoreleasepool(|_| {
            UNUserNotificationCenter::currentNotificationCenter().removeAllDeliveredNotifications();
        });
    }
}

fn category(category: &Category) -> Retained<UNNotificationCategory> {
    // Without an option iOS hides the title too, which is the name of a party.
    UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_hiddenPreviewsBodyPlaceholder_options(
        &NSString::from_str(category.identifier),
        &NSArray::new(),
        &NSArray::new(),
        &NSString::from_str(category.placeholder),
        UNNotificationCategoryOptionNone,
    )
}

/// `request` in the words of iOS. Without a trigger it is shown at once.
fn asked_for(request: &Request) -> Retained<UNNotificationRequest> {
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(&request.title));
    content.setBody(&NSString::from_str(&request.body));
    content.setThreadIdentifier(&NSString::from_str(&request.thread));
    content.setCategoryIdentifier(&NSString::from_str(request.category));
    content.setInterruptionLevel(match request.level {
        Level::Passive => UNNotificationInterruptionLevel::Passive,
        Level::Active => UNNotificationInterruptionLevel::Active,
    });
    if request.has_sound {
        content.setSound(Some(&UNNotificationSound::defaultSound()));
    }
    let identifier = NSString::from_str(&request.identifier);
    UNNotificationRequest::requestWithIdentifier_content_trigger(&identifier, &content, None)
}

define_class!(
    // SAFETY: `NSObject` asks nothing of a class made of it, and this one has no
    // `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "PartiesNoticeDelegate"]
    #[ivars = watch::Sender<Attention>]
    /// Answers what iOS asks about a notification. It only reads who is at the
    /// window, which any thread may.
    struct Delegate;

    // SAFETY: there is nothing to it beyond `NSObject`.
    unsafe impl NSObjectProtocol for Delegate {}

    // SAFETY: the names and types of the methods are those of
    // `UNUserNotificationCenter.h`.
    unsafe impl UNUserNotificationCenterDelegate for Delegate {
        /// The application is in the foreground, perhaps behind the control
        /// centre. Whoever came to the window after it was asked for has it
        /// before them, and those that lay there were taken away already.
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            answer: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            let attended = self.ivars().borrow().attended;
            answer.call((if attended {
                UNNotificationPresentationOptionNone
            } else {
                UNNotificationPresentationOptions::Banner
                    | UNNotificationPresentationOptions::List
                    | UNNotificationPresentationOptions::Sound
            },));
        }

        /// The user tapped one. iOS brings the application to the front, and
        /// there is nothing else to do.
        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(
            &self,
            _center: &UNUserNotificationCenter,
            _response: &UNNotificationResponse,
            done: &DynBlock<dyn Fn()>,
        ) {
            done.call(());
        }
    }
);

/// From here on iOS asks us before it shows a notification over the window.
/// `attention` says whether the user is at that.
///
/// To be called once, and before the application has finished launching: by the
/// header a tap that started it is lost otherwise.
pub(super) fn answer_for(attention: watch::Sender<Attention>) {
    let delegate = Delegate::alloc().set_ivars(attention);
    // SAFETY: `init` of `NSObject` may always be called.
    let delegate: Retained<Delegate> = unsafe { msg_send![super(delegate), init] };
    autoreleasepool(|_| {
        UNUserNotificationCenter::currentNotificationCenter()
            .setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    });
    // The centre holds it weakly, and it has to be there as long as the process.
    core::mem::forget(delegate);
}
