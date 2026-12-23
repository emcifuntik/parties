//! The updates, as the shell has them: the updater that runs beside the
//! window, and the restart into what it fetched.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use parties_store::settings::UpdateSettings;
use parties_ui::live::updates::{self, follows};
use parties_update::Follows;

use super::Inner;
use crate::l10n::msg;
use crate::updates::{Installer, Said, UpdateSetup, Updater};

/// The updater as the window asks things of it.
pub(super) struct ShellUpdater {
    shell: Weak<Inner>,
    /// The feed is being asked for the features.
    listing: Arc<AtomicBool>,
}

impl ShellUpdater {
    pub(super) fn of(shell: &Arc<Inner>) -> Self {
        Self {
            shell: Arc::downgrade(shell),
            listing: Arc::default(),
        }
    }
}

impl updates::Updater for ShellUpdater {
    fn restart(&self) {
        if let Some(shell) = self.shell.upgrade() {
            shell.restart_to_update();
        }
    }

    fn follow(&self, follows: Follows) {
        if let Some(updater) = self
            .shell
            .upgrade()
            .and_then(|it| it.updater.get().cloned())
        {
            updater.follow(follows);
        }
    }

    fn list_features(&self) {
        let Some(shell) = self.shell.upgrade() else {
            return;
        };
        if self.listing.swap(true, Ordering::AcqRel) {
            // Of a dialog that was closed: its answer is this one's.
            return;
        }
        let (weak, listing) = (self.shell.clone(), Arc::clone(&self.listing));
        let updater = shell.updater.get().cloned();
        let runtime = shell.runtime.clone();
        shell.runtime.spawn(async move {
            let asked = runtime.spawn_blocking(move || updater?.features());
            let features = asked.await.unwrap_or_default();
            // Before the answer: a dialog that opens after it asks again.
            listing.store(false, Ordering::Release);
            if let Some(core) = weak.upgrade().and_then(|inner| inner.core()) {
                core.set_features(features);
            }
        });
    }
}

impl Inner {
    /// Starts looking for updates. The updater holds the shell weakly: a
    /// download that is under way does not keep the client from stopping.
    pub(super) fn start_updater(
        self: &Arc<Self>,
        setup: UpdateSetup,
        settings: &UpdateSettings,
        installer: Arc<dyn Installer>,
    ) {
        let weak = Arc::downgrade(self);
        let build = setup.build.clone();
        let updater = Arc::new(Updater::new(
            setup,
            self.data.updates(),
            follows(settings, &build),
            installer,
            Box::new(move |said| {
                let Some(core) = weak.upgrade().and_then(|inner| inner.core()) else {
                    return;
                };
                match said {
                    Said::State(state) => core.set_updates(state),
                    Said::FeatureRemoved(feature) => core.feature_removed(feature),
                }
            }),
        ));
        if let Some(core) = self.core() {
            core.set_updater(build);
        }
        self.runtime.spawn(Arc::clone(&updater).run());
        let _ = self.updater.set(updater);
    }

    /// The user restarts into the update that is ready: it is installed as
    /// far as that goes while this client runs, and the client ends for the
    /// rest. Whatever is wrong with the update, the client stays, and also
    /// when the user joined a voice room meanwhile. A user who is in one
    /// now was asked, and agreed to its end.
    pub(super) fn restart_to_update(self: &Arc<Self>) {
        let Some(updater) = self.updater.get().cloned() else {
            return;
        };
        let agreed = self.is_in_call();
        let inner = Arc::clone(self);
        self.runtime.spawn_blocking(move || {
            inner.notice(false, msg::update_installing());
            match updater.install(&|| agreed || !inner.is_in_call()) {
                Ok(false) => {}
                Ok(true) => {
                    let ui = Arc::clone(&inner);
                    inner.ui.post(move || ui.window.quit());
                }
                Err(error) => inner.notice(true, &error.to_string()),
            }
        });
    }

    /// Whether the user is in a voice room: the same answer the question
    /// before a restart goes by, so that whoever was asked has agreed.
    pub(super) fn is_in_call(&self) -> bool {
        self.core().is_some_and(|core| core.is_in_call())
    }
}
