//! The server under test: a real `parties-server` process on loopback, in a
//! temporary directory that is removed at the end.

use core::net::SocketAddr;
use core::time::Duration;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use parties_identity::JoinLink;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

use crate::usage::{self, Process, Usage};

/// The variables the server reads; the environment of whoever runs this
/// must not change what is measured.
const ENVIRONMENT: [&str; 7] = [
    "PARTIES_PORT",
    "PARTIES_PUBLIC_ADDRESS",
    "PARTIES_PUBLIC_PORT",
    "PARTIES_DATA_DIR",
    "PARTIES_OWNER_KEY",
    "PARTIES_LOG_LEVEL",
    "PARTIES_METRICS_LISTEN",
];

/// How the server is started.
pub struct Options {
    /// The executable.
    pub executable: PathBuf,
    /// The UDP port, and the TCP port of the metrics.
    pub port: u16,
    /// Worker threads of its runtime.
    pub threads: usize,
    /// `[ceilings] max_connections`.
    pub max_connections: u32,
}

/// A running server. Dropping it stops the process and removes its files.
pub struct Server {
    child: Child,
    directory: PathBuf,
    pub address: SocketAddr,
    metrics: SocketAddr,
    /// The code its first start printed: the hash of its key, and the secret
    /// that makes the owner.
    pub first_code: JoinLink,
}

