//! The metrics listener (`docs/rust-rewrite/06-server-design.md` section 9):
//! a few lines of HTTP/1.1 on a TCP socket, off unless `[metrics] listen`
//! is set, on a loopback address unless `allow_remote` says otherwise.
//!
//! | Request | Answer |
//! |---|---|
//! | `GET /metrics` | `200` and [`Server::metrics_text`]: the text format of Prometheus. No member's name, no address, nothing secret |
//! | `GET /health` | `200 ok` when the world answers within [`HEALTH_TIMEOUT`], `503` otherwise |
//! | Anything else | `404`, or `400` for what is not a request line |
//!
//! Every bound has a name: [`MAX_HTTP_CONNECTIONS`] at once (another waits
//! in the system's backlog), [`MAX_REQUEST_HEAD`] bytes of request,
//! [`HTTP_TIMEOUT`] for a whole exchange. Nothing of the request is logged.
//!
//! [`healthcheck`] is the client side, for `parties-server healthcheck`
//! (a container's health probe needs no other program).

use core::net::SocketAddr;
use core::time::Duration;
use std::io::{Read as _, Write as _};
use std::sync::Arc;

use parties_server::net::Server;
use parties_server::outcome::Outcome;
use thiserror::Error;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

/// Connections served at once.
pub const MAX_HTTP_CONNECTIONS: usize = 8;

/// The longest request head read: the request line and its headers.
pub const MAX_REQUEST_HEAD: usize = 2048;

/// How long one exchange may take, from accept to the last byte written.
pub const HTTP_TIMEOUT: Duration = Duration::from_secs(5);

/// How long the world may take to answer the health check.
pub const HEALTH_TIMEOUT: Duration = Duration::from_secs(2);

/// The longest answer [`healthcheck`] reads.
const MAX_HEALTH_ANSWER: u64 = 4096;

/// What a request asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// `GET /metrics`.
    Metrics,
    /// `GET /health`.
    Health,
    /// A request for something else.
    NotFound,
    /// Not a request line.
    BadRequest,
}

/// Reads the request line of `head`.
#[must_use]
pub fn route(head: &[u8]) -> Route {
    let line = head.split(|&byte| byte == b'\n').next().unwrap_or_default();
    let Ok(line) = core::str::from_utf8(line) else {
        return Route::BadRequest;
    };
    let mut parts = line.trim_end_matches('\r').split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Route::BadRequest;
    };
    if !version.starts_with("HTTP/1.") {
        return Route::BadRequest;
    }
    // The query string is not looked at.
    let path = target.split('?').next().unwrap_or_default();
    match (method, path) {
        ("GET", "/metrics") => Route::Metrics,
        ("GET", "/health") => Route::Health,
        _ => Route::NotFound,
    }
}

