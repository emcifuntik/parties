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
#[path = "support/window_seen.rs"]
mod window_seen;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    on_windows::run()
}

#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "a desktop of its own is asked of the system, and windows are moved"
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
    use parties_desktop::shell::{UiQueue, WindowPlace};
    use parties_ui::ShellModel;
    use parties_ui::fixtures::{self, Pictures};
    use parties_ui::window::{Host, StartOptions, run_with};
    use windows_sys::Win32::Foundation::{GENERIC_ALL, HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::StationsAndDesktops::{CreateDesktopW, SetThreadDesktop};
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, HCBT_ACTIVATE, SC_MINIMIZE, SC_RESTORE, SW_MAXIMIZE, SW_MINIMIZE,
        SW_RESTORE, SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW, SetWindowPos, SetWindowsHookExW,
        ShowWindow, WH_CBT, WM_SYSCOMMAND,
    };

    use crate::asked::Asked;
    use crate::window_seen::{Monitor, Seen, look, monitors};

    const NAME: &str = "full_screen_fills_the_monitor_and_gives_back_what_was";

    /// How long the window gets to open, and to do what it was asked.
    const TO_OPEN: Duration = Duration::from_secs(60);
    const TO_ANSWER: Duration = Duration::from_secs(20);
    const BETWEEN_LOOKS: Duration = Duration::from_millis(10);
    /// How long nothing may change for the window to be done.
    const TO_SETTLE: Duration = Duration::from_millis(100);

    /// The size of the window before it is maximised or fills the screen.
    const SIZE: (i32, i32) = (1000, 700);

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

    /// How a window leaves the screen.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Away {
        /// By `SC_MINIMIZE`, which the toolkit takes note of.
        Minimised,
        /// By `SW_MINIMIZE`, as another program can: the toolkit takes no
        /// note of it.
        MinimisedByOthers,
        /// It is closed to the tray.
        Hidden,
        MinimisedAndHidden,
    }

    /// How it comes back.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Opened {
        /// By `SC_RESTORE`.
        Command,
        /// By `SW_RESTORE`, as another program can.
        Others,
        /// By the client: the tray, a second start or a link.
        Client,
    }

    /// Every way away with every way back from it.
    const AWAY_AND_BACK: [(Away, Opened); 8] = [
        (Away::Minimised, Opened::Command),
        (Away::Minimised, Opened::Others),
        (Away::Minimised, Opened::Client),
        (Away::MinimisedByOthers, Opened::Command),
        (Away::MinimisedByOthers, Opened::Others),
        (Away::MinimisedByOthers, Opened::Client),
        (Away::Hidden, Opened::Client),
        (Away::MinimisedAndHidden, Opened::Client),
    ];

    type Job = Box<dyn FnOnce() + Send>;

    /// The window, as the thread of the test holds it.
    struct Stand {
        host: Host,
        window: Arc<dyn WindowControl>,
        jobs: Sender<Job>,
        /// The place the shell would store, and its jobs.
        place: Arc<WindowPlace>,
        ui: Arc<UiQueue>,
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

        /// What the window is once it is as `done` says, or after a while
        /// if it does not get there.
        fn seen_once(&self, done: impl Fn(&Seen) -> bool) -> Seen {
            let started = Instant::now();
            loop {
                let seen = self.seen();
                if done(&seen) || started.elapsed() > TO_ANSWER {
                    return seen;
                }
                std::thread::sleep(BETWEEN_LOOKS);
            }
        }

        /// What the window is when nothing more happens to it.
        fn settled(&self) -> Seen {
            std::thread::sleep(TO_SETTLE);
            self.seen()
        }

        /// Asks for full screen, or for the end of it, as the shell does.
        fn ask(&self, on: bool) {
            self.place.set_full_screen(&self.window, &self.ui, on);
            self.on_its_thread(|_| ());
        }

        /// The same for a window on the screen: what it is then.
        fn full_screen(&self, on: bool) -> Seen {
            self.ask(on);
            self.seen_once(|seen| seen.framed != on)
        }

        fn send_away(&self, away: Away) {
            match away {
                Away::Minimised => drop(self.command(SC_MINIMIZE)),
                Away::MinimisedByOthers => drop(self.show(SW_MINIMIZE)),
                Away::Hidden => self.host.hide(),
                Away::MinimisedAndHidden => {
                    self.command(SC_MINIMIZE);
                    self.host.hide();
                }
            }
            self.assert_away(away, "sent away");
        }

        fn assert_away(&self, away: Away, when: &str) {
            let seen = self.settled();
            let expected = match away {
                Away::Minimised | Away::MinimisedByOthers => (true, true),
                Away::Hidden => (false, false),
                Away::MinimisedAndHidden => (true, false),
            };
            assert_eq!((seen.minimised, seen.shown), expected, "{when}: {away:?}");
        }

        fn open(&self, opened: Opened) {
            match opened {
                Opened::Command => drop(self.command(SC_RESTORE)),
                Opened::Others => drop(self.show(SW_RESTORE)),
                Opened::Client => self.host.show(true),
            }
        }

        /// The window gets to be as `expected`, and stays so.
        fn assert_becomes(&self, expected: Seen, when: &str) {
            let seen = self.seen_once(|seen| *seen == expected);
            assert_eq!(seen, expected, "{when}");
            assert_eq!(self.settled(), expected, "{when}, and stays so");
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

        /// The stream ends while the window is away: the window stays away,
        /// is as it was once it is back, and can fill the screen again.
        fn back_while_away(&self, monitor: Monitor, (away, opened): (Away, Opened)) {
            let when = format!("{away:?}, opened by {opened:?}");
            let before = self.seen();
            let full = self.full_screen(true);
            assert_eq!(full.client, monitor.whole, "{when}, before it {before:?}");
            self.send_away(away);
            self.ask(false);
            self.assert_away(away, "out of full screen");
            self.open(opened);
            self.assert_becomes(before, &when);
            assert_eq!(self.full_screen(true), full, "{when}, once more");
            assert_eq!(self.full_screen(false), before, "{when}, once more");
        }

        /// The stream ends in the turn in which the window goes to the tray.
        fn hidden_as_the_stream_ends(&self) {
            let before = self.seen();
            self.full_screen(true);
            let (host, place) = (self.host.clone(), Arc::clone(&self.place));
            let (window, ui) = (Arc::clone(&self.window), Arc::clone(&self.ui));
            self.on_its_thread(move |_| {
                host.hide();
                place.set_full_screen(&window, &ui, false);
                ui.run();
            });
            self.assert_away(Away::Hidden, "hidden as full screen ends");
            self.open(Opened::Client);
            self.assert_becomes(before, "hidden as full screen ends");
        }

        /// Asked for and taken back while the window is away: the last wish
        /// counts.
        fn change_of_mind_while_away(&self, monitor: Monitor, (away, opened): (Away, Opened)) {
            let when = format!("{away:?}, opened by {opened:?}");
            let before = self.seen();
            for (at_first, wishes) in [
                (true, [false, true]),
                (true, [true, false]),
                (false, [false, true]),
                (false, [true, false]),
            ] {
                let when = format!("{when}, full screen {at_first} and then {wishes:?}");
                if at_first {
                    self.full_screen(true);
                }
                self.send_away(away);
                wishes.iter().for_each(|on| self.ask(*on));
                self.assert_away(away, &when);
                self.open(opened);
                if wishes[1] {
                    let full = self.seen_once(|seen| !seen.framed && !seen.minimised);
                    assert_eq!(full.client, monitor.whole, "{when}");
                    assert_eq!(self.settled(), full, "{when}, and stays so");
                    assert_eq!(self.full_screen(false), before, "{when}, and back");
                } else {
                    self.assert_becomes(before, &when);
                }
            }
        }

        /// The toolkit still takes a window for minimised that was opened
        /// by `SW_RESTORE` after an `SC_MINIMIZE`: in full screen, and before.
        fn opened_by_others(&self, monitor: Monitor) {
            let before = self.seen();
            let away_and_back = || {
                self.send_away(Away::Minimised);
                self.open(Opened::Others);
                self.settled();
            };
            away_and_back();
            assert_eq!(self.full_screen(true).client, monitor.whole, "{before:?}");
            away_and_back();
            assert_eq!(self.full_screen(false), before);
        }

        /// What the client would open the window at the next time is the
        /// same after `steps`.
        fn keeps_its_place(&self, what: &str, steps: impl FnOnce(&Self)) {
            let before = self.settled();
            let kept = self.place.to_store();
            assert!(kept.is_some(), "{what}: the window said where it is");
            steps(self);
            self.settled();
            assert_eq!(self.place.to_store(), kept, "{what}, before it {before:?}");
        }

        /// Everything, for a window that is as it is now.
        fn every_way(&self, monitor: Monitor) {
            self.keeps_its_place("there and back", |stand| stand.there_and_back(monitor));
            self.keeps_its_place("opened by others", |stand| stand.opened_by_others(monitor));
            self.keeps_its_place("hidden", Self::hidden_as_the_stream_ends);
            for ways in AWAY_AND_BACK {
                self.keeps_its_place(&format!("{ways:?}"), |stand| {
                    stand.back_while_away(monitor, ways);
                });
            }
            for ways in [AWAY_AND_BACK[0], AWAY_AND_BACK[6]] {
                self.change_of_mind_while_away(monitor, ways);
            }
        }

        fn check(&self) {
            let monitors = monitors();
            assert!(!monitors.is_empty(), "there is a monitor");
            if monitors.iter().all(|monitor| monitor.whole == monitor.work) {
                println!("no monitor has a taskbar: a window that is short by it would pass");
            }
            for (index, monitor) in monitors.into_iter().enumerate() {
                let ways = |stand: &Self| {
                    if index == 0 {
                        stand.every_way(monitor);
                    } else {
                        stand.there_and_back(monitor);
                        stand.back_while_away(monitor, AWAY_AND_BACK[0]);
                    }
                };
                let normal = self.put_on(monitor);
                assert!(normal.framed && !normal.maximised, "{normal:?}");
                ways(self);

                let maximised = self.show(SW_MAXIMIZE);
                assert!(maximised.framed && maximised.maximised, "{maximised:?}");
                assert_eq!(maximised.client, monitor.work, "maximised on {monitor:?}");
                ways(self);

                // Normal again, but minimised while it was maximised, which
                // the system remembers of it.
                self.send_away(Away::Minimised);
                self.open(Opened::Command);
                assert_eq!(self.settled(), maximised, "opened on {monitor:?}");
                assert_eq!(self.show(SW_RESTORE), normal, "restored on {monitor:?}");
                ways(self);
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
        let ui = Arc::new(UiQueue::default());
        let started_ui = Arc::clone(&ui);
        let place = Arc::new(WindowPlace::default());
        let (moved, resized) = (Arc::clone(&place), Arc::clone(&place));
        let model = ShellModel::new(fixtures::glass_stream(&Pictures::none()));
        // Opened as the client opens it. Told to start without the focus,
        // winit would show it at each change with a command that also
        // restores a maximised window.
        run_with(
            model,
            StartOptions {
                on_start: Some(Box::new(move |host: Host| {
                    let window = Arc::new(SystemWindow::default());
                    window.attach(host.clone());
                    let waker = host.clone();
                    started_ui.attach(Arc::new(move || waker.wake()));
                    let stand = Stand {
                        host,
                        window,
                        jobs,
                        place,
                        ui: started_ui,
                    };
                    std::thread::spawn(move || tell.send(check_and_close(&stand)));
                })),
                on_moved: Some(Box::new(move |x, y| moved.moved(x, y))),
                on_resized: Some(Box::new(move |width, height| {
                    resized.resized(width, height)
                })),
                on_wake: Some(Arc::new(move || {
                    ui.run();
                    let jobs = waiting.lock().unwrap_or_else(PoisonError::into_inner);
                    while let Ok(job) = jobs.try_recv() {
                        job();
                    }
                })),
                change_full_screen: os::change_full_screen(),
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
