use std::sync::Mutex;

use super::*;

/// A provider that does as it is told.
struct Fake {
    name: Option<&'static str>,
    free: u64,
    /// What the file holds, and what comes of the copy.
    bytes: &'static [u8],
    then: Result<(), NotCopied>,
    /// Keeps the copy from ending until the test lets it.
    holds: Option<Mutex<mpsc::Receiver<()>>>,
    asked: Mutex<Vec<(String, u64)>>,
}

impl Fake {
    fn new(name: &'static str) -> Self {
        Self {
            name: Some(name),
            free: RESERVE + 1_000,
            bytes: b"picture",
            then: Ok(()),
            holds: None,
            asked: Mutex::default(),
        }
    }

    /// One that stands still until the sender goes.
    fn silent() -> (Self, mpsc::Sender<()>) {
        let (lets_go, holds) = mpsc::channel();
        let holds = Some(Mutex::new(holds));
        (
            Self {
                holds,
                ..Self::new("a")
            },
            lets_go,
        )
    }
}

impl Provider for Fake {
    fn name_of(&self, _address: &str) -> Option<String> {
        self.name.map(str::to_owned)
    }

    fn free_bytes(&self) -> u64 {
        self.free
    }

    fn copy(&self, address: &str, to: &Path, most: u64) -> Result<(), NotCopied> {
        let asked = (address.to_owned(), most);
        self.asked.lock().expect("one thread").push(asked);
        // The directory is there, unless the copy was given up.
        fs::write(to, self.bytes).map_err(|_| NotCopied::Unreadable)?;
        if let Some(holds) = &self.holds {
            let _ = holds.lock().expect("one thread").recv();
        }
        self.then
    }
}

const ADDRESS: &str = "content://media/1";

fn never() -> bool {
    false
}

fn place() -> (tempfile::TempDir, PathBuf) {
    let cache = tempfile::tempdir().expect("a directory");
    let directory = cache.path().join("chosen");
    (cache, directory)
}

/// What is under the directory of the copies.
fn left(directory: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(directory).into_iter().flatten().flatten();
    entries.map(|entry| entry.path()).collect()
}

fn provider(fake: Fake) -> (Arc<Fake>, Arc<dyn Provider>) {
    let fake = Arc::new(fake);
    (Arc::clone(&fake), fake as Arc<dyn Provider>)
}

#[test]
fn files_of_one_name_each_keep_it() {
    let (_cache, directory) = place();
    let copies = Copies::empty(directory.clone());
    let (fake, provider) = provider(Fake::new("IMG_1.jpg"));
    let paths = [(); 2].map(|()| copies.take(&provider, ADDRESS, never).expect("a copy"));
    assert_ne!(paths[0], paths[1]);
    for path in &paths {
        assert!(path.starts_with(&directory));
        assert_eq!(path.file_name(), Some("IMG_1.jpg".as_ref()));
        assert_eq!(fs::read(path).expect("it is there"), b"picture");
    }
    let asked = (ADDRESS.to_owned(), 1_000);
    assert_eq!(
        *fake.asked.lock().expect("done"),
        [asked.clone(), asked],
        "no more than there is room for beside the reserve"
    );
}

#[test]
fn a_provider_cannot_name_a_file_out_of_the_directory() {
    let (cache, directory) = place();
    let copies = Copies::empty(directory.clone());
    for name in ["../../parties.db", "/data/parties.db", ".."] {
        let (_, provider) = provider(Fake::new(name));
        let path = copies.take(&provider, ADDRESS, never).expect("a copy");
        let own = path.parent().expect("a directory of its own");
        assert_eq!(own.parent(), Some(directory.as_path()), "{name}");
    }
    assert_eq!(left(cache.path()), [directory]);

    // One that tells no name at all.
    let (_, provider) = provider(Fake {
        name: None,
        ..Fake::new("")
    });
    let path = copies.take(&provider, ADDRESS, never).expect("a copy");
    assert_eq!(path.file_name(), Some("download".as_ref()));
}

#[test]
fn a_phone_that_is_full_takes_nothing() {
    let (_cache, directory) = place();
    let copies = Copies::empty(directory);
    let (fake, provider) = provider(Fake {
        free: RESERVE - 1,
        then: Err(NotCopied::NoRoom),
        ..Fake::new("a")
    });
    let refused = copies.take(&provider, ADDRESS, never);
    assert_eq!(refused, Err(NotCopied::NoRoom));
    assert_eq!(fake.asked.lock().expect("done")[0].1, 0);
}

#[test]
fn nothing_is_left_of_a_copy_that_failed() {
    let (_cache, directory) = place();
    let copies = Copies::empty(directory.clone());
    for why in [NotCopied::Unreadable, NotCopied::NoRoom] {
        let (_, provider) = provider(Fake {
            then: Err(why),
            ..Fake::new("a")
        });
        assert_eq!(copies.take(&provider, ADDRESS, never), Err(why));
    }
    assert_eq!(left(&directory), Vec::<PathBuf>::new());
}

#[test]
fn a_provider_that_never_answers_is_given_up_and_only_so_many_are_left() {
    let (_cache, directory) = place();
    let copies = Copies {
        silence: Duration::from_millis(300),
        ..Copies::empty(directory.clone())
    };
    let mut held = Vec::new();
    for _ in 0..MAX_COPYING {
        let (fake, lets_go) = Fake::silent();
        let (_, provider) = provider(fake);
        assert_eq!(
            copies.take(&provider, ADDRESS, never),
            Err(NotCopied::Silent)
        );
        held.push(lets_go);
    }
    assert_eq!(left(&directory), Vec::<PathBuf>::new());

    // All the threads there may be wait: the next one is not even asked.
    let (fake, provider) = provider(Fake::new("a"));
    let refused = copies.take(&provider, ADDRESS, never);
    assert_eq!(refused, Err(NotCopied::Silent));
    assert!(fake.asked.lock().expect("nobody has it").is_empty());

    // One of them comes back, and makes room.
    held.pop();
    let deadline = Instant::now() + Duration::from_secs(20);
    while copies.take(&provider, ADDRESS, never).is_err() {
        assert!(Instant::now() < deadline, "its place is never free");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn the_end_of_the_client_does_not_wait_for_a_copy() {
    let (_cache, directory) = place();
    let copies = Copies::empty(directory.clone());
    let (fake, _lets_go) = Fake::silent();
    let (_, provider) = provider(fake);
    assert_eq!(
        copies.take(&provider, ADDRESS, || true),
        Err(NotCopied::Ended)
    );
    assert_eq!(left(&directory), Vec::<PathBuf>::new());
}

#[test]
fn a_start_deletes_the_copies_of_the_run_before_and_nothing_beside_them() {
    let (cache, directory) = place();
    let beside = cache.path().join("shaders");
    fs::write(&beside, "another's").expect("a file");
    let copies = Copies::empty(directory.clone());
    let (_, provider) = provider(Fake::new("a"));
    let copy = copies.take(&provider, ADDRESS, never).expect("a copy");
    drop(copies);
    assert!(copy.exists(), "an upload may still read it");
    drop(Copies::empty(directory.clone()));
    assert!(!directory.exists());
    assert!(beside.exists());
}
