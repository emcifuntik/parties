//! Real bundles, real images and the real programs of the system, in
//! temporary folders. The client in them is a stand-in: nothing here opens a
//! window or comes to the front.

use std::os::unix::fs::PermissionsExt as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use parties_update::Version;

use super::*;

mod refused;
mod stand_in;

use stand_in::{LINE, StandIn, World, executable_of, info_of, sign, tool, writes_into};

/// Far longer than anything here takes.
const LONG: Duration = Duration::from_secs(60);

/// What a client says that may end at any time.
const ANY_TIME: MayEnd<'static> = &|| true;

/// The version every image here is said to hold.
static NEW: Version = Version::new(2, 0, 1);

fn mode(path: &Path) -> u32 {
    fs::metadata(path).expect("there").permissions().mode() & 0o777
}

#[test]
fn the_new_client_takes_the_place_and_the_name_of_the_old_one() {
    let world = World::new();
    let image = world.image_of(&StandIn::of("2.0.1"));
    assert!(is_installed(&executable_of(&world.app)));
    let installer = world.installer();

    // Somebody looks all the time: there is always a whole client.
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let looks = scope.spawn(|| {
            let whole = ["2.0.0", "2.0.1"].map(|version| StandIn::of(version).info());
            let mut looks = 0_u64;
            while !done.load(Ordering::Acquire) {
                let found = info_of(&world.app).expect("a client is there");
                assert!(whole.contains(&found), "{found}");
                looks += 1;
            }
            looks
        });
        let installed = world.install(&image, None);
        done.store(true, Ordering::Release);
        assert!(looks.join().expect("always whole") > 0);
        installed.expect("installed");
    });
    assert!(world.holds("2.0.1"));
    assert!(
        !world.downloads.join(VOLUME).exists(),
        "the image is closed"
    );

    // The old one is kept while it may still run, where nobody else gets to
    // it; the installer of the old client replaces nothing any more.
    let old = world.work().join(mac::APP);
    assert_eq!(info_of(&old).expect("kept"), StandIn::of("2.0.0").info());
    assert_eq!(mode(&world.work()), 0o700);
    let again = installer.start(&world.update(&image), ANY_TIME);
    assert!(matches!(again, Err(StartError::Service(_))), "{again:?}");
    assert!(old.exists() && world.holds("2.0.1"));

    // The new client removes it, and nothing that has another name.
    let apps = world.app.parent().expect("a folder");
    let others = [".parties-update-notes", ".parties-update-", "Other.app"];
    for name in others {
        fs::create_dir(apps.join(name)).expect("made");
    }
    world.installer().clean_up(&world.downloads);
    assert!(!world.work().exists());
    assert!(others.iter().all(|name| apps.join(name).exists()));
    assert!(world.holds("2.0.1"));
}

#[test]
fn a_build_with_a_publisher_takes_nothing_without_their_signature() {
    let world = World::new();
    let image = world.image_of(&StandIn::of("2.0.1"));
    for publisher in ["AB12CD34EF", "Parties"] {
        let refused = world.install(&image, Some(publisher));
        assert!(
            matches!(refused, Err(StartError::Publisher(_))),
            "{refused:?}"
        );
        world.is_untouched();

        // The image itself, without a signature and with one of nobody.
        let signed = |image: &Path| {
            let file = File::open(image).expect("opened");
            world.installer().is_signed_by(&file, image, publisher)
        };
        assert!(!signed(&image));
        let copy = image.with_extension("signed.dmg");
        fs::copy(&image, &copy).expect("copied");
        sign(&copy);
        assert!(!signed(&copy));
    }
}

