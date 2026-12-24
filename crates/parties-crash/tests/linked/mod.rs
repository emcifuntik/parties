//! A folder of somebody else, and a link to it. For the tests of the crate and
//! for those with real programs.

use std::fs;
use std::path::Path;

/// Makes a folder with files nobody may touch. Some have names as the crash
/// reports have them.
pub fn somebody_elses(folder: &Path) {
    fs::create_dir(folder).expect("made");
    let random = format!("{:032x}", 7);
    for name in [
        "letter.txt".to_owned(),
        "counts".to_owned(),
        "counts.part".to_owned(),
        format!("{random}.report"),
        format!("{random}.part"),
        format!("{random}.run"),
    ] {
        fs::write(folder.join(name), b"a letter").expect("written");
    }
}

/// The files of a folder with what is in them.
pub fn contents(folder: &Path) -> Vec<(String, Vec<u8>)> {
    let entries = fs::read_dir(folder).expect("the folder").flatten();
    let mut contents: Vec<_> = entries
        .map(|entry| {
            let name = entry.file_name().into_string().expect("text");
            (name, fs::read(entry.path()).expect("a file"))
        })
        .collect();
    contents.sort();
    contents
}

/// Makes `link` lead to the folder `target`: a symbolic link, and on Windows a
/// junction, which needs no rights.
pub fn link(link: &Path, target: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).expect("linked");
    #[cfg(windows)]
    {
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([link, target])
            .output()
            .expect("cmd runs");
        assert!(made.status.success(), "{made:?}");
    }
}
