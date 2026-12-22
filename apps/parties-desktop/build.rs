//! Makes the functions of the module `l10n` from the Fluent files, and puts
//! the version and the icon into the executable.

use parties_resources_build::Program;

fn main() {
    parties_l10n_build::generate("desktop");
    parties_resources_build::embed(&Program {
        file: "parties.exe",
        description: "Parties",
        // The one of the shortcut and of "Installed apps".
        icon: Some("../parties-setup/res/parties.ico"),
    });
}
