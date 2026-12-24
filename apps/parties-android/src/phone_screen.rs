//! The bridge to the window of the activity: `MainActivity.setScreen` and
//! `MainActivity.setSecrecy`.

use jni::{JValue, jni_sig, jni_str};
use parties_phone::screen::{Screen, ScreenDisplay};
use parties_phone::secrets::{Secrecy, SecretDisplay};

use crate::java::{Activity, with_java};

/// The window of the activity, and the bars of the system around it.
pub struct PhoneScreen(pub Activity);

impl ScreenDisplay for PhoneScreen {
    fn set(&self, screen: Screen) {
        let told = with_java(|env| {
            env.call_method(
                self.0.object(),
                jni_str!("setScreen"),
                jni_sig!("(ZZ)V"),
                &[
                    JValue::Bool(screen.hides_bars),
                    JValue::Bool(screen.stays_lit),
                ],
            )?
            .v()
        });
        // The stream plays all the same, under the bars.
        if let Err(error) = told {
            tracing::warn!(%error, ?screen, "the screen of the phone stays as it was");
        }
    }
}

impl SecretDisplay for PhoneScreen {
    fn keep(&self, secrecy: Secrecy) {
        let told = with_java(|env| {
            env.call_method(
                self.0.object(),
                jni_str!("setSecrecy"),
                jni_sig!("(ZZ)V"),
                &[
                    JValue::Bool(secrecy.no_pictures),
                    JValue::Bool(secrecy.not_in_recents),
                ],
            )?
            .v()
        });
        if let Err(error) = told {
            tracing::error!(%error, ?secrecy, "the window does not keep its secret");
        }
    }
}
