//! What the command says about the programs as they are.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use serde_json::Value;

use super::known::{WITHOUT_TEXT, WORKS};
use super::*;
use crate::windows::TARGET;

/// Every product for every target it is shipped for.
const SHIPPED: [(Product, &str); 5] = [
    (Product::Client, TARGET),
    (Product::Server, TARGET),
    (Product::Server, "x86_64-unknown-linux-gnu"),
    (Product::Server, "aarch64-unknown-linux-gnu"),
    (Product::Client, "aarch64-apple-darwin"),
];

static PAPERS: LazyLock<Vec<Papers>> = LazyLock::new(|| {
    SHIPPED
        .iter()
        .map(|(product, target)| papers(*product, target).expect("every licence has its text"))
        .collect()
});

fn bills() -> impl Iterator<Item = (&'static str, Value)> {
    PAPERS
        .iter()
        .flat_map(|papers| &papers.boms)
        .map(|(name, text)| {
            let bill = serde_json::from_str(text).expect("JSON");
            (name.as_str(), bill)
        })
}

#[test]
fn every_package_has_notices_of_what_is_in_it() {
    let has = |papers: &Papers, name: &str| papers.notices.contains(&format!("\n{name}"));
    let [client, windows, linux, arm, mac] = PAPERS.as_slice() else {
        panic!("five");
    };
    for papers in &*PAPERS {
        for name in [
            "SQLite 3.",
            "Opus 1.",
            "ring 0.",
            "rav1d 1.",
            "Rust standard library 1.",
        ] {
            assert!(has(papers, name), "{name}");
        }
        // Only a test, a build script or a macro needs these.
        for name in ["tempfile ", "cc ", "syn ", "serde_derive "] {
            assert!(!has(papers, name), "{name}");
        }
        // Nothing of the choice that is not taken.
        assert!(!papers.notices.contains("GNU GENERAL PUBLIC LICENSE"));
        assert!(!papers.notices.contains('\r'));
    }
    for name in ["Phosphor Icons", "lurq 0.", "NVIDIA Video Codec SDK"] {
        assert!(has(client, name), "{name}");
    }
    assert!(
        client
            .notices
            .contains("the Parties client and its installer")
    );
    for name in ["Phosphor Icons", "lurq 0.", "objc2-screen-capture-kit 0."] {
        assert!(has(mac, name), "{name}");
    }
    assert!(!has(mac, "windows") && !mac.notices.contains("its installer"));
    assert!(!has(client, "objc2"));
    assert!(!has(linux, "lurq "));
    assert!(has(windows, "windows-service ") && !has(windows, "alsa "));
    assert!(has(linux, "alsa ") && !has(linux, "windows"));
    assert!(has(arm, "alsa "));
}

/// The tables say nothing about crates that are gone.
#[test]
fn every_entry_of_the_tables_is_used() {
    let names: BTreeSet<_> = bills()
        .flat_map(|(_, bill)| {
            let components = bill["components"].as_array().expect("a list").clone();
            components
                .into_iter()
                .filter_map(|one| Some(one["name"].as_str()?.to_owned()))
        })
        .collect();
    for known in WITHOUT_TEXT {
        assert!(names.contains(known.name), "{}", known.name);
    }
    for work in WORKS {
        assert!(names.contains(work.name), "{}", work.name);
    }
}

#[test]
fn the_same_sources_give_the_same_files() {
    let (product, target) = SHIPPED[0];
    assert_eq!(papers(product, target).expect("again"), PAPERS[0]);
}

/// What the CycloneDX schema asks of the parts that are used here.
#[test]
fn a_bill_of_materials_is_well_formed() {
    let mut names = Vec::new();
    for (name, bill) in bills() {
        names.push(name);
        assert_eq!(bill["bomFormat"], "CycloneDX", "{name}");
        assert_eq!(bill["specVersion"], sbom::SPEC_VERSION);
        assert_eq!(bill["version"], 1);
        let program = &bill["metadata"]["component"];
        assert_eq!(program["type"], "application");
        assert!(name.starts_with(&format!("{}-", program["name"].as_str().expect("text"))));

        let components = bill["components"].as_array().expect("a list");
        assert!(components.len() > 20, "{name}");
        let mut known = BTreeSet::from([program["bom-ref"].as_str().expect("text")]);
        for one in components {
            let text = |field: &str| one[field].as_str().unwrap_or_default();
            assert_eq!(text("type"), "library", "{one}");
            assert!(!text("name").is_empty(), "{one}");
            assert!(known.insert(text("bom-ref")), "{one} twice");
            let licence = one["licenses"][0]["expression"].as_str().expect("text");
            let read = expression::Expression::parse(licence).expect(licence);
            assert_eq!(read.to_string(), licence, "written the way SPDX does");
            let purl = text("purl");
            assert!(purl.is_empty() || purl.starts_with("pkg:"), "{purl}");
            assert!(!purl.contains(['+', ' ']), "{purl}");
            if let Some(hash) = one.get("hashes") {
                assert_eq!(hash[0]["alg"], "SHA-256");
                let digest = hash[0]["content"].as_str().expect("text");
                assert_eq!(digest.len(), 64);
                assert!(digest.chars().all(|digit| digit.is_ascii_hexdigit()));
            } else {
                // Out of the workspace, from Git, or inside of a crate.
                assert!(!purl.starts_with("pkg:cargo/") || purl.contains("vcs_url="));
            }
        }
        let dependencies = bill["dependencies"].as_array().expect("a list");
        let mut told = BTreeSet::new();
        for one in dependencies {
            assert!(
                told.insert(one["ref"].as_str().expect("text")),
                "{one} twice"
            );
            let needs = one["dependsOn"].as_array().expect("a list");
            let distinct: BTreeSet<_> = needs.iter().filter_map(Value::as_str).collect();
            assert_eq!(distinct.len(), needs.len(), "{one}");
            assert!(distinct.is_subset(&known), "{one}");
        }
        assert_eq!(told, known, "{name}: every part says what it needs");
    }
    let version = env!("CARGO_PKG_VERSION");
    assert_eq!(names[0], format!("parties-{version}-{TARGET}.cdx.json"));
    assert_eq!(names.len(), 9);
}

#[test]
fn a_crate_with_a_correction_of_ours_is_not_called_the_one_of_the_registry() {
    let (_, bill) = bills()
        .find(|(name, _)| name.starts_with("parties-") && name.contains(TARGET))
        .expect("the client");
    let components = bill["components"].as_array().expect("a list");
    let swash = components.iter().find(|one| one["name"] == "swash");
    let swash = swash.expect("what draws the glyphs (vendor/swash)");
    let version = swash["version"].as_str().expect("text");
    assert_eq!(swash["bom-ref"], format!("parties:swash@{version}"));
    assert!(swash.get("purl").is_none(), "{swash}");
    let from = &swash["pedigree"]["ancestors"][0];
    assert_eq!(from["purl"], format!("pkg:cargo/swash@{version}"));
}

#[test]
fn the_files_are_written_with_the_notices_first() {
    let temp = tempfile::tempdir().expect("a directory");
    let out = temp.path().join("new");
    let written = write(&PAPERS[1], &out).expect("written");
    assert_eq!(written.len(), 3);
    assert_eq!(written[0], out.join(NOTICES_FILE));
    let text = fs::read_to_string(&written[0]).expect("read");
    assert_eq!(text, PAPERS[1].notices);
}
