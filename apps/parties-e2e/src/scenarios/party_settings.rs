//! The settings of a party: every page, a join code made and revoked, a
//! role, a member muted, kicked out by a ban and let back in, the audit
//! log.

use crate::client::{Area, Client, NETWORK, Res, SOON};
use crate::known;
use crate::press::{self, truthy};
use crate::report::Outcome;
use crate::screen::{self, Screen};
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
        Some(known::OTHER_MOTION),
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
                // Made and saved below, each in its own step.
                skip: &["codes-create", "roles-save", "roles-reset", "role-new"],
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
        if a.wait_id("prompt-accept").is_ok() {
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

/// A role is made, named, and saved.
fn roles(world: &World, a: &Client) -> Res<()> {
    open_page(a, "roles")?;
    let before = a.state()?.at("party_admin.roles").clone();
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
    let unsaved = a.layout()?.has("roles-unsaved");
    world
        .report
        .check("a changed role says that it is not saved", unsaved, "");
    if a.layout()?.has("roles-save") {
        a.click("roles-save")?;
        let saved = a
            .wait("the role to be saved", NETWORK, |state, layout| {
                !layout.has("roles-unsaved") && *state.at("party_admin.roles") != before
            })
            .is_ok();
        world.report.add(
            "a new role with a name in Cyrillic is saved",
            if saved { Outcome::Pass } else { Outcome::Fail },
            a.layout()?.text_in("roles-list"),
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
    screen::expect_animated(
        world,
        "the member menu comes in animated",
        &menu.motion,
        Some(known::OTHER_MOTION),
    );

    // Server mute.
    if menu.layout.has("member-menu-mute") {
        a.click("member-menu-mute")?;
        if a.wait_id("prompt-accept").is_ok() {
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
        if a.wait_id("prompt-accept").is_ok() {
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
    let asked = a.wait_id("prompt-accept").is_ok();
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
            if a.wait_id("prompt-accept").is_ok() {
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
                if b.wait_id("prompt-accept").is_ok() {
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
