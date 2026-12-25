//! The list of a field: opening it, and taking a choice from it.

use super::super::effect::Effect;
use super::super::lists;
use super::super::project::rooms_to_choose;
use super::super::source::Sources;
use super::super::view::ViewState;
use super::{admin, devices};
use crate::model::{ListField, OpenList};

pub(super) fn open(
    view: &mut ViewState,
    sources: &Sources,
    field: ListField,
    now_ms: i64,
) -> Vec<Effect> {
    // The list of rooms belongs to the card of a member, which stays.
    if field == ListField::MoveTo {
        view.open_list = Some(field);
        if rooms_to_choose(sources, view, now_ms).is_none() {
            view.open_list = None;
        }
        return Vec::new();
    }
    view.close_menus();
    // A list with nothing to choose from does not open.
    if lists::listed(field, sources, view).is_some() {
        view.open_list = Some(field);
    }
    // The devices are read again for the next time: one that was plugged in
    // since shows up. So are the cameras, and their list follows while it is
    // open.
    match field {
        ListField::InputDevice | ListField::OutputDevice => vec![Effect::RefreshDevices],
        ListField::Camera => devices::camera_list_opened(view),
        _ => Vec::new(),
    }
}

pub(super) fn choose(
    view: &mut ViewState,
    sources: &Sources,
    index: usize,
    now_ms: i64,
) -> Vec<Effect> {
    if view.open_list != Some(ListField::MoveTo) {
        return lists::choose(view, sources, index);
    }
    let chosen = rooms_to_choose(sources, view, now_ms)
        .and_then(|OpenList { options, .. }| options.get(index)?.room);
    view.open_list = None;
    match (view.profile_card, chosen) {
        (Some(user), Some(room)) => admin::move_member(view, sources, (user, room.0), now_ms),
        _ => Vec::new(),
    }
}
