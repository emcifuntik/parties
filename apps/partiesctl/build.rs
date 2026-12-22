//! Puts the version into the executable, where Windows shows it.

use parties_resources_build::Program;

fn main() {
    parties_resources_build::embed(&Program {
        file: "partiesctl.exe",
        description: "Management of a Parties server",
        icon: None,
    });
}
