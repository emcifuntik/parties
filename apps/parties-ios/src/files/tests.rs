use std::sync::atomic::AtomicUsize;
use std::sync::{Mutex, mpsc};
use std::thread;
use std::{fs, io};

use parties_phone::files::Word;
use parties_ui::model::Chat;

use super::*;
use crate::photos::{Head, MAX_PHOTO_BYTES};

/// Nothing is at the message yet.
const ATTACH: FileRequest = FileRequest::Attach {
    room: Chat::MAX_UPLOADS,
};

/// A system to which every file that begins with "photo" is a JPEG, and one
/// that begins with "heic" a HEIC.
struct ByFirstWord;

impl Images for ByFirstWord {
    fn head(&self, file: &Path) -> Option<Head> {
        let content = fs::read_to_string(file).ok()?;
        let kind = match content.split(' ').next()? {
            "photo" => "public.jpeg",
            "heic" => "public.heic",
            _ => return None,
        };
        Some(Head {
            kind: kind.to_owned(),
            width: 10,
            height: 10,
            has_place: content.ends_with("here"),
        })
    }

    fn copy_without_place(&self, _file: &Path, to: &Path) -> bool {
        fs::write(to, "photo").is_ok()
    }

    fn write_jpeg(&self, _file: &Path, to: &Path, _side: u32) -> bool {
        fs::write(to, "photo").is_ok()
    }
}

/// A phone whose user has chosen before they are asked, or never does.
struct Phone {
    choices: Arc<Choices<Chosen>>,
    /// What the system answers; it does not when there is nothing.
    chooses: Mutex<Option<Option<Chosen>>>,
    asked: Mutex<mpsc::Sender<(i32, Wanted)>>,
}

impl Pickers for Phone {
    fn open(&self, number: i32, wanted: Wanted) {
        let asked = self.asked.lock().expect("no test panics");
        asked.send((number, wanted)).expect("the test looks");
        if let Some(answer) = self.chooses.lock().expect("no test panics").clone() {
            self.choices.answer(number, answer);
        }
    }
}

struct Bench {
    phone: Arc<Phone>,
    files: Arc<Files>,
    asked: mpsc::Receiver<(i32, Wanted)>,
    says: Words,
    words: tokio::sync::mpsc::Receiver<Word>,
    place: tempfile::TempDir,
}

impl Bench {
    fn new() -> Self {
        let place = tempfile::tempdir().expect("a directory");
        let choices = Arc::new(Choices::default());
        let (tells, asked) = mpsc::channel();
        let phone = Arc::new(Phone {
            choices: Arc::clone(&choices),
            chooses: Mutex::default(),
            asked: Mutex::new(tells),
        });
        let (says, words) = Words::channel();
        let access = Access {
            pickers: Arc::clone(&phone) as Arc<dyn Pickers>,
            choices,
            images: Arc::new(ByFirstWord),
            temporary: Arc::new(Temporary::cleared(place.path().join("tmp"), "app")),
            documents: Some(place.path().join("Documents")),
        };
        Self {
            phone,
            files: Arc::new(Files::new(access)),
            asked,
            says,
            words,
            place,
        }
    }

    /// The user chooses copies of these kinds, with these names and contents.
    fn chooses(&self, files: &[(Kind, &str, &str)]) -> Vec<PathBuf> {
        let copy = |(at, (kind, name, content)): (usize, &(Kind, &str, &str))| {
            let folder = self.place.path().join(format!("tmp/parties-chosen/x{at}"));
            fs::create_dir_all(&folder)?;
            let path = folder.join(name);
            fs::write(&path, content)?;
            Ok(ChosenFile { path, kind: *kind })
        };
        let files: io::Result<Vec<_>> = files.iter().enumerate().map(copy).collect();
        let files = files.expect("the files");
        let paths = files.iter().map(|file| file.path.clone()).collect();
        self.answers(Some(Chosen { files, missing: 0 }));
        paths
    }

