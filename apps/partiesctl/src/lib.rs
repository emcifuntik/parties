//! `partiesctl`, the admin command-line client of Parties 2.0
//! (`docs/rust-rewrite/07-server-management.md` section 7).
//!
//! It is "a client that drives an `Engine`"
//! (`docs/rust-rewrite/08-client-design.md` section 1): it signs in to a
//! server over the network like any client, with an identity key, and
//! sends the same requests the window sends. There is no admin port and
//! no admin password; what a command may do is what the identity's roles
//! allow. It is for scripts and for servers without a desktop: every
//! management request of the protocol has a command.
//!
//! | Module | What it holds |
//! |---|---|
//! | [`cli`] | The grammar: arguments in, an [`Invocation`] out. A pure function |
//! | [`command`] | The plain value a command line stands for |
//! | [`values`], [`settings`], [`text`] | The values with a form of their own: a server link, permissions by name, settings by key, durations and instants; and text of a server made safe to print |
//! | [`identity`] | The key file of an identity |
//! | [`known`] | The servers trusted on first use |
//! | [`local`] | `--local`: the server's data directory and the local token in it |
//! | [`private_file`] | Files only this account may read; the server's own code |
//! | [`connect`] | Signing in, and whether the server's key is trusted |
//! | [`exec`] | Carrying a command out against the engine: one async function |
//! | [`output`] | The plain value a command produces |
//! | [`render`] | Tables and JSON: pure functions of an [`Output`] |
//! | [`error`] | Why a command failed, and the exit codes |
//!
//! # The three steps
//!
//! ```text
//! arguments ──cli::parse──▶ Invocation ──exec::execute──▶ Output ──render──▶ text
//!   (pure)                              (engine, network)          (pure)
//! ```
//!
//! [`run`] puts them together and is all the executable calls. It takes
//! the arguments, the environment and the three standard streams as
//! values, so the tests drive the whole program in process.
//!
//! # Trust
//!
//! The key in a server link (`parties://host:port#k=<key>`) is the trust
//! anchor. Without one, a server must be on record from an earlier run, or
//! `--trust-on-first-use` must say that its key is to be trusted; otherwise
//! the six words of the key are printed and nothing is sent. The table is
//! in [`connect`].
//!
//! # Secrets
//!
//! The identity key is read from a file and never printed. A join code, a
//! join password and the ownership claim token can come from standard
//! input or from the environment, so that they need not stand in the
//! process list. The local token of `--local` is read from the server's
//! data directory and from nowhere else: no argument and no environment
//! variable carries it. No error repeats a secret, and none is written
//! anywhere.
//!
//! # Untrusted text
//!
//! Names, topics, reasons and status messages of a server are data. In
//! tables their control characters and direction marks are written as
//! escapes ([`text::visible`]); in JSON they are `\uXXXX`
//! ([`render::json::line`]). Nothing a server sends is interpreted, and
//! nothing it sends makes this program panic.
//!
//! # `--local`
//!
//! On the server's own host, `--local` manages the server for an identity
//! that is no member or has no rights
//! (`docs/rust-rewrite/07-server-management.md` section 7.1). This program
//! finds the server's data directory, reads the loopback address, the
//! server's key and the local token from it ([`local`]), and signs in with
//! the key as the trust anchor and the token as the join credential. A
//! server that presents another key is the trust refusal (exit code 4) and
//! the token is not sent. From there every command works as with
//! `--server`; the session has the owner's rights while it lasts, never
//! reconnects, and what it does is in the audit log as local actions
//! (`audit tail` marks them).
//!
//! # Not here
//!
//! - The chat (sending, history, search) and files: the document lists no
//!   command for them. Moderating a message (`message delete`, `pin`,
//!   `unpin`) is here, because the management surface lists it.
//! - Approving join requests and granting the right to speak: the protocol
//!   has no request for either yet.
//! - Recovery phrases of the 1.x client as key files: only the 2.0 form is
//!   read.

#![warn(missing_docs)]

pub mod cli;
pub mod command;
pub mod connect;
pub mod error;
pub mod exec;
pub mod identity;
pub mod known;
pub mod local;
pub mod output;
/// Files only the account of this program may read: the source of the
/// server's executable, compiled into this program too, so that a key file
/// made here gets the restriction the server gives its own key file. See
/// the documentation in the file for why it is shared this way.
#[path = "../../parties-serverd/src/private_file.rs"]
pub mod private_file;
pub mod render;
pub mod settings;
pub mod text;
pub mod values;

