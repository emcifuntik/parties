//! The commands of editing on what has the focus, for a host whose system
//! gives the toolkit their keys without the key held with them.

pub use lurq::app::events::EditCommand;
use lurq::{app::events::KeyboardEvent, core::NodeId};

use super::Host;

impl Host {
    /// Runs `command` on what has the focus, as its key does. From any
    /// thread; the window does it on its own.
    pub fn edit(&self, command: EditCommand) {
        self.window.edit(command);
    }
}

/// The command a key is that is pressed with the shortcut key held, Ctrl or
/// Command: `says` is what it types without that, and `place` the letter a US
/// keyboard has there. The toolkit knows which key is which command.
#[must_use]
pub fn shortcut(says: Option<char>, place: Option<char>, shift: bool) -> Option<EditCommand> {
    let key = says.map(String::from).unwrap_or_default();
    let code = place.map(|letter| format!("Key{}", letter.to_ascii_uppercase()));
    // Both: which of the two it looks at is the system it was built for.
    let (ctrl, command) = (true, true);
    KeyboardEvent::new(
        key,
        code.unwrap_or_default(),
        shift,
        ctrl,
        false,
        command,
        NodeId::UNASSIGNED,
    )
    .edit_command()
}
