//! Events as a client is sent them.

use parties_proto::v2::{Message, MessageCreated, event};

/// The event of a new message that names nobody who is gone.
pub fn created(message: Message) -> event::Body {
    event::Body::MessageCreated(MessageCreated {
        message: Some(message),
        former_members: Vec::new(),
    })
}