use core::time::Duration;
use std::ffi::OsString;
use std::io::{BufRead, Read as _, Write};
use std::path::Path;

use parties_core::OwnerClaimToken;
use parties_identity::{JoinCode, PublicKey, Zeroizing};

pub use crate::cli::{Parsed, UsageError};
use crate::command::{ClaimToken, JoinSecret, Source};
pub use crate::command::{Command, Invocation};
use crate::connect::{Join, KeystoreFactory};
pub use crate::error::CtlError;
use crate::error::{EXIT_OK, EXIT_USAGE};
use crate::exec::Secrets;
use crate::output::Names;
pub use crate::output::Output;

/// The longest secret read from standard input or from a file, in bytes: a
/// join code, a password, a claim token.
pub const MAX_SECRET_LEN: usize = 4096;

/// The longest file a claim token is looked for in: the server's
/// `owner-claim.txt` is a few lines.
pub const MAX_CLAIM_FILE_LEN: usize = 16 * 1024;

/// How long a finished command waits for its session to leave the server.
/// The leave itself is bounded by
/// [`LEAVE_TIMEOUT`](parties_core::limits::LEAVE_TIMEOUT); this is that,
/// with room.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// What the program is given from outside: the environment, the standard
/// streams, and the keystore of the operating system.
pub struct Io<'a> {
    /// Answers for an environment variable.
    pub env: &'a dyn Fn(&str) -> Option<String>,
    /// Standard input: a secret, when the command line asks for one from
    /// there.
    pub stdin: &'a mut dyn BufRead,
    /// Standard output: the result.
    pub stdout: &'a mut dyn Write,
    /// Standard error: errors and notes.
    pub stderr: &'a mut dyn Write,
    /// Opens the keystore of the operating system, for `--client-data`.
    pub keystore: KeystoreFactory<'a>,
}

/// Writes the result. A reader that closed the stream ends the command
/// quietly.
fn write_out(stdout: &mut dyn Write, text: &str) -> Result<(), CtlError> {
    match stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush())
    {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => Err(CtlError::OutputClosed),
        Err(error) => Err(CtlError::Local(format!("standard output: {error}"))),
    }
}

/// Writes a line for the user to standard error. A closed standard error
/// is nothing to report, and nowhere to report it.
fn note(stderr: &mut dyn Write, text: &str) {
    let _ = writeln!(stderr, "{}", text.trim_end());
    let _ = stderr.flush();
}

fn usage(message: impl core::fmt::Display) -> CtlError {
    CtlError::Usage(format!("error: {message}"))
}

/// Reads the first line of a stream that carries a secret, without its
/// line end. The buffer has its final size from the start and is wiped
/// when dropped.
fn first_line(reader: &mut dyn BufRead, origin: &str) -> Result<Zeroizing<String>, CtlError> {
    let mut line = Zeroizing::new(String::with_capacity(MAX_SECRET_LEN + 2));
    let limit = u64::try_from(MAX_SECRET_LEN + 1).unwrap_or(u64::MAX);
    reader
        .take(limit)
        .read_line(&mut line)
        .map_err(|error| usage(format!("{origin}: {error}")))?;
    if line.len() > MAX_SECRET_LEN {
        return Err(usage(format!("{origin}: the line is too long")));
    }
    while line.ends_with(['\n', '\r']) {
        line.pop();
    }
    if line.is_empty() {
        return Err(usage(format!("{origin}: nothing to read")));
    }
    Ok(line)
}

/// Reads a whole small text that holds a secret.
fn small_text(reader: &mut dyn std::io::Read, origin: &str) -> Result<Zeroizing<String>, CtlError> {
    let mut text = Zeroizing::new(String::with_capacity(MAX_CLAIM_FILE_LEN + 1));
    let limit = u64::try_from(MAX_CLAIM_FILE_LEN + 1).unwrap_or(u64::MAX);
    reader
        .take(limit)
        .read_to_string(&mut text)
        .map_err(|error| usage(format!("{origin}: {error}")))?;
    if text.len() > MAX_CLAIM_FILE_LEN {
        return Err(usage(format!("{origin}: too long")));
    }
    Ok(text)
}

