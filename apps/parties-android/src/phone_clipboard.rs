//! The bridge to `Clipboard.java`.

use jni::objects::JString;
use jni::{JValue, jni_sig, jni_str};
use parties_phone::clipboard::{self, ClipboardOfPhone};
use parties_ui::window::Clipboard;

use crate::java::{Activity, JavaError, Object, with_java};

/// The object of `Clipboard.java` that belongs to the activity.
pub struct PhoneClipboard(Object);

impl PhoneClipboard {
    /// The one of this activity.
    ///
    /// # Errors
    ///
    /// Java is not there or refused.
    pub fn of(activity: &Activity) -> Result<Self, JavaError> {
        activity
            .owned(
                jni_str!("clipboard"),
                jni_sig!("()Lapp/parties/client/Clipboard;"),
            )
            .map(Self)
    }
}

impl ClipboardOfPhone for PhoneClipboard {
    fn put(&self, text: &str) -> bool {
        let put = with_java(|env| {
            let text = env.new_string(text)?;
            env.call_method(
                &*self.0,
                jni_str!("put"),
                jni_sig!("(Ljava/lang/String;)Z"),
                &[JValue::Object(&text)],
            )?
            .z()
        });
        put.unwrap_or_else(|error| {
            tracing::warn!(%error, "a text was not copied");
            false
        })
    }

    fn take(&self, most: usize) -> Option<String> {
        let most = i32::try_from(most).unwrap_or(i32::MAX);
        let taken = with_java(|env| {
            let text = env
                .call_method(
                    &*self.0,
                    jni_str!("take"),
                    jni_sig!("(I)Ljava/lang/String;"),
                    &[JValue::Int(most)],
                )?
                .l()?;
            if text.is_null() {
                return Ok(None);
            }
            env.cast_local::<JString>(text)?
                .try_to_string(env)
                .map(Some)
        });
        taken.unwrap_or_else(|error| {
            tracing::warn!(%error, "the clipboard could not be read");
            None
        })
    }
}

/// For the text fields of the window.
impl Clipboard for PhoneClipboard {
    fn write(&self, text: &str) -> bool {
        self.put(text)
    }

    fn read(&self) -> Option<String> {
        clipboard::read(self)
    }
}
