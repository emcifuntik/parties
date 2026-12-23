//! Requests that run into each other, in every order that matters.

use parties_update::Manifest;

use crate::testing::{Call, Got, Trial, finish, interleave, manifest, package, packages, secret};

const WINDOWS: &str = "windows-x86_64";

/// Orders of the steps of two requests: each of them alone first, in turns,
/// each of them stopped after every number of steps, and mixed at random.
fn orders() -> Vec<Vec<bool>> {
    const STEPS: usize = 40;
    let mut orders = Vec::new();
    for stop in 0..STEPS {
        orders.push((0..STEPS * 4).map(|step| step < stop).collect());
        orders.push((0..STEPS * 4).map(|step| step >= stop).collect());
        orders.push(
            (0..STEPS * 4)
                .map(|step| step < stop || step % 2 == 0)
                .collect(),
        );
    }
    let mut state = 7_u64;
    for _ in 0..150 {
        let mut coin = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            state >> 63 == 1
        };
        orders.push((0..STEPS * 4).map(|_| coin()).collect());
    }
    orders
}

fn run<A, B>(
    order: &[bool],
    one: impl Future<Output = A>,
    other: impl Future<Output = B>,
) -> (A, B) {
    interleave(one, other, |step| order.get(step).copied().unwrap_or(true))
}

/// A Depot that has the keys of both issuers: whoever waits for the other
/// one to fetch them would give up when that one is stopped for long.
fn trial() -> Trial {
    let trial = Trial::new();
    let name = package("2.0.1", WINDOWS);
    assert_eq!(trial.upload("other", &name, b"other").status, 201);
    assert_eq!(trial.delete("nothing").status, 404);
    trial
}

fn release(of: &str, minute: u8, bytes: &[u8]) -> Manifest {
    manifest("mixer", of, minute, 100, packages(of, &[(WINDOWS, bytes)]))
}

/// What a client reads now fits together: the manifest is `expected`, KV has
/// the same, and every package it names is there with its bytes.
fn is_whole(trial: &Trial, expected: &Manifest) {
    let sealed = expected.seal(&secret()).expect("sealed");
    assert_eq!(trial.get("/client/mixer/manifest").body, sealed);
    assert_eq!(trial.world.copies.borrow()["manifest/mixer"], sealed);
    for package in &expected.packages {
        let got = trial.get(&format!("/client/mixer/{}", package.name));
        assert_eq!(got.body.len() as u64, package.size);
        let digest = parties_update::hex::encode(&package.sha256);
        assert_eq!(got.header("Parties-Sha256"), digest);
    }
}

#[test]
fn of_two_publications_the_newer_one_stands() {
    let (older, newer) = (release("2.0.1", 1, b"one"), release("2.0.2", 2, b"two"));
    for order in orders() {
        let trial = trial();
        trial.upload("mixer", &older.packages[0].name, b"one");
        trial.upload("mixer", &newer.packages[0].name, b"two");
        let (first, second) = run(&order, trial.publishing(&older), trial.publishing(&newer));
        assert_eq!(second.status, 201, "{second:?}");
        assert!(matches!(first.status, 201 | 409), "{first:?}");
        is_whole(&trial, &newer);
        let copies = trial.get("/client/features");
        assert!(copies.text().contains("feature mixer 2.0.2 "), "{copies:?}");
    }
}

#[test]
fn two_features_published_at_once_are_both_listed() {
    for order in orders() {
        let trial = trial();
        let name = package("2.0.1", WINDOWS);
        let of = |feature: &str| {
            manifest(
                feature,
                "2.0.1",
                1,
                100,
                packages("2.0.1", &[(WINDOWS, b"x")]),
            )
        };
        trial.upload("mixer", &name, b"x");
        trial.upload("tabs", &name, b"x");
        run(
            &order,
            trial.publishing(&of("mixer")),
            trial.publishing(&of("tabs")),
        );
        let copy = trial.world.copies.borrow()["features"].clone();
        let copy = String::from_utf8(copy).expect("text");
        assert!(
            copy.contains("feature mixer ") && copy.contains("feature tabs "),
            "{copy}"
        );
    }
}