    fn answers(&self, answer: Option<Chosen>) {
        *self.phone.chooses.lock().expect("no test panics") = Some(answer);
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

/// Making them ready takes a moment for each.
#[test]
fn a_choice_is_told_before_its_photos_are_made_ready() {
    let bench = Bench::new();
    let copies = bench.chooses(&[(Kind::Photo, "a.heic", "heic here")]);
    let told = AtomicUsize::new(0);
    let is_chosen = || {
        assert!(copies[0].exists(), "it is as it was chosen");
        told.fetch_add(1, Ordering::Relaxed);
    };
    let paths = bench.files.paths(&ATTACH, &bench.says, &is_chosen);
    assert_eq!(names(&paths), ["a.jpg"]);
    assert_eq!(told.load(Ordering::Relaxed), 1);
    bench.answers(Some(Chosen::default()));
    let nobody = || panic!("the user went back");
    assert!(bench.files.paths(&ATTACH, &bench.says, &nobody).is_empty());
}

#[test]
fn photos_are_made_ready_and_keep_their_order() {
    let mut bench = Bench::new();
    let library = [
        (Kind::Photo, "IMG_2.HEIC", "heic here"),
        (Kind::Video, "IMG_9.MOV", "a video here"),
        (Kind::Photo, "IMG_1.JPG", "photo here"),
    ];
    let copies = bench.chooses(&library);
    let paths = bench.paths(&ATTACH);
    assert_eq!(names(&paths), ["IMG_2.jpg", "IMG_9.MOV", "IMG_1.JPG"]);
    let contents = paths
        .iter()
        .map(|path| fs::read_to_string(path).expect("a file"));
    assert!(contents.eq(["photo", "a video here", "photo"]));
    // Of the copies only the one that is sent is left.
    assert!(
        copies
            .iter()
            .map(|copy| copy.exists())
            .eq([false, true, false])
    );
    let (_, asked) = bench.asked.try_recv().expect("it was asked");
    let most = Chat::MAX_UPLOADS;
    assert_eq!(asked, Wanted::Files { most });
    assert_eq!(bench.said(), []);
}

#[test]
fn what_was_chosen_in_files_goes_as_it_is_and_the_own_picture_as_one_that_is_shown() {
    let mut bench = Bench::new();
    let files = [
        (Kind::File, "a.heic", "heic here"),
        (Kind::File, "b.pdf", "minutes"),
    ];
    let copies = bench.chooses(&files);
    assert_eq!(bench.paths(&ATTACH), copies);
    bench.chooses(&files[..1]);
    assert_eq!(names(&bench.paths(&FileRequest::Picture)), ["a.jpg"]);
    let asked: Vec<_> = bench.asked.try_iter().map(|(_, wanted)| wanted).collect();
    let most = Chat::MAX_UPLOADS;
    assert_eq!(asked, [Wanted::Files { most }, Wanted::Picture]);
    assert_eq!(bench.said(), []);
}

#[test]
fn no_more_is_taken_than_the_message_has_room_for_and_the_user_is_told_once() {
    let mut bench = Bench::new();
    let photos = [("a.jpg", "photo"), ("b.jpg", "broken"), ("c.jpg", "photo")]
        .map(|(name, content)| (Kind::Photo, name, content));
    bench.chooses(&photos);
    let attach = |room| FileRequest::Attach { room };
    assert_eq!(names(&bench.paths(&attach(3))), ["a.jpg", "c.jpg"]);
    assert_eq!(bench.said(), [failure(files_unread(1))]);

    let copies = bench.chooses(&photos);
    assert_eq!(names(&bench.paths(&attach(1))), ["a.jpg"]);
    let (_, asked) = bench.asked.try_iter().last().expect("it was asked");
    assert_eq!(asked, Wanted::Files { most: 1 });
    assert_eq!(bench.said(), [failure(files_left_out(1))]);
    assert!(
        !copies.iter().any(|copy| copy.exists()),
        "nobody reads them"
    );
}

/// The name of a photo or a video decides nothing: many an ending is one that
/// no list of ours has, and a long name comes without any.
#[test]
fn what_the_library_says_of_a_file_counts_and_not_its_name() {
    let mut bench = Bench::new();
    let library = [
        (Kind::Video, "long.m4v", "a video here"),
        (Kind::Video, "film.jpg", "photo here"),
        (Kind::Photo, "raw.dng", "broken here"),
        (Kind::Photo, "clip.mov", "photo here"),
    ];
    let copies = bench.chooses(&library);
    // Longer than any photo that is opened.
    let long = fs::File::options().write(true).open(&copies[0]);
    let long = long.expect("a file");
    long.set_len(MAX_PHOTO_BYTES + 1).expect("a sparse file");
    let paths = bench.paths(&ATTACH);
    assert_eq!(names(&paths), ["long.m4v", "film.jpg", "clip.mov"]);
    // The videos are the very files that were handed over.
    assert_eq!(paths[..2], copies[..2]);
    let photo = fs::read_to_string(&paths[2]).expect("a file");
    assert_eq!(photo, "photo", "it says no place any more");
    assert!(!copies[2].exists(), "the raw photo is gone");
    assert_eq!(bench.said(), [failure(files_unread(1))]);
}

/// One did not come out of the cloud, and one is broken.
#[test]
fn the_user_is_told_of_photos_that_never_came() {
    let mut bench = Bench::new();
    let files = [
        (Kind::Video, "a.mov", "x"),
        (Kind::Photo, "b.jpg", "broken"),
    ];
    let files = (bench.chooses(&files).into_iter().zip(files))
        .map(|(path, (kind, ..))| ChosenFile { path, kind })
        .collect();
    bench.answers(Some(Chosen { files, missing: 2 }));
    assert_eq!(names(&bench.paths(&ATTACH)), ["a.mov"]);
    assert_eq!(bench.said(), [failure(files_unread(3))]);
}

#[test]
fn a_phone_that_could_not_ask_says_so_and_no_choice_says_nothing() {
    let mut bench = Bench::new();
    bench.answers(Some(Chosen::default()));
    assert!(bench.paths(&ATTACH).is_empty());
    assert_eq!(bench.said(), []);
    bench.answers(None);
    assert!(bench.paths(&ATTACH).is_empty());
    assert_eq!(bench.said(), [failure(msg::files_no_choice())]);
}

/// The pickers stay open: the end of the client does not wait for the user.
#[test]
fn the_end_releases_who_waits_and_a_later_choice_goes_nowhere() {
    let mut bench = Bench::new();
    let (files, says) = (Arc::clone(&bench.files), bench.says.clone());
    let waits =
        thread::spawn(move || files.paths(&ATTACH, &says, &|| panic!("nothing was chosen")));
    let (number, _) = bench.asked.recv().expect("it is asked");
    // A second question while the first is on the screen.
    assert!(bench.paths(&FileRequest::Picture).is_empty());
    assert!(bench.asked.try_recv().is_err(), "nothing is asked");

    bench.files.end();
    assert!(waits.join().expect("no panic").is_empty());
    let late = ChosenFile {
        path: bench.place.path().join("late.jpg"),
        kind: Kind::Photo,
    };
    let late = Chosen {
        files: vec![late],
        missing: 0,
    };
    bench.phone.choices.answer(number, Some(late));
    assert!(bench.paths(&ATTACH).is_empty());
    assert!(bench.asked.try_recv().is_err(), "nothing is asked");
    assert_eq!(bench.said(), []);
}

#[test]
fn a_download_goes_to_the_folder_of_the_application_and_the_user_is_told_once() {
    let mut bench = Bench::new();
    let save = |name: &str, earlier| FileRequest::Save {
        name: name.to_owned(),
        earlier,
    };
    let folder = bench.place.path().join("Documents");
    let first = bench.paths(&save("../a.pdf", None));
    assert_eq!(first, [folder.join("a.pdf")]);
    assert_eq!(
        bench.paths(&save("a.pdf", None)),
        [folder.join("a (1).pdf")]
    );
    // A second try of the first goes where that one went.
    let again = bench.paths(&save("a.pdf", first.first().cloned()));
    assert_eq!(again, first);
    let told = Word {
        failed: false,
        text: msg::files_go_to_own_folder().to_owned(),
    };
    assert_eq!(bench.said(), [told]);

    // Something else has the name of the folder.
    fs::remove_dir_all(&folder).expect("it is empty");
    fs::write(&folder, "").expect("a file");
    assert!(bench.paths(&save("b.pdf", None)).is_empty());
    assert_eq!(bench.said(), [failure(file_not_saved())]);
}
