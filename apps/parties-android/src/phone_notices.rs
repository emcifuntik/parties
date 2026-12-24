//! The bridge to `Notices.java`: `MainActivity.showNotice` and
//! `MainActivity.clearNotices`.

use jni::errors::Error as JniError;
use jni::{Env, JValue, jni_sig, jni_str};
use parties_phone::notices::{Notice, NoticeDisplay};

use crate::java::{Activity, with_java};
use crate::java_numbers::{of_channel, of_kind};

/// The notifications of the phone.
pub struct PhoneNotices(pub Activity);

impl NoticeDisplay for PhoneNotices {
    fn show(&self, notice: &Notice) {
        let told = with_java(|env| self.tell(env, notice));
        // The error names no party.
        if let Err(error) = told {
            tracing::warn!(%error, "a notification could not be shown");
        }
    }

    fn clear(&self) {
        let told = with_java(|env| {
            env.call_method(
                self.0.object(),
                jni_str!("clearNotices"),
                jni_sig!("()V"),
                &[],
            )?
            .v()
        });
        if let Err(error) = told {
            tracing::warn!(%error, "the notifications were not taken away");
        }
    }
}

impl PhoneNotices {
    fn tell(&self, env: &mut Env<'_>, notice: &Notice) -> Result<(), JniError> {
        let party = env.new_string(format!("party-{}", notice.session))?;
        let title = env.new_string(&notice.title)?;
        let text = env.new_string(&notice.text)?;
        let hidden = env.new_string(notice.hidden)?;
        let channel_name = env.new_string(notice.channel_name)?;
        env.call_method(
            self.0.object(),
            jni_str!("showNotice"),
            jni_sig!(
                "(Ljava/lang/String;IILjava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V"
            ),
            &[
                JValue::Object(&party),
                JValue::Int(of_kind(notice.kind)),
                JValue::Int(of_channel(notice.channel)),
                JValue::Object(&channel_name),
                JValue::Object(&title),
                JValue::Object(&text),
                JValue::Object(&hidden),
            ],
        )?
        .v()
    }
}
