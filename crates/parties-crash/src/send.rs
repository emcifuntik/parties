//! The way of a report to its receiver.

use std::fmt::Display;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

use crate::dsn::Dsn;
use crate::facts::Program;
use crate::report::SENDER;

/// How long a delivery may take, from the look for the address to the last
/// byte of the answer.
const TIMEOUT: Duration = Duration::from_secs(20);

/// What became of a delivery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Delivery {
    /// The receiver has the report.
    Done,
    /// The receiver will never take this report: it is not worth another try.
    Refused,
    /// There is no network, no answer, or the receiver is busy: later.
    Later,
}

/// Sends reports to one receiver.
///
/// Only over TLS, checked by the operating system, and only to the address
/// of the build: a redirect is not followed. The request says the name and
/// the version of this crate and the key of the project, and nothing else.
pub(crate) struct Sender {
    agent: Agent,
    dsn: Dsn,
    program: Program,
    /// A failure was told in this run.
    told: AtomicBool,
}

impl Sender {
    pub(crate) fn new(dsn: Dsn, program: Program) -> Self {
        let crypto = Arc::new(rustls::crypto::ring::default_provider());
        let tls = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .root_certs(RootCerts::PlatformVerifier)
            .unversioned_rustls_crypto_provider(crypto)
            .build();
        let agent = Agent::config_builder()
            .tls_config(tls)
            .max_redirects(0)
            .http_status_as_error(false)
            .user_agent(SENDER)
            .timeout_global(Some(TIMEOUT))
            .build()
            .new_agent();
        Self {
            agent,
            dsn,
            program,
            told: AtomicBool::new(false),
        }
    }

    /// Delivers one report. Blocks, for [`TIMEOUT`] at most.
    pub(crate) fn deliver(&self, report: &[u8]) -> Delivery {
        let key = self.dsn.key();
        let auth = format!("Sentry sentry_version=7, sentry_client={SENDER}, sentry_key={key}");
        let answer = self
            .agent
            .post(self.dsn.endpoint())
            .header("Content-Type", "application/x-sentry-envelope")
            .header("X-Sentry-Auth", auth)
            .send(report);
        match answer {
            Ok(answer) => {
                let delivery = of_status(answer.status().as_u16());
                if delivery == Delivery::Later {
                    self.tell(&answer.status());
                }
                delivery
            }
            Err(error) => {
                self.tell(&error);
                Delivery::Later
            }
        }
    }

    /// Says why a report waits. Whoever turned the reports of a server on
    /// has to learn that none arrives, once: a system without certificates
    /// never delivers any. A client without a network is nothing to tell.
    fn tell(&self, why: &dyn Display) {
        if self.program == Program::Server && !self.told.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                %why,
                "a crash report could not be delivered and waits; without the certificates \
                 of the system (package ca-certificates) none ever can be"
            );
        } else {
            tracing::debug!(%why, "a crash report could not be delivered and waits");
        }
    }
}

const fn of_status(status: u16) -> Delivery {
    match status {
        200..=299 => Delivery::Done,
        // Not understood, or too large: the same bytes are answered the same.
        400 | 413 | 422 => Delivery::Refused,
        // Busy or down; or the project is gone, the key is withdrawn or
        // something between the two answers: a report waits for a week.
        _ => Delivery::Later,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU32;

    use tracing::span::{Attributes, Id, Record};
    use tracing::{Event, Level, Metadata, Subscriber};

    use super::*;

    #[test]
    fn an_answer_decides_whether_a_report_is_kept() {
        assert_eq!(of_status(200), Delivery::Done);
        assert_eq!(of_status(400), Delivery::Refused);
        assert_eq!(of_status(413), Delivery::Refused);
        for busy in [302, 403, 429, 500, 503] {
            assert_eq!(of_status(busy), Delivery::Later, "{busy}");
        }
    }

    /// Counts the warnings of one thread.
    struct Warnings(Arc<AtomicU32>);

    impl Subscriber for Warnings {
        fn enabled(&self, about: &Metadata<'_>) -> bool {
            *about.level() == Level::WARN
        }
        fn event(&self, _: &Event<'_>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
        fn new_span(&self, _: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }
        fn record(&self, _: &Id, _: &Record<'_>) {}
        fn record_follows_from(&self, _: &Id, _: &Id) {}
        fn enter(&self, _: &Id) {}
        fn exit(&self, _: &Id) {}
    }

    #[test]
    fn a_server_says_once_that_nothing_arrives() {
        // A port nobody listens on.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let port = listener.local_addr().expect("its number").port();
        drop(listener);
        let address = format!("http://0a1b@127.0.0.1:{port}/1");
        for (program, expected) in [(Program::Server, 1), (Program::Client, 0)] {
            let counted = Arc::new(AtomicU32::new(0));
            let sender = Sender::new(Dsn::parse(&address).expect("an address"), program);
            tracing::subscriber::with_default(Warnings(Arc::clone(&counted)), || {
                for _ in 0..2 {
                    assert_eq!(sender.deliver(b"x"), Delivery::Later);
                }
            });
            assert_eq!(counted.load(Ordering::Relaxed), expected, "{program:?}");
        }
    }
}
