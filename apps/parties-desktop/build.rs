//! Makes the functions of the module `l10n` from the Fluent files, puts the
//! version and the icon into the executable, and checks the settings of the
//! updater.

use parties_resources_build::Program;
use parties_update::MadeFor;
use parties_update::config::{CHANNEL_VARIABLE, FEED_VARIABLE, KEY_VARIABLE, PUBLISHER_VARIABLE};

fn main() {
    parties_l10n_build::generate("desktop");
    parties_resources_build::embed(&Program {
        file: "parties.exe",
        description: "Parties",
        // The one of the shortcut and of "Installed apps".
        icon: Some("../parties-setup/res/parties.ico"),
    });
    updater();
}

/// Ends the build when the settings of the updater are wrong, and tells
/// `src/updates.rs` what they make the client for.
fn updater() {
    let [feed, key, channel, publisher] = [
        FEED_VARIABLE,
        KEY_VARIABLE,
        CHANNEL_VARIABLE,
        PUBLISHER_VARIABLE,
    ]
    .map(|name| {
        println!("cargo:rerun-if-env-changed={name}");
        std::env::var(name).ok()
    });
    let made_for = MadeFor::of_build(
        feed.as_deref(),
        key.as_deref(),
        channel.as_deref(),
        publisher.as_deref(),
    );
    match made_for {
        Ok(made_for) => println!("cargo:rustc-env=PARTIES_MADE_FOR={made_for}"),
        Err(error) => panic!("the client would have no updater: {error}"),
    }
}
