//! What the operator sets, in the variables of the Worker (`wrangler.toml`).
//! None of it is a secret.
//!
//! A variable that is missing or is not one is refused where it is needed,
//! and nowhere else: whoever only reads never notices.

use parties_update::ReleaseKey;

use crate::rules::{AccessRules, GithubRules};

/// The variable that is wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unset(pub &'static str);

/// A value, or which variable it lacks.
pub type Setting<T> = Result<T, Unset>;

/// The configuration.
#[derive(Clone, Debug)]
pub struct Config {
    /// The address of this Depot: `https://depot.example.org`.
    pub address: Setting<String>,
    /// Whose manifests are published.
    pub release_key: Setting<ReleaseKey>,
    /// Which run of GitHub may upload.
    pub github: Setting<GithubRules>,
    /// Who may delete a channel.
    pub access: Setting<AccessRules>,
}

impl Config {
    /// Reads the variables.
    #[must_use]
    pub fn read(variable: impl Fn(&'static str) -> Option<String>) -> Self {
        let value = |name| {
            variable(name)
                .filter(|value| !value.is_empty())
                .ok_or(Unset(name))
        };
        let checked = |name, is_good: fn(&str) -> bool| {
            value(name).and_then(|value| is_good(&value).then_some(value).ok_or(Unset(name)))
        };
        let address = checked("ADDRESS", is_origin);
        let github = || {
            let branches = checked("GITHUB_BRANCHES", |list| list.split(',').all(is_branch))?;
            Ok(GithubRules {
                issuer: checked("GITHUB_ISSUER", is_origin)?,
                audience: address.clone()?,
                repository: checked("GITHUB_REPOSITORY", |name| {
                    name.split('/').count() == 2 && name.split('/').all(is_word)
                })?,
                repository_id: checked("GITHUB_REPOSITORY_ID", |id| {
                    id.bytes().all(|byte| byte.is_ascii_digit())
                })?,
                workflow: checked("GITHUB_WORKFLOW", |path| {
                    path.starts_with(".github/workflows/") && path.split('/').all(is_word)
                })?,
                branches: branches.split(',').map(str::to_owned).collect(),
            })
        };
        let access = || {
            Ok(AccessRules {
                team: checked("ACCESS_TEAM", is_origin)?,
                audience: checked("ACCESS_AUDIENCE", is_word)?,
                origin: address.clone()?,
            })
        };
        Self {
            release_key: value("RELEASE_KEY")
                .and_then(|text| ReleaseKey::parse(&text).ok_or(Unset("RELEASE_KEY"))),
            github: github(),
            access: access(),
            address,
        }
    }
}

/// Whether `text` is the start of an address, without a path: of `https`,
/// or of the machine this runs on, for a trial.
fn is_origin(text: &str) -> bool {
    let host = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://").filter(|host| is_here(host)));
    host.is_some_and(|host| {
        let plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b':');
        !host.is_empty() && host.bytes().all(plain)
    })
}

fn is_here(host: &str) -> bool {
    host.strip_prefix("127.0.0.1:")
        .is_some_and(|port| port.parse::<u16>().is_ok())
}

/// Whether `text` is one word of the kind names of branches, folders and
/// repositories have.
fn is_word(text: &str) -> bool {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_');
    // Not "..", which is no name but a way.
    text.bytes().all(plain) && text.bytes().any(|byte| byte.is_ascii_alphanumeric())
}

/// Whether `text` is the name of a branch, without the `refs/heads/` a token
/// has in front of it.
fn is_branch(text: &str) -> bool {
    text.split('/').all(is_word) && !text.starts_with("refs/")
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: [(&str, &str); 9] = [
        ("ADDRESS", "https://depot.example.org"),
        ("RELEASE_KEY", ""),
        (
            "GITHUB_ISSUER",
            "https://token.actions.githubusercontent.com",
        ),
        ("GITHUB_REPOSITORY", "octo-org/octo.repo"),
        ("GITHUB_REPOSITORY_ID", "74"),
        ("GITHUB_WORKFLOW", ".github/workflows/release.yml"),
        ("GITHUB_BRANCHES", "main,next"),
        ("ACCESS_TEAM", "https://team.cloudflareaccess.com"),
        ("ACCESS_AUDIENCE", "aud"),
    ];

    /// The configuration of [`GOOD`] with one variable changed.
    fn with(changed: &str, to: Option<&str>) -> Config {
        Config::read(|name| {
            let good = GOOD.iter().find(|(known, _)| *known == name);
            let good = good.map(|(_, value)| (*value).to_owned());
            if name == changed {
                to.map(str::to_owned)
            } else {
                good
            }
        })
    }

    #[test]
    fn a_good_configuration_is_read() {
        let config = with("RELEASE_KEY", Some(&crate::testing::release_key_text()));
        assert!(config.release_key.is_ok());
        assert_eq!(config.address.as_deref(), Ok("https://depot.example.org"));
        let github = config.github.expect("rules");
        assert_eq!(github.branches, ["main", "next"]);
        assert_eq!(github.audience, "https://depot.example.org");
        assert_eq!(config.access.expect("rules").audience, "aud");
    }

    #[test]
    fn a_missing_or_malformed_variable_is_named_where_it_is_needed() {
        let bad = ["", " ", "a b", "http://depot.example.org", "../x", "<b>"];
        for (name, _) in GOOD {
            for value in bad.into_iter().map(Some).chain([None]) {
                let config = with(name, value);
                let what = format!("{name}={value:?}");
                // A key was not given here at all, which `RELEASE_KEY` says.
                assert_eq!(config.release_key.err(), Some(Unset("RELEASE_KEY")));
                let (github, access) = (config.github.err(), config.access.err());
                let is_githubs = name.starts_with("GITHUB_") || name == "ADDRESS";
                let is_accesses = name.starts_with("ACCESS_") || name == "ADDRESS";
                assert_eq!(github, is_githubs.then_some(Unset(name)), "{what}");
                assert_eq!(access, is_accesses.then_some(Unset(name)), "{what}");
            }
        }
        for address in [
            "https://",
            "https://a/b",
            "https://a?b",
            "http://127.0.0.1",
            "http://127.0.0.1:x",
        ] {
            assert!(with("ADDRESS", Some(address)).address.is_err(), "{address}");
        }
        assert!(
            with("ADDRESS", Some("http://127.0.0.1:8787"))
                .address
                .is_ok()
        );
        for list in ["main,", ",", "main, next", "refs/heads/main"] {
            assert!(
                with("GITHUB_BRANCHES", Some(list)).github.is_err(),
                "{list}"
            );
        }
        let branches = with("GITHUB_BRANCHES", Some("main,next/2.1")).github;
        assert_eq!(branches.expect("rules").branches, ["main", "next/2.1"]);
        for path in ["release.yml", ".github/workflows/", ".github/workflows/a@b"] {
            assert!(
                with("GITHUB_WORKFLOW", Some(path)).github.is_err(),
                "{path}"
            );
        }
    }
}
