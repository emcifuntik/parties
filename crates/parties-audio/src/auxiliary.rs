//! The sending side of the auxiliary stream: programme audio (music, a
//! sound board, a plugin) in, audio packets out. A port of
//! `AudioEngine::push_secondary_pcm` (`client/src/audio_engine.cpp`).
//!
//! Unlike the microphone, this audio is already at its level and is not
//! speech: no echo cancellation, no noise suppression, no gate. It is
//! scaled by the send volume, cut into 20 ms frames and encoded with the
//! music profile. Every frame is sent, so sequence numbers and timestamps
//! both run without gaps while the source feeds.
//!
//! The C++ stream was mono; this one may be stereo
//! (`docs/rust-rewrite/03-protocol-v2.md` section 6.2).
//!
//! The sound of a shared screen or window is sent through the same chain
//! with its own encoder settings ([`AuxSendChain::with_encoder`],
//! [`EncoderConfig::STREAM`]): it is programme audio in every respect.
//! Whoever captures it drives the chain on a thread of its own; the audio
//! worker does not, and nothing feeds an auxiliary track yet (the C++
//! client had no source for it either).

use parties_proto::ids::TrackId;
use parties_proto::media::{AudioFlags, AudioHeader};

use crate::capture::EncodedPacket;
use crate::codec::{ChannelLayout, CodecError, Encoder, EncoderConfig};
use crate::constants::{MAX_OPUS_PACKET, OPUS_FRAME_SIZE, volume_position_to_gain};
#[cfg(test)]
use crate::constants::{VOLUME_MAX_POSITION, clamp_position};
use crate::level::{AudioActivity, level_dbov, rms};

/// The sending chain of the auxiliary stream.
pub struct AuxSendChain {
    track: TrackId,
    channels: ChannelLayout,
    encoder: Encoder,
    /// Samples until they make a frame (`secondary_buf_`).
    frame: Box<[f32]>,
    frame_len: usize,
    /// The position of the send volume slider, 0 to 2
    /// (`secondary_send_volume_`).
    send_volume: f32,
    seq: u16,
    /// The time of the first sample of the next frame, in samples at
    /// 48 kHz.
    timestamp: u32,
    packet: [u8; MAX_OPUS_PACKET],
    activity: AudioActivity,
    encode_errors: u64,
}

impl core::fmt::Debug for AuxSendChain {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("AuxSendChain")
            .field("track", &self.track)
            .field("channels", &self.channels)
            .field("send_volume", &self.send_volume)
            .field("seq", &self.seq)
            .finish_non_exhaustive()
    }
}

impl AuxSendChain {
    /// A chain for the auxiliary track `track`, mono or stereo, at unity
    /// send volume.
    pub fn new(track: TrackId, channels: ChannelLayout) -> Result<Self, CodecError> {
        let config = match channels {
            ChannelLayout::Mono => EncoderConfig::AUX_MONO,
            ChannelLayout::Stereo => EncoderConfig::AUX_STEREO,
        };
        Self::with_encoder(track, config)
    }

    /// A chain for `track` with an encoder of its own settings, at unity
    /// send volume: [`EncoderConfig::STREAM`] for the sound of a shared
    /// screen.
    pub fn with_encoder(track: TrackId, config: EncoderConfig) -> Result<Self, CodecError> {
        let channels = config.channels;
        Ok(Self {
            track,
            channels,
            encoder: Encoder::new(config)?,
            frame: vec![0.0; channels.frame_len()].into_boxed_slice(),
            frame_len: 0,
            send_volume: 1.0,
            seq: 0,
            timestamp: 0,
            packet: [0; MAX_OPUS_PACKET],
            activity: AudioActivity::new(),
            encode_errors: 0,
        })
    }

    /// Sets the send volume as a slider position from 0 to 2
    /// (`set_secondary_send_volume`). A value that is not a number is
    /// ignored.
    #[cfg(test)]
    pub fn set_send_volume(&mut self, position: f32) {
        if let Some(position) = clamp_position(position, VOLUME_MAX_POSITION) {
            self.send_volume = position;
        }
    }

