//! The bridge to `CallAudio.java`, which has Android's `AudioManager` and
//! the permission for the microphone.
//!
//! `FindClass` on a thread that Java did not start knows the classes of the
//! system and none of the application's. So no class is looked up here: the
//! activity gives the object, and its methods are found through it. An
//! exception in Java is cleared by `jni` and comes back as an error.

use std::sync::Arc;

use jni::errors::Error as JniError;
use jni::objects::{JObject, JObjectArray, JString};
use jni::refs::Global;
use jni::{Env, JValue, JavaVM, jni_sig, jni_str};
use parties_audio::device::DeviceError;
use parties_audio::device::call::{CallAudio, CallDevice, CallDevices, MicrophoneAccess};
use parties_ui::window::AndroidApp;

use crate::call_devices;

/// What `CallAudio.microphone` answers when it is allowed, and when the
/// question is on its way. Anything else is a refusal.
const GRANTED: i32 = 0;
const BEING_ASKED: i32 = 1;

/// The object of `CallAudio.java` that belongs to the activity.
#[derive(Clone)]
pub struct PhoneCallAudio(Arc<Global<JObject<'static>>>);

impl PhoneCallAudio {
    /// The one of this activity.
    ///
    /// # Errors
    ///
    /// Java is not there or refused.
    #[expect(unsafe_code, reason = "the activity comes as a pointer")]
    pub fn of(activity: &AndroidApp) -> Result<Self, DeviceError> {
        let raw = activity.activity_as_ptr().cast();
        with_java(|env| {
            // SAFETY: a global reference to the activity, which belongs to
            // `activity` and is valid while that is borrowed here. The cast
            // borrows it and does not delete it.
            let activity = unsafe { env.as_cast_raw::<JObject>(&raw)? };
            let object = env
                .call_method(
                    &*activity,
                    jni_str!("callAudio"),
                    jni_sig!("()Lapp/parties/client/CallAudio;"),
                    &[],
                )?
                .l()?;
            env.new_global_ref(object)
        })
        .map(|object| Self(Arc::new(object)))
    }
}

/// Runs `run` on this thread, attached to Java. The references it makes are
/// freed when it returns.
fn with_java<T>(run: impl FnOnce(&mut Env<'_>) -> Result<T, JniError>) -> Result<T, DeviceError> {
    JavaVM::singleton()
        .and_then(|java| java.attach_current_thread(run))
        .map_err(|error| {
            DeviceError::Backend(match error {
                // Its message and its stack are many lines, with whatever
                // the system put there.
                JniError::CaughtJavaException { name, .. } => format!("{name} in Java"),
                other => other.to_string(),
            })
        })
}

impl CallAudio for PhoneCallAudio {
    fn microphone(&self) -> Result<MicrophoneAccess, DeviceError> {
        let answer = with_java(|env| {
            env.call_method(&*self.0, jni_str!("microphone"), jni_sig!("()I"), &[])?
                .i()
        })?;
        Ok(match answer {
            GRANTED => MicrophoneAccess::Granted,
            BEING_ASKED => MicrophoneAccess::BeingAsked,
            _ => MicrophoneAccess::Refused,
        })
    }

    fn devices(&self) -> Result<CallDevices, DeviceError> {
        let lines = with_java(|env| {
            let told = env
                .call_method(
                    &*self.0,
                    jni_str!("devices"),
                    jni_sig!("()[Ljava/lang/String;"),
                    &[],
                )?
                .l()?;
            let told = env.cast_local::<JObjectArray<JString>>(told)?;
            (0..told.len(env)?)
                .map(|index| told.get_element(env, index)?.try_to_string(env))
                .collect::<Result<Vec<String>, JniError>>()
        })?;
        Ok(call_devices::read(&lines))
    }

    fn begin(&self) -> Result<(), DeviceError> {
        with_java(|env| {
            env.call_method(&*self.0, jni_str!("begin"), jni_sig!("()V"), &[])?
                .v()
        })
    }

    fn choose(&self, device: &CallDevice) -> Result<(), DeviceError> {
        let accepted = with_java(|env| {
            env.call_method(
                &*self.0,
                jni_str!("choose"),
                jni_sig!("(I)Z"),
                &[JValue::Int(device.handle)],
            )?
            .z()
        })?;
        if accepted {
            Ok(())
        } else {
            Err(DeviceError::NotFound(device.info().id))
        }
    }

    fn end(&self) {
        let ended = with_java(|env| {
            env.call_method(&*self.0, jni_str!("end"), jni_sig!("()V"), &[])?
                .v()
        });
        if let Err(error) = ended {
            tracing::warn!(%error, "the phone was not taken out of the mode of a call");
        }
    }
}