fn open_file(path: &Path) -> Result<std::io::BufReader<std::fs::File>, CtlError> {
    std::fs::File::open(path)
        .map(std::io::BufReader::new)
        .map_err(|error| CtlError::Local(format!("{}: {error}", path.display())))
}

/// Reads the secrets the command line points at: the join credential, the
/// claim token, a new join password. Nothing was sent yet.
fn secrets(
    invocation: &Invocation,
    stdin: &mut dyn BufRead,
) -> Result<(Option<Join>, Secrets), CtlError> {
    const STDIN: &str = "standard input";
    let mut join = match &invocation.options.join {
        None => None,
        Some(JoinSecret::Code(source)) => Some(Join::Code(match source {
            Source::Given(code) => code.clone(),
            Source::Stdin => {
                let line = first_line(stdin, STDIN)?;
                JoinCode::parse(line.trim())
                    .map_err(|error| usage(format!("{STDIN}: not a join code: {error}")))?
            }
            Source::File(path) => {
                let line = first_line(&mut open_file(path)?, &path.display().to_string())?;
                JoinCode::parse(line.trim()).map_err(|error| {
                    usage(format!("{}: not a join code: {error}", path.display()))
                })?
            }
        })),
        Some(JoinSecret::Password(source)) => Some(Join::Password(match source {
            Source::Given(password) => password.clone().into_inner(),
            Source::Stdin => first_line(stdin, STDIN)?,
            Source::File(path) => first_line(&mut open_file(path)?, &path.display().to_string())?,
        })),
    };
    let mut secrets = Secrets::default();
    match &invocation.command {
        Command::OwnerClaim { token } => {
            let token = match token {
                Source::Given(token) => token.clone(),
                Source::Stdin => ClaimToken::find(&small_text(stdin, STDIN)?).ok_or_else(|| {
                    usage(format!("{STDIN}: no claim token (64 hex digits) in it"))
                })?,
                Source::File(path) => {
                    let origin = path.display().to_string();
                    ClaimToken::find(&small_text(&mut open_file(path)?, &origin)?).ok_or_else(
                        || usage(format!("{origin}: no claim token (64 hex digits) in it")),
                    )?
                }
            };
            join = Some(Join::Claim(OwnerClaimToken::new(*token.expose())));
            secrets.claim = Some(token);
        }
        Command::SettingsPassword { password, .. } => {
            secrets.new_password = Some(match password {
                Source::Given(password) => password.clone().into_inner(),
                Source::Stdin => first_line(stdin, STDIN)?,
                Source::File(path) => {
                    first_line(&mut open_file(path)?, &path.display().to_string())?
                }
            });
        }
        _ => {}
    }
    Ok((join, secrets))
}

fn identity_output(key: &PublicKey) -> Output {
    Output::Identity {
        public_key: key.to_string(),
        fingerprint: key.fingerprint().to_string(),
    }
}

/// The wall clock, in milliseconds since the Unix epoch.
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// Carries a command line out: reads its secrets, signs in, sends the
/// requests, and writes every result.
fn carry_out(invocation: &Invocation, io: &mut Io<'_>) -> Result<(), CtlError> {
    let Io {
        env,
        stdin,
        stdout,
        stderr,
        keystore,
    } = io;
    let options = &invocation.options;
    let as_json = options.json;
    let mut emit = |output: &Output, names: &Names, continuation: bool| {
        let text = match output {
            // A later batch of a followed log: rows without the header.
            Output::Audit { entries, .. } if continuation && !as_json => {
                render::table::audit_rows(names, entries)
            }
            _ => render::render(output, names, as_json),
        };
        write_out(&mut **stdout, &text)
    };

    // The commands that talk to no server.
    match &invocation.command {
        Command::Permissions => {
            return emit(
                &Output::Permissions(exec::permission_rows()),
                &Names::default(),
                false,
            );
        }
        Command::IdentityNew { path } => {
            let key = identity::write_new_key(path).map_err(CtlError::Local)?;
            return emit(&identity_output(&key), &Names::default(), false);
        }
        Command::IdentityShow => {
            let key = connect::public_key(options, *keystore)?;
            return emit(&identity_output(&key), &Names::default(), false);
        }
        _ => {}
    }

    let (join, secrets) = secrets(invocation, &mut **stdin)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("partiesctl")
        .enable_all()
        .build()
        .map_err(|error| CtlError::Local(format!("the runtime could not start: {error}")))?;
    let result = runtime.block_on(async {
        let mut notes = Vec::new();
        let connected = connect::connect(options, join, *env, *keystore, &mut notes).await;
        for line in &notes {
            note(&mut **stderr, line);
        }
        let session = connected?;
        let result = exec::execute(
            &session.handle,
            &invocation.command,
            &options.reason,
            secrets,
            now_ms(),
            &mut emit,
        )
        .await;
        // Leave as a client leaves: the session finishes its control
        // stream and waits for the server's answer, which comes once the
        // server has ended the session. So the next command, of a script
        // say, is not refused for this one (`SESSION_LIMIT` after a
        // `--local` one). A server that does not answer costs the bound.
        let _ = tokio::time::timeout(
            CLOSE_TIMEOUT,
            session.engine.disconnect(session.handle.id()),
        )
        .await;
        result
    });
    runtime.shutdown_timeout(CLOSE_TIMEOUT);
    result
}

