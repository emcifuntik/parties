use std::fs;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;

use parties_phone::files::Word;
use parties_ui::model::Chat;
use tokio::sync::mpsc;

use super::*;
use crate::copies::RESERVE;

/// Nothing is at the message yet.
const ATTACH: FileRequest = FileRequest::Attach {
    room: Chat::MAX_UPLOADS,
};

/// A phone whose user has chosen before they are asked.
struct Phone {
    choices: Arc<Choices>,
    /// What the system answers; it cannot ask at all when `asks` is off.
    chooses: Mutex<Option<Vec<String>>>,
    asks: bool,
    asked: Mutex<Vec<Wanted>>,
    folder: Mutex<Option<Folder>>,
}

impl Provider for Phone {
    fn name_of(&self, address: &str) -> Option<String> {
        address.rsplit('/').next().map(str::to_owned)
    }

    fn free_bytes(&self) -> u64 {
        2 * RESERVE
    }

    fn copy(&self, address: &str, to: &Path, _most: u64) -> Result<(), NotCopied> {
        match address {
            _ if address.contains("gone") => Err(NotCopied::Unreadable),
            _ if address.contains("huge") => Err(NotCopied::NoRoom),
            _ => fs::write(to, address).map_err(|_| NotCopied::Unreadable),
        }
    }
}

impl FilesOfPhone for Phone {
    fn choose(&self, number: i32, wanted: Wanted) -> bool {
        self.asked.lock().expect("one thread").push(wanted);
        let chosen = self.chooses.lock().expect("one thread").clone();
        self.choices.answer(number, chosen);
        self.asks
    }

    fn downloads(&self) -> Option<Folder> {
        self.folder.lock().expect("one thread").clone()
    }
}

struct Bench {
    phone: Arc<Phone>,
    files: Files,
    says: Words,
    words: mpsc::Receiver<Word>,
    place: tempfile::TempDir,
}

impl Bench {
    fn new(chooses: &[&str]) -> Self {
        let place = tempfile::tempdir().expect("a directory");
        let choices = Arc::new(Choices::default());
        let phone = Arc::new(Phone {
            choices: Arc::clone(&choices),
            chooses: Mutex::new(Some(chooses.iter().map(|it| (*it).to_owned()).collect())),
            asks: true,
            asked: Mutex::default(),
            folder: Mutex::new(None),
        });
        let (says, words) = Words::channel();
        let access = Access {
            phone: Arc::clone(&phone) as Arc<dyn FilesOfPhone>,
            choices,
            copies: place.path().join("chosen"),
        };
        Self {
            phone,
            files: Files::new(access),
            says,
            words,
            place,
        }
    }

    fn paths(&self, request: &FileRequest) -> Vec<PathBuf> {
        self.files.paths(request, &self.says, &|| {})
    }

    fn said(&mut self) -> Vec<Word> {
        core::iter::from_fn(|| self.words.try_recv().ok()).collect()
    }
}

fn failure(text: impl Into<String>) -> Word {
    Word {
        failed: true,
        text: text.into(),
    }
}

fn names(paths: &[PathBuf]) -> Vec<&str> {
    let names = paths.iter().map(|path| path.file_name());
    names
        .map(|name| name?.to_str())
        .map(Option::unwrap)
        .collect()
}

/// The copies are what takes long.
#[test]
fn a_choice_is_told_before_anything_of_it_is_copied() {
    let bench = Bench::new(&["content://media/b.jpg", "content://documents/a.pdf"]);
    let copies = bench.place.path().join("chosen");
    let told = AtomicUsize::new(0);
    let is_chosen = || {
        let there = fs::read_dir(&copies).map_or(0, Iterator::count);
        assert_eq!(there, 0, "nothing is copied yet");
        told.fetch_add(1, Ordering::Relaxed);
    };
    let paths = bench.files.paths(&ATTACH, &bench.says, &is_chosen);
    assert_eq!((paths.len(), told.load(Ordering::Relaxed)), (2, 1));

    let bench = Bench::new(&[]);
    let nobody = || panic!("the user went back");
    assert!(
        (bench.files)
            .paths(&ATTACH, &bench.says, &nobody)
            .is_empty()
    );
}

#[test]
fn what_is_chosen_arrives_as_copies_in_the_order_it_was_chosen() {
    let mut bench = Bench::new(&["content://media/b.jpg", "content://documents/a.pdf"]);
    let paths = bench.paths(&ATTACH);
    assert_eq!(names(&paths), ["b.jpg", "a.pdf"]);
    assert_eq!(
        fs::read(&paths[0]).expect("a copy"),
        b"content://media/b.jpg"
    );
    let most = Chat::MAX_UPLOADS;
    let asked = |bench: &Bench| core::mem::take(&mut *bench.phone.asked.lock().expect("done"));
    assert_eq!(asked(&bench), [Wanted::Files { most }]);

    // One picture, whatever the system answers.
    let paths = bench.paths(&FileRequest::Picture);
    assert_eq!(names(&paths), ["b.jpg"]);
    assert_eq!(asked(&bench), [Wanted::Picture]);
    assert_eq!(bench.said(), []);
}

