//! Changed by Parties (see apps/parties-android/Cargo.toml): the functions of
//! JNI that answer with a `jboolean`.
//!
//! A `jboolean` is one byte. The calling convention of ARM64 (AAPCS64) leaves
//! what is above it in the register of an answer undefined, and Rust takes a
//! function that returns `bool` to have cleared that. So it may test the whole
//! register, and take a "no" for a "yes". Here the functions stand in the
//! table with the byte they return, of which Rust assumes nothing more. They
//! are called as before, by `((*interface).v1_2.ExceptionCheck)(env)`: that
//! goes through [`Deref`] to a function of Rust, which calls the one in the
//! table of `env` and looks at the byte alone.

use core::ops::Deref;

use crate::{jboolean, jclass, jfieldID, jmethodID, jobject, jvalue, va_list, JNIEnv};

macro_rules! answers {
    ($($version:ident $name:ident($($arg:ident: $kind:ty),*);)*) => {$(
        #[repr(transparent)]
        #[derive(Clone, Copy, Debug)]
        pub struct $name(pub unsafe extern "system" fn(env: *mut JNIEnv $(, $arg: $kind)*) -> u8);

        impl Deref for $name {
            type Target = unsafe extern "system" fn(env: *mut JNIEnv $(, $arg: $kind)*) -> jboolean;

            fn deref(&self) -> &Self::Target {
                unsafe extern "system" fn answer(env: *mut JNIEnv $(, $arg: $kind)*) -> jboolean {
                    ((**env).$version.$name.0)(env $(, $arg)*) != 0
                }
                const ANSWER: <$name as Deref>::Target = answer;
                &ANSWER
            }
        }
    )*};
}

answers! {
    v1_1 IsAssignableFrom(sub: jclass, sup: jclass);
    v1_1 IsSameObject(obj1: jobject, obj2: jobject);
    v1_1 IsInstanceOf(obj: jobject, clazz: jclass);
    v1_1 CallBooleanMethodV(obj: jobject, methodID: jmethodID, args: va_list);
    v1_1 CallBooleanMethodA(obj: jobject, methodID: jmethodID, args: *const jvalue);
    v1_1 CallNonvirtualBooleanMethodV(obj: jobject, clazz: jclass, methodID: jmethodID, args: va_list);
    v1_1 CallNonvirtualBooleanMethodA(obj: jobject, clazz: jclass, methodID: jmethodID, args: *const jvalue);
    v1_1 GetBooleanField(obj: jobject, fieldID: jfieldID);
    v1_1 CallStaticBooleanMethodV(clazz: jclass, methodID: jmethodID, args: va_list);
    v1_1 CallStaticBooleanMethodA(clazz: jclass, methodID: jmethodID, args: *const jvalue);
    v1_1 GetStaticBooleanField(clazz: jclass, fieldID: jfieldID);
    v1_2 ExceptionCheck();
    v19 IsVirtualThread(obj: jobject);
}
