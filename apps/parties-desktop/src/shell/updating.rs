//! The updates, as the shell has them: the updater that runs beside the
//! window, and the restart into what it fetched.

use std::sync::Arc;

use parties_store::settings::UpdateChannel;

use super::Inner;
use crate::l10n::msg;
use crate::updates::{Installer, UpdateSetup, Updater};

impl Inner {
    /// Starts looking for updates. The updater holds the shell weakly: a
    /// download that is under way does not keep the client from stopping.
    pub(super) fn start_updater(
        self: &Arc<Self>,
        setup: UpdateSetup,
        channel: UpdateChannel,
        installer: Arc<dyn Installer>,
    ) {
        let weak = Arc::downgrade(self);
        let updater = Arc::new(Updater::new(
            setup,
            self.data.updates(),
            channel,
            installer,
            Box::new(move |state| {
                if let Some(core) = weak.upgrade().and_then(|inner| inner.core()) {
                    core.set_updates(state);
                }
            }),
        ));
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
