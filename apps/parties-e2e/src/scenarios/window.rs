//! The window itself: its smallest size, its buttons.

use std::time::Duration;

use crate::client::{Area, Res};
use crate::press;
use crate::report::Outcome;
use crate::screen;
use crate::world::{NAME_A, World};

use super::first_run::out_of_the_way;
use super::{calm, identity, opened_complete};

pub fn window(world: &mut World) -> Res<()> {
    let a = identity(world, "a", NAME_A)?;
    calm(&a);

    // The smallest size is held by the system while a person drags an
    // edge. A size asked by program is not held to it, and a drag of an
    // edge is the system's own loop on the real pointer.
    world.report.skip(
        "the window does not get smaller than its smallest size",
        "an edge is dragged in a loop of the system's on the real pointer, which a run must not touch; a size \
         asked by program is not held to the smallest size, so it tells nothing",
    );
    screen::home_size(&a)?;

    // Maximised: on the monitor beside the main one, where there is one.
    if let Some((x, y)) = world.side_place(&a) {
        a.move_window(x, y)?;
        let maximised = press::press(&a, "window-maximise", "window-maximise", &Area::Window)?;
        std::thread::sleep(Duration::from_millis(400));
        if let Some(wrong) = a.strayed()? {
            a.go_home()?;
            world.report.fail(
                "a maximised window stays off the main monitor",
                format!("it was put back at once: {wrong}"),
            );
        } else {
            world.report.add(
                "the maximise button maximises the window",
                if a.main_window()?["maximized"] == true {
                    Outcome::Pass
                } else {
                    Outcome::Fail
                },
                maximised.effect(),
                None,
                &a.shot_or_none("window-maximised"),
            );
            a.click("window-maximise")?;
            std::thread::sleep(Duration::from_millis(400));
            world.report.check(
                "a second press puts the window back",
                a.main_window()?["maximized"] == false,
                "",
            );
        }
        screen::discard(&maximised.motion);
        screen::home_size(&a)?;
    } else {
        world.report.skip(
            "maximise",
            "no monitor lies to the left of the main one: a maximised window would cover the screen the person \
             at this machine works on",
        );
    }

    a.click("window-minimise")?;
    std::thread::sleep(Duration::from_millis(400));
    let minimised = a.main_window()?["minimized"] == true;
    world
        .report
        .check("the minimise button minimises the window", minimised, "");
    a.window_mode("normal")?;
    std::thread::sleep(Duration::from_millis(400));
    let wrong = a.strayed()?;
    world.report.check(
        "a restored window is where it was and does not take the focus",
        wrong.is_none() && a.main_window()?["minimized"] == false,
        wrong.unwrap_or_default(),
    );

    // The close button ends the program: tried on a client nothing else
    // needs.
    let d = world.client("d")?;
    opened_complete(world, &d, "the window of a client started alone");
    d.wait_id("window-close")?;
    let node = d.reach("window-close")?;
    let (x, y) = node.rect.center();
    d.click_at(x, y)?;
    let ended = d.with_proc(|proc| proc.wait_exit(Duration::from_secs(15)));
    world.report.check(
        "the close button ends a client that has no tray icon",
        ended.is_some_and(|status| status.success()),
        match ended {
            Some(status) => format!("the program ended with {status}"),
            None => "the program still ran after 15 s".to_owned(),
        },
    );
    world.stop_client("d");

    for client in world.clients() {
        out_of_the_way(world, &client)?;
    }
    Ok(())
}