/// Runs the program: reads the command line, carries it out, writes the
/// result to standard output and what went wrong to standard error.
/// Returns the exit code ([`error`]).
///
/// `args` begins with the name of the program.
pub fn run<I, S>(args: I, io: &mut Io<'_>) -> u8
where
    I: IntoIterator<Item = S>,
    S: Into<OsString> + Clone,
{
    let invocation = match cli::parse(args, io.env) {
        Ok(Parsed::Run(invocation)) => invocation,
        Ok(Parsed::Print(text)) => {
            // Help that nobody reads to its end is not an error.
            let _ = write_out(&mut *io.stdout, &text);
            return EXIT_OK;
        }
        Err(UsageError(text)) => {
            note(&mut *io.stderr, &text);
            return EXIT_USAGE;
        }
    };
    match carry_out(&invocation, io) {
        Ok(()) | Err(CtlError::OutputClosed) => EXIT_OK,
        Err(error) => {
            if invocation.options.json && !matches!(error, CtlError::Usage(_)) {
                let line = render::json::line(&error.json());
                note(&mut *io.stderr, &line);
            } else {
                note(&mut *io.stderr, &error.human());
            }
            error.exit_code()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_line_is_read_without_its_end() {
        let read = |text: &str| {
            first_line(&mut text.as_bytes(), "standard input").map(|line| line.to_string())
        };
        assert_eq!(read("7KQ2M-9X01T\n"), Ok("7KQ2M-9X01T".to_owned()));
        assert_eq!(read("7KQ2M-9X01T\r\n"), Ok("7KQ2M-9X01T".to_owned()));
        assert_eq!(read("pass word\nsecond line\n"), Ok("pass word".to_owned()));
        assert_eq!(read("no end"), Ok("no end".to_owned()));
        for empty in ["", "\n", "\r\n"] {
            let error = read(empty).expect_err("refused");
            assert_eq!(error.exit_code(), EXIT_USAGE);
            assert!(error.human().contains("nothing to read"));
        }
        let long = "a".repeat(MAX_SECRET_LEN + 1);
        let error = read(&long).expect_err("refused");
        assert!(error.human().contains("too long"));
        assert!(!error.human().contains("aaaa"));
        assert_eq!(
            read(&"a".repeat(MAX_SECRET_LEN)).map(|line| line.len()),
            Ok(MAX_SECRET_LEN)
        );
        // Bytes that are not text are refused, not printed.
        let error =
            first_line(&mut &[0xff, 0xfe, b'\n'][..], "standard input").expect_err("refused");
        assert_eq!(error.exit_code(), EXIT_USAGE);
    }

    #[test]
    fn a_closed_output_is_not_a_failure() {
        struct Closed;
        impl Write for Closed {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        assert_eq!(write_out(&mut Closed, "text"), Err(CtlError::OutputClosed));
        assert_eq!(CtlError::OutputClosed.exit_code(), EXIT_OK);

        struct Full;
        impl Write for Full {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::StorageFull.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        assert!(matches!(
            write_out(&mut Full, "text"),
            Err(CtlError::Local(_))
        ));
    }
}
