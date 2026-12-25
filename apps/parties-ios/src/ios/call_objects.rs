//! The objects CallKit is given: what this client's calls are like, and what it
//! asks for. They are made and used on the queue of [`super::call_kit`].

#![allow(unsafe_code)]

use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{class, msg_send};
use objc2_foundation::{NSNumber, NSSet, NSString, NSUUID};

/// `CXHandleTypeGeneric`: neither a number nor an address.
const GENERIC: isize = 1;

#[link(name = "CallKit", kind = "framework")]
unsafe extern "C" {}

pub(super) fn allocated(class: &AnyClass) -> Allocated<AnyObject> {
    // SAFETY: every class answers this, and whoever calls it goes on with an
    // initialiser of the class.
    unsafe { msg_send![class, alloc] }
}

pub(super) fn text(uuid: &NSUUID) -> String {
    uuid.UUIDString().to_string()
}

/// The identifier of an action.
pub(super) fn identifier(action: &AnyObject) -> String {
    // SAFETY: a property of `CXAction.h`, which every action is.
    let uuid: Retained<NSUUID> = unsafe { msg_send![action, UUID] };
    text(&uuid)
}

/// What calls of this client are like: one at a time, without video, and not in
/// the list of the telephone.
pub(super) fn configuration() -> Retained<AnyObject> {
    let kinds = NSSet::from_retained_slice(&[NSNumber::new_isize(GENERIC)]);
    // SAFETY: the types are those of `CXProviderConfiguration.h`, whose `init`
    // may be called from iOS 14 on.
    unsafe {
        let configuration: Retained<AnyObject> = msg_send![class!(CXProviderConfiguration), new];
        let () = msg_send![&configuration, setMaximumCallGroups: 1_usize];
        let () = msg_send![&configuration, setMaximumCallsPerCallGroup: 1_usize];
        let () = msg_send![&configuration, setIncludesCallsInRecents: false];
        let () = msg_send![&configuration, setSupportsVideo: false];
        let () = msg_send![&configuration, setSupportedHandleTypes: &*kinds];
        configuration
    }
}

/// Who is called, for iOS: the name of the room.
fn handle(name: &str) -> Retained<AnyObject> {
    // SAFETY: the types are those of `CXHandle.h`.
    unsafe {
        msg_send![
            allocated(class!(CXHandle)),
            initWithType: GENERIC,
            value: &*NSString::from_str(name),
        ]
    }
}

/// What iOS shows of the call, and what it offers for it.
pub(super) fn description(name: &str) -> Retained<AnyObject> {
    // SAFETY: the types are those of `CXCallUpdate.h`.
    unsafe {
        let update: Retained<AnyObject> = msg_send![class!(CXCallUpdate), new];
        let () = msg_send![&update, setRemoteHandle: &*handle(name)];
        let () = msg_send![&update, setLocalizedCallerName: &*NSString::from_str(name)];
        let () = msg_send![&update, setSupportsHolding: true];
        let () = msg_send![&update, setSupportsGrouping: false];
        let () = msg_send![&update, setSupportsUngrouping: false];
        let () = msg_send![&update, setSupportsDTMF: false];
        let () = msg_send![&update, setHasVideo: false];
        update
    }
}

/// Asks for a call of the room `name`, without video.
pub(super) fn start(call: &NSUUID, name: &str) -> Retained<AnyObject> {
    let action = allocated(class!(CXStartCallAction));
    // SAFETY: the types are those of `CXStartCallAction.h`.
    unsafe { msg_send![action, initWithCallUUID: call, handle: &*handle(name)] }
}

/// Asks for its end.
pub(super) fn end(call: &NSUUID) -> Retained<AnyObject> {
    let action = allocated(class!(CXEndCallAction));
    // SAFETY: the type is the one of `CXCallAction.h`.
    unsafe { msg_send![action, initWithCallUUID: call] }
}

/// Asks for it to be shown muted, or not.
pub(super) fn mute(call: &NSUUID, muted: bool) -> Retained<AnyObject> {
    let action = allocated(class!(CXSetMutedCallAction));
    // SAFETY: the types are those of `CXSetMutedCallAction.h`.
    unsafe { msg_send![action, initWithCallUUID: call, muted: muted] }
}

/// Asks for the end of its hold.
pub(super) fn take_back(call: &NSUUID) -> Retained<AnyObject> {
    let action = allocated(class!(CXSetHeldCallAction));
    // SAFETY: the types are those of `CXSetHeldCallAction.h`.
    unsafe { msg_send![action, initWithCallUUID: call, onHold: false] }
}
