//! The window of the client in full screen on Windows: it fills its monitor
//! whatever it was before, and what it was before comes back
//! (`os::windows::win32::full_screen`). The window is the client's own, made
//! by the toolkit, and what is asked of it goes the way the shell asks
//! (`os::SystemWindow`).
//!
//! The toolkit runs its loop on the main thread only, where the test harness
//! runs nothing, so this program has a `main` of its own.
//!
//! **Nothing is seen and nobody is disturbed.** Windows shows a window to
//! maximise it, hidden or not. So this one is on a desktop of the program's
//! own, which has the monitors and the work areas of the user's and is never
//! the one on the screen; and no window of the program may be activated.
//! Where the system gives no such desktop the test fails and opens nothing.
//!
//! On a computer whose monitors have no taskbar the work area is the whole
//! monitor, and a window that is short by the taskbar cannot be told from
//! one that is not. The program says so then.

#[cfg(not(windows))]
fn main() {
    println!("test result: ok. 0 passed; 0 failed; 1 ignored (the defect was of Windows only)");
}

#[cfg(windows)]
#[path = "support/asked.rs"]
mod asked;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    on_windows::run()
}

#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "a desktop of its own and the place of a window are asked of the system"
)]
mod on_windows {
    use core::ptr;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::process::ExitCode;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::sync::{Arc, Mutex, PoisonError};
    use std::time::{Duration, Instant};

