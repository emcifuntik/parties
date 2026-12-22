//! What a voice packet does to the receiver, and the sounds in the
//! program: `parties-audio`.

use core::cell::RefCell;

use parties_audio::codec::{ChannelLayout, Decoder, packet_has_lbrr};
use parties_audio::jitter::{JitterBuffer, Playout};
use parties_audio::sounds::decode_wav;
use parties_proto::media::Datagram;

use crate::alloc::bounded;
use crate::{Reached, Shape, Target};

/// The harnesses of this module.
pub const TARGETS: &[Target] = &[
    Target {
        name: "opus_packet",
        run: opus_packet,
        shape: Shape::Bytes,
        max_len: 1100,
        inputs: 3_000,
        words: &[],
    },
    Target {
        name: "voice_stream",
        run: voice_stream,
        shape: Shape::Bytes,
        max_len: 4096,
        inputs: 20_000,
        words: &[],
    },
    Target {
        name: "wav",
        run: wav,
        shape: Shape::Bytes,
        max_len: 4096,
        inputs: 100_000,
        words: &[b"RIFF", b"WAVE", b"fmt ", b"data", b"LIST"],
    },
];

/// Opus is C. Its state goes on from packet to packet, as it does for a
/// speaker, so the decoders are kept: a packet that spoils the state shows
/// in a later one.
fn opus_packet(data: &[u8]) -> Reached {
    thread_local! {
        static DECODERS: RefCell<Vec<Decoder>> = const { RefCell::new(Vec::new()) };
    }
    DECODERS.with_borrow_mut(|decoders| {
        if decoders.is_empty() {
            for layout in [ChannelLayout::Mono, ChannelLayout::Stereo] {
                decoders.push(Decoder::new(layout).expect("a decoder"));
            }
        }
        let mut reached = vec![usize::from(packet_has_lbrr(data))];
        for decoder in decoders {
            let layout = decoder.channels();
            let mut pcm = vec![0.0_f32; layout.frame_len()];
            for repair in [true, false] {
                let decoded = if repair {
                    decoder.decode_fec(data, &mut pcm)
                } else {
                    decoder.decode(data, &mut pcm)
                };
                match decoded {
                    Ok(samples) => {
                        assert!(samples * layout.count() <= pcm.len());
                        // The mixer adds these up: one sample that is not a
                        // number would silence every speaker.
                        assert!(
                            pcm.iter().all(|sample| sample.is_finite()),
                            "a packet decodes to what is no number"
                        );
                        reached.push(samples);
                    }
                    Err(_) => reached.push(usize::MAX),
                }
            }
        }
        Reached::at(reached)
    })
}

/// Voice packets as they arrive, between frames that are played: a byte
/// says which, then how long the packet is.
fn voice_stream(data: &[u8]) -> Reached {
    let mut buffer = JitterBuffer::new();
    let mut outcomes = [false; 8];
    let mut rest = data;
    let mut played = 0_u32;
    while let Some((&step, after)) = rest.split_first() {
        if step & 1 == 0 {
            let frames = 1 + usize::from(step >> 4);
            rest = after;
            for _ in 0..frames {
                // Not one allocation: this runs next to the device.
                let playout = bounded(0, || match buffer.next_frame() {
                    Playout::Silence => 0,
                    Playout::Normal { payload, .. } => payload.len(),
                    Playout::Fec { next_payload, .. } => next_payload.len(),
                    Playout::Conceal { .. } => 1,
                });
                played += u32::from(playout > 0);
            }
            continue;
        }
        let len = (usize::from(step >> 1) * 8).min(after.len());
        let (packet, after) = after.split_at(len);
        rest = after;
        let Ok(Datagram::Audio(audio)) = Datagram::decode(packet) else {
            outcomes[7] = true;
            continue;
        };
        let outcome = bounded(0, || {
            buffer.push_stamped(
                audio.header.seq,
                Some(audio.header.timestamp),
                audio.payload,
            )
        });
        outcomes[usize::from(outcome.is_queued())] = true;
        assert!(buffer.len() <= buffer.depth().max_packets + 1);
        assert_eq!(buffer.queued().count(), buffer.len());
    }
    Reached::at((outcomes, played.min(20), buffer.len()))
}

fn wav(data: &[u8]) -> Reached {
    match bounded(256 + 8 * data.len(), || decode_wav(data)) {
        Ok(samples) => {
            assert!(samples.len() * 2 <= data.len());
            assert!(samples.iter().all(|sample| (-1.0..=1.0).contains(sample)));
            Reached::at("sound")
        }
        Err(error) => Reached::at(core::mem::discriminant(&error)),
    }
}
