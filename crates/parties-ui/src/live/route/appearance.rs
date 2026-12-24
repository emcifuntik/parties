//! How the window looks: every command here writes one setting, which every
//! part of the window then follows.

use super::super::effect::Effect;
use super::super::source::Sources;
use super::{save, stored_light};
use crate::commands::Command;

pub(super) fn route(sources: &Sources, command: &Command) -> Vec<Effect> {
    match command {
        Command::SetLight(light) => save(sources, |settings| {
            settings.appearance.light = stored_light(*light);
        }),
        Command::CycleLight => save(sources, |settings| {
            let next = super::super::project::light_id(settings.appearance.light).next();
            settings.appearance.light = stored_light(next);
        }),
        Command::SetBackdropBlur(blur) => save(sources, |settings| {
            settings.appearance.backdrop_blur = *blur;
        }),
        Command::SetReduceMotion(on) => save(sources, |settings| {
            settings.appearance.reduce_motion = *on;
        }),
        // The chat on show follows in the same turn: the projection and
        // the wish for pictures both read the row.
        Command::SetShowChatImages(on) => save(sources, |settings| {
            settings.appearance.show_chat_images = *on;
        }),
        _ => Vec::new(),
    }
}