    /// The send volume as a slider position (`secondary_send_volume`).
    #[cfg(test)]
    #[must_use]
    pub const fn send_volume(&self) -> f32 {
        self.send_volume
    }

    /// Whether audible sound was sent within the last 500 ms before
    /// `now_us` (`is_secondary_transmitting`).
    #[must_use]
    pub fn transmitting(&self, now_us: i64) -> bool {
        self.activity.active(now_us)
    }

    /// Frames the encoder refused.
    #[must_use]
    pub const fn encode_errors(&self) -> u64 {
        self.encode_errors
    }

    /// Forgets buffered samples and the activity, when the source stops.
    pub fn reset(&mut self) {
        self.frame_len = 0;
        self.activity.reset();
    }

    /// The layout the chain takes its samples in.
    #[must_use]
    pub const fn channels(&self) -> ChannelLayout {
        self.channels
    }

    /// How far the encoder of this chain lags, in samples at 48 kHz
    /// ([`Encoder::lookahead`]): what is heard of a packet begins that
    /// many samples before the `timestamp` of its header. 0 when libopus
    /// does not say.
    pub fn lookahead(&mut self) -> u32 {
        self.encoder.lookahead().unwrap_or(0)
    }

    /// Lets time pass that no sample stands for: `frames` frames of the
    /// source were lost before they got here (a full queue between the
    /// capture and this chain). The timestamps of the packets that follow
    /// say so; the sequence numbers have no gap, as for any pause.
    pub fn skip(&mut self, frames: u64) {
        // The clock of the datagram wraps.
        self.timestamp = self.timestamp.wrapping_add(frames as u32);
    }

