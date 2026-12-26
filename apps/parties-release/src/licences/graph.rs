//! Which crates are linked into a program.
//!
//! `cargo tree` says which, because it resolves the features the way the
//! build does; `cargo metadata` puts the features of the whole workspace
//! together, and would name crates only a test or the end-to-end runner
//! brings. What a crate says about itself, and where its sources are, comes
//! from `cargo metadata`, and the digest of its archive from `Cargo.lock`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::output;
use crate::{ReleaseError, cargo, file};

/// A crate, by name and version.
pub type Id = (String, String);

/// A crate that is linked into a program.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Crate {
    /// Its name.
    pub name: String,
    /// Its version.
    pub version: String,
    /// Whether it is one of this repository.
    pub ours: bool,
    /// The registry or the repository it comes from, as cargo writes it.
    pub source: Option<String>,
    /// The digest of its archive in the registry, SHA-256 in hexadecimal.
    pub sha256: Option<String>,
    /// The licence it declares.
    pub licence: Option<String>,
    /// Its authors, without their addresses.
    pub authors: Vec<String>,
    /// Its repository.
    pub repository: Option<String>,
    /// The folder of its sources.
    pub folder: PathBuf,
}

/// Crates, and which needs which.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Linked {
    /// The crates.
    pub crates: BTreeMap<Id, Crate>,
    /// What each of them is built on.
    pub needs: BTreeMap<Id, BTreeSet<Id>>,
}

impl Linked {
    /// The crate `name`, one of ours.
    fn package(&self, name: &str) -> Result<&Id, ReleaseError> {
        self.crates
            .iter()
            .find(|(id, one)| id.0 == name && one.ours)
            .map(|(id, _)| id)
            .ok_or_else(|| ReleaseError::refused(format!("cargo did not name {name}")))
    }

    /// The version of the crate `name` of the workspace.
    ///
    /// # Errors
    ///
    /// A [`ReleaseError`] when it is not here.
    pub fn version_of(&self, name: &str) -> Result<&str, ReleaseError> {
        self.package(name).map(|id| id.1.as_str())
    }

    /// The crate `name` of the workspace and everything it needs.
    ///
    /// # Errors
    ///
    /// A [`ReleaseError`] when it is not here.
    pub fn of_program(&self, name: &str) -> Result<Self, ReleaseError> {
        let mut found = Self::default();
        let mut open = vec![self.package(name)?.clone()];
        while let Some(id) = open.pop() {
            let Some(one) = self.crates.get(&id) else {
                continue;
            };
            if found.crates.insert(id.clone(), one.clone()).is_some() {
                continue;
            }
            let needs = self.needs.get(&id).cloned().unwrap_or_default();
            open.extend(needs.iter().cloned());
            found.needs.insert(id, needs);
        }
        Ok(found)
    }

    /// Puts the crates of another build to these.
    pub fn add(&mut self, other: Self) {
        self.crates.extend(other.crates);
        for (id, needs) in other.needs {
            self.needs.entry(id).or_default().extend(needs);
        }
    }
}

/// The folders of our own crates in the repository. Everything else in it is a
/// crate of others with a correction of ours (`vendor/`), and has to have the
/// text of its licence.
const OURS: [&str; 2] = ["apps", "crates"];

/// The crates that are linked into the `packages` of the workspace in the
/// folder `workspace` of the `repository`, built together for `target`:
/// without what only a build script, a macro or a test needs.
///
/// # Errors
///
/// A [`ReleaseError`] when cargo refuses, or answers what is not understood.
pub fn read(
    repository: &Path,
    workspace: &str,
    packages: &[&str],
    target: &str,
) -> Result<Linked, ReleaseError> {
    let root = &repository.join(workspace);
    let mut tree = cargo(root);
    tree.args(["tree", "--locked", "--target", target])
        .args(["--edges", "normal,no-proc-macro"])
        .args(["--prefix", "depth", "--format", "{p}", "--charset", "ascii"]);
    for package in packages {
        tree.args(["--package", package]);
    }
    let needs = read_tree(&output(&mut tree)?)?;

    let mut metadata = cargo(root);
    metadata.args(["metadata", "--locked", "--format-version", "1"]);
    metadata.args(["--filter-platform", target]);
    let metadata: Value = serde_json::from_str(&output(&mut metadata)?)
        .map_err(|error| ReleaseError::refused(format!("cargo metadata: {error}")))?;
    let lock = root.join("Cargo.lock");
    let digests = read_lock(&fs::read_to_string(&lock).map_err(file(&lock))?)?;
    let ours = OURS.map(|folder| repository.join(folder));
    let described = describe(&metadata, &digests, &ours);

    let crates = needs
        .keys()
        .map(|id| {
            let one = described.get(id).ok_or_else(|| {
                ReleaseError::refused(format!("cargo metadata does not name {} {}", id.0, id.1))
            })?;
            Ok((id.clone(), one.clone()))
        })
        .collect::<Result<_, ReleaseError>>()?;
    Ok(Linked { crates, needs })
}