#[test]
fn an_upload_never_changes_what_is_being_published() {
    never_changes_what_is_being_published(false);
}

#[test]
fn nor_does_one_after_a_publication_that_ended_half_way() {
    never_changes_what_is_being_published(true);
}

/// `is_claimed`: another publication claimed the file before and went no
/// further.
fn never_changes_what_is_being_published(is_claimed: bool) {
    let first = release("2.0.1", 1, b"first");
    let name = first.packages[0].name.clone();
    let mut both = 0;
    for order in orders() {
        let trial = trial();
        trial.upload("mixer", &name, b"first");
        if is_claimed {
            trial.world.fails.replace(vec![(Call::Write, 1)]);
            assert_eq!(trial.publish(&first).status, 503);
            trial.world.fails.take();
        }
        let (published, uploaded): (Got, Got) = run(
            &order,
            trial.publishing(&first),
            trial.uploading("mixer", &name, b"other"),
        );
        match (published.status, uploaded.status) {
            (201, 409) => is_whole(&trial, &first),
            (409, 200) => {
                assert_eq!(trial.get(&format!("/client/mixer/{name}")).text(), "other");
                assert_eq!(trial.get("/client/mixer/manifest").status, 404);
                both += 1;
            }
            _ => panic!("{published:?} {uploaded:?}"),
        }
        assert_eq!(trial.world.keys("files/mixer/0/bytes/").len(), 1);
    }
    assert!(both > 0, "the upload was never the first");
}

#[test]
fn two_uploads_at_once_never_change_what_is_being_published() {
    const MAC: &str = "macos-arm64";
    let of = |minute, mac: &[u8]| {
        let files: &[(&str, &[u8])] = &[(MAC, mac), (WINDOWS, b"first")];
        manifest("mixer", "2.0.1", minute, 100, packages("2.0.1", files))
    };
    let (half, next) = (of(1, b"old"), of(2, b"new"));
    let (windows, mac) = (package("2.0.1", WINDOWS), package("2.0.1", MAC));
    let mut both = 0;
    // The upload is stopped around its look at the channel, and again around
    // its own write there. The other upload and the publication go on in
    // between, as far as to around the claims.
    for (reads, others, writes) in (2..5)
        .flat_map(|reads| (10..26).map(move |others| (reads, others)))
        .flat_map(|(reads, others)| (2..8).map(move |writes| (reads, others, writes)))
    {
        let trial = trial();
        trial.upload("mixer", &windows, b"first");
        trial.upload("mixer", &mac, b"old");
        // This one claims both files, and goes no further.
        trial.world.fails.replace(vec![(Call::Write, 2)]);
        assert_eq!(trial.publish(&half).status, 503);
        trial.world.fails.take();
        let first_stop = reads + others;
        let order: Vec<bool> = (0..first_stop + writes)
            .map(|step| step < reads || step >= first_stop)
            .chain([false; 80])
            .collect();
        let other = async {
            let uploaded = trial.uploading("mixer", &mac, b"new").await;
            (uploaded, trial.publishing(&next).await)
        };
        let (uploaded, (replaced, published)) =
            run(&order, trial.uploading("mixer", &windows, b"other"), other);
        match (uploaded.status, replaced.status, published.status) {
            (409, 200, 201) => {
                is_whole(&trial, &next);
                both += 1;
            }
            // The upload was quicker than the publication, or than the
            // other upload.
            (200, 200 | 409, 409) => {
                assert_eq!(trial.get("/client/mixer/manifest").status, 404);
            }
            _ => panic!("{reads} {others} {writes}: {uploaded:?} {replaced:?} {published:?}"),
        }
    }
    assert!(both > 0, "the publication was never the first");
}

