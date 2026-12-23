//! The settings of a party: every page, its picture and its key, a join
//! code made and revoked, a role, a member muted, kicked out by a ban and
//! let back in, the audit log.

use crate::client::{Area, Client, NETWORK, Res, SOON};
use crate::png;
use crate::press::{self, truthy};
use crate::report::Outcome;
use crate::screen::{self, Screen};
use crate::tree::Layout;
use crate::world::World;

use super::voice::user_of;
use super::{calm, members, open_party, party_of};

/// The pages of a party's settings, by the end of their id in the list.
const PAGES: [&str; 7] = [
    "overview",
    "channels",
    "roles",
    "members",
    "join-codes",
    "bans",
    "audit-log",
];

/// Opens a page of the party's settings.
fn open_page(client: &Client, page: &str) -> Res<()> {
    calm(client);
    if !truthy(client.state()?.at("party_settings")) || !client.layout()?.has("party-settings-nav")
    {
        open_party(client)?;
        client.click("party-menu")?;
        client.wait_id("party-menu-settings")?;
        client.click("party-menu-settings")?;
    }
    client.wait_id("party-settings-nav")?;
    let row = format!("party-settings-{page}");
    if !client
        .layout()?
        .by_id(&row)
        .is_some_and(|row| row.has_class("current"))
    {
        client.click(&row)?;
    }
    client.wait_layout(
        &format!("the page {page} of the party's settings"),
        SOON,
        |layout| {
            layout
                .by_id(&row)
                .is_some_and(|row| row.has_class("current"))
        },
    )?;
    Ok(())
}

pub fn party_settings(world: &mut World) -> Res<()> {
    let (a, b) = members(world)?;
    let mut b_user = user_of(&b)?;

    open_party(&a)?;
    a.click("party-menu")?;
    a.wait_id("party-menu-settings")?;
    let opened = press::press(
        &a,
        "party-menu-settings",
        "open-party-settings",
        &Area::Window,
    )?;
    world.report.check(
        "\"Party settings\" of the party menu opens the settings",
        truthy(opened.after.at("party_settings")),
        opened.effect(),
    );
    screen::expect_animated(
        world,
        "the change to the party's settings is animated",
        &opened.motion,
    );

    // What the owner may do to a member, before anything of the party
    // was changed.
    let mut menu = member_menu(world, &a, &b, b_user)?;
    // A ban, while the owner has the menu; then the member joins again
    // with a new code, for the pages below to have two members.
    if menu {
        ban(world, &a, &b, b_user)?;
        calm(&a);
        a.click_if_there("party-settings-back")?;
        let (a, b) = members(world)?;
        b_user = user_of(&b)?;
        a.click("party-menu")?;
        a.wait_id("party-menu-settings")?;
        a.click("party-menu-settings")?;
        a.wait_state("the party's settings to open again", SOON, |state| {
            truthy(state.at("party_settings"))
        })?;
    }

    for page in PAGES {
        let enter = |client: &Client| -> Res<()> { open_page(client, page) };
        let name = format!("Party settings / {page}");
        let outcome = screen::audit(
            world,
            &a,
            &Screen {
                name: &name,
                root: Some("party-settings-page"),
                // Made below, each in its own step. (The bar of the roles
                // page, with "Reset" and "Save changes", stands under the
                // page and is no part of it: its step is below too.)
                skip: &["codes-create", "role-new"],
                ..Screen::default()
            },
            &enter,
        );
        if let Err(fault) = outcome {
            world.report.add(
                &format!("{name} is audited to its end"),
                Outcome::Fail,
                format!("stopped: {fault}"),
                None,
                &a.shot_or_none(&format!("{name}-stopped")),
            );
            calm(&a);
        }
        if menu {
            menu = still_offered(world, &a, b_user, &format!("the page {page} was used"))?;
        }
    }

    copy_key(world, &a)?;
    picture(world, &a, &b)?;
    codes(world, &a)?;
    if menu {
        menu = still_offered(world, &a, b_user, "join codes were made and revoked")?;
    }
    roles(world, &a)?;
    if menu {
        still_offered(world, &a, b_user, "a role was added and saved")?;
    }

    open_page(&a, "overview")?;
    let back = press::press(
        &a,
        "party-settings-back",
        "leave-party-settings",
        &Area::Window,
    )?;
    world.report.check(
        "\"Back\" leaves the party's settings",
        !truthy(back.after.at("party_settings")),
        back.effect(),
    );
    screen::discard(&back.motion);
    Ok(())
}

