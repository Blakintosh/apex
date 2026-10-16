//! Decoding a sound file to the mixer's format (C# `NotetrackAudio.Decode`, AP-SND-08): a WAV (PCM or float) to float
//! samples, mono up-mixed to stereo, more than two channels undecodable, other rates resampled to 44.1 kHz with a
//! windowed-sinc filter (NAudio used WDL's, which is the same family), anything past 20 s cut.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek};
use std::path::Path;

use hound::{SampleFormat, WavReader};

use crate::cache::Samples;

/// The mixer's sample rate.
pub const MIX_RATE: u32 = 44_100;
/// Notetrack sounds are short; anything longer is cut here, so one odd file can't hold hundreds of megabytes.
pub const MAX_SECONDS: u32 = 20;

/// Why a file gave no samples.
#[derive(Debug, thiserror::Error)]
pub enum DecodeError {
    /// Locked, missing or unreadable right now: not remembered, tried again next time.
    #[error("{0}")]
    Transient(io::Error),
    /// Not a format the decoder reads (or more than two channels).
    #[error("{0}")]
    Undecodable(String),
}

/// The file at `path` as interleaved stereo samples at [`MIX_RATE`].
///
/// # Errors
/// [`DecodeError::Transient`] for a file that can't be opened or read for a reason that may pass (not found, locked,
/// access denied), [`DecodeError::Undecodable`] otherwise.
pub fn decode_file(path: &Path) -> Result<Samples, DecodeError> {
    let file = File::open(path).map_err(DecodeError::Transient)?;
    decode_wav(BufReader::new(file))
}

/// [`decode_file`] over any reader.
///
/// # Errors
/// As [`decode_file`].
pub fn decode_wav<R: Read + Seek>(reader: R) -> Result<Samples, DecodeError> {
    let mut wav = WavReader::new(reader).map_err(map_hound)?;
    let spec = wav.spec();
    if spec.channels == 0 || spec.channels > 2 {
        return Err(DecodeError::Undecodable(format!("{} channels", spec.channels)));
    }
    if spec.sample_rate == 0 {
        return Err(DecodeError::Undecodable("sample rate 0".into()));
    }
    let channels = usize::from(spec.channels);
    // Read no more source than the 20 s cap needs (plus the filter's reach).
    let ratio = f64::from(spec.sample_rate) / f64::from(MIX_RATE);
    let max_source_frames = (f64::from(MAX_SECONDS * MIX_RATE) * ratio).ceil() as usize + FILTER_REACH;
    let max_samples = max_source_frames.saturating_mul(channels);

    let mut interleaved: Vec<f32> = Vec::new();
    match (spec.sample_format, spec.bits_per_sample) {
        (SampleFormat::Float, 32) => {
            for s in wav.samples::<f32>().take(max_samples) {
                match s {
                    Ok(v) => interleaved.push(v),
                    Err(e) => {
                        stop_or_fail(e)?;
                        break;
                    }
                }
            }
        }
        (SampleFormat::Int, bits @ (8 | 16 | 24 | 32)) => {
            let scale = (1.0 / f64::from(1_u32 << (bits - 1))) as f32;
            for s in wav.samples::<i32>().take(max_samples) {
                match s {
                    Ok(v) => interleaved.push(v as f32 * scale),
                    Err(e) => {
                        stop_or_fail(e)?;
                        break;
                    }
                }
            }
        }
        (format, bits) => return Err(DecodeError::Undecodable(format!("{format:?} {bits}-bit"))),
    }

    let mut stereo: Vec<f32> =
        if channels == 1 { interleaved.iter().flat_map(|&s| [s, s]).collect() } else { interleaved };
    // A trailing half frame (a truncated file) is dropped.
    stereo.truncate(stereo.len() / 2 * 2);
    if spec.sample_rate != MIX_RATE {
        stereo = resample_stereo(&stereo, spec.sample_rate, MIX_RATE);
    }
    stereo.truncate((MIX_RATE * MAX_SECONDS) as usize * 2);
    Ok(stereo.into())
}

