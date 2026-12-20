//! What can be shared: the lists of the share picker, as plain data.
//!
//! The platform enumerates (`windows::enumerate` on Windows) into
//! [`WindowInfo`] rows; the decisions about which rows to offer are here,
//! pure, and tested on scripted lists. The filters are those of the C++
//! picker (`enumerate_windows` in `client/src/windows/screen_capture.cpp`):
//!
//! - an invisible window, or one DWM cloaks (a window of another virtual
//!   desktop, a suspended UWP app), is not offered: there is nothing to see;
//! - nor a window without a title, nor a tool window (`WS_EX_TOOLWINDOW`:
//!   palettes, tray pop-ups);
//! - nor a window of our own process: sharing the client into itself makes
//!   a hall of mirrors.
//!
//! The displays are named and ordered here as well ([`arrange_screens`]):
//! the platform reports [`ScreenInfo`] rows with the device name of each
//! display (`\\.\DISPLAY1` on Windows), which says nothing to a person.
//! The picker lists them as "Screen 1", "Screen 2" and so on, the main
//! display first and the others as they stand on the desktop, from left
//! to right.
//!
//! A list is capped at [`MAX_SHARE_TARGETS`].
//!
//! A camera is listed twice: as a row of the picker ([`CameraTarget`]),
//! and with the modes it offers ([`CameraDevice`], at most
//! [`MAX_CAMERA_MODES`] of them) for the settings that choose its size and
//! frame rate.

pub use crate::limits::{MAX_CAMERA_MODES, MAX_SHARE_TARGETS};
use crate::source::camera_format::CameraMode;

/// A display that can be shared.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ScreenTarget {
    /// The platform's handle of the display (an `HMONITOR` on Windows), as
    /// an integer. Valid until the display configuration changes.
    pub id: u64,
    /// The display's name for the picker: "Screen 1" for the first of the
    /// list, "Screen 2" for the next ([`arrange_screens`]).
    pub name: String,
    /// The size in pixels.
    pub width: u32,
    /// The size in pixels.
    pub height: u32,
    /// Whether it is the primary display.
    pub primary: bool,
}

/// One display as the platform reports it, before it is named.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ScreenInfo {
    /// The display's handle, as an integer.
    pub id: u64,
    /// The system's name of the device (`\\.\DISPLAY1` on Windows). It
    /// only settles the order of two displays at the same place.
    pub device: String,
    /// Where the display's left edge is on the desktop, in pixels. The
    /// primary display is at 0; one to its left is below that.
    pub x: i32,
    /// Where its top edge is, in pixels.
    pub y: i32,
    /// The size in pixels.
    pub width: u32,
    /// The size in pixels.
    pub height: u32,
    /// Whether it is the primary display.
    pub primary: bool,
}

/// The displays to offer, named and in the order of the picker, at most
/// [`MAX_SHARE_TARGETS`]: the primary display first, then the others from
/// left to right (of two at the same distance from the left, the upper
/// one first; of two at the same place, by the name of the device). They
/// are called "Screen 1", "Screen 2" and so on in that order.
///
/// The order does not depend on the order the platform reports them in,
/// so a display keeps its number for as long as the displays stand as
/// they do.
pub fn arrange_screens(screens: impl IntoIterator<Item = ScreenInfo>) -> Vec<ScreenTarget> {
    let mut screens: Vec<ScreenInfo> = screens.into_iter().collect();
    screens.sort_by(|a, b| {
        (!a.primary, a.x, a.y, &a.device, a.id).cmp(&(!b.primary, b.x, b.y, &b.device, b.id))
    });
    screens
        .into_iter()
        .take(MAX_SHARE_TARGETS)
        .zip(1_u32..)
        .map(|(screen, number)| ScreenTarget {
            id: screen.id,
            name: format!("Screen {number}"),
            width: screen.width,
            height: screen.height,
            primary: screen.primary,
        })
        .collect()
}

