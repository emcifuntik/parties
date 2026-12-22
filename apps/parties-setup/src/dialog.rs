//! The dialogs: the task dialog of Windows, one at a time, in the look and
//! the typography of the system.

#![allow(unsafe_code)]

use parties_setup::run::Talk;
use parties_setup::system::StillRuns;
use parties_update::Version;
use windows::Win32::UI::Controls::{
    TASKDIALOG_BUTTON, TASKDIALOG_COMMON_BUTTON_FLAGS, TASKDIALOGCONFIG, TDCBF_CANCEL_BUTTON,
    TDCBF_CLOSE_BUTTON, TDCBF_RETRY_BUTTON, TDF_ALLOW_DIALOG_CANCELLATION, TaskDialogIndirect,
};
use windows::Win32::UI::WindowsAndMessaging::{IDCANCEL, IDRETRY};
use windows::core::{BOOL, HSTRING, PCWSTR};

/// The number of the button that goes ahead.
const GO: i32 = 100;

/// One dialog.
#[derive(Default)]
struct Dialog<'a> {
    title: &'a str,
    text: &'a str,
    /// The button that goes ahead, if there is one.
    go: Option<&'a str>,
    /// The buttons of the system beside it.
    buttons: TASKDIALOG_COMMON_BUTTON_FLAGS,
    /// The check box, not checked.
    choice: Option<&'a str>,
}

impl Dialog<'_> {
    /// Shows it and waits for the answer: the number of the button, and
    /// the check box. A dialog that cannot be shown is one that was
    /// cancelled.
    fn show(&self) -> (i32, bool) {
        let window = HSTRING::from("Parties");
        let title = HSTRING::from(self.title);
        let text = HSTRING::from(self.text);
        let go = HSTRING::from(self.go.unwrap_or_default());
        let choice = HSTRING::from(self.choice.unwrap_or_default());
        let buttons = [TASKDIALOG_BUTTON {
            nButtonID: GO,
            pszButtonText: PCWSTR(go.as_ptr()),
        }];
        let mut config = TASKDIALOGCONFIG {
            cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
            dwFlags: TDF_ALLOW_DIALOG_CANCELLATION,
            dwCommonButtons: self.buttons,
            pszWindowTitle: PCWSTR(window.as_ptr()),
            pszMainInstruction: PCWSTR(title.as_ptr()),
            pszContent: PCWSTR(text.as_ptr()),
            ..TASKDIALOGCONFIG::default()
        };
        if self.go.is_some() {
            config.cButtons = 1;
            config.pButtons = buttons.as_ptr();
        }
        if self.choice.is_some() {
            config.pszVerificationText = PCWSTR(choice.as_ptr());
        }
        let mut pressed = IDCANCEL.0;
        let mut chosen = BOOL::default();
        // SAFETY: `config` has its size, and everything it points to (the
        // texts, NUL-terminated, and the one button) is owned by this
        // function and outlives the call, which returns when the dialog is
        // closed. The two places for the answers are valid for writing.
        let shown = unsafe {
            TaskDialogIndirect(
                &raw const config,
                Some(&raw mut pressed),
                None,
                Some(&raw mut chosen),
            )
        };
        match shown {
            Ok(()) => (pressed, chosen.as_bool()),
            Err(_) => (IDCANCEL.0, false),
        }
    }
}

/// The dialogs of the installer.
pub struct Dialogs;

impl Talk for Dialogs {
    fn ask_install(&self, version: &Version, before: Option<&Version>) -> Option<bool> {
        let (title, text, go) = match before {
            None => (
                format!("Install Parties {version}?"),
                "It is installed for you alone. Parties opens when it is done.".to_owned(),
                "Install",
            ),
            Some(before) if before == version => (
                format!("Repair Parties {version}?"),
                "This version is installed already. Its files are written anew; your \
                 parties and settings stay as they are."
                    .to_owned(),
                "Repair",
            ),
            Some(before) => (
                format!("Update Parties to {version}?"),
                format!(
                    "Version {before} is installed. Parties closes for the update and opens \
                     again; your parties and settings stay as they are."
                ),
                "Update",
            ),
        };
        let (pressed, start_with_system) = Dialog {
            title: &title,
            text: &text,
            go: Some(go),
            buttons: TDCBF_CANCEL_BUTTON,
            // An update leaves the setting the user made alone.
            choice: before.is_none().then_some("Start Parties when I sign in"),
        }
        .show();
        (pressed == GO).then_some(start_with_system)
    }

    fn ask_uninstall(&self) -> Option<bool> {
        let (pressed, remove_data) = Dialog {
            title: "Remove Parties?",
            text: "Your identity, your parties and your settings stay on this computer unless \
                   you remove them too. An identity that is removed comes back only with its \
                   recovery phrase or its key.",
            go: Some("Remove"),
            buttons: TDCBF_CANCEL_BUTTON,
            choice: Some("Remove my identity and all data as well"),
        }
        .show();
        (pressed == GO).then_some(remove_data)
    }

    fn still_runs(&self, runs: StillRuns) -> bool {
        let text = if runs.in_call {
            "You are in a call. Leave it and close Parties, then try again."
        } else {
            "Close Parties, then try again. It may be in the notification area next to the clock."
        };
        let (pressed, _) = Dialog {
            title: "Parties is still running",
            text,
            buttons: TDCBF_RETRY_BUTTON | TDCBF_CANCEL_BUTTON,
            ..Dialog::default()
        }
        .show();
        pressed == IDRETRY.0
    }

    fn tell(&self, title: &str, text: &str) {
        Dialog {
            title,
            text,
            buttons: TDCBF_CLOSE_BUTTON,
            ..Dialog::default()
        }
        .show();
    }
}