/// A data chunk that ends early plays what is there (NAudio's reader returns what it has); any other read error fails.
fn stop_or_fail(e: hound::Error) -> Result<(), DecodeError> {
    match e {
        // (hound reports a short read as its own error, not an OS one.)
        hound::Error::IoError(io) if io.raw_os_error().is_none() => Ok(()),
        other => Err(map_hound(other)),
    }
}

fn map_hound(e: hound::Error) -> DecodeError {
    match e {
        // An error from the OS (locked, access denied, gone) may pass; one hound makes up about the bytes it found
        // (a truncated header) is a bad file.
        hound::Error::IoError(io) if io.raw_os_error().is_some() => DecodeError::Transient(io),
        other => DecodeError::Undecodable(other.to_string()),
    }
}

/// Half the filter's width in zero crossings.
const ZERO_CROSSINGS: f64 = 16.0;
const FILTER_REACH: usize = 40;

/// Interleaved stereo from `from` Hz to `to` Hz, by a Hann-windowed sinc (cut below the lower Nyquist when
/// downsampling) normalised to unity gain.
#[must_use]
pub fn resample_stereo(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    let frames_in = input.len() / 2;
    if frames_in == 0 || from == to {
        return input.to_vec();
    }
    let ratio = f64::from(from) / f64::from(to);
    let cutoff = (f64::from(to) / f64::from(from)).min(1.0);
    let half = ZERO_CROSSINGS / cutoff;
    let frames_out = (frames_in as u64 * u64::from(to) / u64::from(from)) as usize;
    let mut out = Vec::with_capacity(frames_out * 2);
    for n in 0..frames_out {
        let center = n as f64 * ratio;
        let first = (center - half).ceil().max(0.0) as usize;
        let last = ((center + half).floor() as usize).min(frames_in - 1);
        let (mut l, mut r, mut norm) = (0.0_f64, 0.0_f64, 0.0_f64);
        for i in first..=last {
            let x = i as f64 - center;
            let w = sinc(x * cutoff) * cutoff * hann(x / half);
            l += w * f64::from(input[i * 2]);
            r += w * f64::from(input[i * 2 + 1]);
            norm += w;
        }
        if norm.abs() < 1e-12 {
            out.extend([0.0, 0.0]);
        } else {
            out.extend([(l / norm) as f32, (r / norm) as f32]);
        }
    }
    out
}

fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-12 {
        1.0
    } else {
        let p = std::f64::consts::PI * x;
        p.sin() / p
    }
}