    use parties_desktop::os::{self, SystemWindow};
    use parties_desktop::services::WindowControl;
    use parties_ui::ShellModel;
    use parties_ui::fixtures::{self, Pictures};
    use parties_ui::window::{Host, StartOptions, run_with};
    use windows_sys::Win32::Foundation::{GENERIC_ALL, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        ClientToScreen, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
    };
    use windows_sys::Win32::System::StationsAndDesktops::{CreateDesktopW, SetThreadDesktop};
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GWL_STYLE, GetClientRect, GetWindowLongPtrW, GetWindowPlacement,
        GetWindowRect, HCBT_ACTIVATE, IsIconic, IsZoomed, SC_MINIMIZE, SC_RESTORE, SW_MAXIMIZE,
        SW_MINIMIZE, SW_RESTORE, SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW, SetWindowPos,
        SetWindowsHookExW, ShowWindow, WH_CBT, WINDOWPLACEMENT, WM_SYSCOMMAND, WS_CAPTION,
    };

    use crate::asked::Asked;

    const NAME: &str = "full_screen_fills_the_monitor_and_gives_back_what_was";

    /// How long the window gets to open, and to do what it was asked.
    const TO_OPEN: Duration = Duration::from_secs(60);
    const TO_ANSWER: Duration = Duration::from_secs(20);
    const BETWEEN_LOOKS: Duration = Duration::from_millis(10);
    /// How long nothing may change for the window to be done.
    const TO_SETTLE: Duration = Duration::from_millis(200);

    /// The size of the window before it is maximised or fills the screen.
    const SIZE: (i32, i32) = (1000, 700);

    /// Left, top, right and bottom on the virtual screen.
    type Sides = [i32; 4];

    const NOWHERE: RECT = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };

    fn sides(rect: RECT) -> Sides {
        [rect.left, rect.top, rect.right, rect.bottom]
    }

    #[derive(Clone, Copy, Debug)]
    struct Monitor {
        whole: Sides,
        work: Sides,
    }

    /// What the system says of the window.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct Seen {
        /// winit takes the styles of a frame off in full screen only.
        framed: bool,
        maximised: bool,
        minimised: bool,
        outer: Sides,
        /// Where the window draws.
        client: Sides,
        /// Where "restore down" leads, as `WINDOWPLACEMENT` says it.
        normal: Sides,
    }

    fn look(window: HWND) -> Seen {
        let mut outer = NOWHERE;
        let mut client = NOWHERE;
        let mut corner = POINT { x: 0, y: 0 };
        let mut placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            flags: 0,
            showCmd: 0,
            ptMinPosition: corner,
            ptMaxPosition: corner,
            rcNormalPosition: NOWHERE,
        };
        // SAFETY: each pointer is a valid place for what its call writes,
        // and the placement says its size; a handle that is no window makes
        // the calls fail, which is checked.
        let (known, style, maximised, minimised) = unsafe {
            (
                GetWindowRect(window, &raw mut outer) != 0
                    && GetClientRect(window, &raw mut client) != 0
                    && ClientToScreen(window, &raw mut corner) != 0
                    && GetWindowPlacement(window, &raw mut placement) != 0,
                GetWindowLongPtrW(window, GWL_STYLE) as u32,
                IsZoomed(window) != 0,
                IsIconic(window) != 0,
            )
        };
        assert!(known, "the window is there");
        Seen {
            framed: style & WS_CAPTION != 0,
            maximised,
            minimised,
            outer: sides(outer),
            client: [
                corner.x,
                corner.y,
                corner.x + client.right,
                corner.y + client.bottom,
            ],
            normal: sides(placement.rcNormalPosition),
        }
    }

    unsafe extern "system" fn note_monitor(
        monitor: HMONITOR,
        _context: HDC,
        _place: *mut RECT,
        found: LPARAM,
    ) -> i32 {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            rcMonitor: NOWHERE,
            rcWork: NOWHERE,
            dwFlags: 0,
        };
        // SAFETY: `info` is a valid place for one `MONITORINFO` and says its
        // size; `found` is the list `monitors` passed, which nothing else
        // touches during the enumeration.
        unsafe {
            if GetMonitorInfoW(monitor, &raw mut info) != 0 {
                (*(found as *mut Vec<Monitor>)).push(Monitor {
                    whole: sides(info.rcMonitor),
                    work: sides(info.rcWork),
                });
            }
        }
        1
    }

    fn monitors() -> Vec<Monitor> {
        let mut found: Vec<Monitor> = Vec::new();
        // SAFETY: the procedure is called during this call only, with the
        // list that lives as long.
        unsafe {
            EnumDisplayMonitors(
                ptr::null_mut(),
                ptr::null(),
                Some(note_monitor),
                (&raw mut found) as LPARAM,
            );
        }
        found
    }

    /// Refuses every activation of a window of the hooked thread.
    unsafe extern "system" fn never_activate(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HCBT_ACTIVATE as i32 {
            return 1;
        }
        // SAFETY: the values are passed on as the system gave them.
        unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) }
    }

    /// Puts the calling thread, which has no window yet, on a desktop of
    /// its own that is not on the screen.
    fn leave_the_users_desktop() {
        let name: Vec<u16> = format!("parties-test-{}\0", std::process::id())
            .encode_utf16()
            .collect();
        // SAFETY: the name is zero-terminated and lives through the call, and
        // the rest is null or a number, as documented. The desktop is never
        // closed: it goes with the program, whose windows are on it. The hook
        // is a function of this program, on this thread, and stays as long.
        let (moved, hook) = unsafe {
            let desktop = CreateDesktopW(
                name.as_ptr(),
                ptr::null(),
                ptr::null(),
                0,
                GENERIC_ALL,
                ptr::null(),
            );
            (
                !desktop.is_null() && SetThreadDesktop(desktop) != 0,
                SetWindowsHookExW(
                    WH_CBT,
                    Some(never_activate),
                    ptr::null_mut(),
                    GetCurrentThreadId(),
                ),
            )
        };
        let error = std::io::Error::last_os_error();
        assert!(moved && !hook.is_null(), "no desktop of its own: {error}");
    }

    type Job = Box<dyn FnOnce() + Send>;

    /// The window, as the thread of the test holds it.
    struct Stand {
        host: Host,
        shell: Arc<SystemWindow>,
        jobs: Sender<Job>,
    }

    impl Stand {
        /// Runs `work` between two turns of the window's thread, where
        /// nothing that was asked of the window is halfway done.
        fn on_its_thread<T: Send + 'static>(
            &self,
            work: impl FnOnce(HWND) -> T + Send + 'static,
        ) -> T {
            let window = self.host.native().expect("the window is open");
            let (tell, told) = channel();
            self.jobs
                .send(Box::new(move || drop(tell.send(work(window as HWND)))))
                .expect("the window runs");
            self.host.wake();
            told.recv_timeout(TO_ANSWER)
                .expect("the window did what it was asked")
        }

        fn seen(&self) -> Seen {
            self.on_its_thread(look)
        }

        /// Asks for full screen, or for the end of it, as the shell does,
        /// and says what the window is once it was told.
        fn full_screen(&self, on: bool) -> Seen {
            let shell = Arc::clone(&self.shell);
            self.on_its_thread(move |_| shell.set_full_screen(on));
            let asked = Instant::now();
            loop {
                let seen = self.seen();
                if seen.framed != on {
                    return seen;
                }
                assert!(asked.elapsed() < TO_ANSWER, "full screen {on}: {seen:?}");
                std::thread::sleep(BETWEEN_LOOKS);
            }
        }

        /// Gives the window a command of its system menu, as a click on its
        /// button in the taskbar does.
        fn command(&self, command: u32) -> Seen {
            self.on_its_thread(move |window| {
                // SAFETY: the window of this thread, and a message without a
                // pointer.
                unsafe { SendMessageW(window, WM_SYSCOMMAND, command as WPARAM, 0) };
                look(window)
            })
        }

        fn show(&self, command: i32) -> Seen {
            self.on_its_thread(move |window| {
                // SAFETY: the window of this thread, and a documented command.
                unsafe { ShowWindow(window, command) };
                look(window)
            })
        }

        /// Puts the window on `monitor`, as it is between two states.
        fn put_on(&self, monitor: Monitor) -> Seen {
            let [left, top, ..] = monitor.work;
            self.on_its_thread(move |window| {
                // SAFETY: the window of this thread; the rest are numbers.
                unsafe {
                    SetWindowPos(
                        window,
                        ptr::null_mut(),
                        left + 20,
                        top + 30,
                        SIZE.0,
                        SIZE.1,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    )
                };
                look(window)
            })
        }

        /// Into full screen and back, twice, asked for twice each time, and
        /// minimised in between: it fills `monitor`, and leaves the window
        /// as it was.
        fn there_and_back(&self, monitor: Monitor) {
            let before = self.seen();
            for round in 1..=2 {
                for ask in 1..=2 {
                    let full = self.full_screen(true);
                    assert_eq!(
                        (full.client, full.outer),
                        (monitor.whole, monitor.whole),
                        "round {round}, asked {ask} times, before it {before:?}"
                    );
                }
                self.command(SC_MINIMIZE);
                let again = self.command(SC_RESTORE);
                assert_eq!(
                    again.client, monitor.whole,
                    "minimised, before it {before:?}"
                );
                assert_eq!(self.full_screen(false), before, "back, round {round}");
            }
        }

        /// Out of full screen while the window is minimised, by the user
        /// (the taskbar) and by the system ("show the desktop"): it stays
        /// minimised, and is as it was once it is opened.
        fn back_while_minimised(&self, monitor: Monitor) {
            let before = self.seen();
            for by_the_user in [true, false] {
                assert_eq!(self.full_screen(true).client, monitor.whole);
                let away = if by_the_user {
                    self.command(SC_MINIMIZE)
                } else {
                    self.show(SW_MINIMIZE)
                };
                assert!(away.minimised, "{away:?}");
                self.full_screen(false);
                // The styles of a frame come back before the toolkit is asked.
                std::thread::sleep(TO_SETTLE);
                let left = self.seen();
                assert!(left.minimised, "by the user: {by_the_user}, {left:?}");
                let opened = self.command(SC_RESTORE);
                assert_eq!(opened, before, "by the user: {by_the_user}");
                // And the next time is as the first.
                self.there_and_back(monitor);
            }
        }

        fn check(&self) {
            let monitors = monitors();
            assert!(!monitors.is_empty(), "there is a monitor");
            if monitors.iter().all(|monitor| monitor.whole == monitor.work) {
                println!("no monitor has a taskbar: a window that is short by it would pass");
            }
            for monitor in monitors {
                self.show(SW_RESTORE);
                let normal = self.put_on(monitor);
                assert!(normal.framed && !normal.maximised, "{normal:?}");
                self.there_and_back(monitor);
                self.back_while_minimised(monitor);

                let maximised = self.show(SW_MAXIMIZE);
                assert!(maximised.framed && maximised.maximised, "{maximised:?}");
                assert_eq!(maximised.client, monitor.work, "maximised on {monitor:?}");
                self.there_and_back(monitor);
                self.back_while_minimised(monitor);

                assert_eq!(self.show(SW_RESTORE), normal, "restored on {monitor:?}");
            }
        }
    }

    /// Checks the window from a thread of its own once it is open, and
    /// closes it. Whether everything held.
    fn check_and_close(stand: &Stand) -> bool {
        let started = Instant::now();
        while stand.host.native().is_none() {
            if started.elapsed() > TO_OPEN {
                eprintln!("the window did not open");
                std::process::exit(1);
            }
            std::thread::sleep(BETWEEN_LOOKS);
        }
        let held = catch_unwind(AssertUnwindSafe(|| stand.check())).is_ok();
        stand.host.close();
        held
    }

    fn window_holds() -> bool {
        leave_the_users_desktop();
        let (jobs, waiting): (Sender<Job>, Receiver<Job>) = channel();
        let waiting = Mutex::new(waiting);
        let (tell, told) = channel();
        let model = ShellModel::new(fixtures::glass_stream(&Pictures::none()));
        // Opened as the client opens it. Told to start without the focus,
        // winit would show it at each change with a command that also
        // restores a maximised window.
        run_with(
            model,
            StartOptions {
                on_start: Some(Box::new(move |host: Host| {
                    let shell = Arc::new(SystemWindow::default());
                    shell.attach(host.clone());
                    let stand = Stand { host, shell, jobs };
                    std::thread::spawn(move || tell.send(check_and_close(&stand)));
                })),
                on_wake: Some(Arc::new(move || {
                    let jobs = waiting.lock().unwrap_or_else(PoisonError::into_inner);
                    while let Ok(job) = jobs.try_recv() {
                        job();
                    }
                })),
                before_full_screen: os::before_full_screen(),
                ..StartOptions::default()
            },
        );
        told.recv_timeout(TO_ANSWER).unwrap_or(false)
    }

    pub fn run() -> ExitCode {
        let asked = Asked::of(std::env::args().skip(1));
        let wanted = asked.wants(NAME);
        if asked.list {
            if wanted {
                println!("{NAME}: test");
            }
            println!("\n{} tests, 0 benchmarks", u8::from(wanted));
            return ExitCode::SUCCESS;
        }
        if !wanted {
            println!("test result: ok. 0 passed; 0 failed; 0 ignored; 1 filtered out");
            return ExitCode::SUCCESS;
        }
        let held = window_holds();
        println!("test {NAME} ... {}", if held { "ok" } else { "FAILED" });
        if held {
            println!("test result: ok. 1 passed; 0 failed; 0 ignored; 0 filtered out");
            ExitCode::SUCCESS
        } else {
            println!("test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 filtered out");
            ExitCode::FAILURE
        }
    }
}