#[test]
fn a_folder_the_user_may_not_change_is_told_from_other_failures() {
    let world = World::new();
    let image = world.image_of(&StandIn::of("2.0.1"));
    let apps = world.app.parent().expect("a folder").to_owned();
    fs::set_permissions(&apps, fs::Permissions::from_mode(0o555)).expect("closed");
    let refused = world.install(&image, None);
    fs::set_permissions(&apps, fs::Permissions::from_mode(0o755)).expect("opened");
    assert!(matches!(refused, Err(StartError::Folder(_))), "{refused:?}");
    world.is_untouched();

    // The folder is the user's, and the client in it is not.
    fs::set_permissions(&world.app, fs::Permissions::from_mode(0o555)).expect("closed");
    let refused = world.install(&image, None);
    fs::set_permissions(&world.app, fs::Permissions::from_mode(0o755)).expect("opened");
    assert!(matches!(refused, Err(StartError::Folder(_))), "{refused:?}");
    world.is_untouched();
}

#[test]
fn an_attempt_that_was_interrupted_is_cleaned_up() {
    let world = World::new();
    let image = world.image_of(&StandIn::of("2.0.1"));
    let volume = world.downloads.join(VOLUME);
    let interrupt = || {
        let half = world.work().join(mac::APP).join("Contents");
        fs::create_dir_all(&half).expect("made");
        fs::write(half.join("half"), b"a file").expect("written");
        let open = OpenImage::open(&image, &volume).expect("opened");
        // Nobody closes it.
        core::mem::forget(open);
    };

    interrupt();
    // A client that runs from an image does not update itself.
    assert!(!is_installed(&executable_of(&volume.join(mac::APP))));
    world.installer().clean_up(&world.downloads);
    world.is_untouched();
    // Again, with nothing there.
    world.installer().clean_up(&world.downloads);
    world.is_untouched();

    interrupt();
    world.install(&image, None).expect("installed");
    assert!(world.holds("2.0.1"));
    assert!(!volume.exists());
    assert!(!world.work().join(mac::APP).join("Contents/half").exists());
}

#[test]
fn a_client_that_was_moved_or_replaced_by_hand_is_left_alone() {
    let world = World::new();
    let image = world.image_of(&StandIn::of("2.0.1"));
    let installer = world.installer();
    let start = || installer.start(&world.update(&image), ANY_TIME);
    let aside = world.temp.path().join("Aside.app");
    fs::rename(&world.app, &aside).expect("moved");
    assert!(start().is_err());
    assert!(!world.app.exists() && !world.work().exists());
    // The user put a newer one there.
    StandIn::of("2.0.2").put(&world.app);
    assert!(start().is_err());
    assert!(world.holds("2.0.2") && !world.work().exists());
}

#[test]
fn a_client_whose_user_joined_a_call_stays() {
    let world = World::new();
    let image = world.image_of(&StandIn::of("2.0.1"));
    // It is asked last: the copy lies beside the client, checked.
    let asked = std::cell::Cell::new(0);
    let in_call = || {
        assert!(world.work().join(mac::APP).exists());
        assert!(world.holds("2.0.0"));
        asked.set(asked.get() + 1);
        false
    };
    let refused = world.installer().start(&world.update(&image), &in_call);
    assert_eq!(refused, Err(StartError::InCall));
    assert_eq!(asked.get(), 1);
    world.is_untouched();
    // After the call the same update installs.
    world.install(&image, None).expect("installed");
    assert!(world.holds("2.0.1"));
}

