//! Messages as a server sends them when nobody they name is gone.

use parties_proto::v2::{Message, MessageCreated, MessageResult, event};

/// The event of a new message.
pub fn created(message: Message) -> event::Body {
    event::Body::MessageCreated(MessageCreated {
        message: Some(message),
        former_members: Vec::new(),
    })
}

/// The result of the request that wrote or edited a message.
pub fn result(message: Message) -> MessageResult {
    MessageResult {
        message: Some(message),
        former_members: Vec::new(),
    }
}
