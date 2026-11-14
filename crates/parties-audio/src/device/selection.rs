//! Which device the user chose: the logic between the device lists of the
//! settings page, the audio engine and the saved preference, as pure code.
//!
//! In the C++ client this was spread over three places, and
//! `tests/audio_device_selection_model_test.cpp` tested it through a
//! document of the UI toolkit:
//!
//! - `LobbyModel` (`capture_selection_changed`): a change of the selection
//!   box stores the new index in the model and then tells the application.
//!   The test pins the order: the application must see the new index, not
//!   the one before, and the model must hold it.
//! - `AppCore` (`on_select_capture`): the application asks the engine for
//!   the device. If the engine takes it, the choice is saved under the
//!   device's name; if not, the model goes back to what the engine really
//!   uses.
//! - `AppCore` at start: a saved name that is in the list is selected.
//!
//! [`DeviceSelection`] is that for one direction. What differs from the
//! C++: devices are known by a stable identifier, not by their position
//! in a list that was read once; a saved choice is found by identifier
//! first and by name second; "the system default" is a choice of its own
//! and can be selected again; and the list can change while the client
//! runs.

use super::{DeviceChoice, DeviceId, DeviceInfo, DeviceList};

/// A choice of device as it is saved in the preferences
/// (`audio.capture_device`, `audio.playback_device`: the C++ saved the
/// name only).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedDevice {
    /// The identifier of the device, when one was saved.
    pub id: Option<DeviceId>,
    /// The name of the device.
    pub name: String,
}

/// What the application is asked to do after the user chose a device:
/// open it, then answer with [`DeviceSelection::settle`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectionRequest {
    /// The device to open.
    pub choice: DeviceChoice,
    /// What was chosen before: where the model goes back to when the
    /// device cannot be opened.
    pub previous: DeviceChoice,
}

/// The chosen device of one direction and the list it is chosen from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceSelection {
    list: DeviceList,
    choice: DeviceChoice,
}

impl DeviceSelection {
    /// A selection of the system default, with an empty list.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The devices to choose from.
    #[must_use]
    pub fn devices(&self) -> &[DeviceInfo] {
        &self.list.devices
    }

    /// What is chosen.
    #[must_use]
    pub const fn choice(&self) -> &DeviceChoice {
        &self.choice
    }

    /// The position in the list of the device in use: the chosen one, or
    /// the default device when the default is chosen
    /// (`selected_capture_index`). `None` when the list has no such
    /// device.
    #[must_use]
    pub fn selected_index(&self) -> Option<usize> {
        match &self.choice {
            DeviceChoice::Default => self.list.position(self.list.default.as_ref()?),
            DeviceChoice::Specific(id) => self.list.position(id),
        }
    }

    /// The device in use, as [`DeviceSelection::selected_index`].
    #[must_use]
    pub fn selected_device(&self) -> Option<&DeviceInfo> {
        self.selected_index().map(|index| &self.list.devices[index])
    }

    /// Takes a new list of devices. When the chosen device is no longer in
    /// it, the choice falls back to the system default and the device that
    /// was lost is returned, so that the application can say so and open
    /// the default device.
    pub fn set_devices(&mut self, list: DeviceList) -> Option<DeviceInfo> {
        let lost = match &self.choice {
            DeviceChoice::Specific(id) if !list.contains(id) => Some(
                self.list
                    .devices
                    .iter()
                    .find(|device| &device.id == id)
                    .cloned()
                    .unwrap_or_else(|| DeviceInfo {
                        id: id.clone(),
                        name: id.0.clone(),
                    }),
            ),
            _ => None,
        };
        if lost.is_some() {
            self.choice = DeviceChoice::Default;
        }
        self.list = list;
        lost
    }

    /// The user picked the entry at `index` of the list
    /// (`capture_selection_changed`). The model takes the new choice at
    /// once and the request carries it. An index outside the list changes
    /// nothing and asks for nothing.
    pub fn select(&mut self, index: usize) -> Option<SelectionRequest> {
        let device = self.list.devices.get(index)?;
        Some(self.choose(DeviceChoice::Specific(device.id.clone())))
    }

    /// The user picked "the system default".
    pub fn select_default(&mut self) -> SelectionRequest {
        self.choose(DeviceChoice::Default)
    }

    fn choose(&mut self, choice: DeviceChoice) -> SelectionRequest {
        let previous = core::mem::replace(&mut self.choice, choice.clone());
        SelectionRequest { choice, previous }
    }

    /// The application answers a request (`on_select_capture`): `applied`
    /// says whether the device was opened. If not, the model goes back to
    /// the choice from before, which is what the engine still uses.
    /// Returns what to save in the preferences when the choice stands:
    /// `Some(None)` for the system default.
    pub fn settle(
        &mut self,
        request: &SelectionRequest,
        applied: bool,
    ) -> Option<Option<SavedDevice>> {
        if applied {
            Some(self.saved())
        } else {
            self.choice = request.previous.clone();
            None
        }
    }

    /// What to save for the current choice: `None` for the system default.
    #[must_use]
    pub fn saved(&self) -> Option<SavedDevice> {
        match &self.choice {
            DeviceChoice::Default => None,
            DeviceChoice::Specific(id) => Some(SavedDevice {
                id: Some(id.clone()),
                name: self
                    .list
                    .devices
                    .iter()
                    .find(|device| &device.id == id)
                    .map_or_else(|| id.0.clone(), |device| device.name.clone()),
            }),
        }
    }

