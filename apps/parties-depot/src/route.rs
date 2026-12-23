//! What a request asks for, by its method and its path alone. Whatever is
//! none of these is answered without a look into the storage.

use parties_update::Channel;
use parties_update::names::is_platform;
use parties_update::release_files::is_release_file;

use crate::answer::Refusal;

/// The longest path there is: the longest names, with room.
pub const MAX_PATH_LEN: usize = 200;

/// The folder of the client. `/server` is kept free for the packages of the
/// server.
pub const CLIENT: &str = "/client/";
/// The file with the list of features.
pub const FEATURES: &str = "features";
/// The manifest in the folder of a channel.
pub const MANIFEST: &str = "manifest";
/// What was published on a channel.
pub const RELEASES: &str = "releases.json";
/// The packages of the newest release.
pub const LATEST: &str = "latest";

/// What is asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route<'p> {
    /// `/`.
    Root,
    /// The list of features.
    Features,
    /// The manifest of a channel.
    Manifest(Channel),
    /// A file of a channel.
    File(Channel, &'p str),
    /// What was published on a channel.
    Releases(Channel),
    /// The newest package for a platform.
    Latest(Channel, &'p str),
    /// Upload a file into a channel.
    Upload(Channel, &'p str),
    /// Publish a manifest.
    Publish(Channel),
    /// The page for managing channels.
    Admin,
    /// Delete a channel.
    Delete(Channel),
}

/// The page for managing channels, and the folder of what it asks for.
pub const ADMIN: &str = "/admin";

/// Whether `path` is one of the page for managing channels, there or not.
#[must_use]
pub fn is_admin(path: &str) -> bool {
    let rest = path.strip_prefix(ADMIN);
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The methods of an address that is only read.
const READ: &str = "GET, HEAD";

/// Whether `method` only reads.
#[must_use]
pub fn is_read(method: &str) -> bool {
    matches!(method, "GET" | "HEAD")
}

/// Whether a request is worked on to its end although whoever sent it is gone:
/// a change, so that nothing is left half done, and the page for managing
/// channels, because it may be the one that fetches the keys of Access while
/// other requests wait for them.
#[must_use]
pub fn is_finished_anyway(method: &str, path: &str) -> bool {
    !is_read(method) || is_admin(path)
}

/// What `method` and `path` ask for. `has_query` is whether anything comes
/// after the path: no address of Depot has a query, and one would get past
/// the cache, which keeps an answer for each.
///
/// # Errors
///
/// The [`Refusal`], 404 or 405.
pub fn route<'p>(method: &str, path: &'p str, has_query: bool) -> Result<Route<'p>, Refusal> {
    if path.len() > MAX_PATH_LEN || has_query {
        return Err(Refusal::not_found());
    }
    let reads = is_read(method);
    let read = |route| reads.then_some(route).ok_or(Refusal::method(READ));
    let read_or_put = |route, put| match method {
        "PUT" => Ok(put),
        _ if reads => Ok(route),
        _ => Err(Refusal::method("GET, HEAD, PUT")),
    };
    if path == "/" {
        return read(Route::Root);
    }
    if path == ADMIN {
        return read(Route::Admin);
    }
    if let Some(name) = path.strip_prefix("/admin/channels/") {
        let channel = Channel::parse(name).ok_or_else(Refusal::not_found)?;
        return match method {
            "DELETE" => Ok(Route::Delete(channel)),
            _ => Err(Refusal::method("DELETE")),
        };
    }
    let rest = path.strip_prefix(CLIENT).ok_or_else(Refusal::not_found)?;
    if rest == FEATURES {
        return read(Route::Features);
    }
    let (channel, file) = rest.split_once('/').ok_or_else(Refusal::not_found)?;
    let channel = Channel::parse(channel).ok_or_else(Refusal::not_found)?;
    match file.split_once('/') {
        None if file == MANIFEST => {
            read_or_put(Route::Manifest(channel.clone()), Route::Publish(channel))
        }
        None if file == RELEASES => read(Route::Releases(channel)),
        None if is_release_file(file) => read_or_put(
            Route::File(channel.clone(), file),
            Route::Upload(channel, file),
        ),
        Some((LATEST, platform)) if is_platform(platform) => read(Route::Latest(channel, platform)),
        _ => Err(Refusal::not_found()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SETUP: &str = "Parties-2.0.1-windows-x86_64-setup.exe";

    fn channel(name: &str) -> Channel {
        Channel::parse(name).expect("a channel")
    }

    #[test]
    fn every_address_leads_to_what_it_names() {
        let setup = format!("/client/mixer/{SETUP}");
        for (method, path, expected) in [
            ("GET", "/", Route::Root),
            ("GET", "/client/features", Route::Features),
            ("HEAD", "/client/features", Route::Features),
            (
                "GET",
                "/client/stable/manifest",
                Route::Manifest(channel("stable")),
            ),
            (
                "PUT",
                "/client/stable/manifest",
                Route::Publish(channel("stable")),
            ),
            (
                "GET",
                "/client/beta/releases.json",
                Route::Releases(channel("beta")),
            ),
            ("GET", &setup, Route::File(channel("mixer"), SETUP)),
            ("PUT", &setup, Route::Upload(channel("mixer"), SETUP)),
            (
                "GET",
                "/client/mixer/latest/macos-arm64",
                Route::Latest(channel("mixer"), "macos-arm64"),
            ),
            (
                "DELETE",
                "/admin/channels/mixer",
                Route::Delete(channel("mixer")),
            ),
        ] {
            assert_eq!(route(method, path, false), Ok(expected), "{method} {path}");
        }
    }

    #[test]
    fn anything_else_is_small_and_plain() {
        let long = format!("/client/{}/manifest", "a".repeat(5000));
        for path in [
            "",
            "client/features",
            "//",
            "/client",
            "/client/",
            "/client/features/",
            "/client/stable",
            "/client/stable/",
            "/client/stable/manifest/",
            "/client//manifest",
            "/client/Stable/manifest",
            "/client/STABLE/manifest",
            "/client/features/manifest",
            "/client/latest/manifest",
            "/client/../client/stable/manifest",
            "/client/%2e%2e/manifest",
            "/client/stable%2fmanifest",
            "/client/stable/..%2f..%2fmanifest",
            "/client/stable/../beta/manifest",
            "/client/stable/setup.exe",
            "/client/stable/MANIFEST",
            "/client/stable/latest",
            "/client/stable/latest/",
            "/client/stable/latest/Windows",
            "/client/stable/latest/macos-arm64/x",
            "/client/stable/\u{0}",
            "/client/\u{441}table/manifest",
            "/server/stable/manifest",
            "/admin/channels/",
            "/admin/channels/a/b",
            "/favicon.ico",
            &long,
        ] {
            for method in ["GET", "PUT", "DELETE", "POST"] {
                let refused = route(method, path, false).expect_err(path);
                assert_eq!(refused.status(), 404, "{method} {path}");
            }
        }
    }

    #[test]
    fn a_query_is_never_looked_at() {
        for path in ["/", "/client/features", "/client/stable/manifest"] {
            assert!(route("GET", path, false).is_ok());
            assert_eq!(route("GET", path, true), Err(Refusal::not_found()));
        }
    }

    #[test]
    fn a_method_there_is_not_says_which_there_are() {
        for (method, path, allow) in [
            ("POST", "/client/features", "GET, HEAD"),
            ("PUT", "/client/features", "GET, HEAD"),
            ("PUT", "/client/stable/releases.json", "GET, HEAD"),
            ("DELETE", "/client/stable/manifest", "GET, HEAD, PUT"),
            ("get", "/client/stable/manifest", "GET, HEAD, PUT"),
            ("GET", "/admin/channels/mixer", "DELETE"),
        ] {
            let refused = route(method, path, false).expect_err(path);
            assert_eq!(refused.status(), 405, "{method} {path}");
            let answer = refused.into_answer::<()>();
            assert_eq!(answer.header("Allow"), Some(allow), "{method} {path}");
        }
    }

    #[test]
    fn whoever_goes_away_leaves_nothing_half_done() {
        for (method, path, is_finished) in [
            ("GET", "/client/features", false),
            ("HEAD", "/client/stable/manifest", false),
            ("GET", "/administration", false),
            ("GET", "/admin", true),
            ("HEAD", "/admin", true),
            ("PUT", "/client/stable/manifest", true),
            ("DELETE", "/admin/channels/mixer", true),
        ] {
            assert_eq!(
                is_finished_anyway(method, path),
                is_finished,
                "{method} {path}"
            );
        }
    }
}
