use super::*;
use crate::constants::MAX_OPUS_PACKET;

fn tone(frame: usize, channels: ChannelLayout) -> Vec<f32> {
    let count = channels.count();
    let mut pcm = vec![0.0; channels.frame_len()];
    for i in 0..OPUS_FRAME_SIZE {
        let n = (frame * OPUS_FRAME_SIZE + i) as f32;
        let sample = 0.3 * (n * 2.0 * std::f32::consts::PI * 220.0 / SAMPLE_RATE as f32).sin();
        for channel in 0..count {
            pcm[i * count + channel] = sample;
        }
    }
    pcm
}

#[test]
fn the_voice_encoder_is_set_up_like_the_c_plus_plus_one() {
    let mut encoder = Encoder::new(EncoderConfig::VOICE).expect("voice encoder");
    assert_eq!(encoder.inband_fec_enabled(), Ok(true));
    assert_eq!(encoder.inner.get_packet_loss_perc().ok(), Some(15));
    assert_eq!(
        encoder.inner.get_bitrate().ok(),
        Some(opus::Bitrate::Bits(40_000))
    );
    assert_eq!(encoder.inner.get_signal().ok(), Some(opus::Signal::Voice));
    assert_eq!(
        encoder.inner.get_application().ok(),
        Some(opus::Application::Voip)
    );
    assert_eq!(encoder.inner.get_dtx().ok(), Some(false));
    assert_eq!(encoder.inner.get_vbr().ok(), Some(true));
    assert_eq!(encoder.inner.get_vbr_constraint().ok(), Some(true));
    assert_eq!(encoder.inner.get_complexity().ok(), Some(10));
    assert_eq!(encoder.inner.get_sample_rate().ok(), Some(48_000));
}

#[test]
fn the_auxiliary_encoder_uses_the_music_profile() {
    for config in [EncoderConfig::AUX_MONO, EncoderConfig::AUX_STEREO] {
        let mut encoder = Encoder::new(config).expect("auxiliary encoder");
        assert_eq!(
            encoder.inner.get_bitrate().ok(),
            Some(opus::Bitrate::Bits(64_000))
        );
        assert_eq!(encoder.inner.get_signal().ok(), Some(opus::Signal::Music));
        assert_eq!(
            encoder.inner.get_application().ok(),
            Some(opus::Application::Audio)
        );
        assert_eq!(encoder.inner.get_dtx().ok(), Some(false));
        assert_eq!(encoder.inner.get_complexity().ok(), Some(10));
    }
}

#[test]
fn a_frame_survives_the_codec_in_mono_and_in_stereo() {
    for (config, layout) in [
        (EncoderConfig::VOICE, ChannelLayout::Mono),
        (EncoderConfig::AUX_MONO, ChannelLayout::Mono),
        (EncoderConfig::AUX_STEREO, ChannelLayout::Stereo),
    ] {
        let mut encoder = Encoder::new(config).expect("encoder");
        let mut decoder = Decoder::new(layout).expect("decoder");
        let mut packet = [0u8; MAX_OPUS_PACKET];
        let mut pcm = vec![0.0; layout.frame_len()];
        let mut energy = 0.0_f64;
        for frame in 0..10 {
            let len = encoder
                .encode(&tone(frame, layout), &mut packet)
                .expect("encode");
            assert!(len > 0 && len <= MAX_OPUS_PACKET);
            let samples = decoder.decode(&packet[..len], &mut pcm).expect("decode");
            assert_eq!(samples, OPUS_FRAME_SIZE);
            energy += pcm
                .iter()
                .map(|&s| f64::from(s) * f64::from(s))
                .sum::<f64>();
        }
        assert!(energy > 1.0, "{config:?} decoded to {energy}");
    }
}

#[test]
fn a_stereo_packet_plays_on_a_mono_decoder_and_the_reverse() {
    let mut packet = [0u8; MAX_OPUS_PACKET];

    let mut stereo_encoder = Encoder::new(EncoderConfig::AUX_STEREO).expect("encoder");
    let mut mono_decoder = Decoder::new(ChannelLayout::Mono).expect("decoder");
    let len = stereo_encoder
        .encode(&tone(0, ChannelLayout::Stereo), &mut packet)
        .expect("encode");
    let mut mono = [0.0; OPUS_FRAME_SIZE];
    assert_eq!(
        mono_decoder.decode(&packet[..len], &mut mono),
        Ok(OPUS_FRAME_SIZE)
    );

    let mut mono_encoder = Encoder::new(EncoderConfig::AUX_MONO).expect("encoder");
    let mut stereo_decoder = Decoder::new(ChannelLayout::Stereo).expect("decoder");
    let len = mono_encoder
        .encode(&tone(0, ChannelLayout::Mono), &mut packet)
        .expect("encode");
    let mut stereo = [0.0; OPUS_FRAME_SIZE * 2];
    assert_eq!(
        stereo_decoder.decode(&packet[..len], &mut stereo),
        Ok(OPUS_FRAME_SIZE)
    );
    for frame in stereo.chunks_exact(2) {
        assert_eq!(frame[0], frame[1]);
    }
}

