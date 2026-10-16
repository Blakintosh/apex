//! The mix (C# `MixingSampleProvider` behind `SoftClipSampleProvider`, AP-SND-07, AP-SND-12): every playing sound
//! summed at its own volume, silence when none plays (`ReadFully`), then the soft clip. Interleaved stereo at
//! [`MIX_RATE`](crate::decode::MIX_RATE). A device pulls it from its callback; tests pull it directly.

use crate::cache::Samples;
use crate::softclip;

/// Who started a sound: each [`SoundHandle`](crate::SoundHandle) is one owner, so stopping one's sounds leaves the
/// others playing.
pub type OwnerId = u64;

#[derive(Debug)]
struct Voice {
    owner: OwnerId,
    samples: Samples,
    position: usize,
    volume: f32,
}

/// The sounds playing now.
#[derive(Debug, Default)]
pub struct Mixer {
    voices: Vec<Voice>,
}

impl Mixer {
    /// Starts `samples` at `volume` (it plays once, to its end).
    pub fn add(&mut self, owner: OwnerId, samples: Samples, volume: f32) {
        self.voices.push(Voice { owner, samples, position: 0, volume });
    }

    /// Silences one owner's sounds.
    pub fn stop_owner(&mut self, owner: OwnerId) {
        self.voices.retain(|v| v.owner != owner);
    }

    /// Silences everything.
    pub fn clear(&mut self) {
        self.voices.clear();
    }

    /// How many sounds are playing.
    #[must_use]
    pub fn playing(&self) -> usize {
        self.voices.len()
    }

    /// Fills `out` (interleaved stereo) with the next stretch of the mix, soft-clipped. Finished sounds drop out.
    pub fn render(&mut self, out: &mut [f32]) {
        out.fill(0.0);
        for voice in &mut self.voices {
            let n = out.len().min(voice.samples.len() - voice.position);
            let src = &voice.samples[voice.position..voice.position + n];
            for (o, s) in out.iter_mut().zip(src) {
                *o += s * voice.volume;
            }
            voice.position += n;
        }
        self.voices.retain(|v| v.position < v.samples.len());
        softclip::process(out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[f32]) -> Samples {
        v.to_vec().into()
    }

    #[test]
    fn ap_snd_07_silence_when_nothing_plays() {
        let mut m = Mixer::default();
        let mut out = [1.0_f32; 4];
        m.render(&mut out);
        assert_eq!(out, [0.0; 4]);
    }

    #[test]
    fn ap_snd_07_sounds_sum_at_their_volumes_and_finish() {
        let mut m = Mixer::default();
        m.add(1, s(&[0.2, 0.2, 0.2, 0.2]), 0.5);
        m.add(2, s(&[0.4, 0.4]), 1.0);
        let mut out = [0.0_f32; 2];
        m.render(&mut out);
        assert_eq!(out, [0.1 + 0.4, 0.1 + 0.4]);
        assert_eq!(m.playing(), 1);
        let mut out = [9.0_f32; 4];
        m.render(&mut out);
        assert_eq!(out, [0.1, 0.1, 0.0, 0.0]);
        assert_eq!(m.playing(), 0);
    }

    #[test]
    fn ap_snd_12_overlap_is_soft_clipped_not_hard_clipped() {
        let mut m = Mixer::default();
        m.add(1, s(&[0.9, 0.9]), 1.0);
        m.add(1, s(&[0.9, 0.9]), 1.0);
        let mut out = [0.0_f32; 2];
        m.render(&mut out);
        assert!(out[0] > 0.8 && out[0] < 1.0, "{}", out[0]);
    }

    #[test]
    fn ap_snd_13_stopping_one_owner_leaves_the_others() {
        let mut m = Mixer::default();
        m.add(1, s(&[0.1; 8]), 1.0);
        m.add(2, s(&[0.1; 8]), 1.0);
        m.stop_owner(1);
        assert_eq!(m.playing(), 1);
        m.clear();
        assert_eq!(m.playing(), 0);
    }
}
