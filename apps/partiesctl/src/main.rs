//! The executable `partiesctl`: the process around [`partiesctl::run`].

use std::process::ExitCode;
use std::sync::Arc;

use parties_store::{KEYSTORE_SERVICE, Keystore, OsKeystore};

fn main() -> ExitCode {
    let env = |name: &str| std::env::var(name).ok();
    // The keystore of the operating system is opened only when
    // `--client-data` asks for the desktop client's identity.
    let keystore = || {
        OsKeystore::open(KEYSTORE_SERVICE)
            .map(|keystore| Arc::new(keystore) as Arc<dyn Keystore>)
            .map_err(|error| error.to_string())
    };
    let mut stdin = std::io::stdin().lock();
    let mut stdout = std::io::stdout().lock();
    let mut stderr = std::io::stderr().lock();
    let code = partiesctl::run(
        std::env::args_os(),
        &mut partiesctl::Io {
            env: &env,
            stdin: &mut stdin,
            stdout: &mut stdout,
            stderr: &mut stderr,
            keystore: &keystore,
        },
    );
    ExitCode::from(code)
}
