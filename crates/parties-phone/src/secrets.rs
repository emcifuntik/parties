//! Keeps pictures of the window from being taken while it shows a secret
//! ([`ShellModel::secret_on_show`]).
//!
//! The words of a recovery phrase are the user: no screenshot has them, no
//! recording, and not the picture among the recent applications. A join code
//! is made to be given away, by a screenshot too: it is only kept out of the
//! recent applications, where the system can do that.
//!
//! The change that shows a phrase reaches the phone after the window, so the
//! phone is told as soon as the key is made whose phrase comes next. The other
//! way round it is told late on purpose: a page that goes is drawn on for a
//! moment.

use std::sync::Arc;
use std::time::Duration;

use parties_ui::ShellModel;
use parties_ui::model::{Onboarding, SecretOnShow};
use parties_ui::theme::motion::Motion;
use tokio::sync::Notify;
use tokio::time::{Instant, sleep_until};

/// How long a page or a sheet may be on the screen after it was left: the
/// longest way out of the phone's layout, and some frames of a slow phone.
const WAY_OUT: Duration = Motion::Full
    .carried()
    .saturating_add(Duration::from_millis(300));

/// What is asked of the phone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Secrecy {
    /// Nothing takes a picture of the window.
    pub no_pictures: bool,
    /// The list of the recent applications has none.
    pub not_in_recents: bool,
}

impl Secrecy {
    fn of(model: &ShellModel) -> Self {
        let on_show = model.secret_on_show();
        let comes = matches!(model.onboarding(), Some(Onboarding::Create(create)) if create.making);
        Self {
            no_pictures: comes || on_show == Some(SecretOnShow::RecoveryPhrase),
            not_in_recents: on_show == Some(SecretOnShow::JoinCode),
        }
    }

    const fn and(self, other: Self) -> Self {
        Self {
            no_pictures: self.no_pictures || other.no_pictures,
            not_in_recents: self.not_in_recents || other.not_in_recents,
        }
    }
}

/// What keeps the pictures from being taken.
pub trait SecretDisplay: Send + Sync {
    /// The window is this secret from now on.
    fn keep(&self, secrecy: Secrecy);
}

/// The task: it runs until it is aborted. `turned` says that the window may
/// show something else now.
pub async fn follow(turned: Arc<Notify>, model: ShellModel, display: Arc<dyn SecretDisplay>) {
    let mut told = Secrecy::default();
    // When what is no longer on show is gone from the screen too.
    let mut gone_at: Option<Instant> = None;
    loop {
        let now = Secrecy::of(&model);
        let mut wanted = told.and(now);
        if wanted == now {
            gone_at = None;
        } else if Instant::now() >= *gone_at.get_or_insert_with(|| Instant::now() + WAY_OUT) {
            gone_at = None;
            wanted = now;
        }
        if wanted != told {
            display.keep(wanted);
            told = wanted;
        }
        tokio::select! {
            () = turned.notified() => {}
            () = until(gone_at) => {}
        }
    }
}

async fn until(moment: Option<Instant>) {
    match moment {
        Some(moment) => sleep_until(moment).await,
        None => core::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use parties_ui::Command;
    use parties_ui::fixtures::{Pictures, glass_backup, glass_restore, glass_shell, glass_welcome};
    use parties_ui::model::ShellState;
    use tokio::task::JoinHandle;

    use super::*;

    const OPEN: Secrecy = Secrecy {
        no_pictures: false,
        not_in_recents: false,
    };
    const PHRASE: Secrecy = Secrecy {
        no_pictures: true,
        not_in_recents: false,
    };
    const CODE: Secrecy = Secrecy {
        no_pictures: false,
        not_in_recents: true,
    };

    #[derive(Default)]
    struct Phone(Mutex<Vec<Secrecy>>);

    impl SecretDisplay for Phone {
        fn keep(&self, secrecy: Secrecy) {
            self.0.lock().expect("one thread").push(secrecy);
        }
    }

    struct Bench {
        model: ShellModel,
        turned: Arc<Notify>,
        phone: Arc<Phone>,
        task: JoinHandle<()>,
    }

    impl Bench {
        fn new(state: ShellState) -> Self {
            let model = ShellModel::new(state);
            let (turned, phone) = (Arc::new(Notify::new()), Arc::new(Phone::default()));
            let display = Arc::clone(&phone) as Arc<dyn SecretDisplay>;
            let task = tokio::spawn(follow(Arc::clone(&turned), model.clone(), display));
            Self {
                model,
                turned,
                phone,
                task,
            }
        }

        /// What the phone is told of what the window shows now.
        async fn told(&self) -> Vec<Secrecy> {
            self.turned.notify_one();
            self.after(Duration::ZERO).await
        }

        async fn after(&self, time: Duration) -> Vec<Secrecy> {
            tokio::time::sleep(time).await;
            for _ in 0..3 {
                tokio::task::yield_now().await;
            }
            core::mem::take(&mut *self.phone.0.lock().expect("one thread"))
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_phrase_is_kept_until_its_page_is_off_the_screen() {
        for state in [glass_backup, glass_restore] {
            let bench = Bench::new(state(&Pictures::none()));
            assert_eq!(bench.told().await, [PHRASE]);
            bench.model.apply(glass_welcome(&Pictures::none()));
            assert_eq!(bench.told().await, [], "the page is still drawn");
            // The window turns on meanwhile, which does not put it off.
            let half = WAY_OUT / 2;
            assert_eq!(bench.after(half).await, []);
            assert_eq!(bench.told().await, []);
            assert_eq!(bench.after(half).await, [OPEN]);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_phrase_that_is_shown_again_meanwhile_is_kept_on() {
        let bench = Bench::new(glass_backup(&Pictures::none()));
        assert_eq!(bench.told().await, [PHRASE]);
        bench.model.apply(glass_welcome(&Pictures::none()));
        assert_eq!(bench.told().await, []);
        bench.model.apply(glass_restore(&Pictures::none()));
        assert_eq!(bench.told().await, []);
        assert_eq!(bench.after(2 * WAY_OUT).await, []);
    }

    /// The words are on the screen a moment after the key is there: the phone
    /// is told before that.
    #[tokio::test(start_paused = true)]
    async fn the_phone_is_told_while_the_key_is_made() {
        let mut state = glass_welcome(&Pictures::none());
        let bench = Bench::new(state.clone());
        assert_eq!(bench.told().await, []);
        if let Some(Onboarding::Create(create)) = &mut state.onboarding {
            create.making = true;
        }
        bench.model.apply(state);
        assert_eq!(bench.told().await, [PHRASE]);
        bench.model.apply(glass_backup(&Pictures::none()));
        assert_eq!(bench.told().await, []);
        assert_eq!(bench.after(2 * WAY_OUT).await, []);
    }

    #[tokio::test(start_paused = true)]
    async fn a_join_code_is_only_kept_out_of_the_recent_applications() {
        let bench = Bench::new(glass_shell(&Pictures::none()));
        bench.model.dispatch(Command::CreatePartyJoinCode);
        assert_eq!(bench.told().await, [], "there is no code yet");
        bench.model.dispatch(Command::AcceptPrompt);
        assert_eq!(bench.told().await, [CODE]);
        bench.model.dispatch(Command::CancelPrompt);
        assert_eq!(bench.told().await, []);
        assert_eq!(bench.after(WAY_OUT).await, [OPEN]);
    }
}
