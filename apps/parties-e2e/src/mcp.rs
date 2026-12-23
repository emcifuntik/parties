//! The MCP endpoint of a client, as this program calls it.
//!
//! A client started with `--mcp` serves MCP over streamable HTTP on
//! `127.0.0.1`, behind a bearer token it writes to a discovery file
//! (`%LOCALAPPDATA%\lurq\mcp\<pid>.json` on Windows). A call is one HTTP
//! request with a JSON-RPC message, and its answer is either a JSON body
//! or a short stream of server-sent events that ends with the result.
//!
//! That is little enough to write out: one connection per call, HTTP/1.1
//! with `Connection: close`, and nothing kept between calls but the id of
//! the session. No TLS, no redirects, no pooling: the other end is a
//! process this program started on the same machine. A connection the
//! system has no port for at the moment is tried again ([`connect`]).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// The longest an answer is waited for. `frames_sheet` waits for its
/// frames inside the call, at most a minute.
const CALL_TIMEOUT: Duration = Duration::from_secs(90);
/// The largest answer that is read: a screenshot of a large window as
/// base64, with room.
const MAX_ANSWER: usize = 256 * 1024 * 1024;
/// The version of MCP this program speaks.
const PROTOCOL: &str = "2025-06-18";

/// Why a call failed.
#[derive(Debug, thiserror::Error)]
pub enum McpError {
    /// The discovery file is not there or not what it should be.
    #[error("the discovery file {path}: {reason}")]
    Discovery { path: PathBuf, reason: String },
    /// The connection.
    #[error("the connection to the client: {0}")]
    Io(#[from] std::io::Error),
    /// An answer that is not HTTP, not JSON-RPC, or not what was asked.
    #[error("an unexpected answer: {0}")]
    Protocol(String),
    /// The server no longer knows the session.
    #[error("the session with the client ended")]
    SessionGone,
    /// The tool said no.
    #[error("{tool}: {message}")]
    Tool { tool: String, message: String },
}

/// What a client says about its endpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Discovery {
    pub address: SocketAddr,
    /// The path of the endpoint: `/mcp`.
    pub path: String,
    pub token: String,
}

impl Discovery {
    /// Where the client with `pid` writes its discovery file.
    #[must_use]
    pub fn file_of(pid: u32) -> Option<PathBuf> {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("XDG_RUNTIME_DIR")
                    .or_else(|| std::env::var_os("TMPDIR"))
                    .map(PathBuf::from)
            })?;
        Some(base.join("lurq").join("mcp").join(format!("{pid}.json")))
    }

    /// Reads a discovery file.
    ///
    /// # Errors
    ///
    /// [`McpError::Discovery`].
    pub fn read(path: &Path) -> Result<Self, McpError> {
        let wrong = |reason: String| McpError::Discovery {
            path: path.to_path_buf(),
            reason,
        };
        let text = std::fs::read_to_string(path).map_err(|error| wrong(error.to_string()))?;
        Self::parse(&text).map_err(wrong)
    }

    fn parse(text: &str) -> Result<Self, String> {
        let value: Value = serde_json::from_str(text).map_err(|error| error.to_string())?;
        let url = value["url"].as_str().ok_or("no url")?;
        let token = value["token"].as_str().ok_or("no token")?;
        let rest = url
            .strip_prefix("http://")
            .ok_or("the url is not plain http")?;
        let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
        let address: SocketAddr = host.parse().map_err(|_| "the url names no address")?;
        if !address.ip().is_loopback() {
            return Err("the endpoint is not on this machine".to_owned());
        }
        Ok(Self {
            address,
            path: format!("/{path}"),
            token: token.to_owned(),
        })
    }
}

/// What a tool answered.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Answer {
    /// Its text blocks, joined.
    pub text: String,
    /// Its picture, decoded: a PNG.
    pub image: Option<Vec<u8>>,
}

impl Answer {
    /// The text as JSON.
    ///
    /// # Errors
    ///
    /// [`McpError::Protocol`] when it is not JSON.
    pub fn json(&self) -> Result<Value, McpError> {
        serde_json::from_str(&self.text)
            .map_err(|error| McpError::Protocol(format!("not JSON ({error}): {}", self.text)))
    }
}

