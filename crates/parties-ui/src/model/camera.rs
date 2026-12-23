//! Turning the camera on: the menu the "Camera" row of the Stream menu
//! opens. A camera is a stream of its own, next to a screen the user may
//! share, and is never chosen in the share dialog.

use crate::msg;

/// The camera menu, while it is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameraMenu {
    /// The room everyone in which will see the camera.
    pub room: String,
    /// The cameras of this machine, in the order the system lists them.
    pub cameras: Vec<CameraChoice>,
    /// The machine is still being asked which cameras it has.
    pub looking: bool,
    /// The camera that will be turned on.
    pub selected: Option<u32>,
    /// "720p", "30 fps": what the two lists under the cameras show. They
    /// are the ones of the Video and sharing page.
    pub resolution: String,
    pub frame_rate: String,
}

impl CameraMenu {
    /// The most cameras the menu shows without scrolling.
    pub const VISIBLE_ROWS: usize = 4;

    /// The camera that will be turned on, when it is one the menu lists.
    pub fn chosen(&self) -> Option<&CameraChoice> {
        let id = self.selected?;
        self.cameras.iter().find(|camera| camera.id == id)
    }

    /// What the menu says where its cameras would be, while it has none
    /// to list: that it is looking, or that the machine has no camera.
    /// `None` once it lists one.
    pub fn empty_line(&self) -> Option<&'static str> {
        match (self.cameras.is_empty(), self.looking) {
            (false, _) => None,
            (true, true) => Some(msg::camera_looking()),
            (true, false) => Some(msg::camera_none()),
        }
    }
}

/// One camera of the machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameraChoice {
    pub id: u32,
    /// What the system calls it: "Integrated camera".
    pub name: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu(cameras: &[(u32, &str)], selected: Option<u32>, looking: bool) -> CameraMenu {
        CameraMenu {
            room: "General".to_owned(),
            cameras: cameras
                .iter()
                .map(|(id, name)| CameraChoice {
                    id: *id,
                    name: (*name).to_owned(),
                })
                .collect(),
            looking,
            selected,
            resolution: "720p".to_owned(),
            frame_rate: "30 fps".to_owned(),
        }
    }

    #[test]
    fn the_choice_is_a_camera_the_menu_lists() {
        let listed = menu(
            &[(1, "Integrated camera"), (2, "USB camera")],
            Some(2),
            false,
        );
        assert_eq!(
            listed.chosen().map(|camera| camera.name.as_str()),
            Some("USB camera")
        );
        assert_eq!(listed.empty_line(), None);
        // A choice that is not listed any more is no choice.
        assert_eq!(
            menu(&[(1, "Integrated camera")], Some(2), false).chosen(),
            None
        );
    }

    #[test]
    fn a_menu_without_cameras_says_why() {
        assert_eq!(
            menu(&[], None, true).empty_line(),
            Some("Looking for cameras")
        );
        let none = menu(&[], None, false);
        assert_eq!(none.empty_line(), Some("No camera found on this computer"));
        assert_eq!(none.chosen(), None);
    }
}
