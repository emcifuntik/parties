//! The Glass theme: lights, colour tokens and typography roles.
//!
//! - [`lights`] is the table of the eight lights (plain data).
//! - [`tokens`] resolves a light into every colour, radius and surface the
//!   components use.
//! - [`typography`] defines the text roles and registers them with lurq.
//! - [`motion`] defines how long things take, along which curves, and the
//!   named movements; it gives a tree its keyframes.
//!
//! The light is switched with one call: build `Tokens::for_light(id)` and
//! provide it to the tree, which is what the shell does whenever the light in
//! the view model changes.

pub mod color;
mod glass;
pub mod lights;
pub mod metrics;
pub mod motion;
pub mod tokens;
pub mod typography;

pub use lights::{LIGHTS, Light, LightId};
pub use motion::{Animated, Enter, Exit, Motion};
pub use tokens::{Glass, Surface, Tokens};
pub use typography::{TextRole, TypeScale};

/// Prepares a lurq [`App`](lurq::app::App) for the Parties UI: registers the
/// font families and the typography roles. Colours do not live in lurq's
/// theme; they travel as [`Tokens`] through the component context.
///
/// The keyframes of the interface's motion live in a tree, not in the app:
/// give every tree the views are mounted in to [`motion::install`] as well.
pub fn install(app: &mut lurq::app::App) {
    typography::install(app, TypeScale::Desktop);
}

/// [`install`] for an application whose window is a
/// [`PhoneShell`](crate::PhoneShell): the same roles at the sizes of a phone.
pub fn install_for_phone(app: &mut lurq::app::App) {
    typography::install(app, TypeScale::Phone);
}
