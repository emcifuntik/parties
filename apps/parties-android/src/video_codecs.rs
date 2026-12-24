//! The bridge to `VideoDecoders.java`, which has Android's `MediaCodecList`.

use std::time::Instant;

use jni::jni_str;
use parties_encdec::backends::media_codec::MediaCodecDecoderFactory;

use crate::java::{Activity, text_lines, with_java};
use crate::video_decoders;

/// The decoders of this phone. None when Java does not answer: the streams
/// are decoded on the processor then.
pub fn of_phone(activity: &Activity) -> MediaCodecDecoderFactory {
    let started = Instant::now();
    let told = with_java(|env| text_lines(env, activity.object(), jni_str!("videoDecoders")));
    let decoders = match told {
        Ok(lines) => video_decoders::read(&lines),
        Err(error) => {
            tracing::warn!(%error, "the video decoders of the phone are not known");
            Vec::new()
        }
    };
    tracing::info!(took = ?started.elapsed(), ?decoders, "the phone was asked for its video decoders");
    MediaCodecDecoderFactory::new(decoders)
}
