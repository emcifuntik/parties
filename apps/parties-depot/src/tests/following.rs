//! What follows a change: the cache, and the copies in KV.

use parties_update::{Manifest, SignedAt};

use crate::delete::{BATCH, BATCHES};
use crate::testing::{
    Call, KV_LAG, Steps, Trial, finish, manifest, package, packages, secret, version,
};

const WINDOWS: &str = "windows-x86_64";
const MANIFEST: &str = "/client/mixer/manifest";
const LIST: &str = "/client/features";
const EMPTY_LIST: &str = "PARTIES-FEATURES 1\n";
/// The calls that write something or that the platform counts dearly.
const DEAR: [Call; 7] = [
    Call::Write,
    Call::Store,
    Call::List,
    Call::Remove,
    Call::PutCopy,
    Call::RemoveCopy,
    Call::Purge,
];

fn later(release: &Manifest, rollout: u8) -> Manifest {
    let mut later = release.clone();
    later.rollout = rollout;
    later.signed = SignedAt::parse("2026-12-22T11:00:00Z").expect("a moment");
    later
}

/// Everything a client reads of a channel with 2.0.1.
fn paths() -> [String; 5] {
    let file = package("2.0.1", WINDOWS);
    let own = ["manifest", "releases.json", "latest/windows-x86_64", &file];
    let [a, b, c, d] = own.map(|name| format!("/client/mixer/{name}"));
    [a, b, c, d, LIST.to_owned()]
}

/// Lets `change` go on step by step, with somebody who reads everything
/// between any two of them, as they may at every place on the network.
fn among_readers<T>(trial: &Trial, change: impl Future<Output = T>) -> T {
    let mut change = Steps::of(change);
    for path in paths() {
        trial.visit(&path);
    }
    while change.go() {
        for path in paths() {
            trial.visit(&path);
        }
    }
    change.finish()
}

#[test]
fn a_release_is_seen_at_once_whoever_read_before() {
    let trial = Trial::new();
    let old = trial.release("mixer", "2.0.1", 1, 100);
    let new = later(&old, 0);
    let done = among_readers(&trial, trial.publishing(&new));
    assert_eq!(done.status, 201, "{done:?}");
    assert!(done.text().contains("usually at once"), "{}", done.text());
    let sealed = new.seal(&secret()).expect("sealed");
    assert_eq!(trial.visit(MANIFEST).body, sealed);
    assert_eq!(trial.visit(LIST).text(), EMPTY_LIST);
    assert_eq!(
        trial.visit("/client/mixer/latest/windows-x86_64").status,
        404
    );
    // A package that was not there a moment ago is there.
    let bytes = b"next";
    let next = manifest(
        "mixer",
        "2.0.2",
        1,
        100,
        packages("2.0.2", &[(WINDOWS, bytes)]),
    );
    let next = Manifest {
        signed: SignedAt::parse("2026-12-22T12:00:00Z").expect("a moment"),
        ..next
    };
    let path = format!("/client/mixer/{}", package("2.0.2", WINDOWS));
    assert_eq!(trial.visit(&path).status, 404);
    trial.upload("mixer", &package("2.0.2", WINDOWS), bytes);
    assert_eq!(trial.publish(&next).status, 201);
    assert_eq!(trial.visit(&path).text(), "next");
}

#[test]
fn a_deleted_feature_is_gone_at_once_whoever_read_before() {
    let trial = Trial::new();
    trial.release("mixer", "2.0.1", 1, 100);
    // More files than one request removes: the cache does not wait for the
    // last of them.
    for number in 0..BATCH as usize * BATCHES {
        let key = format!("files/mixer/0/names/f{number:05}");
        trial.world.place(&key, b"{}", "");
    }
    let first = among_readers(&trial, trial.deleting("mixer"));
    assert_eq!(first.status, 202, "{first:?}");
    assert_eq!(trial.world.count(Call::Purge), 2, "the release, the mark");
    is_gone(&trial);
    // The rest does not empty the cache again and again.
    assert_eq!(trial.delete("mixer").status, 200);
    assert_eq!(trial.world.count(Call::Purge), 3);
    is_gone(&trial);
}

fn is_gone(trial: &Trial) {
    for path in &paths()[..4] {
        assert_eq!(trial.visit(path).status, 410, "{path}");
    }
    assert_eq!(trial.visit(LIST).text(), EMPTY_LIST);
}

#[test]
fn an_answer_that_was_on_its_way_does_not_outlive_a_deletion() {
    let trial = Trial::new();
    trial.release("mixer", "2.0.1", 1, 100);
    let late = paths().map(|path| (trial.get(&path), path));
    let mut deletion = Steps::of(trial.deleting("mixer"));
    let purges = trial.world.count(Call::Purge);
    deletion.go_until(|| trial.world.count(Call::Purge) > purges);
    for (got, path) in &late {
        assert!(matches!(got.status, 200 | 302), "{path}");
        trial.world.cache(path, got);
    }
    assert_eq!(deletion.finish().status, 200);
    is_gone(&trial);
}

