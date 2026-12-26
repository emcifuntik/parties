//! What the user types in the first run. The text inputs edit it in place,
//! and it follows the state as the state changes.

use super::{ShellModel, Signals, set_if_changed, set_unless_kept};
use crate::model::Onboarding;

impl ShellModel {
    /// The step of the first run as the state has it: what is typed there now
    /// is only in [`Self::onboarding`], which changes with every keystroke.
    pub(crate) fn onboarding_step(&self) -> Option<Onboarding> {
        self.inner.signals.onboarding.get()
    }
}

impl Signals {
    /// Takes what the inputs of `step` hold. What is as `base` had it stays
    /// as the user has it by now.
    pub(super) fn follow_first_run(&self, step: &Option<Onboarding>, base: Option<&Onboarding>) {
        if let Some(name) = name_of(step.as_ref()) {
            let kept = base.is_some() && name_of(base) == Some(name);
            set_unless_kept(&self.onboarding_name, name.to_owned(), kept);
        }
        if let Some(phrase) = phrase_of(step.as_ref()) {
            let kept = base.is_some() && phrase_of(base) == Some(phrase);
            set_unless_kept(&self.onboarding_phrase, phrase.to_owned(), kept);
        } else {
            // The step was left. A recovery phrase is the identity itself:
            // nothing keeps it once nobody looks at it.
            set_if_changed(&self.onboarding_phrase, String::new());
        }
    }
}

fn name_of(step: Option<&Onboarding>) -> Option<&str> {
    match step {
        Some(Onboarding::Create(create)) => Some(&create.name),
        _ => None,
    }
}

fn phrase_of(step: Option<&Onboarding>) -> Option<&str> {
    match step {
        Some(Onboarding::Restore(restore)) => Some(&restore.phrase),
        _ => None,
    }
}
