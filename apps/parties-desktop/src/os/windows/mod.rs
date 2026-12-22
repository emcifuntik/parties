//! What only Windows has: the state of the keys, the client's window as
//! the system knows it, the registry, toasts, and passkeys and security
//! keys.

pub mod installer;
pub mod keys;
pub mod registry;
pub mod toast;
pub mod webauthn;
pub mod win32;