/// A session with one client.
#[derive(Debug)]
pub struct Mcp {
    discovery: Discovery,
    session: Option<String>,
    next_id: u64,
}

impl Mcp {
    /// Opens a session.
    ///
    /// # Errors
    ///
    /// What the first two messages failed with.
    pub fn connect(discovery: Discovery) -> Result<Self, McpError> {
        let mut mcp = Self {
            discovery,
            session: None,
            next_id: 1,
        };
        mcp.initialize()?;
        Ok(mcp)
    }

    /// Begins a session: the first two messages of the protocol.
    fn initialize(&mut self) -> Result<(), McpError> {
        self.session = None;
        let (answer, session) = self.post(&json!({
            "jsonrpc": "2.0",
            "id": 0,
            "method": "initialize",
            "params": {
                "protocolVersion": PROTOCOL,
                "capabilities": {},
                "clientInfo": { "name": "parties-e2e", "version": env!("CARGO_PKG_VERSION") },
            },
        }))?;
        if answer
            .as_ref()
            .is_none_or(|answer| answer.get("result").is_none())
        {
            return Err(McpError::Protocol(format!(
                "initialize was not answered: {answer:?}"
            )));
        }
        self.session = session;
        self.post(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))?;
        Ok(())
    }

    /// Calls a tool.
    ///
    /// # Errors
    ///
    /// [`McpError::Tool`] when the tool refuses; the others when the call
    /// itself fails.
    pub fn call(&mut self, tool: &str, arguments: Value) -> Result<Answer, McpError> {
        let id = self.next_id;
        self.next_id += 1;
        let message = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": tool, "arguments": arguments },
        });
        let (answer, _) = match self.post(&message) {
            // The server forgets a session nobody used for a while: begin
            // another and ask again.
            Err(McpError::SessionGone) => {
                self.initialize()?;
                self.post(&message)?
            }
            other => other?,
        };
        let answer = answer.ok_or_else(|| McpError::Protocol(format!("{tool}: no answer")))?;
        if let Some(error) = answer.get("error") {
            return Err(McpError::Tool {
                tool: tool.to_owned(),
                message: error["message"].as_str().unwrap_or("refused").to_owned(),
            });
        }
        let result = &answer["result"];
        let mut out = Answer::default();
        for block in result["content"].as_array().into_iter().flatten() {
            match block["type"].as_str() {
                Some("text") => {
                    if !out.text.is_empty() {
                        out.text.push('\n');
                    }
                    out.text
                        .push_str(block["text"].as_str().unwrap_or_default());
                }
                Some("image") => {
                    let data = block["data"].as_str().unwrap_or_default();
                    out.image = Some(base64_decode(data).ok_or_else(|| {
                        McpError::Protocol(format!("{tool}: a picture that is not base64"))
                    })?);
                }
                _ => {}
            }
        }
        if result["isError"].as_bool() == Some(true) {
            return Err(McpError::Tool {
                tool: tool.to_owned(),
                message: out.text,
            });
        }
        Ok(out)
    }

    /// One request: the JSON-RPC answer, when there is one, and the id of
    /// the session the server named.
    fn post(&self, message: &Value) -> Result<(Option<Value>, Option<String>), McpError> {
        let body = message.to_string();
        let mut stream = connect(&self.discovery.address)?;
        stream.set_read_timeout(Some(CALL_TIMEOUT))?;
        stream.set_write_timeout(Some(Duration::from_secs(10)))?;
        let mut request = format!(
            "POST {} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\n\
             Content-Type: application/json\r\nAccept: application/json, text/event-stream\r\n\
             MCP-Protocol-Version: {PROTOCOL}\r\nConnection: close\r\nContent-Length: {}\r\n",
            self.discovery.path,
            self.discovery.address,
            self.discovery.token,
            body.len(),
        );
        if let Some(session) = &self.session {
            request.push_str(&format!("Mcp-Session-Id: {session}\r\n"));
        }
        request.push_str("\r\n");
        stream.write_all(request.as_bytes())?;
        stream.write_all(body.as_bytes())?;
        stream.flush()?;
        let response = read_response(&mut BufReader::new(stream), Instant::now() + CALL_TIMEOUT)?;
        if response.status == 404 && self.session.is_some() {
            return Err(McpError::SessionGone);
        }
        if !(200..300).contains(&response.status) {
            return Err(McpError::Protocol(format!(
                "HTTP {}: {}",
                response.status,
                String::from_utf8_lossy(&response.body)
            )));
        }
        let text = String::from_utf8_lossy(&response.body);
        let answer = if response
            .header("content-type")
            .is_some_and(|kind| kind.contains("event-stream"))
        {
            last_event(&text)
        } else if text.trim().is_empty() {
            None
        } else {
            Some(
                serde_json::from_str(&text)
                    .map_err(|error| McpError::Protocol(format!("not JSON: {error}")))?,
            )
        };
        Ok((answer, response.header("mcp-session-id").map(str::to_owned)))
    }
}

