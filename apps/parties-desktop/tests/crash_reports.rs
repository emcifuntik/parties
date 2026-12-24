//! The switch of the crash reports in the running client: what it does to
//! the reports of this process.
//!
//! There is one reporter in a process, so this file has one test. The
//! address the reports go to is a port of this machine nobody listens on.

mod support;

use std::net::TcpListener;
use std::path::Path;

use parties_crash::{Part, Program, Setup, given_up};
use parties_desktop::paths::DataDir;
use parties_desktop::services::fake::Fakes;
use parties_ui::Command;
use parties_ui::model::AppSwitch;
use support::{setup, soon, start, until};

fn waiting(folder: &Path) -> usize {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .filter(|entry| {
            entry
                .path()
                .extension()
                .is_some_and(|ending| ending == "report")
        })
        .count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_switch_of_the_window_is_the_switch_of_the_reports() {
    support::log_dir();
    let data = tempfile::tempdir().expect("a directory");
    let folder = DataDir::custom(data.path().to_owned()).crash_reports();
    let nobody = TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = nobody.local_addr().expect("its number").port();
    drop(nobody);
    // What a release does by itself: this build has no address.
    parties_crash::start(&Setup {
        program: Program::Client,
        version: "2.0.1",
        channel: "stable",
        dsn: Some(&format!("http://0a1b@127.0.0.1:{port}/1")),
        folder: folder.clone(),
        enabled: true,
    })
    .expect("started");

    let shell = start(setup(data.path(), false), &Fakes::new()).await;
    let model = shell.model();
    assert!(model.app().reports_crashes, "there is something to switch");
    assert!(model.app().is_on(AppSwitch::CrashReports), "on by itself");
    given_up(Part::VideoDecoder, ["NVDEC", "AV1"]);
    assert_eq!(waiting(&folder), 1);

    // Off, without a restart: what waited goes, and nothing new comes.
    model.dispatch(Command::SetAppSwitch(AppSwitch::CrashReports, false));
    until("the report is deleted", || waiting(&folder) == 0).await;
    given_up(Part::VideoDecoder, ["NVDEC", "H.264"]);
    assert_eq!(waiting(&folder), 0);

    // Moved to and fro, the last position counts.
    for on in [true, false, true, false, true] {
        model.dispatch(Command::SetAppSwitch(AppSwitch::CrashReports, on));
    }
    until("reports come again", || {
        given_up(Part::VideoEncoder, ["AMF", "H.264"]);
        waiting(&folder) == 1
    })
    .await;
    soon(shell.stop()).await;
}
