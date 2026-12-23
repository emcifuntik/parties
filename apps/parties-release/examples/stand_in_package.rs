//! Writes a stand-in for a package of the client, for the test of the scripts
//! that publish one (`.github/scripts/test_depot.py`):
//!
//! `stand_in_package <file> <channel>`. The name of the file says what it is.

use std::path::PathBuf;

#[path = "../src/testing.rs"]
mod testing;

fn main() {
    let mut args = std::env::args().skip(1);
    let path = PathBuf::from(args.next().expect("the file"));
    let made_for = args.next().expect("the channel it is made for");
    let name = path.file_name().and_then(|name| name.to_str());
    let name = name.expect("a name of a file");
    let bytes = testing::package(name, &format!("a stand-in for {name}"), &made_for);
    std::fs::write(&path, bytes).expect("written");
}