    /// Takes samples of the source at 48 kHz, interleaved when stereo, in
    /// any amount (`push_secondary_pcm`), and gives every packet they
    /// complete to `send`. `now_us` is a reading of a monotonic clock in
    /// microseconds, for [`AuxSendChain::transmitting`].
    ///
    /// A sample that is not a finite number is sent as silence, and
    /// everything is clipped to full scale after the send volume.
    pub fn push<F>(&mut self, pcm: &[f32], now_us: i64, mut send: F)
    where
        F: FnMut(EncodedPacket<'_>),
    {
        let gain = volume_position_to_gain(self.send_volume);
        let mut rest = pcm;
        while !rest.is_empty() {
            let room = self.frame.len() - self.frame_len;
            let count = rest.len().min(room);
            let target = &mut self.frame[self.frame_len..self.frame_len + count];
            for (slot, &sample) in target.iter_mut().zip(&rest[..count]) {
                let scaled = sample * gain;
                *slot = if scaled.is_finite() {
                    scaled.clamp(-1.0, 1.0)
                } else {
                    0.0
                };
            }
            self.frame_len += count;
            rest = &rest[count..];

            if self.frame_len >= self.frame.len() {
                self.frame_len = 0;
                let timestamp = self.timestamp;
                self.timestamp = self.timestamp.wrapping_add(OPUS_FRAME_SIZE as u32);
                match self.encoder.encode(&self.frame, &mut self.packet) {
                    Ok(len) if len > 0 => {
                        let level = rms(&self.frame);
                        self.activity.observe_level(level, now_us);
                        let header = AudioHeader {
                            track: self.track,
                            seq: self.seq,
                            timestamp,
                            flags: AudioFlags::EMPTY,
                            level: level_dbov(level),
                        };
                        self.seq = self.seq.wrapping_add(1);
                        send(EncodedPacket {
                            header,
                            payload: &self.packet[..len],
                        });
                    }
                    Ok(_) => {}
                    Err(_) => self.encode_errors = self.encode_errors.wrapping_add(1),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::Decoder;

    fn music(frames: usize, channels: usize, amplitude: f32) -> Vec<f32> {
        let mut pcm = Vec::with_capacity(frames * channels);
        for n in 0..frames {
            let t = n as f32 / 48_000.0;
            let sample = amplitude
                * ((t * 2.0 * std::f32::consts::PI * 220.0).sin()
                    + 0.4 * (t * 2.0 * std::f32::consts::PI * 660.0).sin());
            for _ in 0..channels {
                pcm.push(sample);
            }
        }
        pcm
    }

    #[test]
    fn samples_in_any_amount_become_whole_frames() {
        for layout in [ChannelLayout::Mono, ChannelLayout::Stereo] {
            let channels = layout.count();
            let pcm = music(960 * 10 + 100, channels, 0.2);
            let mut chain = AuxSendChain::new(TrackId(4), layout).expect("encoder");
            let mut decoder = Decoder::new(layout).expect("decoder");
            let mut headers = Vec::new();
            let mut energy = 0.0_f64;
            let mut decoded = vec![0.0; layout.frame_len()];
            // Odd pieces that do not line up with frames.
            for piece in pcm.chunks(331 * channels) {
                chain.push(piece, 0, |packet| {
                    headers.push(packet.header);
                    decoder
                        .decode(packet.payload, &mut decoded)
                        .expect("decode");
                    energy += decoded
                        .iter()
                        .map(|&s| f64::from(s) * f64::from(s))
                        .sum::<f64>();
                });
            }
            assert_eq!(headers.len(), 10);
            for (number, header) in headers.iter().enumerate() {
                assert_eq!(header.track, TrackId(4));
                assert_eq!(usize::from(header.seq), number);
                assert_eq!(header.timestamp as usize, number * 960);
                assert_eq!(header.flags, AudioFlags::EMPTY);
                assert!((15..=19).contains(&header.level), "level {}", header.level);
            }
            assert!(energy > 1.0, "{layout:?}: decoded energy {energy}");
            assert!(chain.transmitting(0));
            assert!(!chain.transmitting(500_000));
        }
    }

    #[test]
    fn the_send_volume_scales_and_silence_is_not_activity() {
        let pcm = music(960 * 5, 1, 0.2);
        let mut muted = AuxSendChain::new(TrackId(4), ChannelLayout::Mono).expect("encoder");
        muted.set_send_volume(0.0);
        let mut levels = Vec::new();
        muted.push(&pcm, 0, |packet| levels.push(packet.header.level));
        assert_eq!(levels, [127; 5]);
        assert!(!muted.transmitting(0));

        let mut loud = AuxSendChain::new(TrackId(4), ChannelLayout::Mono).expect("encoder");
        loud.set_send_volume(7.0);
        assert_eq!(loud.send_volume(), 2.0);
        loud.set_send_volume(f32::NAN);
        assert_eq!(loud.send_volume(), 2.0);
        let mut boosted = Vec::new();
        loud.push(&pcm, 0, |packet| boosted.push(packet.header.level));
        // +6 dB on about -17 dBov.
        assert!(
            boosted.iter().all(|&level| (9..=13).contains(&level)),
            "{boosted:?}"
        );
    }

    #[test]
    fn bad_samples_are_sent_as_silence_and_loud_ones_clipped() {
        let mut chain = AuxSendChain::new(TrackId(4), ChannelLayout::Mono).expect("encoder");
        let mut pcm = vec![5.0_f32; 960];
        pcm[3] = f32::NAN;
        pcm[4] = f32::INFINITY;
        let mut levels = Vec::new();
        chain.push(&pcm, 0, |packet| levels.push(packet.header.level));
        // Clipped to full scale: 0 dBov.
        assert_eq!(levels, [0]);
        assert_eq!(chain.encode_errors(), 0);
    }

    #[test]
    fn reset_drops_what_is_buffered() {
        let mut chain = AuxSendChain::new(TrackId(4), ChannelLayout::Mono).expect("encoder");
        let mut count = 0;
        chain.push(&[0.1; 900], 0, |_| count += 1);
        chain.reset();
        chain.push(&[0.1; 900], 0, |_| count += 1);
        assert_eq!(count, 0);
        chain.push(&[0.1; 60], 0, |_| count += 1);
        assert_eq!(count, 1);
    }
}
