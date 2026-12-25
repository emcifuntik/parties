//! How the sheets of a question to the user end: the menu of the two sources,
//! the picker, and the photos that are still on their way when it is gone.
//!
//! iOS says in several ways that a sheet is done, may say it twice, and once
//! perhaps not at all. A question has one answer all the same. Each sheet counts
//! the first word alone ([`Sheet`]), so that a sheet that goes away after a
//! choice takes nothing back. And whoever hears a sheet holds the [`Sheet`]: when
//! iOS lets go of the one, the other goes too and answers, if nobody did. The
//! same holds for each photo ([`Photo`]). There is no clock in it.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use parties_phone::choices::Choices;

use crate::files::{Chosen, ChosenFile};
use crate::photos::Kind;

/// Where the user may look for files, as the menu offers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The photo library.
    Library,
    /// The files of the phone and what is connected to them.
    Files,
}

/// The question of a number, for whoever may answer it.
#[derive(Clone, Debug)]
struct Question {
    number: i32,
    choices: Arc<Choices<Chosen>>,
}

/// One sheet of a question on the screen.
#[derive(Debug)]
pub struct Sheet {
    question: Question,
    is_over: AtomicBool,
}

impl Sheet {
    /// The first sheet of the question `number`.
    #[must_use]
    pub fn new(number: i32, choices: Arc<Choices<Chosen>>) -> Self {
        Self::of(Question { number, choices })
    }

    fn of(question: Question) -> Self {
        Self {
            question,
            is_over: AtomicBool::new(false),
        }
    }

    /// Whether this is the first word about the end of the sheet.
    fn ends(&self) -> bool {
        !self.is_over.swap(true, Ordering::AcqRel)
    }

    /// The user chose where they look: the sheet that comes next. None if this
    /// one is over, or the client ends.
    #[must_use]
    pub fn next(&self) -> Option<Self> {
        let goes_on = self.ends() && !self.question.choices.has_ended();
        goes_on.then(|| Self::of(self.question.clone()))
    }

    /// The user went back without a choice.
    pub fn is_left(&self) {
        if self.ends() {
            self.question.answer(Some(Chosen::default()));
        }
    }

    /// The user chose these in Files, and they are there: nothing in the place
    /// of one that is not.
    pub fn has_files(&self, files: Vec<Option<PathBuf>>) {
        if self.ends() {
            let file = |path| ChosenFile {
                path,
                kind: Kind::File,
            };
            let files = files.into_iter().map(|path| path.map(file)).collect();
            self.question.answer(Some(chosen(files)));
        }
    }

    /// The user chose so many photos, which are to be loaded now: one [`Photo`]
    /// for each, in their order. No photos are no choice. None to load if the
    /// sheet is over, or the client ends.
    #[must_use]
    pub fn has_photos(&self, count: usize) -> Vec<Photo> {
        if count == 0 {
            self.is_left();
            return Vec::new();
        }
        if !self.ends() || self.question.choices.has_ended() {
            return Vec::new();
        }
        // The picker is gone, and a photo may have to come out of the cloud.
        self.question.choices.choice_is_made(self.question.number);
        let loading = Arc::new(Loading {
            question: self.question.clone(),
            files: Mutex::new(vec![None; count]),
        });
        let photo = |at| Photo {
            loading: Arc::clone(&loading),
            at,
        };
        (0..count).map(photo).collect()
    }
}

impl Drop for Sheet {
    /// It could not be shown, or iOS took it away and told nobody.
    fn drop(&mut self) {
        if self.ends() {
            tracing::warn!("a sheet for files is gone without a word");
            self.question.answer(None);
        }
    }
}

impl Question {
    fn answer(&self, answer: Option<Chosen>) {
        self.choices.answer(self.number, answer);
    }
}

/// The photos of one choice. Each [`Photo`] holds it: with the last of them it
/// goes, and answers.
#[derive(Debug)]
struct Loading {
    question: Question,
    /// In the order of the choice; nothing where none has come.
    files: Mutex<Vec<Option<ChosenFile>>>,
}

impl Drop for Loading {
    fn drop(&mut self) {
        let files = self.files.get_mut().unwrap_or_else(PoisonError::into_inner);
        let files = core::mem::take(files);
        self.question.answer(Some(chosen(files)));
    }
}

fn chosen(files: Vec<Option<ChosenFile>>) -> Chosen {
    let count = files.len();
    let files: Vec<_> = files.into_iter().flatten().collect();
    Chosen {
        missing: count - files.len(),
        files,
    }
}

/// A chosen photo or video that is on its way. One that is dropped is one that
/// did not come.
#[derive(Debug)]
pub struct Photo {
    loading: Arc<Loading>,
    at: usize,
}