/// A join code is made on its page, listed, and revoked.
fn codes(world: &World, a: &Client) -> Res<()> {
    open_page(a, "join-codes")?;
    let before = a.layout()?.with_prefix("code-").len();
    let asked = press::press(a, "codes-create", "codes-create", &Area::Window)?;
    world.report.check(
        "\"Create\" of the join codes page does something",
        asked.did_something(),
        asked.effect(),
    );
    screen::discard(&asked.motion);
    if a.layout()?.has("new-code-make") {
        a.click("new-code-make")?;
    }
    let made = a.wait_layout("the new code", NETWORK, |layout| {
        layout.has("new-code-copy")
    });
    world.report.add(
        "a join code is made on the join codes page",
        if made.is_ok() {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        "",
        None,
        // The picture would show a working code: none is taken.
        &[],
    );
    if made.is_ok() {
        a.click("new-code-copy")?;
        world.report.check(
            "the new code can be copied",
            a.state()?.system["clipboard"]
                .as_str()
                .is_some_and(|code| code.len() >= 12),
            "",
        );
        let _ = a.click_if_there("new-code-close");
    }
    calm(a);
    open_page(a, "join-codes")?;
    let layout = a.wait_layout("the code in the list", NETWORK, |layout| {
        layout.with_prefix("code-").len() > before
    })?;
    let revoke = layout
        .with_prefix("code-")
        .into_iter()
        .filter_map(|node| node.id.clone())
        .find(|id| id.ends_with("-revoke"));
    world
        .report
        .check("the list of join codes has the new code", true, "");
    if let Some(revoke) = revoke {
        a.click(&revoke)?;
        if a.shows_shortly("prompt-accept") {
            a.click("prompt-accept")?;
        }
        let status = revoke.replace("-revoke", "-status");
        let revoked = a
            .wait_layout("the code to be revoked", NETWORK, |layout| {
                !layout.has(&revoke) || layout.text_in(&status).to_lowercase().contains("revoked")
            })
            .is_ok();
        world.report.check(
            "a join code can be revoked",
            revoked,
            a.layout()?.text_in(&status),
        );
    } else {
        world.report.fail(
            "a join code can be revoked",
            "no code of the list offers it",
        );
    }
    Ok(())
}

/// The letters and digits of a fingerprint, to compare two spellings.
fn bare(fingerprint: &str) -> String {
    fingerprint
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|character| character.to_ascii_uppercase())
        .collect()
}

