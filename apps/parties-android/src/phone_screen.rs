//! The bridge to the screen of the phone: `MainActivity.setScreen`.

use jni::{JValue, jni_sig, jni_str};

use crate::java::{Activity, with_java};
use crate::screen::{Screen, ScreenDisplay};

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