#[test]
fn of_two_uploads_of_a_name_one_is_there_whole() {
    let name = package("2.0.1", WINDOWS);
    for order in orders() {
        for is_there in [false, true] {
            let trial = trial();
            if is_there {
                trial.upload("mixer", &name, b"one");
            }
            let (one, two) = run(
                &order,
                trial.uploading("mixer", &name, b"one"),
                trial.uploading("mixer", &name, b"two"),
            );
            assert!(matches!(one.status, 200 | 201 | 409), "{one:?}");
            assert!(one.status != 409 || two.status != 409);
            let text = trial
                .get(&format!("/client/mixer/{name}"))
                .text()
                .to_owned();
            assert!(text == "one" || text == "two", "{text:?}");
            assert_eq!(trial.world.keys("files/mixer/0/bytes/").len(), 1);
        }
    }
}

#[test]
fn a_deleted_feature_stays_deleted_whoever_comes_meanwhile() {
    let next = release("2.0.2", 2, b"two");
    for order in orders() {
        let trial = trial();
        trial.release("mixer", "2.0.1", 1, 100);
        trial.upload("mixer", &next.packages[0].name, b"two");
        let (deleted, published) = run(&order, trial.deleting("mixer"), trial.publishing(&next));
        assert_eq!(deleted.status, 200, "{deleted:?}");
        assert!(matches!(published.status, 201 | 409), "{published:?}");
        assert_eq!(trial.get("/client/mixer/manifest").status, 410);
        assert!(!trial.world.copies.borrow().contains_key("manifest/mixer"));
        assert_eq!(trial.get("/client/features").text(), "PARTIES-FEATURES 1\n");
        assert_eq!(trial.world.keys("files/mixer/"), Vec::<String>::new());
    }
}

#[test]
fn a_late_deletion_takes_nothing_of_what_came_after_it() {
    let next = release("2.0.2", 2, b"two");
    let name = next.packages[0].name.clone();
    let mut survived = 0;
    for order in orders() {
        let trial = trial();
        trial.release("mixer", "2.0.1", 1, 100);
        let again = async {
            trial.deleting("mixer").await;
            trial.uploading("mixer", &name, b"two").await;
            trial.publishing(&next).await.status
        };
        let (late, published) = run(&order, trial.deleting("mixer"), again);
        assert_eq!(late.status, 200, "{late:?}");
        if published == 201 && trial.get("/client/mixer/manifest").status == 200 {
            is_whole(&trial, &next);
            survived += 1;
        } else {
            assert_eq!(trial.get("/client/mixer/manifest").status, 410);
        }
    }
    assert!(survived > 0, "nothing ever came after the deletion");
}

#[test]
fn a_file_that_comes_during_a_deletion_is_never_published_broken() {
    let next = release("2.0.2", 2, b"two");
    let name = next.packages[0].name.clone();
    for order in orders() {
        let trial = trial();
        trial.release("mixer", "2.0.1", 1, 100);
        let (deleted, uploaded) = run(
            &order,
            trial.deleting("mixer"),
            trial.uploading("mixer", &name, b"two"),
        );
        assert_eq!(deleted.status, 200, "{deleted:?}");
        assert!(matches!(uploaded.status, 201 | 409), "{uploaded:?}");
        for path in ["manifest", "releases.json", &name] {
            assert_eq!(trial.get(&format!("/client/mixer/{path}")).status, 410);
        }
        // Nothing is left that nobody would ever find again.
        assert_eq!(trial.world.keys("files/mixer/0/"), Vec::<String>::new());
        // The name can be used again, whether or not that upload counts.
        let published = finish(trial.publishing(&next));
        if published.status == 409 {
            assert!(matches!(
                trial.upload("mixer", &name, b"two").status,
                200 | 201
            ));
            assert_eq!(trial.publish(&next).status, 201);
        }
        is_whole(&trial, &next);
    }
}