#[test]
fn a_frame_that_is_not_finite_is_refused_before_libopus_sees_it() {
    let mut encoder = Encoder::new(EncoderConfig::VOICE).expect("encoder");
    let mut packet = [0u8; MAX_OPUS_PACKET];
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mut pcm = [0.0_f32; OPUS_FRAME_SIZE];
        pcm[17] = bad;
        assert_eq!(
            encoder.encode(&pcm, &mut packet),
            Err(CodecError::NotFinite)
        );
    }
    assert!(encoder.encode(&[0.0; OPUS_FRAME_SIZE], &mut packet).is_ok());
}

/// The bundled libopus may share one scratch buffer between all its
/// users (see the module documentation). Codecs on several threads
/// must still give what one thread gives.
#[test]
fn codecs_on_several_threads_do_not_disturb_each_other() {
    fn run() -> (Vec<u8>, Vec<f32>) {
        let mut encoder = Encoder::new(EncoderConfig::VOICE).expect("encoder");
        let mut decoder = Decoder::new(ChannelLayout::Mono).expect("decoder");
        let mut packet = [0u8; MAX_OPUS_PACKET];
        let mut pcm = [0.0_f32; OPUS_FRAME_SIZE];
        let mut bytes = Vec::new();
        let mut samples = Vec::new();
        for frame in 0..100 {
            let len = encoder
                .encode(&tone(frame, ChannelLayout::Mono), &mut packet)
                .expect("encode");
            bytes.extend_from_slice(&packet[..len]);
            decoder.decode(&packet[..len], &mut pcm).expect("decode");
            samples.extend_from_slice(&pcm);
        }
        (bytes, samples)
    }
    let expected = run();
    let threads: Vec<_> = (0..8).map(|_| std::thread::spawn(run)).collect();
    for thread in threads {
        let got = thread.join().expect("a codec thread panicked");
        assert!(got == expected, "a thread got a different stream");
    }
}

#[test]
fn wrong_lengths_are_errors() {
    let mut encoder = Encoder::new(EncoderConfig::VOICE).expect("encoder");
    let mut packet = [0u8; MAX_OPUS_PACKET];
    assert_eq!(
        encoder.encode(&[0.0; 480], &mut packet),
        Err(CodecError::FrameLength {
            expected: 960,
            got: 480
        })
    );
    let mut decoder = Decoder::new(ChannelLayout::Mono).expect("decoder");
    let mut short = [0.0; 480];
    assert_eq!(
        decoder.conceal(&mut short),
        Err(CodecError::BufferLength {
            expected: 960,
            got: 480
        })
    );
}

#[test]
fn garbage_from_a_peer_is_an_error_or_sound_but_never_a_panic() {
    let mut decoder = Decoder::new(ChannelLayout::Mono).expect("decoder");
    let mut pcm = [0.0; OPUS_FRAME_SIZE];
    let mut state = 0x1234_5678_u32;
    for len in 0..200 {
        let packet: Vec<u8> = (0..len)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 24) as u8
            })
            .collect();
        let _ = decoder.decode(&packet, &mut pcm);
        let _ = decoder.decode_fec(&packet, &mut pcm);
        let _ = packet_has_lbrr(&packet);
        assert!(pcm.iter().all(|sample| sample.is_finite()));
    }
    assert_eq!(decoder.conceal(&mut pcm), Ok(OPUS_FRAME_SIZE));
}

#[test]
fn a_packet_without_frames_has_no_fec() {
    assert!(!packet_has_lbrr(&[]));
    // A CELT-only packet.
    assert!(!packet_has_lbrr(&[0x80, 0, 0]));
    // A SILK table-of-contents byte with nothing behind it.
    assert!(!packet_has_lbrr(&[0x08]));
}
