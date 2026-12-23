//! What every cargo-fuzz target of this crate is: a harness of
//! `parties-fuzz`, under the allocator that measures it.

pub use libfuzzer_sys;
pub use parties_fuzz;

/// Runs the harness called `$name` over what libFuzzer makes.
#[macro_export]
macro_rules! target {
    ($name:literal) => {
        #[global_allocator]
        static ALLOCATOR: $crate::parties_fuzz::alloc::Counting =
            $crate::parties_fuzz::alloc::Counting;

        static TARGET: std::sync::LazyLock<&$crate::parties_fuzz::Target> =
            std::sync::LazyLock::new(|| $crate::parties_fuzz::target($name).expect("a target"));

        $crate::libfuzzer_sys::fuzz_target!(|data: &[u8]| {
            // An input the deterministic runner would not make either.
            if data.len() <= TARGET.max_len {
                (TARGET.run)(data);
            }
        });
    };
}