/// Reads what `cargo tree --prefix depth --format {p}` prints: a line for
/// each crate, `2rand v0.10.3`, below the one that needs it. What a crate
/// needs stands under it the first time only; later it is marked `(*)`.
fn read_tree(text: &str) -> Result<BTreeMap<Id, BTreeSet<Id>>, ReleaseError> {
    let mut needs = BTreeMap::<Id, BTreeSet<Id>>::new();
    let mut above: Vec<Id> = Vec::new();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let read = || {
            let digits = line.find(|letter: char| !letter.is_ascii_digit())?;
            let (depth, rest) = line.split_at(digits);
            let mut words = rest.split(' ');
            let name = words.next()?.to_owned();
            let version = words.next()?.strip_prefix('v')?.to_owned();
            Some((depth.parse::<usize>().ok()?, (name, version)))
        };
        let (depth, id) = read()
            .filter(|(depth, _)| *depth <= above.len())
            .ok_or_else(|| ReleaseError::refused(format!("cargo tree: {line}")))?;
        above.truncate(depth);
        if let Some(parent) = above.last() {
            needs.entry(parent.clone()).or_default().insert(id.clone());
        }
        needs.entry(id.clone()).or_default();
        above.push(id);
    }
    Ok(needs)
}

/// The digests of the archives in `Cargo.lock`.
fn read_lock(text: &str) -> Result<BTreeMap<Id, String>, ReleaseError> {
    let lock: toml::Table = text
        .parse()
        .map_err(|error| ReleaseError::refused(format!("Cargo.lock: {error}")))?;
    let packages = lock.get("package").and_then(toml::Value::as_array);
    Ok(packages
        .into_iter()
        .flatten()
        .filter_map(|package| {
            let field = |name| Some(package.get(name)?.as_str()?.to_owned());
            Some(((field("name")?, field("version")?), field("checksum")?))
        })
        .collect())
}

/// What the crates say about themselves. The ones below a folder of `ours` are
/// our own: a workspace has only some of them as its members.
fn describe(
    metadata: &Value,
    digests: &BTreeMap<Id, String>,
    ours: &[PathBuf],
) -> BTreeMap<Id, Crate> {
    let list = |value: &Value| -> Vec<String> {
        let items = value.as_array().into_iter().flatten();
        items.filter_map(Value::as_str).map(str::to_owned).collect()
    };
    let packages = metadata["packages"].as_array().into_iter().flatten();
    packages
        .filter_map(|package| {
            let field = |name: &str| package[name].as_str().map(str::to_owned);
            let id = (field("name")?, field("version")?);
            let folder = Path::new(&field("manifest_path")?).parent()?.to_owned();
            let one = Crate {
                name: id.0.clone(),
                version: id.1.clone(),
                ours: ours.iter().any(|of_ours| folder.starts_with(of_ours)),
                source: field("source"),
                sha256: digests.get(&id).cloned(),
                licence: field("license"),
                authors: list(&package["authors"])
                    .iter()
                    .map(|author| author.split('<').next().unwrap_or_default().trim())
                    .filter(|author| !author.is_empty())
                    .map(str::to_owned)
                    .collect(),
                repository: field("repository"),
                folder,
            };
            Some((id, one))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(name: &str, version: &str) -> Id {
        (name.to_owned(), version.to_owned())
    }

    #[test]
    fn a_tree_is_read_back_into_what_needs_what() {
        let needs = read_tree(
            "0one v0.0.0 (C:\\a folder\\one)\n\
             1deep v1.2.3+4.5\n\
             2deeper v0.1.0 (https://example.org/deeper?rev=1#1)\n\
             1wide v2.0.0\n\
             \n\
             0two v0.0.0 (C:\\a folder\\two)\n\
             1deep v1.2.3+4.5 (*)\n",
        )
        .expect("read");
        assert_eq!(needs.len(), 5);
        assert_eq!(
            needs[&id("one", "0.0.0")],
            [id("deep", "1.2.3+4.5"), id("wide", "2.0.0")].into()
        );
        assert_eq!(needs[&id("two", "0.0.0")], [id("deep", "1.2.3+4.5")].into());
        assert_eq!(
            needs[&id("deep", "1.2.3+4.5")],
            [id("deeper", "0.1.0")].into()
        );
        for wrong in ["one v1", "0one", "0one 1.0", "0one v1\n2two v1"] {
            assert!(read_tree(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_program_has_what_it_needs_and_no_more() {
        let needs = read_tree("0one v0\n1deep v1\n2deeper v1\n0two v0\n1wide v1\n").expect("read");
        let crates = needs
            .keys()
            .map(|id| {
                let one = Crate {
                    ours: id.1 == "0",
                    ..Crate::default()
                };
                (id.clone(), one)
            })
            .collect();
        let linked = Linked { crates, needs };
        let one = linked.of_program("one").expect("there");
        assert_eq!(
            one.crates
                .keys()
                .map(|id| id.0.as_str())
                .collect::<Vec<_>>(),
            ["deep", "deeper", "one"]
        );
        assert!(
            linked.of_program("deep").is_err(),
            "not one of the workspace"
        );
        let mut both = one;
        both.add(linked.of_program("two").expect("there"));
        assert_eq!(both, linked);
    }
}