impl Photo {
    /// It is there, and of the kind the library said.
    pub fn came(self, file: ChosenFile) {
        let mut files = (self.loading.files.lock()).unwrap_or_else(PoisonError::into_inner);
        files[self.at] = Some(file);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use parties_phone::choices::Answer;

    use super::*;

    /// Asks on a thread of its own, and lets `ends` do with the first sheet what
    /// the user and the system do. What comes of it.
    fn answer(ends: impl FnOnce(Sheet)) -> Answer<Chosen> {
        let (answers, first) = open(&Arc::default());
        ends(first);
        let answer = answers.recv_timeout(Duration::from_secs(10));
        answer.expect("nobody waits for ever")
    }

    fn open(choices: &Arc<Choices<Chosen>>) -> (mpsc::Receiver<Answer<Chosen>>, Sheet) {
        // Not every test asks when the user had chosen.
        open_telling(choices, || {})
    }

    /// The same, and `chosen` once the user is known to have chosen.
    fn open_telling(
        choices: &Arc<Choices<Chosen>>,
        chosen: impl Fn() + Send + 'static,
    ) -> (mpsc::Receiver<Answer<Chosen>>, Sheet) {
        let (shows, shown) = mpsc::channel();
        let (tells, told) = mpsc::channel();
        let choices = Arc::clone(choices);
        thread::spawn(move || {
            let ask = |number| {
                let sheet = Sheet::new(number, Arc::clone(&choices));
                shows.send(sheet).expect("the test waits");
                true
            };
            let answer = choices.ask(ask, &chosen);
            // The test may have seen enough.
            let _ = tells.send(answer);
        });
        (told, shown.recv().expect("it is asked"))
    }

    fn file(name: &str, kind: Kind) -> ChosenFile {
        let path = name.into();
        ChosenFile { path, kind }
    }

    fn photos(names: &[&str], missing: usize) -> Answer<Chosen> {
        let files = names.iter().map(|name| file(name, Kind::Photo));
        Some(Chosen {
            files: files.collect(),
            missing,
        })
    }

    fn picker(menu: &Sheet) -> Sheet {
        menu.next().expect("the user chose a source")
    }

    #[test]
    fn a_sheet_that_is_left_is_no_choice_however_often_ios_says_it() {
        let nothing = Some(Chosen::default());
        assert_eq!(answer(|menu| menu.is_left()), nothing);
        let left = answer(|menu| {
            let picker = picker(&menu);
            // The menu goes off the screen for the picker.
            menu.is_left();
            assert!(menu.next().is_none(), "one picker is enough");
            drop(menu);
            assert!(picker.has_photos(0).is_empty());
            picker.is_left();
        });
        assert_eq!(left, nothing);
    }

    #[test]
    fn a_sheet_that_is_gone_without_a_word_is_a_question_that_was_not_asked() {
        assert_eq!(answer(drop), None);
        assert_eq!(answer(|menu| drop(picker(&menu))), None);
    }

    #[test]
    fn files_are_the_answer_whatever_is_said_after_them() {
        let chose = answer(|menu| {
            let picker = picker(&menu);
            picker.has_files(vec![Some("b".into()), None, Some("a".into())]);
            picker.is_left();
            picker.has_files(vec![Some("c".into())]);
        });
        let expected = Chosen {
            files: vec![file("b", Kind::File), file("a", Kind::File)],
            missing: 1,
        };
        assert_eq!(chose, Some(expected));
    }

    /// The picker is gone long before the photos are there.
    #[test]
    fn photos_keep_the_order_of_the_choice_and_nobody_goes_on_without_the_last() {
        let choices = Arc::default();
        let (answers, menu) = open(&choices);
        let picker = picker(&menu);
        let mut photos = picker.has_photos(3).into_iter();
        let [first, second, third] = [(); 3].map(|()| photos.next().expect("a photo"));
        picker.is_left();
        assert!(picker.has_photos(1).is_empty());
        drop((picker, menu));
        // The library says of each what it is, and the name does not matter.
        third.came(file("3.jpg", Kind::Video));
        first.came(file("1.mov", Kind::Photo));
        let early = answers.recv_timeout(Duration::from_millis(50));
        assert_eq!(early, Err(mpsc::RecvTimeoutError::Timeout));
        second.came(file("2", Kind::Photo));
        let expected = Chosen {
            files: vec![
                file("1.mov", Kind::Photo),
                file("2", Kind::Photo),
                file("3.jpg", Kind::Video),
            ],
            missing: 0,
        };
        assert_eq!(answers.recv(), Ok(Some(expected)));
    }

    /// The window says that they are on their way: from the choice on, and not
    /// while the picker is open.
    #[test]
    fn photos_are_chosen_as_soon_as_the_picker_says_so() {
        let choices = Arc::default();
        let (tells, told) = mpsc::channel();
        let tell = move || tells.send(()).expect("the test listens");
        let (answers, menu) = open_telling(&choices, tell);
        let picker = picker(&menu);
        let early = told.recv_timeout(Duration::from_millis(50));
        assert_eq!(early, Err(mpsc::RecvTimeoutError::Timeout));
        let photos = picker.has_photos(2);
        assert_eq!(told.recv_timeout(Duration::from_secs(10)), Ok(()));
        assert_eq!(answers.try_recv(), Err(mpsc::TryRecvError::Empty));
        drop(photos);
        assert!(answers.recv().is_ok());
        assert_eq!(told.recv(), Err(mpsc::RecvError), "once");
    }

    #[test]
    fn photos_that_do_not_come_are_counted() {
        let some = answer(|menu| {
            let mut photos = picker(&menu).has_photos(3).into_iter();
            // The first one failed, and the last was forgotten by the system.
            drop(photos.next());
            let second = photos.next().expect("a photo");
            second.came(file("2", Kind::Photo));
        });
        assert_eq!(some, photos(&["2"], 2));
        let none = answer(|menu| drop(picker(&menu).has_photos(2)));
        assert_eq!(none, photos(&[], 2));
    }

    #[test]
    fn after_the_end_no_picker_opens_and_no_photo_is_loaded() {
        let choices: Arc<Choices<Chosen>> = Arc::default();
        let (answers, menu) = open(&choices);
        let picker = picker(&menu);
        choices.end();
        let later = Sheet::new(2, Arc::clone(&choices));
        // The pickers are still on the screen.
        assert_eq!(answers.recv(), Ok(Some(Chosen::default())));
        assert!(picker.has_photos(2).is_empty());
        assert!(later.next().is_none());
    }
}
