//! The bridge to the notification of a call and the service that goes with
//! it: `MainActivity.showCall` and `CallService.java`.

use jni::errors::Error as JniError;
use jni::{Env, JValue, jni_sig, jni_str};

use crate::call::CallNotice;
use crate::call_watch::CallDisplay;
use crate::java::{Activity, with_java};

/// What `CallService.java` reads as no button.
const NO_BUTTON: i32 = 0;

/// The notification of the phone.
pub struct CallNotification(pub Activity);

impl CallDisplay for CallNotification {
    fn show(&self, notice: Option<&CallNotice>) {
        let told = with_java(|env| match notice {
            Some(notice) => self.tell(env, notice),
            None => env
                .call_method(self.0.object(), jni_str!("endCall"), jni_sig!("()V"), &[])?
                .v(),
        });
        // The call goes on without it. The error names no room.
        if let Err(error) = told {
            tracing::warn!(%error, "the phone was not told of the call");
        }
    }
}

impl CallNotification {
    fn tell(&self, env: &mut Env<'_>, notice: &CallNotice) -> Result<(), JniError> {
        let (order, label) = match &notice.microphone {
            Some(button) => (button.order as i32, button.label.as_str()),
            None => (NO_BUTTON, ""),
        };
        let title = env.new_string(&notice.title)?;
        let text = env.new_string(&notice.text)?;
        let hidden = env.new_string(&notice.hidden)?;
        let label = env.new_string(label)?;
        let leave = env.new_string(&notice.leave.label)?;
        let channel = env.new_string(&notice.channel)?;
        env.call_method(
            self.0.object(),
            jni_str!("showCall"),
            jni_sig!(
                "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;ILjava/lang/String;Ljava/lang/String;Ljava/lang/String;)V"
            ),
            &[
                JValue::Object(&title),
                JValue::Object(&text),
                JValue::Object(&hidden),
                JValue::Int(order),
                JValue::Object(&label),
                JValue::Object(&leave),
                JValue::Object(&channel),
            ],
        )?
        .v()
    }
}
