//! The software bill of materials of one program: CycloneDX 1.6, in JSON.
//!
//! It lists every crate that is linked in, the project's own included, the
//! works inside of them ([`super::known::WORKS`]), the standard library, what
//! is beside the crates in the package for Android, and which of them needs
//! which. It carries no serial number and no time,
//! which the format leaves open: the same sources give the same bytes.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::Program;
use super::collect::{Kind, Part};
use super::graph::{Crate, Id, Linked};
use super::java;
use crate::ReleaseError;

/// The version of the format.
pub const SPEC_VERSION: &str = "1.6";

/// Writes the bill of `program`, built for `target`.
///
/// # Errors
///
/// A [`ReleaseError`] when the program is not in `linked`.
pub fn write(
    program: &Program,
    target: &str,
    linked: &Linked,
    parts: &[Part],
) -> Result<String, ReleaseError> {
    let version = linked.version_of(program.package)?;
    let root: Id = (program.package.to_owned(), version.to_owned());
    let mut components = Vec::new();
    let mut depends: BTreeMap<String, Vec<String>> = linked
        .needs
        .iter()
        .map(|(id, needs)| {
            let needs = needs.iter().map(|id| reference(&linked.crates[id]));
            (reference(&linked.crates[id]), needs.collect())
        })
        .collect();

    for one in linked.crates.values().filter(|one| one.ours) {
        if one.name != root.0 {
            let licence = one.licence.as_deref().unwrap_or_default();
            components.push(component(one, &reference(one), licence));
        }
    }
    let mut of_the_program = Vec::new();
    for part in parts {
        let made = match &part.kind {
            Kind::Crate(id) => {
                let one = &linked.crates[id];
                component(one, &reference(one), &part.licence)
            }
            Kind::Work { inside, purl } => {
                let owner = reference(&linked.crates[inside]);
                let name = format!("{owner}#{}", slug(&part.name));
                depends.entry(owner).or_default().push(name.clone());
                let version = part.version.as_ref();
                let purl = purl
                    .zip(version)
                    .map(|(purl, version)| format!("{purl}@{version}"));
                other(part, &name, purl)
            }
            Kind::Std => {
                let name = "rust-std".to_owned();
                of_the_program.push(name.clone());
                other(part, &name, None)
            }
            Kind::Beside { purl } => {
                let name = purl.clone().unwrap_or_else(|| slug(&part.name));
                of_the_program.push(name.clone());
                other(part, &name, purl.clone())
            }
            Kind::JavaWork { inside } => {
                let owner = java::purl(inside);
                let name = format!("{owner}#{}", slug(&part.name));
                depends.entry(owner).or_default().push(name.clone());
                other(part, &name, None)
            }
        };
        components.push(made);
    }
    let program_needs = depends.entry(reference(&linked.crates[&root]));
    program_needs.or_default().extend(of_the_program);
    components.sort_by_cached_key(|one| one["bom-ref"].to_string());

    let dependencies: Vec<_> = components
        .iter()
        .filter_map(|one| one["bom-ref"].as_str())
        .chain([reference(&linked.crates[&root]).as_str()])
        .map(|name| {
            let mut needs = depends.get(name).cloned().unwrap_or_default();
            needs.sort();
            json!({ "ref": name, "dependsOn": needs })
        })
        .collect();
    let licence = linked.crates[&root].licence.as_deref().unwrap_or_default();
    let bill = json!({
        "$schema": format!("http://cyclonedx.org/schema/bom-{SPEC_VERSION}.schema.json"),
        "bomFormat": "CycloneDX",
        "specVersion": SPEC_VERSION,
        "version": 1,
        "metadata": {
            "lifecycles": [{ "phase": "build" }],
            "tools": { "components": [{
                "type": "application",
                "name": env!("CARGO_PKG_NAME"),
                "version": env!("CARGO_PKG_VERSION"),
            }]},
            "component": {
                "type": "application",
                "bom-ref": reference(&linked.crates[&root]),
                "name": program.binary,
                "version": version,
                "licenses": [{ "expression": licence }],
            },
            "properties": [{ "name": "parties:target", "value": target }],
        },
        "components": components,
        "dependencies": dependencies,
    });
    Ok(format!("{bill:#}\n"))
}

/// Whether a crate of others is built from a copy in this repository, with a
/// correction of ours (`vendor/`): it comes from no registry then.
fn is_corrected(one: &Crate) -> bool {
    !one.ours && one.source.is_none()
}

/// What a crate is called within the bill: its package URL, or a name of
/// our own for a crate that is in no registry.
fn reference(one: &Crate) -> String {
    let at = format!("{}@{}", one.name, one.version);
    if one.ours || is_corrected(one) {
        return format!("parties:{at}");
    }
    let git = one.source.as_deref().filter(|url| url.starts_with("git+"));
    match git {
        // `git+https://host/path?rev=<rev>#<commit>`
        Some(url) => {
            let commit = url.rsplit_once('#').map_or("", |(_, commit)| commit);
            let address = url.split(['?', '#']).next().unwrap_or_default();
            let address = address.replace(':', "%3A").replace('/', "%2F");
            let address = address.replace('+', "%2B");
            format!("pkg:cargo/{}?vcs_url={address}%40{commit}", escaped(&at))
        }
        None => format!("pkg:cargo/{}", escaped(&at)),
    }
}

/// A version may have a plus, which a package URL writes as `%2B`.
fn escaped(text: &str) -> String {
    text.replace('+', "%2B")
}

fn component(one: &Crate, name: &str, licence: &str) -> Value {
    let mut made = json!({
        "type": "library",
        "bom-ref": name,
        "name": one.name,
        "version": one.version,
        "licenses": [{ "expression": licence }],
    });
    if is_corrected(one) {
        // It is not the package of the registry, but what is known of that
        // one, a weakness for example, may hold for it.
        let at = format!("{}@{}", one.name, one.version);
        made["pedigree"] = json!({ "ancestors": [{
            "type": "library",
            "name": one.name,
            "version": one.version,
            "purl": format!("pkg:cargo/{}", escaped(&at)),
        }] });
    } else if !one.ours {
        made["purl"] = json!(name);
    }
    if let Some(digest) = &one.sha256 {
        made["hashes"] = json!([{ "alg": "SHA-256", "content": digest }]);
    }
    if let Some(url) = &one.repository {
        made["externalReferences"] = json!([{ "type": "vcs", "url": url }]);
    }
    made
}

fn other(part: &Part, name: &str, purl: Option<String>) -> Value {
    let mut made = json!({
        "type": "library",
        "bom-ref": name,
        "name": part.name,
        "licenses": [{ "expression": part.licence }],
    });
    if let Some(version) = &part.version {
        made["version"] = json!(version);
    }
    if let Some(purl) = purl {
        made["purl"] = json!(purl);
    }
    if let Some(url) = &part.url {
        made["externalReferences"] = json!([{ "type": "website", "url": url }]);
    }
    made
}

/// The letters and digits of a name, in lower case, with hyphens between.
fn slug(name: &str) -> String {
    let letters: String = name
        .to_lowercase()
        .chars()
        .map(|letter| {
            if letter.is_ascii_alphanumeric() {
                letter
            } else {
                ' '
            }
        })
        .collect();
    letters.split_whitespace().collect::<Vec<_>>().join("-")
}
