//! What changed between two listings of the devices.

use super::{DeviceId, DeviceInfo, DeviceList, Direction};

/// A change of the devices of the system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceEvent {
    /// A device appeared.
    Added {
        /// Its direction.
        direction: Direction,
        /// The device.
        device: DeviceInfo,
    },
    /// A device disappeared.
    Removed {
        /// Its direction.
        direction: Direction,
        /// The device.
        device: DeviceInfo,
    },
    /// The system uses another device by default, or none.
    DefaultChanged {
        /// The direction.
        direction: Direction,
        /// The new default device.
        default: Option<DeviceId>,
    },
}

/// Finds what changed between two listings of the devices. Pure: it is
/// given the lists.
#[derive(Clone, Debug, Default)]
pub struct DeviceWatcher {
    capture: Option<DeviceList>,
    playback: Option<DeviceList>,
}

impl DeviceWatcher {
    /// A watcher that has seen nothing yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes the current list of a direction and appends what changed
    /// since the last one to `events`. The first list of a direction is the
    /// base: it gives no events.
    pub fn update(
        &mut self,
        direction: Direction,
        list: &DeviceList,
        events: &mut Vec<DeviceEvent>,
    ) {
        let known = match direction {
            Direction::Capture => &mut self.capture,
            Direction::Playback => &mut self.playback,
        };
        if let Some(previous) = known {
            if previous == list {
                return;
            }
            for device in &previous.devices {
                if !list.contains(&device.id) {
                    events.push(DeviceEvent::Removed {
                        direction,
                        device: device.clone(),
                    });
                }
            }
            for device in &list.devices {
                if !previous.contains(&device.id) {
                    events.push(DeviceEvent::Added {
                        direction,
                        device: device.clone(),
                    });
                }
            }
            if previous.default != list.default {
                events.push(DeviceEvent::DefaultChanged {
                    direction,
                    default: list.default.clone(),
                });
            }
        }
        *known = Some(list.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(devices: &[&str], default: Option<&str>) -> DeviceList {
        DeviceList {
            devices: devices
                .iter()
                .map(|id| DeviceInfo::new(*id, id.to_uppercase()))
                .collect(),
            default: default.map(DeviceId::new),
        }
    }

    #[test]
    fn the_first_list_is_the_base() {
        let mut watcher = DeviceWatcher::new();
        let mut events = Vec::new();
        watcher.update(
            Direction::Capture,
            &list(&["a", "b"], Some("a")),
            &mut events,
        );
        assert!(events.is_empty());
        watcher.update(
            Direction::Capture,
            &list(&["a", "b"], Some("a")),
            &mut events,
        );
        assert!(events.is_empty());
    }

    #[test]
    fn devices_that_come_and_go_are_reported() {
        let mut watcher = DeviceWatcher::new();
        let mut events = Vec::new();
        watcher.update(
            Direction::Playback,
            &list(&["a", "b"], Some("a")),
            &mut events,
        );
        watcher.update(
            Direction::Playback,
            &list(&["b", "c"], Some("b")),
            &mut events,
        );
        assert_eq!(
            events,
            [
                DeviceEvent::Removed {
                    direction: Direction::Playback,
                    device: DeviceInfo::new("a", "A"),
                },
                DeviceEvent::Added {
                    direction: Direction::Playback,
                    device: DeviceInfo::new("c", "C"),
                },
                DeviceEvent::DefaultChanged {
                    direction: Direction::Playback,
                    default: Some(DeviceId::new("b")),
                },
            ]
        );
    }

    #[test]
    fn the_directions_are_watched_apart() {
        let mut watcher = DeviceWatcher::new();
        let mut events = Vec::new();
        watcher.update(
            Direction::Capture,
            &list(&["mic"], Some("mic")),
            &mut events,
        );
        watcher.update(
            Direction::Playback,
            &list(&["out"], Some("out")),
            &mut events,
        );
        watcher.update(Direction::Capture, &list(&[], None), &mut events);
        assert_eq!(
            events,
            [
                DeviceEvent::Removed {
                    direction: Direction::Capture,
                    device: DeviceInfo::new("mic", "MIC"),
                },
                DeviceEvent::DefaultChanged {
                    direction: Direction::Capture,
                    default: None,
                },
            ]
        );
    }
}