#[test]
fn a_client_nobody_would_start_again_takes_its_place_back() {
    let world = World::new();
    let image = world.image_of(&StandIn::of("2.0.1"));
    let old = file_at(&world.app);
    let refused = world
        .installer()
        .install(&world.update(&image), ANY_TIME, |app| {
            // A shell that ends before it is told anything.
            let mut gone = Relaunch::within("exit 1", app, LONG)?;
            let end = Instant::now() + LONG;
            while gone.allow().is_ok() {
                assert!(Instant::now() < end, "the shell is still there");
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(gone)
        });
    assert!(
        matches!(refused, Err(StartError::Service(_))),
        "{refused:?}"
    );
    world.is_untouched();
    assert_eq!(file_at(&world.app), old, "the bundle that was there");
    // Nothing is in the way of the next attempt.
    world.install(&image, None).expect("installed");
    assert!(world.holds("2.0.1"));
}

/// A disk that is made for a test, as a folder nobody sees in the Finder.
struct Disk(PathBuf);

impl Disk {
    fn of(format: &str, folder: &Path) -> Self {
        let (image, volume) = (folder.join("disk.dmg"), folder.join("disk"));
        tool(
            Command::new(disk_image::HDIUTIL)
                .args(["create", "-size", "20m", "-fs", format, "-volname", "Other"])
                .arg(&image),
        );
        fs::create_dir(&volume).expect("made");
        let disk = Self(volume);
        tool(
            Command::new(disk_image::HDIUTIL)
                .args(["attach", "-nobrowse", "-noautoopen", "-mountpoint"])
                .arg(&disk.0)
                .arg(&image),
        );
        disk
    }
}

impl Drop for Disk {
    fn drop(&mut self) {
        disk_image::close(&self.0);
    }
}

#[test]
fn a_volume_that_cannot_change_two_places_at_once_keeps_its_client() {
    let mut world = World::new();
    let image = world.image_of(&StandIn::of("2.0.1"));
    let root = world.temp.path().canonicalize().expect("there");
    let disk = Disk::of("HFS+", &root);
    world.app = disk.0.join("apps").join("Our voices.app");
    StandIn::of("2.0.0").put(&world.app);
    assert!(is_installed(&executable_of(&world.app)));

    match world.install(&image, None) {
        Err(StartError::Service(error)) => {
            assert!(error.to_string().contains("not supported"), "{error}");
        }
        other => panic!("{other:?}"),
    }
    world.is_untouched();
}

/// The diary, once it has `lines` lines or `limit` has passed.
fn diary_after(diary: &Path, lines: usize, limit: Duration) -> Vec<String> {
    let end = Instant::now() + limit;
    loop {
        let text = fs::read_to_string(diary).unwrap_or_default();
        if text.lines().count() >= lines || Instant::now() >= end {
            return text.lines().map(str::to_owned).collect();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Names the world to the process that plays the old client.
const OLD_CLIENT: &str = "PARTIES_TEST_OLD_CLIENT";

#[test]
#[ignore = "no test: the old client of the test below, which starts it as a process of its own"]
fn the_old_client() {
    let Some(root) = std::env::var_os(OLD_CLIENT).map(PathBuf::from) else {
        return;
    };
    let app = root.join("apps").join("Our voices.app");
    let installer = SystemInstaller::new(&executable_of(&app));
    let update = Update {
        package: &root.join("new.dmg"),
        version: &NEW,
        allow_older: false,
        publisher: None,
        downloads: &root.join("updates"),
    };
    installer.start(&update, ANY_TIME).expect("installed");
    // It takes its time to end.
    std::thread::sleep(Duration::from_secs(2));
    let mut diary = fs::read_to_string(root.join("diary")).unwrap_or_default();
    diary.push_str("old ends\n");
    fs::write(root.join("diary"), diary).expect("written");
}

#[test]
fn the_new_client_is_started_when_the_old_one_has_ended() {
    let world = World::new();
    let root = world.temp.path().canonicalize().expect("there");
    let diary = root.join("diary");
    let new = StandIn {
        runs: &writes_into(&diary),
        ..StandIn::of("2.0.1")
    };
    fs::rename(world.image_of(&new), root.join("new.dmg")).expect("moved");
    let old = Command::new(std::env::current_exe().expect("this test"))
        .args(["--ignored", "--exact"])
        .arg("os::macos::installer::tests::the_old_client")
        .env(OLD_CLIENT, &root)
        .output()
        .expect("started");
    assert!(old.status.success(), "{old:?}");
    assert_eq!(diary_after(&diary, 2, LONG), ["old ends", LINE]);
    assert!(world.holds("2.0.1"));
}
