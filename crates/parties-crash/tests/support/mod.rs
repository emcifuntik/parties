//! A receiver of reports on the loopback interface, and programs that crash:
//! this test program itself, started again.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The project of the tests.
const PROJECT: &str = "42";
/// The key of the tests: nobody else knows it.
const KEY: &str = "0a1b2c3d";
/// How long a test waits for something that comes at once.
const SOON: Duration = Duration::from_secs(15);

/// What the variables of a child say.
pub const SCENARIO: &str = "PARTIES_CRASH_TEST_SCENARIO";
pub const ADDRESS: &str = "PARTIES_CRASH_TEST_ADDRESS";
pub const FOLDER: &str = "PARTIES_CRASH_TEST_FOLDER";
/// What a report must not hold: the child puts it wherever it can.
pub const SECRET: &str = "PARTIES_CRASH_TEST_SECRET";
/// The secret itself.
pub const TOLD_TO_CHILDREN: &str = "Oksana of the Kitchen club, at eight tonight, alone!";

/// What a receiver does with a report.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Status(u16),
    /// Takes the connection and never says a word.
    Silence,
}

/// A delivery as it arrived.
#[derive(Clone, Debug)]
pub struct Arrived {
    pub head: String,
    pub body: String,
}

impl Arrived {
    /// The event in the envelope.
    pub fn event(&self) -> serde_json::Value {
        let event = self.body.lines().nth(2).expect("an event");
        serde_json::from_str(event).expect("JSON")
    }

    /// What happened, and the words with it.
    pub fn heading(&self) -> (String, String) {
        let event = self.event();
        let exception = &event["exception"]["values"][0];
        let text = |name: &str| exception[name].as_str().expect("a text").to_owned();
        (text("type"), text("value"))
    }
}

pub struct Receiver {
    port: u16,
    arrived: Arc<Mutex<Vec<Arrived>>>,
}

impl Receiver {
    pub fn new(answer: Answer) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let port = listener.local_addr().expect("its number").port();
        let arrived = Arc::new(Mutex::new(Vec::new()));
        let into = Arc::clone(&arrived);
        std::thread::spawn(move || {
            let mut silent = Vec::new();
            for stream in listener.incoming().flatten() {
                if answer == Answer::Silence {
                    silent.push(stream);
                } else if let Answer::Status(status) = answer {
                    into.lock().expect("the list").extend(take(stream, status));
                }
            }
        });
        Self { port, arrived }
    }

    pub fn address(&self) -> String {
        address(self.port)
    }

    pub fn arrived(&self) -> Vec<Arrived> {
        self.arrived.lock().expect("the list").clone()
    }

    /// The deliveries, once there are `count` of them.
    pub fn wait_for(&self, count: usize) -> Vec<Arrived> {
        let begun = Instant::now();
        while self.arrived().len() < count && begun.elapsed() < SOON {
            std::thread::sleep(Duration::from_millis(20));
        }
        let arrived = self.arrived();
        assert_eq!(arrived.len(), count, "{arrived:?}");
        arrived
    }
}

fn address(port: u16) -> String {
    format!("http://{KEY}@127.0.0.1:{port}/{PROJECT}")
}

/// The address of a receiver that is not there.
pub fn nobody() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    address(listener.local_addr().expect("its number").port())
}

fn take(stream: TcpStream, status: u16) -> Option<Arrived> {
    let mut reader = BufReader::new(stream);
    let mut head = String::new();
    while !head.ends_with("\r\n\r\n") {
        if reader.read_line(&mut head).ok()? == 0 {
            return None;
        }
    }
    let length = head
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, length)| length.trim().parse().ok())
        .expect("the length of a report");
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    let answer =
        format!("HTTP/1.1 {status} X\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}");
    reader.get_mut().write_all(answer.as_bytes()).ok()?;
    Some(Arrived {
        head,
        body: String::from_utf8(body).expect("text"),
    })
}

/// The folder and the address a series of starts shares.
pub struct Installation {
    _temp: tempfile::TempDir,
    pub folder: PathBuf,
}

impl Installation {
    pub fn new() -> Self {
        let temp = tempfile::tempdir().expect("a directory");
        let folder = temp.path().join("crash-reports");
        Self {
            _temp: temp,
            folder,
        }
    }

    /// Runs a scenario of `child` to its end.
    pub fn run(&self, scenario: &str, address: &str) -> ExitStatus {
        let program = std::env::current_exe().expect("this program");
        let output = Command::new(program)
            .args(["--exact", "child", "--nocapture", "--test-threads=1"])
            .env(SCENARIO, scenario)
            .env(ADDRESS, address)
            .env(FOLDER, &self.folder)
            .env(SECRET, TOLD_TO_CHILDREN)
            .output()
            .expect("the child runs");
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(!said.contains("SCENARIO FAILED"), "{scenario}: {said}");
        output.status
    }

    /// The record of the only run.
    #[cfg(target_arch = "x86_64")]
    pub fn record(&self) -> String {
        let entries = std::fs::read_dir(&self.folder)
            .expect("the folder")
            .flatten();
        let mut records = entries
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ending| ending == "run"));
        let record = records.next().expect("a record");
        std::fs::read_to_string(record).expect("text")
    }

    /// The reports that wait in the folder.
    pub fn waiting(&self) -> usize {
        files(&self.folder, "report")
    }
}

/// The files of a folder with an ending.
pub fn files(folder: &Path, ending: &str) -> usize {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .filter(|entry| {
            entry
                .path()
                .extension()
                .is_some_and(|found| found == ending)
        })
        .count()
}

/// Waits until `done`, in a child.
pub fn wait_until(done: impl Fn() -> bool) {
    let begun = Instant::now();
    while !done() {
        assert!(begun.elapsed() < SOON, "SCENARIO FAILED: it did not come");
        std::thread::sleep(Duration::from_millis(20));
    }
}