#[test]
fn a_name_that_is_used_again_brings_nothing_old() {
    let trial = Trial::new();
    let old = trial.release("mixer", "2.0.1", 1, 100);
    let name = &old.packages[0].name;
    let path = format!("/client/mixer/{name}");
    assert_eq!(trial.visit(&path).text(), "mixer 2.0.1");
    // The cache keeps everything: the deletion says so, and the page too.
    trial.world.fails.replace(vec![(Call::Purge, 0)]);
    let failed = trial.delete("mixer");
    assert_eq!(failed.status, 503, "{failed:?}");
    assert!(
        failed.text().contains("delete it again"),
        "{}",
        failed.text()
    );
    assert_eq!(trial.visit(&path).status, 200);
    // It is used again all the same, with other bytes under the old name.
    trial.world.fails.take();
    assert_eq!(trial.upload("mixer", name, b"other").status, 201);
    let packages = packages("2.0.1", &[(WINDOWS, b"other")]);
    let new = manifest("mixer", "2.0.1", 2, 100, packages);
    assert_eq!(trial.publish(&new).status, 201);
    assert_eq!(trial.visit(&path).text(), "other");
    // To delete it once more is enough where that is what was wanted.
    trial.world.fails.replace(vec![(Call::Purge, 0)]);
    assert_eq!(trial.delete("mixer").status, 503);
    trial.world.fails.take();
    assert_eq!(trial.delete("mixer").status, 200);
    is_gone(&trial);
}

#[test]
fn the_same_manifest_again_costs_one_read() {
    let trial = Trial::new();
    let release = trial.release("mixer", "2.0.1", 1, 100);
    let everything = trial.world.everything();
    trial.world.calls.borrow_mut().clear();
    for _ in 0..3 {
        let again = trial.publish(&release);
        assert_eq!(again.status, 200, "{again:?}");
        assert!(again.text().starts_with("it is published already"));
    }
    let calls = trial.world.calls.borrow().clone();
    assert_eq!(calls, [Call::Whole, Call::Read].repeat(3));
    assert_eq!(trial.world.everything(), everything);
}

#[test]
fn only_what_is_missing_is_done_again() {
    for (fails, done, words) in [
        (Call::Purge, Call::PutCopy, "15 minutes at the latest"),
        (Call::PutCopy, Call::Purge, "when R2 fails"),
    ] {
        let trial = Trial::new();
        trial.upload("mixer", &package("2.0.1", WINDOWS), b"good");
        let packages = packages("2.0.1", &[(WINDOWS, b"good")]);
        let release = manifest("mixer", "2.0.1", 1, 100, packages);
        trial.world.fails.replace(vec![(fails, 0)]);
        let first = trial.publish(&release);
        assert_eq!(first.status, 201, "{first:?}");
        assert!(first.text().contains(words), "{}", first.text());
        assert!(first.text().contains("bring the same manifest again"));
        assert_eq!(trial.get(MANIFEST).status, 200);
        trial.world.calls.borrow_mut().clear();
        // It fails again: nothing is written.
        assert_eq!(trial.publish(&release).status, 200);
        assert_eq!(trial.world.count(Call::Write), 0);
        trial.world.fails.take();
        assert_eq!(trial.publish(&release).status, 200);
        assert_eq!(trial.world.count(done), 0, "{fails:?}");
        trial.world.calls.borrow_mut().clear();
        assert_eq!(trial.publish(&release).status, 200);
        for call in DEAR {
            assert_eq!(trial.world.count(call), 0, "{fails:?}: {call:?}");
        }
    }
}

#[test]
fn a_copy_answers_only_when_r2_does_not() {
    let trial = Trial::new();
    let old = trial.release("mixer", "2.0.1", 1, 100);
    trial.world.now.set(KV_LAG);
    let new = later(&old, 50);
    assert_eq!(trial.publish(&new).status, 201);
    let [old, new] = [old, new].map(|one| one.seal(&secret()).expect("sealed"));
    // KV still has the old one here, and nobody reads it.
    trial.world.calls.borrow_mut().clear();
    assert_eq!(trial.get(MANIFEST).body, new);
    assert_eq!(trial.get(LIST).status, 200);
    assert_eq!(*trial.world.calls.borrow(), [Call::Read, Call::List]);
    trial
        .world
        .fails
        .replace(vec![(Call::Read, 0), (Call::List, 0)]);
    let got = trial.get(MANIFEST);
    assert_eq!((got.status, &got.body), (200, &old));
    assert_eq!(got.header("Cache-Control"), "public, max-age=60");
    trial.world.now.set(2 * KV_LAG);
    assert_eq!(trial.get(MANIFEST).body, new);
    let list = trial.get(LIST);
    assert!(
        list.text()
            .contains(&format!("mixer {} ", version("2.0.1")))
    );
    assert_eq!(list.header("Cache-Control"), "public, max-age=60");
    // Without a copy it is a failure, and never the end of a feature.
    assert_eq!(trial.get("/client/tabs/manifest").status, 503);
    // The copy goes with the feature.
    trial.world.fails.take();
    assert_eq!(trial.delete("mixer").status, 200);
    trial.world.now.set(3 * KV_LAG);
    trial.world.fails.replace(vec![(Call::Read, 0)]);
    assert_eq!(trial.get(MANIFEST).status, 503);
}

#[test]
fn a_reader_changes_nothing() {
    let trial = Trial::new();
    trial.release("mixer", "2.0.1", 1, 100);
    trial.world.copies.borrow_mut().clear();
    trial.world.calls.borrow_mut().clear();
    for path in paths() {
        finish(trial.visiting(&path));
    }
    for call in DEAR.into_iter().filter(|call| *call != Call::List) {
        assert_eq!(trial.world.count(call), 0, "{call:?}");
    }
    assert_eq!(trial.world.count(Call::List), 1, "for the features alone");
}
