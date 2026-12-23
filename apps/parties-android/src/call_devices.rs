//! The devices of a call as `CallAudio.java` tells them: the numbers of
//! Android's `AudioDeviceInfo` read as the kinds the client knows. Nothing
//! here calls the system, so it is tested without a phone.

use parties_audio::device::call::{CallDevice, CallDeviceKind, CallDevices};

/// How many lines `CallAudio.devices` has for each device: its number, its
/// type and its name.
const LINES_PER_DEVICE: usize = 3;

/// What a device of the type `device_type` is, by the constants `TYPE_*` of
/// `android.media.AudioDeviceInfo`.
#[must_use]
pub const fn kind_of(device_type: i32) -> CallDeviceKind {
    match device_type {
        // BUILTIN_EARPIECE
        1 => CallDeviceKind::Earpiece,
        // BUILTIN_SPEAKER
        2 => CallDeviceKind::Speaker,
        // WIRED_HEADSET, WIRED_HEADPHONES
        3 | 4 => CallDeviceKind::Wired,
        // BLUETOOTH_SCO, BLE_HEADSET
        7 | 26 => CallDeviceKind::Bluetooth,
        // USB_DEVICE, USB_ACCESSORY, USB_HEADSET
        11 | 12 | 22 => CallDeviceKind::Usb,
        // HEARING_AID
        23 => CallDeviceKind::HearingAid,
        _ => CallDeviceKind::Other,
    }
}

/// The devices in what `CallAudio.devices` returns: the number of the
/// current one, or nothing, and then three lines for each. A device whose
/// numbers are none is left out.
#[must_use]
pub fn read(lines: &[String]) -> CallDevices {
    let Some((current, devices)) = lines.split_first() else {
        return CallDevices::default();
    };
    CallDevices {
        current: current.parse().ok(),
        devices: devices
            .chunks_exact(LINES_PER_DEVICE)
            .filter_map(|device| {
                Some(CallDevice {
                    handle: device[0].parse().ok()?,
                    kind: kind_of(device[1].parse().ok()?),
                    name: device[2].clone(),
                })
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &[&str]) -> Vec<String> {
        text.iter().map(|&line| line.to_owned()).collect()
    }

    #[test]
    fn the_types_of_android_are_the_kinds_of_the_client() {
        let kinds = [
            (1, CallDeviceKind::Earpiece),
            (2, CallDeviceKind::Speaker),
            (3, CallDeviceKind::Wired),
            (4, CallDeviceKind::Wired),
            (7, CallDeviceKind::Bluetooth),
            (26, CallDeviceKind::Bluetooth),
            (11, CallDeviceKind::Usb),
            (12, CallDeviceKind::Usb),
            (22, CallDeviceKind::Usb),
            (23, CallDeviceKind::HearingAid),
        ];
        for (device_type, kind) in kinds {
            assert_eq!(kind_of(device_type), kind, "type {device_type}");
        }
        // HDMI, a loudspeaker over Bluetooth, and one no Android has yet:
        // offered, and never taken for a headset.
        for device_type in [9, 27, 1_000, -1] {
            assert_eq!(kind_of(device_type), CallDeviceKind::Other);
        }
    }

    #[test]
    fn devices_are_read_with_the_current_one() {
        let read = read(&lines(&["7", "3", "2", "Phone 9", "7", "26", "Buds"]));
        assert_eq!(read.current, Some(7));
        assert_eq!(
            read.devices,
            [
                CallDevice {
                    handle: 3,
                    kind: CallDeviceKind::Speaker,
                    name: "Phone 9".to_owned(),
                },
                CallDevice {
                    handle: 7,
                    kind: CallDeviceKind::Bluetooth,
                    name: "Buds".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn what_cannot_be_read_is_left_out() {
        assert_eq!(read(&[]), CallDevices::default());
        assert_eq!(read(&lines(&[""])), CallDevices::default());
        let odd = read(&lines(&[
            "", "x", "2", "a", "4", "y", "b", "5", "2", "c", "6",
        ]));
        assert_eq!(odd.current, None);
        assert_eq!(odd.devices.len(), 1);
        assert_eq!(odd.devices[0].handle, 5);
    }
}