fn hann(t: f64) -> f64 {
    if t.abs() >= 1.0 { 0.0 } else { 0.5 * (1.0 + (std::f64::consts::PI * t).cos()) }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use hound::{WavSpec, WavWriter};

    use super::*;

    fn wav(spec: WavSpec, write: impl FnOnce(&mut WavWriter<&mut Cursor<Vec<u8>>>)) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut w = WavWriter::new(&mut cursor, spec).unwrap();
            write(&mut w);
            w.finalize().unwrap();
        }
        cursor.into_inner()
    }

    fn int16(channels: u16, rate: u32) -> WavSpec {
        WavSpec { channels, sample_rate: rate, bits_per_sample: 16, sample_format: SampleFormat::Int }
    }

    #[test]
    fn ap_snd_08_mono_pcm16_is_upmixed_to_stereo() {
        let bytes = wav(int16(1, MIX_RATE), |w| {
            for s in [16384_i16, -16384, 0] {
                w.write_sample(s).unwrap();
            }
        });
        let s = decode_wav(Cursor::new(bytes)).unwrap();
        assert_eq!(&s[..], &[0.5, 0.5, -0.5, -0.5, 0.0, 0.0]);
    }

    #[test]
    fn ap_snd_08_stereo_float_passes_through_and_24_bit_scales() {
        let float =
            WavSpec { channels: 2, sample_rate: MIX_RATE, bits_per_sample: 32, sample_format: SampleFormat::Float };
        let bytes = wav(float, |w| {
            for s in [0.25_f32, -0.75] {
                w.write_sample(s).unwrap();
            }
        });
        assert_eq!(&decode_wav(Cursor::new(bytes)).unwrap()[..], &[0.25, -0.75]);
        let deep =
            WavSpec { channels: 1, sample_rate: MIX_RATE, bits_per_sample: 24, sample_format: SampleFormat::Int };
        let bytes = wav(deep, |w| {
            w.write_sample(4_194_304_i32).unwrap(); // 2^22 of 2^23
        });
        assert_eq!(&decode_wav(Cursor::new(bytes)).unwrap()[..], &[0.5, 0.5]);
    }

    #[test]
    fn ap_snd_08_more_than_two_channels_is_undecodable() {
        let bytes = wav(int16(3, MIX_RATE), |w| {
            for _ in 0..6 {
                w.write_sample(0_i16).unwrap();
            }
        });
        assert!(matches!(decode_wav(Cursor::new(bytes)), Err(DecodeError::Undecodable(_))));
    }

    #[test]
    fn ap_snd_08_garbage_is_undecodable_and_a_missing_file_is_transient() {
        assert!(matches!(decode_wav(Cursor::new(b"not a wav file at all".to_vec())), Err(DecodeError::Undecodable(_))));
        assert!(matches!(decode_wav(Cursor::new(Vec::new())), Err(DecodeError::Undecodable(_))));
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(decode_file(&dir.path().join("nope.wav")), Err(DecodeError::Transient(_))));
    }

    #[test]
    fn ap_snd_08_other_rates_are_resampled_keeping_pitch_and_level() {
        // A 1 kHz sine at 48 kHz, 0.5 s, comes out as 22050 frames of the same sine at 44.1 kHz.
        let bytes = wav(int16(1, 48_000), |w| {
            for i in 0..24_000 {
                let v = (2.0 * std::f64::consts::PI * 1000.0 * f64::from(i) / 48_000.0).sin();
                w.write_sample((v * 16384.0) as i16).unwrap();
            }
        });
        let s = decode_wav(Cursor::new(bytes)).unwrap();
        assert_eq!(s.len() / 2, 22_050);
        for n in 100..21_900 {
            let want = 0.5 * (2.0 * std::f64::consts::PI * 1000.0 * n as f64 / 44_100.0).sin();
            assert!((f64::from(s[n * 2]) - want).abs() < 0.01, "frame {n}: {} vs {want}", s[n * 2]);
        }
    }

    #[test]
    fn ap_snd_08_downsampling_rejects_what_the_lower_rate_cannot_hold() {
        // 20 kHz survives a 44.1 kHz mix (Nyquist 22.05 kHz); 30 kHz must not alias into it.
        let tone = |hz: f64| {
            wav(int16(1, 96_000), |w| {
                for i in 0..9600 {
                    let v = (2.0 * std::f64::consts::PI * hz * f64::from(i) / 96_000.0).sin();
                    w.write_sample((v * 16384.0) as i16).unwrap();
                }
            })
        };
        let rms = |bytes: Vec<u8>| {
            let s = decode_wav(Cursor::new(bytes)).unwrap();
            let mid = &s[2000..s.len() - 2000];
            (mid.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>() / mid.len() as f64).sqrt()
        };
        assert!(rms(tone(20_000.0)) > 0.3);
        assert!(rms(tone(30_000.0)) < 0.02);
    }

    #[test]
    fn ap_snd_08_anything_past_twenty_seconds_is_cut() {
        let bytes = wav(int16(1, 8_000), |w| {
            for _ in 0..(8_000 * 25) {
                w.write_sample(1000_i16).unwrap();
            }
        });
        let s = decode_wav(Cursor::new(bytes)).unwrap();
        assert_eq!(s.len(), (MIX_RATE * MAX_SECONDS) as usize * 2);
    }

    #[test]
    fn ap_snd_08_a_data_chunk_that_ends_early_plays_what_is_there() {
        let mut bytes = wav(int16(1, MIX_RATE), |w| {
            for _ in 0..100 {
                w.write_sample(8192_i16).unwrap();
            }
        });
        bytes.truncate(bytes.len() - 60); // the header still says 200 bytes of data
        let s = decode_wav(Cursor::new(bytes)).unwrap();
        assert_eq!(s.len() / 2, 70);
    }
}