impl Server {
    pub async fn start(options: &Options) -> Result<Self, String> {
        let directory = std::env::temp_dir().join(format!("parties-load-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
        let address = SocketAddr::from(([127, 0, 0, 1], options.port));
        // The clients are on many loopback addresses; the server listens on
        // one.
        let config = directory.join("server.toml");
        let text = format!(
            "[listen]\naddresses = [\"127.0.0.1\"]\nport = {port}\n\n\
             [public]\naddress = \"127.0.0.1\"\n\n\
             [storage]\ndata_dir = '{data}'\n\n\
             [backup]\ninterval_hours = 0\n\n\
             [ceilings]\nmax_connections = {connections}\n\
             max_new_identities_per_address = 0\n\n\
             [metrics]\nlisten = \"127.0.0.1:{port}\"\n",
            port = options.port,
            connections = options.max_connections,
            data = directory.join("data").display(),
        );
        std::fs::write(&config, text).map_err(|error| error.to_string())?;
        let log =
            |name| std::fs::File::create(directory.join(name)).map_err(|error| error.to_string());
        let mut command = Command::new(&options.executable);
        command
            .arg("--config")
            .arg(&config)
            .env("TOKIO_WORKER_THREADS", options.threads.to_string())
            .stdin(Stdio::null())
            .stdout(log("out.log")?)
            .stderr(log("err.log")?);
        for name in ENVIRONMENT {
            command.env_remove(name);
        }
        background(&mut command);
        let child = command
            .spawn()
            .map_err(|error| format!("{}: {error}", options.executable.display()))?;

        // From here on, dropping it stops the process.
        let mut starting = Starting(Some(child), directory);
        let code_file = starting.1.join("data").join("first-join-code.txt");
        for _ in 0..300 {
            if let Some(Ok(Some(status))) = starting.0.as_mut().map(Child::try_wait) {
                return Err(format!(
                    "the server ended ({status}): {}",
                    tail(&starting.1)
                ));
            }
            if get(address, "/health").await.is_ok()
                && let Some(first_code) = read_code(&code_file)
            {
                let child = starting.0.take().ok_or("no process")?;
                let directory = core::mem::take(&mut starting.1);
                return Ok(Self {
                    child,
                    directory,
                    address,
                    metrics: address,
                    first_code,
                });
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err(format!("the server did not start: {}", tail(&starting.1)))
    }

    /// What the process has used, or `None` when it has ended.
    pub fn usage(&mut self) -> Option<Usage> {
        if !self.runs() {
            return None;
        }
        usage::read(&Process::Child(&self.child))
    }

    pub fn runs(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// The server's own counters by name with labels.
    pub async fn metrics(&self) -> Result<Metrics, String> {
        let text = get(self.metrics, "/metrics").await?;
        Ok(Metrics(
            text.lines()
                .filter(|line| !line.starts_with('#'))
                .filter_map(|line| {
                    let (name, value) = line.rsplit_once(' ')?;
                    Some((name.to_owned(), value.parse().ok()?))
                })
                .collect(),
        ))
    }

    /// The warnings and errors in its log: how many, and the first ones.
    pub fn complaints(&self) -> (usize, Vec<String>) {
        let mut all = Vec::new();
        for name in ["out.log", "err.log"] {
            let bytes = std::fs::read(self.directory.join(name)).unwrap_or_default();
            all.extend(
                String::from_utf8_lossy(&bytes)
                    .lines()
                    .filter(|line| {
                        line.contains("WARN") || line.contains("ERROR") || line.contains("panicked")
                    })
                    .map(str::to_owned),
            );
        }
        let count = all.len();
        all.truncate(5);
        (count, all)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

/// A server that does not answer yet, stopped when it never does.
struct Starting(Option<Child>, PathBuf);

impl Drop for Starting {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_dir_all(&self.1);
        }
    }
}

/// The counters and gauges of `/metrics`.
#[derive(Clone, Debug, Default)]
pub struct Metrics(BTreeMap<String, f64>);

impl Metrics {
    pub fn get(&self, name: &str) -> f64 {
        self.0.get(name).copied().unwrap_or(0.0)
    }

    /// The counters called `name`, with their labels, that grew since
    /// `before`.
    pub fn grown(&self, before: &Self, name: &str) -> String {
        let grown: Vec<String> = self
            .0
            .iter()
            .filter(|(key, _)| key.split('{').next() == Some(name))
            .filter_map(|(key, value)| {
                let more = value - before.get(key);
                let label = key.split_once('{').map_or("", |(_, labels)| labels);
                let label = label.trim_end_matches('}').replace('"', "");
                (more > 0.0).then(|| format!("{label} {more}"))
            })
            .collect();
        if grown.is_empty() {
            "none".to_owned()
        } else {
            grown.join(", ")
        }
    }
}

/// Below-normal priority and no window: whoever uses the machine comes
/// first.
fn background(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x4000;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(BELOW_NORMAL_PRIORITY_CLASS | CREATE_NO_WINDOW);
    }
    // Elsewhere a child has the niceness of this program: `nice -n 10`.
    #[cfg(not(windows))]
    let _ = command;
}

fn read_code(file: &Path) -> Option<JoinLink> {
    let text = std::fs::read_to_string(file).ok()?;
    text.split_whitespace()
        .find_map(|word| JoinLink::parse_code(word).ok())
}

/// The end of what the server wrote, for an error message.
fn tail(directory: &Path) -> String {
    let mut text = String::new();
    for name in ["out.log", "err.log"] {
        let bytes = std::fs::read(directory.join(name)).unwrap_or_default();
        text.push_str(&String::from_utf8_lossy(&bytes));
    }
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(5)..].join("\n")
}

/// The body of an HTTP answer with status 200.
async fn get(address: SocketAddr, path: &str) -> Result<String, String> {
    let exchange = async {
        let mut stream = TcpStream::connect(address).await?;
        stream
            .write_all(
                format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                    .as_bytes(),
            )
            .await?;
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await?;
        std::io::Result::Ok(answer)
    };
    let answer = tokio::time::timeout(Duration::from_secs(5), exchange)
        .await
        .map_err(|_| format!("no answer to {path}"))?
        .map_err(|error| error.to_string())?;
    match answer.split_once("\r\n\r\n") {
        Some((head, body)) if head.split(' ').nth(1) == Some("200") => Ok(body.to_owned()),
        _ => Err(format!("{path} was not answered with 200")),
    }
}
