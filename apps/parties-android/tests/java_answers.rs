//! What Java's native interface answers with a `jboolean` is one byte, and what
//! stands above it in the register means nothing. The copy of `jni-sys` that
//! this workspace builds reads it so (`vendor/jni-sys`, why: `Cargo.toml`).
//!
//! On x86 Rust looks at the low byte of a `bool` anyway, so there these tests
//! say that each function calls its own place in the table and that the copy is
//! the one that is built: without it they do not compile. On ARM64 they also
//! fail when the whole register is read.
#![expect(unsafe_code, reason = "calls the functions of a table of JNI")]

use std::ffi::c_void;
use std::ptr::null_mut;

use jni_sys::{JNIEnv, JNINativeInterface_, answers, jobject};

/// How many functions the table of JNI 24 has, with the four empty places at
/// its start.
const PLACES: usize = 236;

/// A function of Java: what is asked of it does not matter here.
type Function = extern "system" fn(*mut JNIEnv, jobject, jobject, *mut c_void, *mut c_void) -> u64;

extern "system" fn no(
    _: *mut JNIEnv,
    _: jobject,
    _: jobject,
    _: *mut c_void,
    _: *mut c_void,
) -> u64 {
    0xdead_beef_dead_be00
}

extern "system" fn yes(
    _: *mut JNIEnv,
    _: jobject,
    _: jobject,
    _: *mut c_void,
    _: *mut c_void,
) -> u64 {
    0xdead_beef_dead_be01
}

/// What the function at every place says when only the one at `place` answers
/// with `one`, and all others with `rest`: in the order of [`AT`].
fn asked(place: usize, one: Function, rest: Function) -> Vec<bool> {
    let mut table = [rest; PLACES];
    table[place] = one;
    let interface: *const JNINativeInterface_ = table.as_ptr().cast();
    let env = &raw const interface as *mut JNIEnv;
    let nil = null_mut();
    // SAFETY: every place of the table holds a function, which takes at least
    // as many pointers as each is called with and looks at none of them; its
    // answer is in the register of the one byte that is read. The table and
    // the pointer to it live until the end of this function.
    unsafe {
        let old = &(*interface).v1_2;
        let new = &(*interface).v19;
        let exception: &answers::ExceptionCheck = &old.ExceptionCheck;
        vec![
            (old.IsAssignableFrom)(env, nil, nil),
            (old.IsSameObject)(env, nil, nil),
            (old.IsInstanceOf)(env, nil, nil),
            (old.CallBooleanMethodV)(env, nil, null_mut(), null_mut()),
            (old.CallBooleanMethodA)(env, nil, null_mut(), null_mut()),
            (old.CallNonvirtualBooleanMethodV)(env, nil, nil, null_mut(), null_mut()),
            (old.CallNonvirtualBooleanMethodA)(env, nil, nil, null_mut(), null_mut()),
            (old.GetBooleanField)(env, nil, null_mut()),
            (old.CallStaticBooleanMethodV)(env, nil, null_mut(), null_mut()),
            (old.CallStaticBooleanMethodA)(env, nil, null_mut(), null_mut()),
            (old.GetStaticBooleanField)(env, nil, null_mut()),
            exception(env),
            (new.IsVirtualThread)(env, nil),
        ]
    }
}

/// The places of these functions in the table, from the specification of JNI.
const AT: [usize; 13] = [11, 24, 32, 38, 39, 68, 69, 96, 118, 119, 146, 228, 234];

#[test]
fn an_answer_of_java_is_one_byte_from_its_own_place() {
    for (which, place) in AT.into_iter().enumerate() {
        let only: Vec<bool> = (0..AT.len()).map(|at| at == which).collect();
        assert_eq!(asked(place, yes, no), only, "place {place} says yes");
        let others: Vec<bool> = only.iter().map(|one| !one).collect();
        assert_eq!(asked(place, no, yes), others, "place {place} says no");
    }
}
