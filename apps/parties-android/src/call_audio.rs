//! The bridge to `CallAudio.java`, which has Android's `AudioManager` and
//! the permission for the microphone.

use std::sync::Arc;

use jni::errors::Error as JniError;
use jni::objects::{JObject, JObjectArray, JString};
use jni::refs::Global;
use jni::{JValue, jni_sig, jni_str};
use parties_audio::device::DeviceError;
use parties_audio::device::call::{
    CallAudio, CallDevice, CallDevices, CallState, MicrophoneAccess,
};

use crate::java::{Activity, JavaError, with_java};
use crate::{call_devices, call_state};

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
    pub fn of(activity: &Activity) -> Result<Self, JavaError> {
        with_java(|env| {
            let object = env
                .call_method(
                    activity.object(),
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

impl From<JavaError> for DeviceError {
    fn from(error: JavaError) -> Self {
        Self::Backend(error.to_string())
    }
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

    fn state(&self) -> Result<CallState, DeviceError> {
        let (focus, mode) = with_java(|env| {
            let focus = env
                .call_method(&*self.0, jni_str!("focus"), jni_sig!("()I"), &[])?
                .i()?;
            let mode = env
                .call_method(&*self.0, jni_str!("mode"), jni_sig!("()I"), &[])?
                .i()?;
            Ok((focus, mode))
        })?;
        Ok(call_state::read(focus, mode))
    }

    fn begin(&self) -> Result<(), DeviceError> {
        with_java(|env| {
            env.call_method(&*self.0, jni_str!("begin"), jni_sig!("()V"), &[])?
                .v()
        })?;
        Ok(())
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