/// A window that can be shared.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct WindowTarget {
    /// The platform's handle of the window (an `HWND` on Windows), as an
    /// integer. Valid until the window is closed.
    pub id: u64,
    /// The window's title.
    pub title: String,
    /// The executable's file name, when it could be read.
    pub process_name: Option<String>,
    /// The id of the process that owns it.
    pub process_id: u32,
}

/// A camera that can be shared.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CameraTarget {
    /// The platform's identifier of the device (the symbolic link of a
    /// Media Foundation source on Windows). Stable across restarts.
    pub id: String,
    /// The device's friendly name.
    pub name: String,
}

/// A camera with the modes it offers: what a settings page lists the
/// cameras by, and reads the sizes and frame rates of each from
/// ([`camera_reaches`](crate::source::camera_format::camera_reaches)).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CameraDevice {
    /// The platform's identifier of the device ([`CameraTarget::id`]).
    pub id: String,
    /// The device's friendly name.
    pub name: String,
    /// The modes the camera reports, in its order: at most
    /// [`MAX_CAMERA_MODES`]. Empty when they could not be read.
    pub modes: Vec<CameraMode>,
}

impl From<CameraTarget> for CameraDevice {
    /// The camera of a picker's row, with no modes read.
    fn from(target: CameraTarget) -> Self {
        Self {
            id: target.id,
            name: target.name,
            modes: Vec::new(),
        }
    }
}

/// One top-level window as the platform reports it, before filtering.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct WindowInfo {
    /// The window's handle, as an integer.
    pub id: u64,
    /// The window's title; empty when it has none.
    pub title: String,
    /// The executable's file name, when it could be read.
    pub process_name: Option<String>,
    /// The id of the process that owns it.
    pub process_id: u32,
    /// `IsWindowVisible`.
    pub visible: bool,
    /// `DWMWA_CLOAKED` is non-zero.
    pub cloaked: bool,
    /// `WS_EX_TOOLWINDOW` is set.
    pub tool_window: bool,
}

/// Why a window is not offered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WindowRejection {
    /// It is not visible.
    Invisible,
    /// DWM cloaks it.
    Cloaked,
    /// It has no title.
    Untitled,
    /// It is a tool window.
    ToolWindow,
    /// It belongs to this process.
    OwnProcess,
}

/// Whether `window` is offered to the picker; `own_process_id` is this
/// process's id.
///
/// # Errors
///
/// Why it is not, the first reason in the order of the C++ checks.
pub fn check_window(window: &WindowInfo, own_process_id: u32) -> Result<(), WindowRejection> {
    if !window.visible {
        return Err(WindowRejection::Invisible);
    }
    if window.cloaked {
        return Err(WindowRejection::Cloaked);
    }
    if window.title.trim().is_empty() {
        return Err(WindowRejection::Untitled);
    }
    if window.tool_window {
        return Err(WindowRejection::ToolWindow);
    }
    if window.process_id == own_process_id {
        return Err(WindowRejection::OwnProcess);
    }
    Ok(())
}

