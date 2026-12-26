//! The user's own pages, as the live core fills them on a phone: the key is
//! kept on it, and a camera or a shortcut is nowhere.

use parties_ui::{
    fixtures::{self, Pictures},
    model::{KeyEntry, KeyKind, KeyStorage, ShellState, View},
};

use super::phone::Phone;

/// The pages, by the end of the ids of the rows that lead to them.
pub const PAGES: [&str; 7] = [
    "name",
    "voice",
    "keys",
    "notifications",
    "appearance",
    "storage",
    "about",
];

/// Somebody at home, with the key of this phone and no other.
pub fn me() -> ShellState {
    let mut state = fixtures::glass_home(&Pictures::none());
    state.me.room = None;
    state.home.identity.key = KeyStorage::Device;
    state.keys.keys.clear();
    state
}

pub fn other_keys() -> Vec<KeyEntry> {
    let key = |id, kind, name: &str| KeyEntry {
        id,
        kind,
        name: name.to_owned(),
        detail: "Added 11 Nov 2026, last used today".to_owned(),
    };
    vec![
        key(3, KeyKind::Passkey, "Passkey of the laptop"),
        key(8, KeyKind::HardwareKey, "Blue key"),
    ]
}

/// The tab "You" on a phone of `size`.
pub fn you_at(state: ShellState, size: (u32, u32)) -> Phone {
    let mut phone = Phone::sized(state, size, super::looks::safe_area(size));
    phone.press("phone-tab-you");
    assert_eq!(phone.window.model.switcher().view, View::Settings);
    phone.sent();
    phone
}

pub fn you(state: ShellState) -> Phone {
    you_at(state, super::phone::SIZE)
}

/// Opens `page` by its row, wherever that is.
pub fn go_to(phone: &mut Phone, page: &str) {
    let id = format!("phone-you-{page}");
    let (_, top, _, height) = phone.bounds("phone-content");
    let (x, y, _, row) = phone.bounds(&id);
    let (over, under) = (y - top, y + row - (top + height));
    if over < 0.0 || under > 0.0 {
        let by = if over < 0.0 { over } else { under };
        phone.scroll((x + 60.0, top + 60.0), by);
    }
    phone.press(&id);
}

/// `page` over the tab.
pub fn page_at(state: ShellState, page: &str, size: (u32, u32)) -> Phone {
    let mut phone = you_at(state, size);
    go_to(&mut phone, page);
    phone
}

pub fn page(state: ShellState, page: &str) -> Phone {
    page_at(state, page, super::phone::SIZE)
}
