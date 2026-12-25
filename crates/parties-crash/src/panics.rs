//! Panics of Rust.

use std::any::Any;
use std::cell::Cell;
use std::panic::{self, AssertUnwindSafe, PanicHookInfo};
use std::thread;

use crate::allowed::PanicText;
use crate::report::{Evidence, Part, Place};

thread_local! {
    /// The part that catches the panics of this thread at the moment.
    static CAUGHT_BY: Cell<Option<Part>> = const { Cell::new(None) };
}

/// Reports panics from now on, after whatever was done with them before.
pub(crate) fn install() {
    let before = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        before(info);
        crate::report_here(&evidence(info));
    }));
}

/// Runs `run` and catches its panic, like [`panic::catch_unwind`]. The report
/// of the panic says that `part` caught it and that the program went on.
///
/// # Errors
///
/// What the panic carried.
pub fn caught<T>(part: Part, run: impl FnOnce() -> T) -> thread::Result<T> {
    let outer = CAUGHT_BY.replace(Some(part));
    let result = panic::catch_unwind(AssertUnwindSafe(run));
    CAUGHT_BY.set(outer);
    result
}

fn evidence(info: &PanicHookInfo<'_>) -> Evidence {
    Evidence::Panic {
        text: text_of(info.payload()),
        place: info.location().map(|location| Place {
            file: location.file().to_owned(),
            line: location.line(),
        }),
        // A thread that is being taken down has no such cell any more.
        caught_by: CAUGHT_BY.try_with(Cell::get).ok().flatten(),
    }
}

/// `panic!` with a text alone carries the text of the source; with anything
/// put into it, a text of its own.
fn text_of(payload: &(dyn Any + Send)) -> PanicText {
    if let Some(text) = payload.downcast_ref::<&'static str>() {
        PanicText::Literal((*text).into())
    } else if let Some(text) = payload.downcast_ref::<String>() {
        PanicText::PutTogether(text.clone())
    } else {
        PanicText::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_of_the_source_is_told_from_one_that_was_put_together() {
        let of = |run: fn()| text_of(&*panic::catch_unwind(run).expect_err("a panic"));
        assert_eq!(
            of(|| panic!("a frame")),
            PanicText::Literal("a frame".into())
        );
        let name = "Oksana";
        assert_eq!(name.len(), 6);
        let put_together = panic::catch_unwind(|| panic!("no user {name}"));
        assert_eq!(
            text_of(&*put_together.expect_err("a panic")),
            PanicText::PutTogether("no user Oksana".to_owned())
        );
        assert_eq!(of(|| panic::panic_any(7)), PanicText::None);
    }

    #[test]
    fn a_caught_panic_is_known_by_the_part_that_catches_it() {
        let inside = caught(Part::Renderer, || {
            let deeper = caught(Part::VideoDecoder, || CAUGHT_BY.get()).expect("no panic");
            (deeper, CAUGHT_BY.get())
        });
        let expected = (Some(Part::VideoDecoder), Some(Part::Renderer));
        assert_eq!(inside.expect("no panic"), expected);
        caught(Part::Renderer, || panic!("a frame")).expect_err("a panic");
        assert_eq!(CAUGHT_BY.get(), None);
    }
}
