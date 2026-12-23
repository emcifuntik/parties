//! The feed the release command writes, taken by the client's own check.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::Read;
use std::path::PathBuf;

use parties_release::{cli, key};
use parties_update::channel::Channel;
use parties_update::check::{Checker, Found};
use parties_update::choice::{Installation, RolloutId};
use parties_update::feed::{Feed, FeedError, FeedFile};
use parties_update::staging::Staging;

#[path = "../src/testing.rs"]
mod testing;

/// The folder on the disk as a server hands it out.
struct Folder(PathBuf);

impl Feed for Folder {
    fn open(&self, file: FeedFile<'_>) -> Result<Box<dyn Read + Send>, FeedError> {
        let path = file.path().ok_or(FeedError::Name)?;
        match File::open(self.0.join(path)) {
            Ok(file) => Ok(Box::new(file)),
            Err(_) => Err(FeedError::Status(404)),
        }
    }
}

/// The package of a version for a platform.
fn bytes_of(version: &str, platform: &str, end: &str, channel: &str) -> Vec<u8> {
    testing::package(end, &format!("{version} for {platform}"), channel)
}

fn run(args: &[OsString]) -> String {
    let command = cli::parse(args.iter().cloned()).expect("a command");
    cli::run(&command).expect("done")
}

#[test]
fn a_client_takes_what_the_release_command_wrote() {
    let temp = tempfile::tempdir().expect("a directory");
    let (secret, out) = (temp.path().join("release.key"), temp.path().join("feed"));
    run(&["keygen".into(), secret.clone().into()]);

    let platforms = [
        ("windows-x86_64", "-setup.exe"),
        ("macos-arm64", ".dmg"),
        ("macos-x86_64", ".dmg"),
    ];
    for (channel, version) in [("stable", "2.0.1"), ("new-mixer", "2.1.0-rc.1")] {
        let mut args: Vec<OsString> = vec![
            "manifest".into(),
            "--secret".into(),
            secret.clone().into(),
            "--channel".into(),
            channel.into(),
            "--data".into(),
            "3".into(),
            "--out".into(),
            out.clone().into(),
        ];
        for (platform, end) in platforms {
            let package = temp
                .path()
                .join(format!("Parties-{version}-{platform}{end}"));
            fs::write(&package, bytes_of(version, platform, end, channel)).expect("written");
            args.push(package.into());
        }
        run(&args);
    }

    let feed = Folder(out);
    let key = key::read(&secret).expect("the key").public();
    for (channel, version) in [("stable", "2.0.1"), ("new-mixer", "2.1.0-rc.1")] {
        for (platform, end) in platforms {
            let staging = Staging::new(temp.path().join(format!("updates-{channel}-{platform}")));
            let installation = |data| Installation {
                version: parties_update::Version::new(2, 0, 0),
                build: Channel::Stable,
                data,
                platform: platform.to_owned(),
                rollout: RolloutId([1; 16]),
            };
            let check = |data| {
                let checker = Checker {
                    feed: &feed,
                    key: &key,
                    staging: &staging,
                    installation: &installation(data),
                };
                let channel = Channel::parse(channel).expect("a channel");
                checker.check(&channel, &|_| true).expect("checked")
            };
            let Found::Ready(staged) = check(3) else {
                panic!("{channel} for {platform}");
            };
            assert_eq!(
                fs::read(staged.path()).expect("there"),
                bytes_of(version, platform, end, channel)
            );
            assert!(matches!(check(4), Found::DataTooNew(_)));
        }
    }
}