/// How often a connection is tried again when the system has no port
/// for it, and how long after the last try.
const CONNECT_TRIES: u32 = 100;
const CONNECT_AGAIN_AFTER: Duration = Duration::from_millis(100);

/// Whether a connection failed because the system had no port to make it
/// from. Every call is a connection of its own, and a port that was used
/// stays taken for a while after: several runs at once, each with tens
/// of calls a second, can use up the ports of the machine for a moment.
fn no_port(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::AddrInUse | std::io::ErrorKind::AddrNotAvailable
    )
}

/// A connection to the endpoint. When the system has no port for it at
/// the moment, it is tried again for a while: nothing was sent yet, so
/// trying again repeats nothing.
fn connect(address: &SocketAddr) -> std::io::Result<TcpStream> {
    let mut tries = 0;
    loop {
        match TcpStream::connect_timeout(address, Duration::from_secs(5)) {
            Err(error) if no_port(&error) && tries < CONNECT_TRIES => {
                tries += 1;
                crate::timing::waited("a port to call a client from", CONNECT_AGAIN_AFTER);
                std::thread::sleep(CONNECT_AGAIN_AFTER);
            }
            other => return other,
        }
    }
}

/// The last message of a stream of server-sent events that is an answer:
/// a JSON-RPC message with a result or an error.
fn last_event(text: &str) -> Option<Value> {
    let mut answer = None;
    let mut data = String::new();
    for line in text.lines().chain([""]) {
        if let Some(rest) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(rest.strip_prefix(' ').unwrap_or(rest));
        } else if line.is_empty() && !data.is_empty() {
            if let Ok(value) = serde_json::from_str::<Value>(&data)
                && (value.get("result").is_some() || value.get("error").is_some())
            {
                answer = Some(value);
            }
            data.clear();
        }
    }
    answer
}

struct Response {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Response {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

fn protocol(reason: &str) -> McpError {
    McpError::Protocol(reason.to_owned())
}

/// Reads one HTTP/1.1 response: its body by its length, in chunks, or to
/// the end of the connection.
fn read_response(reader: &mut impl BufRead, deadline: Instant) -> Result<Response, McpError> {
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let status = line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| protocol("no status line"))?;
    let mut headers = Vec::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Err(protocol("the headers ended early"));
        }
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':') {
            headers.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
        }
        if headers.len() > 256 {
            return Err(protocol("too many headers"));
        }
    }
    let header = |name: &str| {
        headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    };
    let mut body = Vec::new();
    if header("transfer-encoding").is_some_and(|encoding| encoding.contains("chunked")) {
        loop {
            line.clear();
            if reader.read_line(&mut line)? == 0 {
                break;
            }
            let size = line.trim().split(';').next().unwrap_or_default();
            if size.is_empty() {
                continue;
            }
            let size = usize::from_str_radix(size, 16).map_err(|_| protocol("a bad chunk size"))?;
            if size == 0 {
                break;
            }
            if body.len() + size > MAX_ANSWER {
                return Err(protocol("the answer is too large"));
            }
            let start = body.len();
            body.resize(start + size, 0);
            reader.read_exact(&mut body[start..])?;
            if Instant::now() > deadline {
                return Err(protocol("the answer took too long"));
            }
        }
    } else if let Some(length) = header("content-length") {
        let length: usize = length.parse().map_err(|_| protocol("a bad length"))?;
        if length > MAX_ANSWER {
            return Err(protocol("the answer is too large"));
        }
        body.resize(length, 0);
        reader.read_exact(&mut body)?;
    } else {
        reader.take(MAX_ANSWER as u64).read_to_end(&mut body)?;
    }
    Ok(Response {
        status,
        headers,
        body,
    })
}

