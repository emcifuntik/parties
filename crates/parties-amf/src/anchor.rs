//! What keeps a context and a component from being terminated while objects
//! that came out of them are still in use.
//!
//! `AMFComponent::Terminate` and `AMFContext::Terminate` free the device
//! resources behind the surfaces and buffers they handed out. The C++ code
//! this crate replaces kept a decoder and its context alive by hand until the
//! last decoded frame had left the renderer. Here every buffer and surface
//! holds an [`Anchor`]: a shared handle to the component or context it came
//! from. The object behind the handle is terminated when the last handle is
//! dropped, whichever thread that happens on, and never earlier.

use std::sync::Arc;

use crate::component::ComponentShared;
use crate::context::ContextShared;

/// A share in the life of a context, or of a component and its context.
///
/// The type is public only because the sealed traits of the crate mention it;
/// its module is private, so it cannot be named outside the crate.
#[derive(Clone)]
pub struct Anchor(#[allow(dead_code)] Keep);

/// What an [`Anchor`] keeps alive. The fields are never read: holding them is
/// the point.
#[derive(Clone)]
enum Keep {
    /// The object was made by a context.
    Context(#[allow(dead_code)] Arc<ContextShared>),
    /// The object was made by a component, which holds its context in turn.
    Component(#[allow(dead_code)] Arc<ComponentShared>),
}

impl Anchor {
    pub(crate) fn context(shared: Arc<ContextShared>) -> Self {
        Self(Keep::Context(shared))
    }

    pub(crate) fn component(shared: Arc<ComponentShared>) -> Self {
        Self(Keep::Component(shared))
    }
}
