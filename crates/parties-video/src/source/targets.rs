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
//! A list is capped at [`MAX_SHARE_TARGETS`].

pub use crate::limits::MAX_SHARE_TARGETS;

/// A display that can be shared.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ScreenTarget {
    /// The platform's handle of the display (an `HMONITOR` on Windows), as
    /// an integer. Valid until the display configuration changes.
    pub id: u64,
    /// The display's name for the picker ("Display 1", or the device name).
    pub name: String,
    /// The size in pixels.
    pub width: u32,
    /// The size in pixels.
    pub height: u32,
    /// Whether it is the primary display.
    pub primary: bool,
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
    }
}
