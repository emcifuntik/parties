//! How a direction of the devices is opened, with the way back to the default
//! device, and which direction an event is about.

use parties_audio::device::manager::Switch;
use parties_audio::device::{DeviceChoice, DeviceError, DeviceEvent, Direction};

use super::super::DeviceProblem;

/// How a switch of device ended: the end of the new stream, and the error
/// when the device asked for did not open.
fn outcome<E>(switch: Switch<E>) -> (Option<E>, Option<DeviceError>) {
    match switch {
        Switch::Unchanged => (None, None),
        Switch::Switched(end) => (Some(end), None),
        Switch::Restored { error, end } => (Some(end), Some(error)),
        Switch::Rejected(error) | Switch::Failed { error, .. } => (None, Some(error)),
    }
}

/// Opens a direction on `choice`, the device called `name`, and on the
/// default device when that does not open. Returns the end of the stream
/// and what went wrong.
pub(super) fn open_with<E>(
    choice: &DeviceChoice,
    name: String,
    mut switch: impl FnMut(DeviceChoice) -> Switch<E>,
) -> (Option<E>, Option<DeviceProblem>) {
    let (end, error) = outcome(switch(choice.clone()));
    if end.is_some() {
        return (end, None);
    }
    if *choice == DeviceChoice::Default {
        return (None, error.map(DeviceProblem::Unavailable));
    }
    match outcome(switch(DeviceChoice::Default)) {
        (Some(end), _) => (
            Some(end),
            Some(DeviceProblem::FellBack {
                wanted: name,
                error,
            }),
        ),
        (None, fallback_error) => (
            None,
            fallback_error.or(error).map(DeviceProblem::Unavailable),
        ),
    }
}

pub(super) const fn direction_of(event: &DeviceEvent) -> Direction {
    match event {
        DeviceEvent::Added { direction, .. }
        | DeviceEvent::Removed { direction, .. }
        | DeviceEvent::DefaultChanged { direction, .. } => *direction,
    }
}
