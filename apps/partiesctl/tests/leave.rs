//! A command that ends has left the server: the next one with the same key
//! is never refused for the session of the one before
//! (`docs/architecture/03-protocol-v2.md` section 10, the leave).

mod support;

use std::collections::BTreeMap;

use support::{Actor, TempDir, TestServer, run_with};

fn local(data_dir: &str, actor: &Actor, args: &[&str]) -> support::Outcome {
    let mut all = vec![
        "--local",
        "--server-data",
        data_dir,
        "--identity",
        &actor.key_file,
        "--timeout",
        "20s",
    ];
    all.extend_from_slice(args);
    run_with(&all, "", &BTreeMap::new(), None)
}

/// While a member has a local session, a login of theirs without the
/// local token is refused with `SESSION_LIMIT`. A `--local` command that
/// has returned has left: an ordinary command right after it is admitted,
/// every time, also with several such pairs running at once.
#[test]
fn local_then_plain_with_the_same_key_is_never_refused() {
    const PAIRS: usize = 40;
    const SCRIPTS: usize = 4;
    let server = TestServer::start();
    let data_dir = server.offer_local_access();
    let dir = TempDir::new("leave");
    std::thread::scope(|scope| {
        for script in 0..SCRIPTS {
            let operator = Actor::new(&dir, &format!("operator-{script}"));
            let data_dir = &data_dir;
            let server = &server;
            scope.spawn(move || {
                for pair in 0..PAIRS {
                    local(data_dir, &operator, &["status", "--json"]).ok();
                    let plain = operator.run(&server.link(), &["status", "--json"]);
                    assert_eq!(
                        plain.code, 0,
                        "script {script}, pair {pair}: stdout: {}\nstderr: {}",
                        plain.stdout, plain.stderr
                    );
                }
            });
        }
    });
}