/// The windows to offer, in the platform's order (front to back), at most
/// [`MAX_SHARE_TARGETS`].
pub fn filter_windows(
    windows: impl IntoIterator<Item = WindowInfo>,
    own_process_id: u32,
) -> Vec<WindowTarget> {
    windows
        .into_iter()
        .filter(|window| check_window(window, own_process_id).is_ok())
        .take(MAX_SHARE_TARGETS)
        .map(|window| WindowTarget {
            id: window.id,
            title: window.title,
            process_name: window.process_name,
            process_id: window.process_id,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: u32 = 42;

    fn window(id: u64, title: &str) -> WindowInfo {
        WindowInfo {
            id,
            title: title.to_owned(),
            process_name: Some("app.exe".to_owned()),
            process_id: 7,
            visible: true,
            cloaked: false,
            tool_window: false,
        }
    }

    #[test]
    fn every_filter_rejects_its_window() {
        let ok = window(1, "Editor");
        assert_eq!(check_window(&ok, OWN), Ok(()));

        let cases = [
            (
                WindowInfo {
                    visible: false,
                    ..ok.clone()
                },
                WindowRejection::Invisible,
            ),
            (
                WindowInfo {
                    cloaked: true,
                    ..ok.clone()
                },
                WindowRejection::Cloaked,
            ),
            (window(1, ""), WindowRejection::Untitled),
            (window(1, "   "), WindowRejection::Untitled),
            (
                WindowInfo {
                    tool_window: true,
                    ..ok.clone()
                },
                WindowRejection::ToolWindow,
            ),
            (
                WindowInfo {
                    process_id: OWN,
                    ..ok.clone()
                },
                WindowRejection::OwnProcess,
            ),
        ];
        for (info, reason) in cases {
            assert_eq!(check_window(&info, OWN), Err(reason), "{info:?}");
        }
    }

    #[test]
    fn the_first_reason_wins() {
        let info = WindowInfo {
            visible: false,
            cloaked: true,
            tool_window: true,
            process_id: OWN,
            ..window(1, "")
        };
        assert_eq!(check_window(&info, OWN), Err(WindowRejection::Invisible));
    }

    #[test]
    fn a_scripted_list_keeps_order_and_drops_the_rejected() {
        let list = vec![
            window(1, "Browser"),
            WindowInfo {
                visible: false,
                ..window(2, "Hidden")
            },
            WindowInfo {
                process_id: OWN,
                ..window(3, "Parties")
            },
            window(4, ""),
            WindowInfo {
                tool_window: true,
                ..window(5, "Palette")
            },
            WindowInfo {
                cloaked: true,
                ..window(6, "Other desktop")
            },
            window(7, "Terminal"),
        ];
        let offered = filter_windows(list, OWN);
        let ids: Vec<u64> = offered.iter().map(|target| target.id).collect();
        assert_eq!(ids, [1, 7]);
        assert_eq!(offered[0].title, "Browser");
        assert_eq!(offered[1].process_name.as_deref(), Some("app.exe"));
    }

    #[test]
    fn a_long_list_is_capped() {
        let list = (0..(MAX_SHARE_TARGETS as u64 + 50)).map(|id| window(id, "W"));
        let offered = filter_windows(list, OWN);
        assert_eq!(offered.len(), MAX_SHARE_TARGETS);
        assert_eq!(
            offered.last().map(|t| t.id),
            Some(MAX_SHARE_TARGETS as u64 - 1)
        );
    }

    #[test]
    fn an_empty_list_offers_nothing() {
        assert!(filter_windows(Vec::new(), OWN).is_empty());
        assert!(arrange_screens(Vec::new()).is_empty());
    }

    fn screen(id: u64, device: &str, x: i32, y: i32, size: (u32, u32)) -> ScreenInfo {
        ScreenInfo {
            id,
            device: device.to_owned(),
            x,
            y,
            width: size.0,
            height: size.1,
            primary: false,
        }
    }

    fn listed(screens: &[ScreenTarget]) -> Vec<(u64, &str, u32, u32, bool)> {
        screens
            .iter()
            .map(|screen| {
                (
                    screen.id,
                    screen.name.as_str(),
                    screen.width,
                    screen.height,
                    screen.primary,
                )
            })
            .collect()
    }

    #[test]
    fn the_main_screen_is_first_and_the_others_follow_from_left_to_right() {
        // Three displays as a desk has them: one to the left of the main
        // one, one to its right. The system lists them by device.
        let desk = vec![
            screen(31, r"\\.\DISPLAY1", -1920, 180, (1920, 1080)),
            ScreenInfo {
                primary: true,
                ..screen(32, r"\\.\DISPLAY2", 0, 0, (3840, 2160))
            },
            screen(33, r"\\.\DISPLAY3", 3840, 0, (2560, 1440)),
        ];
        let arranged = arrange_screens(desk);
        assert_eq!(
            listed(&arranged),
            [
                (32, "Screen 1", 3840, 2160, true),
                (31, "Screen 2", 1920, 1080, false),
                (33, "Screen 3", 2560, 1440, false),
            ]
        );
        // No device name reaches the picker.
        assert!(arranged.iter().all(|screen| !screen.name.contains('\\')));
    }

    #[test]
    fn the_order_of_the_screens_does_not_depend_on_the_order_they_are_reported_in() {
        let desk = [
            screen(31, r"\\.\DISPLAY1", -1920, 180, (1920, 1080)),
            ScreenInfo {
                primary: true,
                ..screen(32, r"\\.\DISPLAY2", 0, 0, (3840, 2160))
            },
            screen(33, r"\\.\DISPLAY3", 3840, 0, (2560, 1440)),
            // Above the main display, and one under it at the same left
            // edge: the upper one first.
            screen(34, r"\\.\DISPLAY4", 0, -1080, (1920, 1080)),
            screen(35, r"\\.\DISPLAY5", 0, 2160, (1920, 1080)),
        ];
        let expected = arrange_screens(desk.to_vec());
        assert_eq!(
            expected
                .iter()
                .map(|screen| screen.id)
                .collect::<Vec<u64>>(),
            [32, 31, 34, 35, 33]
        );
        // Every rotation and the reverse of the list give the same.
        for start in 0..desk.len() {
            let mut turned = desk.to_vec();
            turned.rotate_left(start);
            assert_eq!(arrange_screens(turned.clone()), expected);
            turned.reverse();
            assert_eq!(arrange_screens(turned), expected);
        }
    }

    #[test]
    fn screens_at_the_same_place_and_a_list_without_a_main_one_still_have_an_order() {
        // A duplicated desktop: two displays at the same place. The name
        // of the device settles it, then the handle.
        let mirrored = vec![
            screen(8, r"\\.\DISPLAY2", 0, 0, (1920, 1080)),
            screen(7, r"\\.\DISPLAY1", 0, 0, (1920, 1080)),
            screen(6, r"\\.\DISPLAY1", 0, 0, (1920, 1080)),
        ];
        // Nothing says which is the main one: left to right alone.
        let arranged = arrange_screens(mirrored);
        assert_eq!(
            listed(&arranged),
            [
                (6, "Screen 1", 1920, 1080, false),
                (7, "Screen 2", 1920, 1080, false),
                (8, "Screen 3", 1920, 1080, false),
            ]
        );
        // One display is "Screen 1", main or not.
        let one = arrange_screens(vec![screen(1, "", 100, 100, (800, 600))]);
        assert_eq!(listed(&one), [(1, "Screen 1", 800, 600, false)]);
    }

    #[test]
    fn a_long_list_of_screens_is_capped_after_it_is_ordered() {
        let many = (0..(MAX_SHARE_TARGETS as u64 + 10)).map(|id| ScreenInfo {
            // The main display is the last the system reports.
            primary: id == MAX_SHARE_TARGETS as u64 + 9,
            ..screen(
                id,
                "",
                i32::try_from(id).unwrap_or(0) * 100 + 100,
                0,
                (800, 600),
            )
        });
        let arranged = arrange_screens(many);
        assert_eq!(arranged.len(), MAX_SHARE_TARGETS);
        assert!(arranged[0].primary, "the main display is kept, and first");
        assert_eq!(
            arranged.last().map(|screen| screen.name.clone()),
            Some(format!("Screen {MAX_SHARE_TARGETS}"))
        );
    }

    #[test]
    fn a_camera_of_the_picker_is_a_device_without_modes() {
        let device = CameraDevice::from(CameraTarget {
            id: "usb#vid_046d".to_owned(),
            name: "HD Pro Webcam".to_owned(),
        });
        assert_eq!(
            device,
            CameraDevice {
                id: "usb#vid_046d".to_owned(),
                name: "HD Pro Webcam".to_owned(),
                modes: Vec::new(),
            }
        );
    }
}
