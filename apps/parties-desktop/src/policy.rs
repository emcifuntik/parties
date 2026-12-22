//! The shell's decisions about its window and about the system, as pure
//! functions of the settings and of how the client was started.
//!
//! Two more families of decisions live with what they decide about: which
//! chords are watched ([`crate::hotkeys::registered`]), and when a cue
//! plays and a notification is shown ([`crate::facts`]).

/// What a close of the window does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Close {
    /// The window hides and the client keeps running in the tray.
    ToTray,
    /// The client ends.
    Quit,
}

/// What a close of the window does: it goes to the tray when the setting
/// "Close to tray" is on *and* there is a tray icon to bring it back with.
/// Without an icon (`--no-tray`, or the system refused one) a hidden
/// window could not be reached again, so a close quits, as the C++ client
/// does when its icon is unavailable.
#[must_use]
pub const fn on_close(close_to_tray: bool, tray_available: bool) -> Close {
    if close_to_tray && tray_available {
        Close::ToTray
    } else {
        Close::Quit
    }
}

/// What the client keeps the computer from doing by itself. The user can
/// still do it: close the lid, or choose "Sleep".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Awake {
    /// Nothing: it sleeps when it is left alone.
    #[default]
    No,
    /// Going to sleep. The screen may turn itself off.
    System,
    /// Going to sleep, and turning the screen off.
    Screen,
}

/// What the client keeps awake: the computer while its user is in a voice
/// room, who may listen for an hour without a touch of the keyboard, and
/// the screen too while they watch a stream.
#[must_use]
pub const fn stays_awake(in_room: bool, watching: bool) -> Awake {
    match (in_room, watching) {
        (_, true) => Awake::Screen,
        (true, false) => Awake::System,
        (false, false) => Awake::No,
    }
}

/// How the client was started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Start {
    /// The system started it at sign-in (`--autostart`).
    pub by_system: bool,
    /// It was given a link to open.
    pub with_link: bool,
}

/// Whether the window starts hidden in the tray: only when the setting
/// "Start minimised" is on, the system started the client at sign-in,
/// there is a tray icon, and the start has nothing to show. A user who
/// starts the client by hand, or opens a link with it, wants its window.
#[must_use]
pub const fn starts_hidden(start_minimised: bool, tray_available: bool, start: Start) -> bool {
    start_minimised && tray_available && start.by_system && !start.with_link
}

/// Whether this client may change how the system starts Parties: the
/// autostart entry and the handler of `parties://` links. Only a client on
/// the default data directory may, and not when the command line said to
/// leave the system alone: a trial or a second profile with its own data
/// directory must not take the links of the installed client.
#[must_use]
pub const fn may_register(default_data_dir: bool, no_autostart_change: bool) -> bool {
    default_data_dir && !no_autostart_change
}

/// What to do about the autostart entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutostartStep {
    /// Leave it.
    Keep,
    /// Write it.
    Enable,
    /// Remove it.
    Disable,
}

/// Brings the autostart entry in line with the setting "Start with
/// system": written when the setting is on and the entry is missing,
/// removed when the setting is off and the entry is there. Nothing is
/// touched when they agree, or when this client may not register.
#[must_use]
pub const fn autostart_step(may_register: bool, wanted: bool, present: bool) -> AutostartStep {
    match (may_register, wanted, present) {
        (true, true, false) => AutostartStep::Enable,
        (true, false, true) => AutostartStep::Disable,
        _ => AutostartStep::Keep,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_close_goes_to_the_tray_only_when_there_is_one() {
        assert_eq!(on_close(true, true), Close::ToTray);
        assert_eq!(on_close(true, false), Close::Quit);
        assert_eq!(on_close(false, true), Close::Quit);
        assert_eq!(on_close(false, false), Close::Quit);
    }

    #[test]
    fn a_call_keeps_the_computer_awake_and_a_stream_the_screen() {
        assert_eq!(stays_awake(false, false), Awake::No);
        assert_eq!(stays_awake(true, false), Awake::System);
        assert_eq!(stays_awake(true, true), Awake::Screen);
        assert_eq!(stays_awake(false, true), Awake::Screen);
    }

    #[test]
    fn only_a_start_by_the_system_with_nothing_to_show_is_hidden() {
        let by_system = Start {
            by_system: true,
            with_link: false,
        };
        assert!(starts_hidden(true, true, by_system));
        assert!(!starts_hidden(false, true, by_system), "the setting is off");
        assert!(!starts_hidden(true, false, by_system), "no tray icon");
        assert!(
            !starts_hidden(true, true, Start::default()),
            "started by hand"
        );
        assert!(
            !starts_hidden(
                true,
                true,
                Start {
                    by_system: true,
                    with_link: true
                }
            ),
            "a link to open"
        );
    }

    #[test]
    fn only_the_installed_client_registers_with_the_system() {
        assert!(may_register(true, false));
        assert!(!may_register(false, false), "its own data directory");
        assert!(!may_register(true, true), "--no-autostart-change");
        assert!(!may_register(false, true));
    }

    #[test]
    fn the_autostart_entry_follows_the_setting() {
        assert_eq!(autostart_step(true, true, false), AutostartStep::Enable);
        assert_eq!(autostart_step(true, false, true), AutostartStep::Disable);
        assert_eq!(autostart_step(true, true, true), AutostartStep::Keep);
        assert_eq!(autostart_step(true, false, false), AutostartStep::Keep);
        for wanted in [false, true] {
            for present in [false, true] {
                assert_eq!(
                    autostart_step(false, wanted, present),
                    AutostartStep::Keep,
                    "a client that may not register touches nothing"
                );
            }
        }
    }
}
