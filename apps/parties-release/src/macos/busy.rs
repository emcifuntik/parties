//! Patience with a disk image that something else holds.
//!
//! `hdiutil create` opens the image it makes, copies the bundle into it and
//! closes it again. Something of the system that looks at the new volume in
//! that moment (the scanner of programs, the index of the search) makes it
//! end with "Resource busy". That passes within seconds, and without another
//! attempt a whole release ends there.

use std::time::Duration;

use crate::ReleaseError;

/// How long to wait before each further attempt: a minute in all.
const PAUSES: [Duration; 5] = [
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(16),
    Duration::from_secs(30),
];

/// What `hdiutil` says of an image that something else holds.
const BUSY: &str = "Resource busy";

/// Does `attempt` again for as long as it fails because something is busy,
/// with a `pause` before each further time. Any other failure is the answer
/// at once, and so is the last one.
pub(super) fn patiently(
    mut attempt: impl FnMut() -> Result<String, ReleaseError>,
    mut pause: impl FnMut(Duration),
) -> Result<String, ReleaseError> {
    for wait in PAUSES {
        match attempt() {
            Err(error) if error.to_string().contains(BUSY) => {
                eprintln!("{error}; the next attempt is in {} s", wait.as_secs());
                pause(wait);
            }
            answer => return answer,
        }
    }
    attempt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn busy() -> Result<String, ReleaseError> {
        Err(ReleaseError::refused(
            "hdiutil: hdiutil: create failed - Resource busy",
        ))
    }

    /// The answer of [`patiently`] to `answers`, the attempts it took and the
    /// pauses it made.
    fn tried(
        mut answers: impl FnMut(usize) -> Result<String, ReleaseError>,
    ) -> (Result<String, ReleaseError>, usize, Vec<Duration>) {
        let (mut attempts, mut pauses) = (0, Vec::new());
        let answer = patiently(
            || {
                attempts += 1;
                answers(attempts)
            },
            |wait| pauses.push(wait),
        );
        (answer, attempts, pauses)
    }

    #[test]
    fn an_image_that_is_busy_for_a_moment_is_made_in_the_end() {
        let (answer, attempts, pauses) = tried(|attempt| {
            if attempt < 3 {
                busy()
            } else {
                Ok("made".to_owned())
            }
        });
        assert_eq!(answer.expect("made"), "made");
        assert_eq!(attempts, 3);
        assert_eq!(pauses, PAUSES[..2]);
    }

    #[test]
    fn one_that_stays_busy_ends_with_what_was_said() {
        let (answer, attempts, pauses) = tried(|_| busy());
        assert!(answer.expect_err("busy").to_string().contains(BUSY));
        assert_eq!(attempts, PAUSES.len() + 1);
        assert_eq!(pauses, PAUSES);
    }

    #[test]
    fn another_failure_is_not_tried_again() {
        let (answer, attempts, pauses) =
            tried(|_| Err(ReleaseError::refused("hdiutil: No space left on device")));
        assert!(answer.is_err());
        assert_eq!(attempts, 1);
        assert!(pauses.is_empty());
    }
}
