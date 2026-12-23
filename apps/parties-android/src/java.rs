//! The way from the library to its own Java.
//!
//! `FindClass` on a thread that Java did not start knows the classes of the
//! system and none of the application's. So no class is looked up here: the
//! activity is an object we are given, and what it offers is found through
//! it. An exception in Java is cleared by `jni` and comes back as an error.

use std::sync::Arc;

use jni::errors::Error as JniError;
use jni::objects::JObject;
use jni::refs::Global;
use jni::{Env, JavaVM};
use parties_ui::window::AndroidApp;

/// Why Java did not do what it was asked for.
#[derive(Debug, thiserror::Error)]
pub enum JavaError {
    /// It threw. The message and the stack are many lines, with whatever
    /// the system put there, and are left out.
    #[error("{0} in Java")]
    Threw(String),
    /// It could not be asked.
    #[error(transparent)]
    Unreachable(JniError),
}

/// Runs `run` on this thread, attached to Java. The references it makes are
/// freed when it returns.
pub fn with_java<T>(run: impl FnOnce(&mut Env<'_>) -> Result<T, JniError>) -> Result<T, JavaError> {
    JavaVM::singleton()
        .and_then(|java| java.attach_current_thread(run))
        .map_err(|error| match error {
            JniError::CaughtJavaException { name, .. } => JavaError::Threw(name),
            other => JavaError::Unreachable(other),
        })
}

/// The activity, for as long as one of these is kept.
#[derive(Clone)]
pub struct Activity(Arc<Global<JObject<'static>>>);

impl Activity {
    /// The activity of `android_main`.
    ///
    /// # Errors
    ///
    /// Java is not there.
    #[expect(unsafe_code, reason = "the activity comes as a pointer")]
    pub fn of(app: &AndroidApp) -> Result<Self, JavaError> {
        let raw = app.activity_as_ptr().cast();
        with_java(|env| {
            // SAFETY: a global reference to the activity, which belongs to
            // `app` and is valid while that is borrowed here. The cast
            // borrows it and does not delete it.
            let activity = unsafe { env.as_cast_raw::<JObject>(&raw)? };
            env.new_global_ref(&*activity)
        })
        .map(|activity| Self(Arc::new(activity)))
    }

    /// The object its methods are called on.
    pub fn object(&self) -> &JObject<'static> {
        &self.0
    }
}
