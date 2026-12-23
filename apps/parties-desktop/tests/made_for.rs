//! The built client says which channel it was made for, where the release
//! command reads it: in the executable itself.

use parties_update::MadeFor;
use parties_update::made_for::read_mark;

#[test]
fn the_executable_says_what_the_build_was_given() {
    let path = env!("CARGO_BIN_EXE_parties");
    let said = read_mark(&std::fs::read(path).expect("the executable"));
    // This test was given the same.
    let given = MadeFor::of_build(
        option_env!("PARTIES_UPDATE_FEED"),
        option_env!("PARTIES_UPDATE_KEY"),
        option_env!("PARTIES_UPDATE_CHANNEL"),
        option_env!("PARTIES_UPDATE_PUBLISHER"),
    );
    assert_eq!(said, Some(given.expect("it was built")), "{path}");
}