#[test]
fn no_more_is_copied_than_the_message_takes_and_the_user_is_told_once() {
    let mut bench = Bench::new(&["content://media/a", "content://gone/b", "content://media/c"]);
    let attach = |room| FileRequest::Attach { room };
    assert_eq!(bench.paths(&attach(3)).len(), 2);
    assert_eq!(bench.said(), [failure(files_unread(1))]);

    assert_eq!(names(&bench.paths(&attach(1))), ["a"]);
    let asked = bench.phone.asked.lock().expect("done").pop();
    assert_eq!(asked, Some(Wanted::Files { most: 1 }));
    assert_eq!(bench.said(), [failure(files_left_out(1))]);
}

/// Another application answers the choice: a path of ours, which it could not
/// read itself, would be sent to the party.
#[test]
fn an_address_that_is_no_file_of_another_is_not_read() {
    let own = "file:///data/data/app.parties.client/files/parties.db";
    let mut bench = Bench::new(&[own, "/etc/hosts", "content://media/a"]);
    assert_eq!(names(&bench.paths(&ATTACH)), ["a"]);
    assert_eq!(bench.said(), [failure(files_unread(2))]);
}

#[test]
fn the_user_is_told_once_of_the_files_that_could_not_be_read() {
    let mut bench = Bench::new(&["content://gone/1", "content://media/a", "content://huge/2"]);
    assert_eq!(names(&bench.paths(&ATTACH)), ["a"]);
    assert_eq!(
        bench.said(),
        [failure(files_unread(1)), failure(msg::files_no_room())]
    );
}

#[test]
fn a_phone_with_nothing_to_choose_with_says_so_and_no_choice_says_nothing() {
    let mut bench = Bench::new(&[]);
    assert!(bench.paths(&ATTACH).is_empty());
    assert_eq!(bench.said(), []);
    *bench.phone.chooses.lock().expect("one thread") = None;
    assert!(bench.paths(&ATTACH).is_empty());
    assert_eq!(bench.said(), [failure(msg::files_no_choice())]);
}

#[test]
fn after_the_end_nothing_is_asked_and_nothing_is_said() {
    let mut bench = Bench::new(&["content://media/a"]);
    bench.files.end();
    assert!(bench.paths(&FileRequest::Picture).is_empty());
    assert!(bench.phone.asked.lock().expect("one thread").is_empty());
    assert_eq!(bench.said(), []);
}

#[test]
fn a_download_goes_to_the_folder_and_the_user_is_told_where_once() {
    let mut bench = Bench::new(&[]);
    let save = |name: &str| FileRequest::Save {
        name: name.to_owned(),
        earlier: None,
    };
    // The storage is away.
    assert!(bench.paths(&save("a.pdf")).is_empty());
    assert_eq!(bench.said(), [failure(file_not_saved())]);

    let path = bench.place.path().join("Download");
    for (shared, second, says) in [
        (true, "b.pdf", msg::files_go_to_downloads()),
        (false, "c.pdf", msg::files_go_to_own_folder()),
    ] {
        *bench.phone.folder.lock().expect("one thread") = Some(Folder {
            path: path.clone(),
            shared,
        });
        bench.files.said_where.store(false, Ordering::Relaxed);
        let paths = bench.paths(&save("../a.pdf"));
        assert_eq!(paths[0].parent(), Some(path.as_path()));
        assert_eq!(bench.paths(&save(second)), [path.join(second)]);
        assert_eq!(
            bench.said(),
            [Word {
                failed: false,
                text: says.to_owned()
            }]
        );
    }
}

/// The core says which path a failed download had.
#[test]
fn a_second_try_goes_where_the_first_one_went_and_another_file_does_not() {
    let bench = Bench::new(&[]);
    let path = bench.place.path().to_owned();
    *bench.phone.folder.lock().expect("one thread") = Some(Folder { path, shared: true });
    let save = |earlier: Option<&PathBuf>| {
        let request = FileRequest::Save {
            name: "a.pdf".to_owned(),
            earlier: earlier.cloned(),
        };
        bench.paths(&request).remove(0)
    };
    let first = save(None);
    fs::write(first.with_extension("pdf.part"), "half").expect("a file");
    assert_eq!(save(Some(&first)), first);
    assert_ne!(save(None), first);
    // Somebody else has the name meanwhile.
    fs::write(&first, "theirs").expect("a file");
    assert_ne!(save(Some(&first)), first);
}
