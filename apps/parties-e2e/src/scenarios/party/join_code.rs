//! The dialog of a new join code, with the keyboard.

use crate::client::{Client, NETWORK, Res};
use crate::press::truthy;
use crate::report::Outcome;
use crate::scenarios::{calm, open_chat};
use crate::world::World;

/// The dialog of a new join code and the two keys: Enter makes the code
/// (the button the dialog goes on with); once the code shows, which is
/// shown once, neither Enter nor Escape takes the dialog away: only its
/// own button does.
pub(super) fn join_code_keys(world: &World, a: &Client) -> Res<()> {
    open_chat(a)?;
    a.click("party-menu")?;
    a.wait_id("party-menu-code")?;
    a.click("party-menu-code")?;
    a.wait_id("prompt-title")?;
    if a.layout()?.has("prompt-copy-code") {
        // The dialog came with a code already: nothing for Enter to make.
        a.click("prompt-close")?;
        a.wait_gone("prompt-title")?;
        world.report.skip(
            "Enter in the dialog of a new join code makes the code",
            "the dialog opened with a code already made",
        );
        return Ok(());
    }
    a.key("Enter", &[])?;
    let made = a
        .wait_layout("the new join code", NETWORK, |layout| {
            layout.has("prompt-copy-code")
        })
        .is_ok();
    world.report.add(
        "Enter in the dialog of a new join code makes the code",
        if made { Outcome::Pass } else { Outcome::Fail },
        a.layout()?.text_in("prompt-title"),
        None,
        &a.shot_or_none("join-code-made-with-enter"),
    );
    if made {
        a.key("Enter", &[])?;
        a.escape()?;
        std::thread::sleep(std::time::Duration::from_millis(400));
        let kept = truthy(a.state()?.at("prompt")) && a.layout()?.has("prompt-copy-code");
        world.report.check(
            "a join code that is shown once is not taken away by Enter or Escape",
            kept,
            if kept {
                ""
            } else {
                "the dialog closed, and the code with it"
            },
        );
    }
    if a.layout()?.has("prompt-close") {
        a.click("prompt-close")?;
    } else {
        calm(a);
    }
    a.wait_gone("prompt-title")?;
    Ok(())
}
