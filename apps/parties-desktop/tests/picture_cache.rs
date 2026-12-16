//! The pictures the client keeps on disk, as `main` wires them: they live
//! in the data directory of the start, a trial with `--data-dir` keeps its
//! own, and the Storage page of the window shows and empties them. What a
//! build from before the files were sealed left there is removed by the
//! start.
//!
//! On the fake services, with keys in a file, silent audio and temporary
//! data directories under the build's directory. No server: the files are
//! put into the folder by hand, as an earlier run would have left them.
//! Without a party nobody has the key of any of them, so they are counted
//! and removed, and never read.

mod support;

use std::path::{Path, PathBuf};

use parties_desktop::paths::DataDir;
use parties_desktop::services::fake::Fakes;
use parties_ui::Command;
use parties_ui::model::{SettingsPage, StorageSettings, View};
use support::{settled, setup, start, until};

/// A directory under the build's directory for test files.
fn temp() -> tempfile::TempDir {
    tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("a directory")
}

/// Puts a file of the cache into the data directory at `data` by hand:
/// `len` bytes in the folder of a server, under a name of 64 hexadecimal
/// digits made of `mark`.
fn plant(data: &Path, mark: u8, len: u64) -> PathBuf {
    let name = format!("{mark:02x}").repeat(32);
    let folder = DataDir::custom(data.to_owned())
        .picture_cache()
        .join("7c".repeat(16))
        .join(&name[..2]);
    std::fs::create_dir_all(&folder).expect("a folder");
    let path = folder.join(name);
    std::fs::File::create(&path)
        .expect("a file")
        .set_len(len)
        .expect("a length");
    path
}

/// Puts a file into the data directory at `data` as a build from before
/// the files were sealed kept one: the bytes as they are, under a name
/// of 128 hexadecimal digits, which was the hash of the bytes.
fn plant_unsealed(data: &Path, mark: u8, len: u64) -> PathBuf {
    let name = format!("{mark:02x}").repeat(64);
    let folder = DataDir::custom(data.to_owned())
        .picture_cache()
        .join(&name[..2]);
    std::fs::create_dir_all(&folder).expect("a folder");
    let path = folder.join(name);
    std::fs::File::create(&path)
        .expect("a file")
        .set_len(len)
        .expect("a length");
    path
}

/// What the Storage page of a shell says, read by a turn of its own: the
/// engine reads its folder a moment after it starts.
async fn storage_says(shell: &parties_desktop::shell::Shell, kept: &str) -> StorageSettings {
    let model = shell.model();
    until(&format!("the Storage page saying {kept:?}"), || {
        model.dispatch(Command::ShowSettingsPage(SettingsPage::Storage));
        model.snapshot().storage.pictures_kept == kept
    })
    .await;
    model.snapshot().storage
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_pictures_live_in_the_data_directory_and_the_window_empties_them() {
    let (installed, trial) = (temp(), temp());
    // Two starts, each with a data directory of its own. Earlier runs of
    // the first left three pictures; the second is new.
    let kept: Vec<PathBuf> = (1..=3)
        .map(|mark| plant(installed.path(), mark, 4096))
        .collect();
    // And two more from a build that kept pictures as they are.
    let unsealed: Vec<PathBuf> = (4..=5)
        .map(|mark| plant_unsealed(installed.path(), mark, 4096))
        .collect();
    let fakes = Fakes::new();
    let first = start(setup(installed.path(), false), &fakes).await;
    let second = start(setup(trial.path(), false), &fakes).await;

    // The window of each says what its own folder holds. The pictures
    // that were kept as they are do not count: the start removed them.
    let page = storage_says(&first, "12.0 KB in 3 pictures").await;
    assert_eq!(page.picture_limit, "256 MB");
    assert!(page.can_clear && page.keeps_pictures);
    assert!(unsealed.iter().all(|file| !file.exists()));
    assert!(kept.iter().all(|file| file.exists()));
    let page = storage_says(&second, StorageSettings::NOTHING_KEPT).await;
    assert!(page.keeps_pictures && !page.can_clear);
    // A start that kept nothing made no folder for it.
    assert!(!trial.path().join("cache").exists());

    // "Clear" in the trial touches nothing of the other client.
    second.model().dispatch(Command::ClearPictureCache);
    settled(&second).await;
    assert!(kept.iter().all(|file| file.exists()));

    // "Clear" in the first removes its files, and only what is the
    // cache's: the database and the logs beside it stay.
    first.model().dispatch(Command::ShowView(View::Settings));
    first.model().dispatch(Command::ClearPictureCache);
    storage_says(&first, StorageSettings::NOTHING_KEPT).await;
    settled(&first).await;
    assert!(kept.iter().all(|file| !file.exists()));
    let data = DataDir::custom(installed.path().to_owned());
    assert!(data.database().exists());
    assert!(data.logs().is_dir());

    first.stop().await;
    second.stop().await;
}
