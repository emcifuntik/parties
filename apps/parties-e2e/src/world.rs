//! What a run has: the server, the clients, the report, and what the
//! scenarios before found out.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::client::{Client, Fault, Res, Start};
use crate::proc::{self, Proc};
use crate::report::Report;

/// The programs under test.
#[derive(Clone, Debug)]
pub struct Programs {
    pub client: PathBuf,
    pub server: PathBuf,
}

/// The running server.
#[derive(Debug)]
pub struct Server {
    proc: Proc,
    pub port: u16,
    /// The join code that makes the first member the owner.
    pub first_code: String,
}

impl Server {
    pub fn runs(&mut self) -> bool {
        self.proc.exited().is_none()
    }
}

/// A size of the window to audit the layout at, in logical pixels: the
/// window is asked for it times its scale factor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    /// The smallest the window says it takes.
    Minimum,
    Logical(u32, u32),
    Maximised,
}

impl Size {
    #[must_use]
    pub fn label(self) -> String {
        match self {
            Self::Minimum => "minimum".to_owned(),
            Self::Logical(width, height) => format!("{width}x{height}"),
            Self::Maximised => "maximised".to_owned(),
        }
    }
}

/// The sizes every screen is audited at.
pub const SIZES: [Size; 5] = [
    Size::Minimum,
    Size::Logical(1280, 720),
    Size::Logical(1600, 900),
    Size::Logical(2160, 1350),
    Size::Maximised,
];

/// How far right of the main monitor's left edge, in physical pixels, a
/// window of a client may reach: the border a maximised window has
/// beyond its monitor, and no more.
pub const MAIN_MONITOR_REACH: i64 = 16;

/// How far from the main monitor, in physical pixels, a window is put
/// that is moved onto the monitor to the left of it.
const SIDE_GAP: i32 = 240;

/// The size the window has between audits: the design's.
pub const HOME_SIZE: (u32, u32) = (1440, 900);

/// How often a server is started before the run gives up on it.
const SERVER_STARTS: usize = 3;

/// Whether `system` of a client's `app_state` says that its passkeys and
/// hardware keys are the driven ones, kept in memory.
#[must_use]
pub fn driven_authenticator(system: &Value) -> bool {
    system["authenticator"]["driven"] == true
}

/// What of the machine's devices a client may open, from `system` of its
/// `app_state`; `None` for a client that runs on virtual audio devices
/// and on test patterns, and says so.
#[must_use]
pub fn machine_devices(system: &Value) -> Option<String> {
    let devices = &system["devices"];
    if devices["audio"] == "virtual" && devices["video"] == "synthetic" {
        return None;
    }
    Some(format!(
        "does not say that it runs on virtual audio devices and on test patterns \
         (system.devices of app_state is {devices})"
    ))
}

/// The seed of the first credential the client that was started as the
/// `start`-th of the run makes: a row of eight for each start, so that no
/// two clients of a run share a secret, nor a client and the one that
/// ran on its data before it.
#[must_use]
pub const fn key_seed(start: u8) -> u8 {
    1 + (start % 31) * 8
}

/// What earlier scenarios found out and later ones use.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    /// The recovery phrase of client a's identity.
    pub phrase: Vec<String>,
    /// The fingerprint of client a's key, as Home shows it.
    pub fingerprint: String,
}

/// Everything a scenario works with.
#[derive(Debug)]
pub struct World {
    pub report: Report,
    pub programs: Programs,
    /// Scratch data of this run: the server's, the clients', files to
    /// attach.
    pub work: PathBuf,
    /// The folder the reports of all runs are in, for the list of what
    /// runs.
    reports: PathBuf,
    /// Where the first client's window opens.
    pub position: (i32, i32),
    /// Skip the sizes of the layout audit but the minimum and the home
    /// size: a quick run.
    pub quick: bool,
    pub server: Option<Server>,
    clients: BTreeMap<String, Arc<Client>>,
    /// How many clients were started so far.
    starts: u8,
    pub facts: Facts,
    /// Where a window is maximised or made to fill a screen, once it
    /// was looked for: see [`World::side_place`].
    side_place: Option<Option<(i32, i32)>>,
}

/// The names the two members of every scenario have: one in Cyrillic,
/// because names in other alphabets are where text breaks first.
pub const NAME_A: &str = "Мила Ross";
pub const NAME_B: &str = "Guest Bo";