/// The copy button beside the key of the party on the Overview page: the
/// fingerprint goes to the clipboard, and a notice says so.
fn copy_key(world: &World, a: &Client) -> Res<()> {
    let step = "the copy button beside the party's key copies its fingerprint and says so";
    open_page(a, "overview")?;
    if !a.layout()?.has("party-copy-key") {
        world.report.fail(step, "there is no #party-copy-key");
        return Ok(());
    }
    let shown = a.layout()?.text_in("party-fingerprint");
    let pressed = press::press(a, "party-copy-key", "party-copy-key", &Area::Window)?;
    screen::discard(&pressed.motion);
    let state = a
        .wait_state("the fingerprint on the clipboard", SOON, |state| {
            state.system["clipboard"]
                .as_str()
                .is_some_and(|text| !bare(text).is_empty() && bare(text) == bare(&shown))
        })
        .or_else(|_| a.state())?;
    let copied = state.system["clipboard"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let notice = state.at("toasts").to_string();
    world.report.add(
        step,
        if !bare(&shown).is_empty()
            && bare(&copied) == bare(&shown)
            && notice.contains("Key fingerprint copied")
        {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        format!(
            "the page shows \"{shown}\", the clipboard holds \"{copied}\"; the notices: {notice}"
        ),
        None,
        &a.shot_or_none("party-key-copied"),
    );
    Ok(())
}

/// The picture of the party: the owner chooses a file, crops it and it
/// shows on the Overview page; the other member sees it above the
/// channels, in the title bar and on the card of Home; then the owner
/// removes it, and it is gone for both.
fn picture(world: &World, a: &Client, b: &Client) -> Res<()> {
    open_page(a, "overview")?;
    if !a.layout()?.has("party-change-picture") {
        world.report.fail(
            "the Overview page of a party offers to change its picture",
            "there is no #party-change-picture",
        );
        return Ok(());
    }
    if truthy(a.state()?.at("party.picture")) && a.click_if_there("party-remove-picture")? {
        a.wait_state("the party to have no picture", NETWORK, |state| {
            !truthy(state.at("party.picture"))
        })?;
    }
    let file = world.scratch_file("party.png", &png::picture(256))?;
    a.answer_dialog("open_picture", &[&file])?;
    let pressed = press::press(
        a,
        "party-change-picture",
        "party-change-picture",
        &Area::Window,
    )?;
    world.report.check(
        "\"Change\" of the party's picture asks for a file",
        pressed.system_changed,
        pressed.effect(),
    );
    if a.wait_id("crop-save").is_err() {
        screen::discard(&pressed.motion);
        world.report.add(
            "the chosen picture of the party can be cropped",
            Outcome::Fail,
            "no crop dialog came after the file was chosen",
            None,
            &a.shot_or_none("party-picture-no-crop"),
        );
        calm(a);
        return Ok(());
    }
    screen::expect_animated(
        world,
        "the crop dialog of the party's picture comes in animated",
        &pressed.motion,
    );
    // Enter goes on with the dialog: it saves the crop.
    a.key("Enter", &[])?;
    let by_enter = a.wait_gone("crop-save").is_ok();
    world.report.check(
        "Enter in the crop dialog saves the crop",
        by_enter,
        if by_enter {
            ""
        } else {
            "the dialog stayed open; its button was pressed instead"
        },
    );
    if !by_enter {
        a.click("crop-save")?;
        a.wait_gone("crop-save")?;
    }
    let set = a.wait("the picture of the party", NETWORK, |state, layout| {
        truthy(state.at("party.picture")) && layout.has("party-picture-shown")
    });
    let layout = a.layout()?;
    let left_of = |first: &str, second: &str| match (layout.by_id(first), layout.by_id(second)) {
        (Some(first), Some(second)) => first.rect.right() <= second.rect.x + 1.0,
        _ => false,
    };
    world.report.add(
        "the party has the picture the owner chose",
        if set.is_ok() {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        format!(
            "the state of the owner names a picture of the party: {}",
            truthy(a.state()?.at("party.picture"))
        ),
        None,
        &a.shot_or_none("party-picture-set"),
    );
    if set.is_err() {
        return Ok(());
    }
    world.report.check(
        "a party with a picture offers \"Remove\" before \"Change\"",
        left_of("party-remove-picture", "party-change-picture"),
        "",
    );

    // The other member: above the channels, in the title bar, on Home.
    let party = party_of(&b.state()?);
    if party.is_none() {
        world.report.skip(
            "the member sees the picture of the party",
            "client b is in no party at this point of the run",
        );
        a.click("party-remove-picture")?;
        return Ok(());
    }
    open_party(b)?;
    let in_bar = |state: &crate::client::State| {
        state
            .at("switcher.parties")
            .as_array()
            .is_some_and(|parties| parties.iter().any(|party| truthy(&party["picture"])))
    };
    let arrived = b.wait(
        "the picture of the party at the member",
        NETWORK,
        |state, layout| {
            truthy(state.at("party.picture")) && layout.has("party-picture") && in_bar(state)
        },
    );
    world.report.add(
        "the member sees the picture of the party above the channels and in the title bar",
        if arrived.is_ok() {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        format!(
            "above the channels: {}; in the title bar: {}",
            b.layout()?.has("party-picture"),
            in_bar(&b.state()?)
        ),
        None,
        &b.shot_or_none("party-picture-at-the-member"),
    );
    if let Some(party) = party {
        b.click("switch-home")?;
        let card = format!("party-picture-{party}");
        let on_home = b
            .wait_layout("the picture on the card of Home", NETWORK, |layout| {
                layout.has(&card)
            })
            .is_ok();
        world.report.add(
            "the member sees the picture of the party on its card of Home",
            if on_home {
                Outcome::Pass
            } else {
                Outcome::Fail
            },
            "",
            None,
            &b.shot_or_none("party-picture-on-home"),
        );
        open_party(b)?;
    }

    // Removed again: gone for both.
    open_page(a, "overview")?;
    a.click("party-remove-picture")?;
    let removed = a
        .wait("the party to have no picture", NETWORK, |state, layout| {
            !truthy(state.at("party.picture")) && !layout.has("party-remove-picture")
        })
        .is_ok();
    let gone = b
        .wait(
            "the picture to go at the member",
            NETWORK,
            |state, layout| {
                !truthy(state.at("party.picture")) && !layout.has("party-picture") && !in_bar(state)
            },
        )
        .is_ok();
    world.report.add(
        "\"Remove\" takes the picture of the party away, for the member too",
        if removed && gone {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        format!("gone at the owner: {removed}; gone at the member: {gone}"),
        None,
        &b.shot_or_none("party-picture-removed"),
    );
    Ok(())
}

/// The rows of the roles in the list of the roles page: `role-{number}`.
fn role_rows(layout: &Layout) -> Vec<&crate::tree::Node> {
    layout
        .with_prefix("role-")
        .into_iter()
        .filter(|node| {
            node.id
                .as_deref()
                .and_then(|id| id.strip_prefix("role-"))
                .is_some_and(|number| {
                    !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
                })
        })
        .collect()
}

/// Makes a new role and gives it a name: the page then has changes that
/// are not saved.
fn new_role(a: &Client) -> Res<()> {
    a.click("role-new")?;
    if a.layout()?.has("role-name") {
        a.click("role-name")?;
        a.key("a", &["ctrl"])?;
        a.type_text("Модераторы")?;
    }
    Ok(())
}

/// The roles page: its bar, which is always there; the row of the owner,
/// which nobody edits; a role made, named, taken back with "Reset", made
/// again and saved.
fn roles(world: &World, a: &Client) -> Res<()> {
    open_page(a, "roles")?;
    // The audit of the page may have left a change behind: start from
    // none.
    a.click_if_there("roles-reset")?;
    // The part of the bar that left fades out: it is in the window a
    // moment longer.
    let at_rest = a
        .wait_layout("the bar of the roles page at rest", SOON, |layout| {
            layout.has("roles-saved") && !layout.has("roles-unsaved")
        })
        .is_ok();
    let layout = a.layout()?;
    let inert = |id: &str| layout.by_id(id).is_some_and(|node| node.has_class("inert"));
    world.report.add(
        "the roles page keeps its bar: at rest it says that nothing is unsaved, and its buttons are inert",
        if at_rest
            && layout.has("roles-bar")
            && inert("roles-save-idle")
            && inert("roles-reset-idle")
            && !layout.has("roles-save")
            && !layout.has("roles-reset")
        {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        format!("the bar says: {}", layout.text_in("roles-bar")),
        None,
        &a.shot_or_none("roles-bar-at-rest"),
    );
    let bar = Area::Element {
        id: "roles-bar".to_owned(),
        margin: 4.0,
    };
    if layout.has("roles-save-idle") {
        let idle = press::press(a, "roles-save-idle", "roles-save-idle", &bar)?;
        world.report.check(
            "the resting \"Save changes\" of the roles page takes no press",
            idle.changed.is_empty() && !idle.system_changed,
            idle.effect(),
        );
        screen::discard(&idle.motion);
    }

    // The row of the owner is no role anyone edits.
    let owner = role_rows(&layout)
        .into_iter()
        .find(|row| row.has_class("inert"))
        .and_then(|row| row.id.clone());
    match owner {
        Some(owner) => {
            let pressed = press::press(
                a,
                &owner,
                "owner-role-row",
                &Area::Element {
                    id: "roles-list".to_owned(),
                    margin: 0.0,
                },
            )?;
            world.report.check(
                "the row of the owner in the list of roles takes no press",
                pressed.changed.is_empty() && !pressed.system_changed,
                pressed.effect(),
            );
            screen::discard(&pressed.motion);
        }
        None => world.report.fail(
            "the list of roles has the row of the owner, which takes no press",
            format!(
                "no row of the list is inert: {}",
                layout.text_in("roles-list")
            ),
        ),
    }

    let before = a.state()?.at("party_admin.roles").clone();
    let rows_before = role_rows(&layout).len();
    let made = press::press(a, "role-new", "role-new", &Area::Window)?;
    world.report.check(
        "\"New role\" adds a role to edit",
        made.did_something(),
        made.effect(),
    );
    screen::discard(&made.motion);
    if a.layout()?.has("role-name") {
        a.click("role-name")?;
        a.key("a", &["ctrl"])?;
        a.type_text("Модераторы")?;
    }
    let changed = a.wait_layout("the bar to say what is not saved", SOON, |layout| {
        layout.has("roles-unsaved")
            && layout.has("roles-save")
            && layout.has("roles-reset")
            && !layout.has("roles-saved")
    });
    world.report.check(
        "a changed role says that it is not saved, and brings \"Reset\" and \"Save changes\"",
        changed.is_ok() && a.layout()?.has("roles-bar"),
        a.layout()?.text_in("roles-bar"),
    );

    // "Reset" takes the changes back.
    if a.layout()?.has("roles-reset") {
        let reset = press::press(a, "roles-reset", "roles-reset", &bar)?;
        let clean = a
            .wait_layout("the changes to be taken back", SOON, |layout| {
                layout.has("roles-saved")
                    && !layout.has("roles-unsaved")
                    && role_rows(layout).len() == rows_before
            })
            .is_ok();
        world.report.check(
            "\"Reset\" of the roles page takes the changes back",
            clean,
            format!(
                "{}; the list has {} roles, {rows_before} before the new one",
                reset.effect(),
                role_rows(&a.layout()?).len()
            ),
        );
        screen::expect_animated(
            world,
            "the bar of the roles page changes animated",
            &reset.motion,
        );
        new_role(a)?;
        let _ = a.wait_id("roles-save");
    } else {
        world.report.fail(
            "changes to the roles can be taken back",
            "there is no #roles-reset",
        );
    }

    if a.layout()?.has("roles-save") {
        a.click("roles-save")?;
        let saved = a
            .wait("the role to be saved", NETWORK, |state, layout| {
                layout.has("roles-saved")
                    && !layout.has("roles-unsaved")
                    && *state.at("party_admin.roles") != before
            })
            .is_ok();
        world.report.add(
            "a new role with a name in Cyrillic is saved, and the bar says that nothing is unsaved",
            if saved { Outcome::Pass } else { Outcome::Fail },
            format!(
                "{}; the bar says: {}",
                a.layout()?.text_in("roles-list"),
                a.layout()?.text_in("roles-bar")
            ),
            None,
            &a.shot_or_none("roles-saved"),
        );
    } else {
        world
            .report
            .fail("a changed role can be saved", "there is no #roles-save");
    }
    Ok(())
}

/// The most presses of the role chip of the members page that are tried
/// to get back to members of every role.
const MAX_ROLE_PRESSES: usize = 6;

/// Opens the members page with members of every role listed: an audit
/// of the page pressed its filters. The role chip moves to the next role
/// with each press, and to no role after the last.
fn all_members(a: &Client, row: &str) -> Res<()> {
    open_page(a, "members")?;
    a.click_if_there("members-filter-all")?;
    for _ in 0..MAX_ROLE_PRESSES {
        if a.layout()?.has(row) {
            break;
        }
        a.click_if_there("members-filter-role")?;
        a.settle();
    }
    Ok(())
}

/// Whether the owner is still offered a menu for the member, after
/// `what` was done in the party's settings. Said only when it is gone:
/// nothing that is done there takes the owner's rights.
fn still_offered(world: &World, a: &Client, b_user: u64, what: &str) -> Res<bool> {
    let row = format!("member-row-{b_user}");
    all_members(a, &row)?;
    let layout = a.layout()?;
    let offered = layout.has(&format!("{row}-more"));
    if !offered {
        world.report.add(
            "the owner keeps the menu for another member",
            Outcome::Fail,
            format!(
                "after {what} the row of the member has no menu any more: the owner can no longer mute, kick or \
                 ban them from the members page. It says: {}",
                layout.text_in("members-card")
            ),
            None,
            &a.shot_or_none("members-menu-gone"),
        );
    }
    Ok(offered)
}

/// The menu of a member on the members page, and a server mute both
/// ways. Answers with whether the owner is offered a menu for the member.
fn member_menu(world: &World, a: &Client, b: &Client, b_user: u64) -> Res<bool> {
    let row = format!("member-row-{b_user}");
    let more = format!("{row}-more");
    all_members(a, &row)?;
    let layout = a.layout()?;
    if !layout.has(&more) {
        world.report.add(
            "the owner's members page offers a menu for another member",
            Outcome::Fail,
            format!(
                "the row of the member has no #{more}: nothing can be done to them from here. The page has the \
                 controls {:?} and says: {}",
                layout
                    .with_prefix("member-row-")
                    .iter()
                    .filter_map(|node| node.id.clone())
                    .filter(|id| id.ends_with("-more"))
                    .collect::<Vec<_>>(),
                layout.text_in("members-card")
            ),
            None,
            &a.shot_or_none("members-page"),
        );
        return Ok(false);
    }
    let menu = press::press(a, &more, "member-menu-opens", &Area::Window)?;
    world.report.check(
        "the menu of a member opens",
        menu.layout.has("member-menu"),
        menu.layout.text_in("member-menu"),
    );
    screen::expect_animated(world, "the member menu comes in animated", &menu.motion);

    // Server mute.
    if menu.layout.has("member-menu-mute") {
        a.click("member-menu-mute")?;
        if a.shows_shortly("prompt-accept") {
            a.click("prompt-accept")?;
        }
        let muted = b
            .wait_state("the member to be muted by the party", NETWORK, |state| {
                state.at("me.server_muted") == true
            })
            .is_ok();
        world.report.add(
            "a server mute reaches the member",
            if muted { Outcome::Pass } else { Outcome::Fail },
            "",
            None,
            &b.shot_or_none("server-muted"),
        );
        calm(a);
        all_members(a, &row)?;
        a.click(&more)?;
        a.wait_id("member-menu")?;
        a.click("member-menu-mute")?;
        if a.shows_shortly("prompt-accept") {
            a.click("prompt-accept")?;
        }
        let unmuted = b
            .wait_state("the mute to be taken back", NETWORK, |state| {
                state.at("me.server_muted") == false
            })
            .is_ok();
        world
            .report
            .check("a server mute can be taken back", unmuted, "");
    }
    calm(a);
    Ok(true)
}

/// A ban: the member is out, the ban is listed, and can be lifted.
fn ban(world: &World, a: &Client, b: &Client, b_user: u64) -> Res<()> {
    let row = format!("member-row-{b_user}");
    let more = format!("{row}-more");
    all_members(a, &row)?;
    a.click(&more)?;
    a.wait_id("member-menu")?;
    if !a.layout()?.has("member-menu-ban") {
        world.report.fail(
            "the member menu offers a ban",
            a.layout()?.text_in("member-menu"),
        );
        calm(a);
        return Ok(());
    }
    a.click("member-menu-ban")?;
    let asked = a.shows_shortly("prompt-accept");
    world.report.check("a ban asks first", asked, "");
    if asked {
        a.click("prompt-accept")?;
    }
    let out = b
        .wait_state("the banned member to be out", NETWORK, |state| {
            party_of(state).is_none()
                || state.at("switcher.parties")[0]["reachable"] == false
                || state
                    .at("toasts")
                    .as_array()
                    .is_some_and(|toasts| !toasts.is_empty())
                || truthy(state.at("reconnecting"))
        })
        .is_ok();
    world.report.add(
        "a banned member is put out of the party and told so",
        if out { Outcome::Pass } else { Outcome::Fail },
        format!(
            "the member's window: parties {}, notices {}",
            b.state()?.at("switcher.parties"),
            b.state()?.at("toasts")
        ),
        None,
        &b.shot_or_none("banned"),
    );
    open_page(a, "bans")?;
    let layout = a.wait_layout("the ban in the list", NETWORK, |layout| {
        layout
            .with_prefix("ban-")
            .iter()
            .any(|node| node.id.as_deref().is_some_and(|id| id.ends_with("-unban")))
    });
    world.report.add(
        "the bans page lists the ban",
        if layout.is_ok() {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        a.layout()?.text_in("bans-card"),
        None,
        &a.shot_or_none("bans-page"),
    );
    if let Ok(layout) = layout {
        let unban = layout
            .with_prefix("ban-")
            .into_iter()
            .filter_map(|node| node.id.clone())
            .find(|id| id.ends_with("-unban"));
        if let Some(unban) = unban {
            a.click(&unban)?;
            if a.shows_shortly("prompt-accept") {
                a.click("prompt-accept")?;
            }
            let lifted = a
                .wait_layout("the ban to be lifted", NETWORK, |layout| {
                    !layout.has(&unban)
                })
                .is_ok();
            world.report.check("a ban can be lifted", lifted, "");
        }
    }
    open_page(a, "audit-log")?;
    let layout = a.wait_layout("entries in the audit log", NETWORK, |layout| {
        layout.has("audit-entry-0")
    });
    world.report.add(
        "the audit log tells what the owner did",
        if layout
            .as_ref()
            .is_ok_and(|layout| layout.text_in("audit-card").to_lowercase().contains("ban"))
        {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        format!(
            "{} entries are listed",
            a.layout()?.with_prefix("audit-entry-").len()
        ),
        None,
        &a.shot_or_none("audit-log"),
    );
    // The member's window is left as it is: the next scenario that needs
    // two members joins again with a new code.
    calm(b);
    if party_of(&b.state()?).is_some() {
        // A party that put the member out stays in the list: take it
        // from this device, so that a new join is a new membership.
        if b.state()?.at("switcher.view") != "Home" {
            b.click("switch-home")?;
        }
        if let Some(party) = party_of(&b.state()?) {
            let menu = format!("party-menu-{party}");
            if b.click_if_there(&menu)? && b.wait_id("party-menu-forget").is_ok() {
                b.click("party-menu-forget")?;
                if b.shows_shortly("prompt-accept") {
                    b.click("prompt-accept")?;
                }
                let _ = b.wait_state("the party to be gone", NETWORK, |state| {
                    party_of(state).is_none()
                });
            }
        }
    }
    Ok(())
}
