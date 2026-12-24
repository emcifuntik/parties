//! What the middle of the window shows of the party in front.

use super::{AdminView, ViewState};
use crate::model::{CenterView, SettingsPage, View};

impl ViewState {
    /// Whether the window is on this page of Settings.
    pub fn shows_settings(&self, page: SettingsPage) -> bool {
        self.onboarding.is_none() && self.view == View::Settings && self.settings_page == page
    }

    /// What the middle shows for a user who is in a room of the party in
    /// front, or is not: a room is there only while they are in one.
    pub fn middle(&self, in_room: bool) -> CenterView {
        match self.center {
            CenterView::Room if !in_room => self.fallback_center,
            center => center,
        }
    }

    /// The window shows only lists, and from now on also where nothing
    /// else is asked for: a phone has no chat beside its lists that could
    /// be in view when a room is left or another party comes to the front.
    pub fn show_lists(&mut self) {
        self.center = CenterView::Lists;
        self.fallback_center = CenterView::Lists;
    }

    /// The room goes from the middle; what else is there stays.
    pub fn leave_room_view(&mut self) {
        self.center = self.middle(false);
    }

    /// What is about one party is put away: the window turns to another
    /// party, or to none.
    pub fn leave_party_view(&mut self) {
        self.close_menus();
        self.party_settings = None;
        self.center = self.fallback_center;
        self.renaming = None;
        self.prompt = None;
        // A stream in the main window belongs to the room of the party it
        // was watched in, and goes with it. One in a window of its own
        // stays: it follows the room the user is in, whichever party is in
        // front.
        if self.stream.is_some_and(|shown| !shown.popped_out) {
            self.stream = None;
        }
        self.share = None;
        self.camera = None;
        self.leave_chat();
        self.member_search.clear();
        let pages = core::mem::take(&mut self.admin.pages);
        self.admin = AdminView {
            pages,
            ..AdminView::default()
        };
    }
}
