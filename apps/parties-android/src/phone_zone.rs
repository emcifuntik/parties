//! The bridge to `Zone.java`: the time zone of the phone.

use jni::{JValue, jni_sig, jni_str};
use parties_phone::zone::ZoneOfPhone;

use crate::java::{Activity, JavaError, Object, with_java};

/// The object of `Zone.java` that belongs to the activity.
pub struct PhoneZone(Object);

impl PhoneZone {
    /// The one of this activity.
    ///
    /// # Errors
    ///
    /// Java is not there or refused.
    pub fn of(activity: &Activity) -> Result<Self, JavaError> {
        activity
            .owned(jni_str!("zone"), jni_sig!("()Lapp/parties/client/Zone;"))
            .map(Self)
    }
}

impl ZoneOfPhone for PhoneZone {
    fn offset_seconds(&self, unix_ms: i64) -> Option<i32> {
        let offset = with_java(|env| {
            env.call_method(
                &*self.0,
                jni_str!("offset"),
                jni_sig!("(J)I"),
                &[JValue::Long(unix_ms)],
            )?
            .i()
        });
        match offset {
            Ok(offset_ms) => Some(offset_ms / 1000),
            Err(error) => {
                tracing::warn!(%error, "the time zone of the phone is not known");
                None
            }
        }
    }
}