impl World {
    #[must_use]
    pub fn new(
        report: Report,
        programs: Programs,
        reports: PathBuf,
        position: (i32, i32),
        quick: bool,
    ) -> Self {
        let work = report.dir().join("work");
        Self {
            report,
            programs,
            work,
            reports,
            position,
            quick,
            server: None,
            clients: BTreeMap::new(),
            starts: 0,
            facts: Facts::default(),
            side_place: None,
        }
    }

    /// The running server, started when there is none.
    ///
    /// # Errors
    ///
    /// When it does not start or prints no first join code.
    pub fn server(&mut self) -> Res<&Server> {
        if self.server.as_mut().is_none_or(|server| !server.runs()) {
            self.server = Some(self.start_server()?);
        }
        self.server
            .as_ref()
            .ok_or_else(|| Fault("no server".to_owned()))
    }

    /// Starts the server. Its port is one that was free a moment before:
    /// another run on this machine may take it in between, so a server
    /// that ends at once is started again on another port, a few times.
    fn start_server(&self) -> Res<Server> {
        let mut last = Fault("the server was not started".to_owned());
        for _ in 0..SERVER_STARTS {
            match self.start_server_once() {
                Ok(server) => return Ok(server),
                Err(fault) => last = fault,
            }
        }
        Err(last)
    }

