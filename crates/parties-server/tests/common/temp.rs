//! A database file of one test.

use std::path::PathBuf;

use parties_server::Storage;

/// A path for a database file of one test, removed when the value drops.
pub struct TempDatabase(pub PathBuf);

impl TempDatabase {
    pub fn new(test: &str) -> Self {
        let name = format!("parties-server-test-{}-{test}.db", std::process::id());
        let path = std::env::temp_dir().join(name);
        let database = Self(path);
        database.remove();
        database
    }

    fn remove(&self) {
        for suffix in ["", "-wal", "-shm"] {
            let mut path = self.0.clone().into_os_string();
            path.push(suffix);
            let _ = std::fs::remove_file(path);
        }
    }

    pub fn open(&self) -> Storage {
        let mut storage = Storage::open(&self.0).expect("the file opens");
        storage.migrate().expect("the schema is brought up to date");
        storage
    }
}

impl Drop for TempDatabase {
    fn drop(&mut self) {
        self.remove();
    }
}
