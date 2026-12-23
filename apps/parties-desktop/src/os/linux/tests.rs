//! What the services of Linux do where there is no desktop.
//!
//! Whoever runs these tests may well sit at one. So those that would reach
//! it run in a process of their own that cannot ([`without_a_desktop`]).

use std::process::Command;
use std::sync::Arc;

use super::clipboard::HeldClipboard;
use crate::os::{SystemDialogs, tray};
use crate::services::{Clipboard, FileDialogs, ServiceError};

/// Set in the process that has no desktop.
const WITHOUT_A_DESKTOP: &str = "PARTIES_TEST_WITHOUT_A_DESKTOP";

/// Runs `body` of the test called `name` in a process that finds neither a
/// display, nor the bus of the session with its portal, nor a program that
/// would show a dialog in their place (`zenity`).
fn without_a_desktop(name: &str, body: impl FnOnce()) {
    if std::env::var_os(WITHOUT_A_DESKTOP).is_some() {
        return body();
    }
    let empty = tempfile::tempdir().expect("a directory");
    let no_bus = format!("unix:path={}", empty.path().join("bus").display());
    let run = Command::new(std::env::current_exe().expect("this program"))
        .args(["--exact", &format!("os::linux::tests::{name}")])
        .arg("--nocapture")
        .env(WITHOUT_A_DESKTOP, "1")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env("XDG_RUNTIME_DIR", empty.path())
        .env("DBUS_SESSION_BUS_ADDRESS", no_bus)
        .env("PATH", empty.path())
        .output()
        .expect("started");
    let said = String::from_utf8_lossy(&run.stdout);
    // A name that fits no test would succeed too.
    assert!(
        run.status.success() && said.contains("1 passed"),
        "{said}\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn there_is_no_tray_yet() {
    let made = tray::create(Arc::new(|event| panic!("nobody clicked: {event:?}")));
    assert_eq!(made, Err(ServiceError::Unsupported));
}

#[test]
fn a_copy_without_an_x_server_fails() {
    without_a_desktop("a_copy_without_an_x_server_fails", || {
        let clipboard = HeldClipboard::open();
        for _ in 0..2 {
            let copied = clipboard.set_text("a text");
            assert!(matches!(copied, Err(ServiceError::Failed(_))), "{copied:?}");
        }
    });
}

#[test]
fn a_dialog_without_a_portal_chooses_nothing() {
    without_a_desktop("a_dialog_without_a_portal_chooses_nothing", || {
        // As the client does: the runtime of `main`, and the way the shell
        // opens a dialog.
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        let asked = runtime.spawn_blocking(|| {
            assert_eq!(SystemDialogs.open_key_file(), None);
            assert_eq!(SystemDialogs.save_recovery_phrase("phrase.txt"), None);
            assert_eq!(SystemDialogs.open_picture(), None);
            assert!(SystemDialogs.open_attachments().is_empty());
            assert_eq!(SystemDialogs.save_download("file.txt"), None);
        });
        runtime.block_on(asked).expect("no panic");
    });
}