/// Standard base64 with padding, as MCP sends pictures. `None` for text
/// that is not base64.
#[must_use]
pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let mut buffer = 0_u32;
    let mut bits = 0_u32;
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\r' | b'\n' => continue,
            _ => return None,
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn only_a_missing_port_is_tried_again() {
        use std::io::{Error, ErrorKind};
        assert!(no_port(&Error::from(ErrorKind::AddrInUse)));
        assert!(no_port(&Error::from(ErrorKind::AddrNotAvailable)));
        // A client that is gone, or does not answer, is not asked again.
        assert!(!no_port(&Error::from(ErrorKind::ConnectionRefused)));
        assert!(!no_port(&Error::from(ErrorKind::TimedOut)));
    }

    #[test]
    fn a_discovery_file_names_a_loopback_endpoint() {
        let discovery = Discovery::parse(
            r#"{"version":1,"pid":7,"app":"parties","transport":"streamable-http",
                "port":4100,"url":"http://127.0.0.1:4100/mcp","token":"secret"}"#,
        )
        .unwrap();
        assert_eq!(discovery.address, "127.0.0.1:4100".parse().unwrap());
        assert_eq!(discovery.path, "/mcp");
        assert_eq!(discovery.token, "secret");
        // Another machine, another scheme and a file without a token are
        // not endpoints of a client this program started.
        for wrong in [
            r#"{"url":"http://192.0.2.1:4100/mcp","token":"t"}"#,
            r#"{"url":"https://127.0.0.1:4100/mcp","token":"t"}"#,
            r#"{"url":"http://127.0.0.1:4100/mcp"}"#,
            "not json",
        ] {
            assert!(Discovery::parse(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn base64_is_decoded_and_anything_else_refused() {
        assert_eq!(base64_decode("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(base64_decode("aGVsbG8h").unwrap(), b"hello!");
        assert_eq!(base64_decode("aA==").unwrap(), b"h");
        assert_eq!(base64_decode("").unwrap(), b"");
        assert_eq!(base64_decode("a GVs"), None);
    }

    fn response(text: &str) -> Response {
        let deadline = Instant::now() + Duration::from_secs(1);
        read_response(&mut Cursor::new(text.as_bytes().to_vec()), deadline).unwrap()
    }

    #[test]
    fn a_response_is_read_by_length_in_chunks_or_to_the_end() {
        let by_length = response(
            "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nMcp-Session-Id: abc\r\n\r\nhello, and more",
        );
        assert_eq!(by_length.status, 200);
        assert_eq!(by_length.body, b"hello");
        assert_eq!(by_length.header("mcp-session-id"), Some("abc"));
        let chunked = response(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nhel\r\n2;x=y\r\nlo\r\n0\r\n\r\n",
        );
        assert_eq!(chunked.body, b"hello");
        let to_the_end = response("HTTP/1.1 401 Unauthorized\r\n\r\nno token");
        assert_eq!(to_the_end.status, 401);
        assert_eq!(to_the_end.body, b"no token");
        let deadline = Instant::now() + Duration::from_secs(1);
        assert!(read_response(&mut Cursor::new(b"nonsense".to_vec()), deadline).is_err());
    }

    #[test]
    fn the_answer_of_an_event_stream_is_its_last_result() {
        let stream = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}\n\n\
                      : keep-alive\n\ndata: {\"jsonrpc\":\"2.0\",\"id\":3,\n\
                      data: \"result\":{\"ok\":true}}\n\n";
        let answer = last_event(stream).unwrap();
        assert_eq!(answer["id"], 3);
        assert_eq!(answer["result"]["ok"], true);
        assert_eq!(last_event(": nothing yet\n\n"), None);
    }
}
