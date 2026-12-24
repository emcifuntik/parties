//! The shadow of a panel goes on under it, over whatever the page has there:
//! cut off where the content of the page ends, it is a seam across the
//! backdrop.

mod common;

use common::{
    looks,
    own::{self, PAGES, go_to},
    phone::Phone,
};
use lurq::layout::quad::QuadContent;
use parties_ui::fixtures::{self, Pictures};

/// Looks at the shadows on the page. They may end only where its place does.
fn whole(phone: &mut Phone, what: &str) {
    let (_, y, _, height) = phone.bounds("phone-content");
    let mut shadows = 0;
    for quad in looks::painted_in(phone, "phone-content") {
        let QuadContent::BoxShadow(shadow) = quad.content else {
            continue;
        };
        let reach = quad.y + quad.height + shadow.offset_y + shadow.outset();
        let end = quad.clip.y + quad.clip.height;
        assert!(
            !quad.clip.active || end + 0.5 >= reach.min(y + height),
            "{what}: the shadow of the panel at {} is cut at {end}, and the page ends at {}",
            quad.y,
            y + height
        );
        shadows += 1;
    }
    assert!(shadows > 0, "{what}: no panel");
}

#[test]
fn the_shadow_of_a_panel_is_not_cut_off_under_it() {
    let home = || fixtures::glass_home(&Pictures::none());
    let mut phone = Phone::new(home());
    phone.change(|state| state.home.parties.truncate(1));
    whole(&mut phone, "one party");
    phone.change(|state| state.home.parties.clear());
    whole(&mut phone, "no parties");

    let mut phone = Phone::new(home());
    phone.press("phone-party-1");
    phone.change(|state| state.text_channels.truncate(1));
    whole(&mut phone, "a party");

    let mut phone = Phone::new(home());
    phone.change(|state| state.me.room = None);
    phone.press("phone-tab-room");
    whole(&mut phone, "no room");
    phone.press("phone-tab-chat");
    phone.change(|state| state.text_channels.truncate(1));
    whole(&mut phone, "the channels");

    let mut phone = own::you(own::me());
    whole(&mut phone, "you");
    for page in PAGES {
        let mut phone = own::you(own::me());
        go_to(&mut phone, page);
        whole(&mut phone, page);
    }
}
