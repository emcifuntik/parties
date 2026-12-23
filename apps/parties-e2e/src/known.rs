//! The failures that are somebody's work already.
//!
//! While a defect is being worked on, its line here gives the failure a
//! label in the report, so that a run tells what is new from what is
//! known. The labels name single controls, fields and steps: anything
//! else that fails, and anything that was fixed and breaks again, is new.
//! A label says nothing about whether a check passes: every check runs the
//! same either way, and once a defect is fixed its line here is removed.
//!
//! Nothing is assigned at the moment: the tables are empty, and every
//! failure of a run is new.

/// Escape, the keyboard focus, controls that do nothing, the menu of a
/// member.
pub const BEHAVIOUR: &str = "assigned: behaviour";
/// What does not fit at some window sizes.
pub const LAYOUT: &str = "assigned: layout";
/// What changes without an animation.
pub const MOTION: &str = "assigned: motion";

/// The fields of the state for what Escape does not close.
const ESCAPE_LEAVES_OPEN: [&str; 0] = [];

/// The label of "Escape does not close what `field` of the state holds".
#[must_use]
pub fn escape(field: &str) -> Option<&'static str> {
    ESCAPE_LEAVES_OPEN.contains(&field).then_some(BEHAVIOUR)
}

/// The controls that are drawn and do nothing, by their ids.
const DEAD_CONTROLS: [&str; 0] = [];

/// The label of a control that does nothing, by its id.
#[must_use]
pub fn dead_control(id: &str) -> Option<&'static str> {
    DEAD_CONTROLS.contains(&id).then_some(BEHAVIOUR)
}

/// The labels of the window sizes at which a layout is known not to fit.
const LAYOUT_SIZES: [&str; 0] = [];

/// The label of what the audit of a layout found at `sizes`, the labels
/// of the window sizes it was found at: known when every one of them is.
#[must_use]
pub fn layout(sizes: &[String]) -> Option<&'static str> {
    let known = |size: &String| LAYOUT_SIZES.contains(&size.as_str());
    (!sizes.is_empty() && sizes.iter().all(known)).then_some(LAYOUT)
}

/// The steps that say "animated" about what the product changes at once,
/// by the parts of their text that must all be in it.
const MOTION_GAPS: [&[&str]; 0] = [];

/// The label of a step about motion that fails.
#[must_use]
pub fn motion(step: &str) -> Option<&'static str> {
    MOTION_GAPS
        .iter()
        .any(|gap| gap.iter().all(|part| step.contains(part)))
        .then_some(MOTION)
}

/// The steps of the scenarios that are known to fail, by a part of their
/// text.
const BEHAVIOUR_STEPS: [&str; 0] = [];

/// The label of a step that fails and names none itself.
#[must_use]
pub fn step(step: &str) -> Option<&'static str> {
    BEHAVIOUR_STEPS
        .iter()
        .any(|named| step.contains(named))
        .then_some(BEHAVIOUR)
        .or_else(|| motion(step))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_fixed_is_new_when_it_breaks_again() {
        assert_eq!(escape("prompt"), None);
        assert_eq!(dead_control("composer-emoji"), None);
        assert_eq!(
            motion("Party settings / roles: #role-perm-speak moves when toggled"),
            None
        );
        assert_eq!(step("Escape closes the camera menu"), None);
        assert_eq!(
            step("the change from the chat to the room is animated"),
            None
        );
        assert_eq!(layout(&["minimum".to_owned()]), None);
        assert_eq!(layout(&[]), None);
    }
}
