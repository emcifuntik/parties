//! The WAVE files of the cues: 16-bit mono PCM at 48 kHz and nothing else.

use thiserror::Error;

use crate::constants::SAMPLE_RATE;

/// Why a sound file was not taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum WavError {
    /// The file does not start with a RIFF header of type WAVE.
    #[error("not a WAVE file")]
    NotWave,
    /// The file ends inside a chunk header.
    #[error("the file ends inside a chunk")]
    Truncated,
    /// There is no format chunk before the samples.
    #[error("no format chunk")]
    NoFormat,
    /// The samples are not 16-bit mono PCM at 48 kHz.
    #[error(
        "unsupported format: tag {format_tag}, {channels} channels, {sample_rate} Hz, {bits} bits"
    )]
    UnsupportedFormat {
        /// The format tag; 1 is PCM.
        format_tag: u16,
        /// The number of channels.
        channels: u16,
        /// The sample rate.
        sample_rate: u32,
        /// Bits per sample.
        bits: u16,
    },
    /// There is no data chunk.
    #[error("no data chunk")]
    NoData,
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    let pair = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([pair[0], pair[1]]))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let quad = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([quad[0], quad[1], quad[2], quad[3]]))
}

/// Decodes a WAVE file of 16-bit mono PCM at 48 kHz into samples between -1
/// and 1. A data chunk that claims more bytes than the file has is cut at the
/// end of the file. The chunks are walked and the format is checked, so a file
/// of another format is an error and not noise.
pub fn decode_wav(bytes: &[u8]) -> Result<Vec<f32>, WavError> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(WavError::NotWave);
    }
    let mut position = 12;
    let mut format_seen = false;
    while position < bytes.len() {
        let id = bytes
            .get(position..position + 4)
            .ok_or(WavError::Truncated)?;
        let size = u32_at(bytes, position + 4).ok_or(WavError::Truncated)? as usize;
        let body = position + 8;
        match id {
            b"fmt " => {
                let format_tag = u16_at(bytes, body).ok_or(WavError::Truncated)?;
                let channels = u16_at(bytes, body + 2).ok_or(WavError::Truncated)?;
                let sample_rate = u32_at(bytes, body + 4).ok_or(WavError::Truncated)?;
                let bits = u16_at(bytes, body + 14).ok_or(WavError::Truncated)?;
                if format_tag != 1 || channels != 1 || sample_rate != SAMPLE_RATE || bits != 16 {
                    return Err(WavError::UnsupportedFormat {
                        format_tag,
                        channels,
                        sample_rate,
                        bits,
                    });
                }
                format_seen = true;
            }
            b"data" => {
                if !format_seen {
                    return Err(WavError::NoFormat);
                }
                let end = body.saturating_add(size).min(bytes.len());
                let samples = bytes[body..end]
                    .chunks_exact(2)
                    .map(|pair| f32::from(i16::from_le_bytes([pair[0], pair[1]])) / 32768.0)
                    .collect();
                return Ok(samples);
            }
            _ => {}
        }
        // Chunks are padded to an even length.
        position = body.saturating_add(size).saturating_add(size & 1);
    }
    Err(WavError::NoData)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(format_tag: u16, channels: u16, sample_rate: u32, bits: u16, data: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&format_tag.to_le_bytes());
        bytes.extend_from_slice(&channels.to_le_bytes());
        bytes.extend_from_slice(&sample_rate.to_le_bytes());
        bytes.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&bits.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
        bytes.extend_from_slice(data);
        bytes
    }

    #[test]
    fn a_wave_file_decodes_to_samples() {
        let bytes = wav(1, 1, 48_000, 16, &[0x00, 0x40, 0x00, 0xC0, 0xFF, 0x7F]);
        assert_eq!(decode_wav(&bytes), Ok(vec![0.5, -0.5, 32_767.0 / 32_768.0]));
    }

    #[test]
    fn chunks_before_the_data_are_skipped() {
        let mut bytes = wav(1, 1, 48_000, 16, &[0x00, 0x40]);
        // Put a chunk of odd length, which mentions "data", before the
        // samples.
        let data_at = bytes.len() - 10;
        let tail = bytes.split_off(data_at);
        bytes.extend_from_slice(b"LIST");
        bytes.extend_from_slice(&5u32.to_le_bytes());
        bytes.extend_from_slice(b"data!");
        bytes.push(0);
        bytes.extend_from_slice(&tail);
        assert_eq!(decode_wav(&bytes), Ok(vec![0.5]));
    }

    #[test]
    fn files_that_are_not_what_the_player_needs_are_errors() {
        assert_eq!(decode_wav(b""), Err(WavError::NotWave));
        assert_eq!(decode_wav(b"RIFF\0\0\0\0AVI "), Err(WavError::NotWave));
        assert_eq!(decode_wav(b"RIFF\0\0\0\0WAVE"), Err(WavError::NoData));
        assert_eq!(decode_wav(b"RIFF\0\0\0\0WAVEfm"), Err(WavError::Truncated));
        assert_eq!(
            decode_wav(b"RIFF\0\0\0\0WAVEdata\x02\0\0\0\0\0"),
            Err(WavError::NoFormat)
        );
        assert!(matches!(
            decode_wav(&wav(1, 2, 48_000, 16, &[0; 8])),
            Err(WavError::UnsupportedFormat { channels: 2, .. })
        ));
        assert!(matches!(
            decode_wav(&wav(1, 1, 44_100, 16, &[0; 8])),
            Err(WavError::UnsupportedFormat {
                sample_rate: 44_100,
                ..
            })
        ));
        assert!(matches!(
            decode_wav(&wav(3, 1, 48_000, 32, &[0; 8])),
            Err(WavError::UnsupportedFormat { format_tag: 3, .. })
        ));
    }

    #[test]
    fn a_data_chunk_longer_than_the_file_is_cut() {
        let mut bytes = wav(1, 1, 48_000, 16, &[0x00, 0x40, 0x00, 0x40]);
        let size_at = bytes.len() - 8;
        bytes[size_at..size_at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(decode_wav(&bytes), Ok(vec![0.5, 0.5]));
    }

    #[test]
    fn no_slice_of_a_cue_file_panics() {
        let bytes = include_bytes!("../../../../sounds/parties-mute.wav");
        for end in (0..200).chain([bytes.len() - 1]) {
            let _ = decode_wav(&bytes[..end]);
        }
    }
}