fn response(status: &str, content_type: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

/// Serves `listener` until the task is dropped.
pub async fn serve(listener: TcpListener, server: Arc<Server>) {
    let slots = Arc::new(Semaphore::new(MAX_HTTP_CONNECTIONS));
    let mut exchanges = JoinSet::new();
    loop {
        // Waiting for a slot first leaves further connections in the
        // system's backlog.
        let Ok(slot) = Arc::clone(&slots).acquire_owned().await else {
            return;
        };
        let accepted = tokio::select! {
            accepted = listener.accept() => accepted,
            Some(_) = exchanges.join_next(), if !exchanges.is_empty() => continue,
        };
        let Ok((stream, _)) = accepted else {
            continue;
        };
        let server = Arc::clone(&server);
        exchanges.spawn(async move {
            let _ = tokio::time::timeout(HTTP_TIMEOUT, exchange(stream, &server)).await;
            drop(slot);
        });
    }
}

async fn exchange(mut stream: TcpStream, server: &Server) {
    let mut head = Vec::with_capacity(256);
    let mut buffer = [0_u8; 512];
    while !head.windows(4).any(|window| window == b"\r\n\r\n") {
        let Ok(read) = stream.read(&mut buffer).await else {
            return;
        };
        if read == 0 {
            break;
        }
        head.extend_from_slice(buffer.get(..read).unwrap_or_default());
        if head.len() > MAX_REQUEST_HEAD {
            let _ = stream
                .write_all(&response(
                    "431 Request Header Fields Too Large",
                    "text/plain",
                    "",
                ))
                .await;
            return;
        }
    }
    let answer = match route(&head) {
        Route::Metrics => response(
            "200 OK",
            "text/plain; version=0.0.4; charset=utf-8",
            &server.metrics_text(),
        ),
        Route::Health => {
            let alive = tokio::time::timeout(
                HEALTH_TIMEOUT,
                server.with_world(|_, _| ((), Outcome::default())),
            )
            .await;
            if matches!(alive, Ok(Ok(()))) {
                response("200 OK", "text/plain", "ok\n")
            } else {
                response(
                    "503 Service Unavailable",
                    "text/plain",
                    "the world does not answer\n",
                )
            }
        }
        Route::NotFound => response("404 Not Found", "text/plain", ""),
        Route::BadRequest => response("400 Bad Request", "text/plain", ""),
    };
    let _ = stream.write_all(&answer).await;
    let _ = stream.shutdown().await;
}

/// Why the health check failed.
#[derive(Debug, Error)]
pub enum HealthError {
    /// `[metrics] listen` is not set: there is nothing to ask.
    #[error("[metrics] listen is not set: the server has no health endpoint")]
    NotConfigured,
    /// The listener could not be reached.
    #[error("{0}: {1}")]
    Unreachable(SocketAddr, std::io::Error),
    /// The answer was not `200`.
    #[error("the server answered: {0}")]
    Unhealthy(String),
}

/// Asks `address` for `/health`.
///
/// # Errors
///
/// A [`HealthError`].
pub fn healthcheck(address: SocketAddr, timeout: Duration) -> Result<(), HealthError> {
    let unreachable = |error| HealthError::Unreachable(address, error);
    let mut stream =
        std::net::TcpStream::connect_timeout(&address, timeout).map_err(unreachable)?;
    stream
        .set_read_timeout(Some(timeout))
        .map_err(unreachable)?;
    stream
        .set_write_timeout(Some(timeout))
        .map_err(unreachable)?;
    stream
        .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .map_err(unreachable)?;
    let mut answer = String::new();
    stream
        .take(MAX_HEALTH_ANSWER)
        .read_to_string(&mut answer)
        .map_err(unreachable)?;
    let status = answer.lines().next().unwrap_or_default();
    if status.starts_with("HTTP/1.1 200") {
        Ok(())
    } else {
        Err(HealthError::Unhealthy(status.chars().take(64).collect()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_routed_by_their_line() {
        assert_eq!(
            route(b"GET /metrics HTTP/1.1\r\nHost: x\r\n\r\n"),
            Route::Metrics
        );
        assert_eq!(route(b"GET /health?x=1 HTTP/1.0\r\n\r\n"), Route::Health);
        assert_eq!(route(b"POST /metrics HTTP/1.1\r\n\r\n"), Route::NotFound);
        assert_eq!(route(b"GET / HTTP/1.1\r\n\r\n"), Route::NotFound);
        assert_eq!(route(b"GET /metrics\r\n\r\n"), Route::BadRequest);
        assert_eq!(route(b"GET /metrics SPDY/3\r\n\r\n"), Route::BadRequest);
        assert_eq!(route(b"\xff\xfe\r\n"), Route::BadRequest);
        assert_eq!(route(b""), Route::BadRequest);
    }

    #[test]
    fn a_response_says_its_length() {
        let text = String::from_utf8(response("200 OK", "text/plain", "ok\n")).expect("text");
        assert!(text.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(text.contains("Content-Length: 3\r\n"));
        assert!(text.ends_with("\r\n\r\nok\n"));
    }
}