    /// Selects a saved device, at start: by identifier when it was saved
    /// and is in the list, otherwise by name, the first that matches. A
    /// saved device that is not in the list changes nothing and asks for
    /// nothing: the client stays on the system default and keeps the
    /// preference for when the device is back.
    pub fn restore(&mut self, saved: &SavedDevice) -> Option<SelectionRequest> {
        let by_id = saved.id.as_ref().and_then(|id| self.list.position(id));
        let index = by_id.or_else(|| {
            self.list
                .devices
                .iter()
                .position(|device| device.name == saved.name)
        })?;
        self.select(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(devices: &[(&str, &str)], default: Option<&str>) -> DeviceList {
        DeviceList {
            devices: devices
                .iter()
                .map(|(id, name)| DeviceInfo::new(*id, *name))
                .collect(),
            default: default.map(DeviceId::new),
        }
    }

    fn specific(id: &str) -> DeviceChoice {
        DeviceChoice::Specific(DeviceId::new(id))
    }

    #[test]
    fn the_default_choice_shows_the_default_device() {
        let mut selection = DeviceSelection::new();
        assert_eq!(selection.selected_index(), None);
        selection.set_devices(list(&[("a", "Cable"), ("b", "Microphone")], Some("b")));
        assert_eq!(selection.choice(), &DeviceChoice::Default);
        assert_eq!(selection.selected_index(), Some(1));
        assert_eq!(
            selection.selected_device().map(|d| d.name.as_str()),
            Some("Microphone")
        );
        assert_eq!(selection.saved(), None);
    }

    #[test]
    fn a_device_that_cannot_be_opened_puts_the_model_back() {
        let mut selection = DeviceSelection::new();
        selection.set_devices(list(&[("a", "Cable"), ("b", "Microphone")], Some("a")));
        let first = selection.select(1).expect("a request");
        assert_eq!(
            selection.settle(&first, true),
            Some(Some(SavedDevice {
                id: Some(DeviceId::new("b")),
                name: "Microphone".into(),
            }))
        );
        let second = selection.select(0).expect("a request");
        assert_eq!(second.previous, specific("b"));
        assert_eq!(selection.settle(&second, false), None);
        assert_eq!(selection.choice(), &specific("b"));
        assert_eq!(selection.selected_index(), Some(1));
    }

    #[test]
    fn an_index_outside_the_list_changes_nothing() {
        let mut selection = DeviceSelection::new();
        selection.set_devices(list(&[("a", "Cable")], Some("a")));
        assert_eq!(selection.select(1), None);
        assert_eq!(selection.select(usize::MAX), None);
        assert_eq!(selection.choice(), &DeviceChoice::Default);
    }

    #[test]
    fn the_default_can_be_chosen_again() {
        let mut selection = DeviceSelection::new();
        selection.set_devices(list(&[("a", "Cable"), ("b", "Microphone")], Some("a")));
        selection.select(1);
        let request = selection.select_default();
        assert_eq!(request.choice, DeviceChoice::Default);
        assert_eq!(request.previous, specific("b"));
        assert_eq!(selection.settle(&request, true), Some(None));
        assert_eq!(selection.selected_index(), Some(0));
    }

    #[test]
    fn a_saved_device_is_found_by_identifier_then_by_name() {
        let devices = list(
            &[("a", "Microphone"), ("b", "Microphone"), ("c", "Headset")],
            Some("a"),
        );
        let mut selection = DeviceSelection::new();
        selection.set_devices(devices.clone());
        let request = selection
            .restore(&SavedDevice {
                id: Some(DeviceId::new("b")),
                name: "Microphone".into(),
            })
            .expect("found by identifier");
        assert_eq!(request.choice, specific("b"));

        // The identifier changed, for example after a driver update: the
        // name still finds it, the first of that name.
        let mut selection = DeviceSelection::new();
        selection.set_devices(devices.clone());
        let request = selection
            .restore(&SavedDevice {
                id: Some(DeviceId::new("gone")),
                name: "Headset".into(),
            })
            .expect("found by name");
        assert_eq!(request.choice, specific("c"));

        // A preference of the C++ client: a name only.
        let mut selection = DeviceSelection::new();
        selection.set_devices(devices.clone());
        let request = selection
            .restore(&SavedDevice {
                id: None,
                name: "Microphone".into(),
            })
            .expect("found by name");
        assert_eq!(request.choice, specific("a"));

        // Not plugged in: nothing changes.
        let mut selection = DeviceSelection::new();
        selection.set_devices(devices);
        assert_eq!(
            selection.restore(&SavedDevice {
                id: None,
                name: "Webcam".into(),
            }),
            None
        );
        assert_eq!(selection.choice(), &DeviceChoice::Default);
    }

    #[test]
    fn a_chosen_device_that_disappears_falls_back_to_the_default() {
        let mut selection = DeviceSelection::new();
        selection.set_devices(list(&[("a", "Speakers"), ("b", "Headset")], Some("a")));
        selection.select(1);
        // Another device comes: the choice stands.
        assert_eq!(
            selection.set_devices(list(
                &[("a", "Speakers"), ("b", "Headset"), ("c", "Monitor")],
                Some("a")
            )),
            None
        );
        assert_eq!(selection.choice(), &specific("b"));
        // The headset is unplugged.
        let lost = selection.set_devices(list(&[("a", "Speakers"), ("c", "Monitor")], Some("a")));
        assert_eq!(lost, Some(DeviceInfo::new("b", "Headset")));
        assert_eq!(selection.choice(), &DeviceChoice::Default);
        assert_eq!(selection.selected_index(), Some(0));
        // Losing the default device loses no choice.
        assert_eq!(
            selection.set_devices(list(&[("c", "Monitor")], Some("c"))),
            None
        );
        assert_eq!(selection.selected_index(), Some(0));
    }
}
