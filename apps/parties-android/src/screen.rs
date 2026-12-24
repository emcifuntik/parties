//! What the screen of the phone does for a watched stream: the bars of the
//! system leave one that fills the phone, and the light stays on while the
//! user looks at one.
//!
//! Both follow what the window shows. The feed of the window says that a
//! stream is to fill the phone in the middle of a turn, where nothing may
//! wait, so it is noted there and a task tells the phone. The task looks
//! after each turn: it polls nothing, and tells only of a change.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use parties_ui::ShellModel;
use parties_ui::model::{CenterView, View};
use tokio::sync::Notify;

/// What is asked of the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Screen {
    /// The bars of the system are away.
    pub hides_bars: bool,
    /// It does not go dark by itself.
    pub stays_lit: bool,
}

impl Screen {
    /// For what `model` shows, where a stream fills the phone or not. A
    /// stream is watched on behind a chat too, for its sound: the light is
    /// only for the page of the room, which has its picture.
    fn of(fills: bool, model: &ShellModel) -> Self {
        let in_its_room = matches!(model.switcher().view, View::Party(_))
            && model.center() == CenterView::Room
            && model.me().room_here().is_some();
        Self {
            hides_bars: fills,
            stays_lit: fills || in_its_room && model.stream_view().is_some(),
        }
    }
}

/// The screen of the phone.
pub trait ScreenDisplay: Send + Sync {
    /// The screen is like this from now on.
    fn set(&self, screen: Screen);
}

/// What the feed of the window leaves for the task. None of it waits.
#[derive(Debug, Default)]
pub struct ScreenWatch {
    fills: AtomicBool,
    turned: Notify,
}

impl ScreenWatch {
    /// The stream on show is to fill the phone, or not any more.
    pub fn fill(&self, fills: bool) {
        self.fills.store(fills, Ordering::Release);
        self.turned.notify_one();
    }

    /// The window may show something else now.
    pub fn look(&self) {
        self.turned.notify_one();
    }
}

/// The task: it runs until it is aborted.
pub async fn follow(watch: Arc<ScreenWatch>, model: ShellModel, display: Arc<dyn ScreenDisplay>) {
    let mut told = Screen::default();
    loop {
        let screen = Screen::of(watch.fills.load(Ordering::Acquire), &model);
        if screen != told {
            display.set(screen);
            told = screen;
        }
        watch.turned.notified().await;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use parties_ui::Command;
    use parties_ui::fixtures::{Pictures, glass_stream};

    use super::*;

    const LIT: Screen = Screen {
        hides_bars: false,
        stays_lit: true,
    };
    const FILLED: Screen = Screen {
        hides_bars: true,
        stays_lit: true,
    };

    #[derive(Default)]
    struct Phone(Mutex<Vec<Screen>>);

    impl ScreenDisplay for Phone {
        fn set(&self, screen: Screen) {
            self.0.lock().expect("one thread").push(screen);
        }
    }

    /// Lets the task do all it can, and returns what the phone was told.
    async fn told(phone: &Phone) -> Vec<Screen> {
        for _ in 0..3 {
            tokio::task::yield_now().await;
        }
        core::mem::take(&mut *phone.0.lock().expect("one thread"))
    }

    #[tokio::test]
    async fn the_screen_stays_lit_only_where_the_picture_is() {
        let model = ShellModel::new(glass_stream(&Pictures::none()));
        let (watch, phone) = (Arc::new(ScreenWatch::default()), Arc::new(Phone::default()));
        let display = Arc::clone(&phone) as Arc<dyn ScreenDisplay>;
        let task = tokio::spawn(follow(Arc::clone(&watch), model.clone(), display));
        assert_eq!(told(&phone).await, [LIT], "a stream in its room");

        let party = model.switcher().view;
        for (command, expected) in [
            (Command::ShowChat, Screen::default()),
            (Command::ShowRoom, LIT),
            (Command::ShowView(View::Home), Screen::default()),
            (Command::ShowView(party), LIT),
            (Command::LeaveRoom, Screen::default()),
        ] {
            let what = format!("{command:?}");
            model.dispatch(command);
            watch.look();
            assert_eq!(told(&phone).await, [expected], "{what}");
            assert!(model.stream_view().is_some() || what == "LeaveRoom");
        }
        // Another turn that changes nothing of it.
        watch.look();
        assert_eq!(told(&phone).await, []);
        task.abort();
    }

    #[tokio::test]
    async fn the_bars_go_and_come_with_the_stream_that_fills_the_phone() {
        let model = ShellModel::new(glass_stream(&Pictures::none()));
        let (watch, phone) = (Arc::new(ScreenWatch::default()), Arc::new(Phone::default()));
        // Said before the task runs.
        watch.fill(true);
        let display = Arc::clone(&phone) as Arc<dyn ScreenDisplay>;
        let task = tokio::spawn(follow(Arc::clone(&watch), model, display));
        assert_eq!(told(&phone).await, [FILLED]);
        watch.fill(false);
        assert_eq!(told(&phone).await, [LIT]);

        // Back and there again before the phone was told: nothing changed
        // for it. The other way round the last word counts.
        watch.fill(true);
        watch.fill(false);
        assert_eq!(told(&phone).await, []);
        watch.fill(false);
        watch.fill(true);
        assert_eq!(told(&phone).await, [FILLED]);
        task.abort();
    }
}