    fn start_server_once(&self) -> Res<Server> {
        let data = self.work.join("server");
        std::fs::create_dir_all(&data)?;
        let port = proc::free_udp_port()?;
        // Loopback only: no firewall question, nothing of the network.
        let config = data.join("server.toml");
        std::fs::write(
            &config,
            format!(
                "[listen]\naddresses = [\"127.0.0.1\"]\nport = {port}\n\n[public]\naddress = \"127.0.0.1\"\nport = {port}\n"
            ),
        )?;
        let args = [
            "--config".to_owned(),
            config.display().to_string(),
            "--data-dir".to_owned(),
            data.display().to_string(),
        ];
        let mut proc = Proc::start(
            "server",
            &self.programs.server,
            &args,
            &self.report.dir().join("server.log"),
        )?;
        proc::note(&self.reports, &proc);
        let code_file = data.join("first-join-code.txt");
        let deadline = Instant::now() + Duration::from_secs(30);
        let first_code = loop {
            if let Some(status) = proc.exited() {
                return Err(format!("the server ended at once ({status}); see server.log").into());
            }
            if let Some(code) = std::fs::read_to_string(&code_file)
                .ok()
                .and_then(|text| join_code(&text))
            {
                break code;
            }
            if Instant::now() >= deadline {
                return Err(
                    "the server wrote no first join code within 30 s; see server.log".into(),
                );
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        Ok(Server {
            proc,
            port,
            first_code,
        })
    }

    /// The client named `name` ("a", "b", ...), started when it does not
    /// run.
    ///
    /// # Errors
    ///
    /// When it does not start.
    pub fn client(&mut self, name: &str) -> Res<Arc<Client>> {
        if let Some(client) = self.clients.get(name).filter(|client| client.runs()) {
            return Ok(Arc::clone(client));
        }
        self.start_client(name, None)
    }

    /// Every client that runs.
    #[must_use]
    pub fn clients(&self) -> Vec<Arc<Client>> {
        self.clients
            .values()
            .filter(|client| client.runs())
            .cloned()
            .collect()
    }

    /// Where the data of the client named `name` is kept.
    #[must_use]
    pub fn data_dir(&self, name: &str) -> PathBuf {
        self.work.join(format!("client-{name}"))
    }

    /// Starts the client named `name`, with a join link when the system
    /// would pass one.
    ///
    /// # Errors
    ///
    /// When it does not start.
    pub fn start_client(&mut self, name: &str, link: Option<&str>) -> Res<Arc<Client>> {
        // Where no monitor is, each window a little beside the last. On
        // a monitor that was asked for they share the place: beside it
        // may be the main one.
        let slot = i32::from(name.bytes().next().unwrap_or(b'a').saturating_sub(b'a') % 8);
        let position = if self.position.0 < -20_000 {
            (self.position.0 + slot * 400, self.position.1)
        } else {
            self.position
        };
        let data_dir = self.data_dir(name);
        let client = Client::start(&Start {
            name,
            program: &self.programs.client,
            data_dir: &data_dir,
            position,
            link,
            log: &self.report.dir().join(format!("client-{name}.log")),
            shots: &self.report.dir().join("shots"),
            sheets: &self.report.dir().join("sheets"),
        })?;
        client.with_proc(|proc| proc::note(&self.reports, proc));
        // A client that would let a window onto the main monitor is not
        // driven at all.
        if cfg!(windows) && !client.fence()?.is_some_and(|(windows, ..)| windows > 0) {
            return Err(format!(
                "client {name} has no fence around the main monitor at {position:?}: it is not driven"
            )
            .into());
        }
        // Nor is one whose passkeys and hardware keys are the system's: a
        // press on "Passkey" would open the system's dialog on the screen
        // of the person at this machine and wait for their touch.
        let system = client.state()?.system;
        if !driven_authenticator(&system) {
            return Err(format!(
                "client {name} does not say that its passkeys and hardware keys are kept in memory \
                 (system.authenticator.driven of app_state is {}): it is not driven",
                system["authenticator"]["driven"]
            )
            .into());
        }
        // Nor one that may open a microphone, speakers, a screen or a
        // camera of the machine.
        if let Some(open) = machine_devices(&system) {
            return Err(format!("client {name} {open}: it is not driven").into());
        }
        // Its new credentials get secrets of their own, so that two
        // clients of a run never make the same identity.
        client.authenticator(&json!({ "action": "next_seed", "seed": key_seed(self.starts) }))?;
        self.starts = self.starts.wrapping_add(1);
        // Somebody looks at the window that is driven: what a person
        // sees there counts as seen.
        client.attend(true)?;
        let client = Arc::new(client);
        self.clients.insert(name.to_owned(), Arc::clone(&client));
        Ok(client)
    }

    /// A second start of the program on the data of client `name`, with a
    /// join link: what the system does when a link is opened while the
    /// client runs. It hands the link over and ends.
    ///
    /// # Errors
    ///
    /// When the second start does not end cleanly.
    pub fn open_link(&self, name: &str, link: &str) -> Res<()> {
        // Without the client that takes the link over, the second start
        // would be a client of its own, with a window and with the
        // services of the system: it is not made.
        if !self.clients.get(name).is_some_and(|client| client.runs()) {
            return Err(
                format!("client {name} does not run: no second start hands a link to it").into(),
            );
        }
        let mut args = crate::client::arguments(&self.data_dir(name), self.position);
        // The second start opens no window: it only passes the link on.
        args.retain(|arg| arg != "--mcp");
        args.push(link.to_owned());
        proc::run(&self.programs.client, &args, Duration::from_secs(20))?;
        Ok(())
    }

    /// Ends the client named `name` and forgets it. Its data stays.
    pub fn stop_client(&mut self, name: &str) {
        self.clients.remove(name);
    }

    /// A place for the window of `client` on the monitor to the left of
    /// the main one, where it lies wholly: its top left corner in
    /// physical pixels. `None` when there is no such monitor.
    ///
    /// The windows of a run are where no monitor is. A window that is
    /// maximised or made to fill a screen from there lands on the main
    /// monitor, where the person at this machine works: so it is moved
    /// here first, and home again afterwards.
    pub fn side_place(&mut self, client: &Client) -> Option<(i32, i32)> {
        if let Some(place) = self.side_place {
            return place;
        }
        let mut found = None;
        if let Ok((_, _, width, height)) = client.place()
            && let (Ok(width), Ok(height)) = (i32::try_from(width), i32::try_from(height))
        {
            let x = -width - SIDE_GAP;
            for y in [200, 60, -900, 900, -1800, 1800] {
                let corners = [
                    (x, y),
                    (x + width, y),
                    (x, y + height),
                    (x + width, y + height),
                ];
                if corners
                    .iter()
                    .all(|(x, y)| client.point_on_screen(*x, *y).unwrap_or(false))
                {
                    found = Some((x, y));
                    break;
                }
            }
        }
        self.side_place = Some(found);
        found
    }

    /// A file in the scratch folder with these bytes, for a scenario to
    /// attach or to choose.
    ///
    /// # Errors
    ///
    /// When it cannot be written.
    pub fn scratch_file(&self, name: &str, bytes: &[u8]) -> Res<PathBuf> {
        let folder = self.work.join("files");
        std::fs::create_dir_all(&folder)?;
        let path = folder.join(name);
        std::fs::write(&path, bytes)?;
        Ok(path)
    }

    /// Ends everything this run started.
    pub fn shut_down(&mut self) {
        self.clients.clear();
        self.server = None;
        proc::forget(&self.reports);
    }
}

/// The join code in what the server wrote for its first owner: the one
/// line that is a single word of the code's alphabet and length.
fn join_code(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| {
            line.len() >= 24
                && line.chars().all(|character| {
                    character.is_ascii_alphanumeric() || character == '-' || character == '_'
                })
        })
        .map(str::to_owned)
}

/// The file a scenario's fault is illustrated with: a picture of every
/// window, its tree and its state.
pub fn snapshot(world: &World, label: &str) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for client in world.clients() {
        if let Ok(path) = client.shot(&format!("{label}-fault")) {
            let base = path.with_extension("");
            if let Ok(layout) = client.layout() {
                let tree = PathBuf::from(format!("{}-tree.txt", base.display()));
                if std::fs::write(&tree, layout.outline()).is_ok() {
                    files.push(tree);
                }
            }
            if let Ok(state) = client.state() {
                let file = PathBuf::from(format!("{}-state.json", base.display()));
                let text = serde_json::to_string_pretty(&serde_json::json!({
                    "state": state.state, "system": state.system, "window": state.window,
                }))
                .unwrap_or_default();
                if std::fs::write(&file, text).is_ok() {
                    files.push(file);
                }
            }
            files.push(path);
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_client_that_says_its_keys_are_in_memory_is_driven() {
        assert!(driven_authenticator(&json!({
            "authenticator": { "driven": true, "credentials": [] }
        })));
        // A client built before the driven authenticator says nothing,
        // and one that says anything else is not believed either.
        assert!(!driven_authenticator(&json!({ "clipboard": null })));
        assert!(!driven_authenticator(&json!({ "authenticator": null })));
        assert!(!driven_authenticator(
            &json!({ "authenticator": { "driven": false } })
        ));
        assert!(!driven_authenticator(
            &json!({ "authenticator": { "driven": "yes" } })
        ));
        assert!(!driven_authenticator(&Value::Null));
    }

    #[test]
    fn only_a_client_on_virtual_devices_is_driven() {
        assert_eq!(
            machine_devices(&json!({
                "devices": { "audio": "virtual", "video": "synthetic", "capture": null }
            })),
            None
        );
        for devices in [
            json!({ "audio": "system", "video": "synthetic" }),
            json!({ "audio": "speakers", "video": "synthetic" }),
            json!({ "audio": "virtual", "video": "system" }),
            json!({ "audio": "virtual", "video": "custom" }),
            Value::Null,
        ] {
            let said = machine_devices(&json!({ "devices": devices })).expect("refused");
            assert!(said.contains("system.devices"), "{said}");
        }
        // A client built before it said anything about its devices.
        assert!(machine_devices(&json!({ "clipboard": null })).is_some());
    }

    #[test]
    fn every_start_of_a_client_gets_seeds_of_its_own() {
        let seeds: Vec<u8> = (0..31).map(key_seed).collect();
        for (index, seed) in seeds.iter().enumerate() {
            // Eight credentials of one start never reach the next start's.
            assert!(
                seeds
                    .iter()
                    .skip(index + 1)
                    .all(|other| other.abs_diff(*seed) >= 8)
            );
        }
        assert_eq!(key_seed(0), 1);
        assert!(seeds.iter().all(|seed| *seed <= 247));
    }

    #[test]
    fn the_first_join_code_is_found_in_what_the_server_wrote() {
        let text = "This server has no owner yet. Whoever joins with this join code becomes its owner:\n\n\
                    EX8AAAFtBxWNFHIQ6hNKOPEq3ibqR429LenWfQgAyZD-\n\n\
                    Paste it into \"Add a party\" in Parties. It works once.\n";
        assert_eq!(
            join_code(text).as_deref(),
            Some("EX8AAAFtBxWNFHIQ6hNKOPEq3ibqR429LenWfQgAyZD-")
        );
        assert_eq!(join_code("no code here\n"), None);
    }

    #[test]
    fn the_sizes_have_names() {
        let labels: Vec<String> = SIZES.iter().map(|size| size.label()).collect();
        assert_eq!(
            labels,
            ["minimum", "1280x720", "1600x900", "2160x1350", "maximised"]
        );
    }
}
