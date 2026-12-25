//! The image of the server is built from the folders its ignore list lets
//! in. A folder that cargo needs and the list leaves out stops that build
//! and nothing else, and the image is built after a merge only.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use toml::{Table, Value};

const IGNORE_LIST: &str = "packaging/server/Dockerfile.dockerignore";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(file: &str) -> String {
    fs::read_to_string(root().join(file)).unwrap_or_else(|error| panic!("{file}: {error}"))
}

/// `path`, as a manifest in `folder` writes it, from the root.
fn from_root(folder: &str, path: &str) -> String {
    let mut parts: Vec<&str> = folder.split('/').filter(|part| !part.is_empty()).collect();
    for part in path.split('/') {
        match part {
            "." | "" => {}
            ".." => {
                parts.pop().expect("inside the repository");
            }
            part => parts.push(part),
        }
    }
    parts.join("/")
}

/// Every `path` in a manifest: of a dependency, for every system, of a
/// patch, and of a program or a library of the crate itself.
fn paths(value: &Value, found: &mut Vec<String>) {
    match value {
        Value::Table(table) => {
            for (key, value) in table {
                match value {
                    Value::String(path) if key == "path" => found.push(path.clone()),
                    value => paths(value, found),
                }
            }
        }
        Value::Array(values) => values.iter().for_each(|value| paths(value, found)),
        _ => {}
    }
}

/// The crates that a pattern of `members` stands for.
fn members(pattern: &str) -> Vec<String> {
    let Some(folder) = pattern.strip_suffix("/*") else {
        return vec![pattern.to_owned()];
    };
    let entries = fs::read_dir(root().join(folder)).expect("a folder of crates");
    entries
        .map(|entry| entry.expect("an entry").file_name())
        .map(|name| format!("{folder}/{}", name.to_str().expect("a plain name")))
        .filter(|member| is_crate(member))
        .collect()
}

fn is_crate(folder: &str) -> bool {
    root().join(folder).join("Cargo.toml").is_file()
}

/// What cargo reads to load the workspace, each with the manifest that names
/// it.
fn needed() -> BTreeMap<String, String> {
    let manifest = "Cargo.toml".to_owned();
    let mut needed = BTreeMap::from([
        ("Cargo.toml".to_owned(), "cargo".to_owned()),
        ("Cargo.lock".to_owned(), "cargo".to_owned()),
    ]);
    let workspace: Table = toml::from_str(&read(&manifest)).expect("a manifest");
    let patterns = workspace["workspace"]["members"]
        .as_array()
        .expect("a list");
    let mut open: Vec<(String, String)> = patterns
        .iter()
        .flat_map(|pattern| members(pattern.as_str().expect("a text")))
        .map(|member| (member, manifest.clone()))
        .collect();
    let mut named = Vec::new();
    paths(&Value::Table(workspace), &mut named);
    open.extend(
        named
            .iter()
            .map(|path| (from_root("", path), manifest.clone())),
    );

    while let Some((path, by)) = open.pop() {
        if needed.contains_key(&path) {
            continue;
        }
        needed.insert(path.clone(), by);
        if is_crate(&path) {
            let manifest = format!("{path}/Cargo.toml");
            let table: Table = toml::from_str(&read(&manifest)).expect("a manifest");
            let mut named = Vec::new();
            paths(&Value::Table(table), &mut named);
            open.extend(
                named
                    .iter()
                    .map(|named| (from_root(&path, named), manifest.clone())),
            );
        }
    }
    needed
}

/// Whether `list` lets `path` into the build: the last pattern that names it
/// or a folder it is in says so.
fn lets_in(list: &str, path: &str) -> bool {
    let mut lets_in = true;
    let patterns = list.lines().map(str::trim);
    for line in patterns.filter(|line| !line.is_empty() && !line.starts_with('#')) {
        let (pattern, exception) = match line.strip_prefix('!') {
            Some(pattern) => (pattern, true),
            None => (line, false),
        };
        assert!(
            pattern == "*" || !pattern.contains(['*', '?', '[', '\\']),
            "{IGNORE_LIST}: this test does not know patterns like {line:?} yet"
        );
        if pattern == "*" || Path::new(path).starts_with(pattern.trim_matches('/')) {
            lets_in = exception;
        }
    }
    lets_in
}

/// What `list` leaves out of what cargo needs, in words.
fn left_out(list: &str) -> Vec<String> {
    needed()
        .iter()
        .filter(|(path, _)| !lets_in(list, path))
        .map(|(path, by)| format!("{IGNORE_LIST} leaves out {path}, which {by} needs"))
        .collect()
}

#[test]
fn the_image_of_the_server_is_built_from_every_folder_cargo_needs() {
    let left_out = left_out(&read(IGNORE_LIST));
    assert!(left_out.is_empty(), "{}", left_out.join("\n"));
}

#[test]
fn a_folder_that_is_left_out_is_named() {
    let list = read(IGNORE_LIST).replace("!crates", "");
    let left_out = left_out(&list);
    let expected = format!("{IGNORE_LIST} leaves out crates/parties-proto, which ");
    assert!(
        left_out.iter().any(|line| line.starts_with(&expected)),
        "{left_out:?}"
    );
}
