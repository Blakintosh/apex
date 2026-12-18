//! The mix (C# `MixingSampleProvider` behind `SoftClipSampleProvider`, AP-SND-07, AP-SND-12): every playing sound
//! summed at its own volume, silence when none plays (`ReadFully`), then the soft clip. Interleaved stereo at
//! [`MIX_RATE`](crate::decode::MIX_RATE). A device pulls it from its callback; tests pull it directly.
//!
//! Beyond the C#: each sound has a playback rate (the alias's pitch shift, read with linear interpolation, so the
//! length changes with the pitch as a tape would), a start delay counted in output frames (sample exact, and dropped
//! with its owner's sounds), a loop flag, and a tag (its alias) so a Stop Sound action silences only that alias.

use crate::cache::Samples;
use crate::softclip;

/// Who started a sound: each [`SoundHandle`](crate::SoundHandle) is one owner, so stopping one's sounds leaves the
/// others playing.
pub type OwnerId = u64;

/// How one sound plays: its volume, playback rate (pitch), a start delay, whether it loops, and a tag (its alias)
/// so a stop action can find it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VoiceSpec {
    /// Linear gain.
    pub volume: f32,
    /// Frames of the sound per output frame (2.0 an octave up). Read with linear interpolation.
    pub rate: f64,
    /// Silent output frames before it starts.
    pub delay_frames: usize,
    /// Wraps to its start at the end instead of finishing.
    pub looping: bool,
    /// Who it belongs to within its owner (0 for untagged).
    pub tag: u64,
}

impl Default for VoiceSpec {
    fn default() -> Self {
        Self { volume: 1.0, rate: 1.0, delay_frames: 0, looping: false, tag: 0 }
    }
}

#[derive(Debug)]
struct Voice {
    owner: OwnerId,
    samples: Samples,
    /// In frames (a stereo pair each), fractional when the rate is not 1.
    position: f64,
    spec: VoiceSpec,
    done: bool,
}

/// The sounds playing now.
#[derive(Debug, Default)]
pub struct Mixer {
    voices: Vec<Voice>,
}

impl Mixer {
    /// Starts `samples` at `volume` (it plays once, to its end).
    pub fn add(&mut self, owner: OwnerId, samples: Samples, volume: f32) {
        self.add_voice(owner, samples, VoiceSpec { volume, ..VoiceSpec::default() });
    }

    /// Starts `samples` as `spec` says. A non-positive or non-finite rate plays at 1.
    pub fn add_voice(&mut self, owner: OwnerId, samples: Samples, mut spec: VoiceSpec) {
        if !(spec.rate.is_finite() && spec.rate > 0.0) {
            spec.rate = 1.0;
        }
        self.voices.push(Voice { owner, samples, position: 0.0, spec, done: false });
    }

    /// Silences one owner's sounds.
    pub fn stop_owner(&mut self, owner: OwnerId) {
        self.voices.retain(|v| v.owner != owner);
    }

    /// Silences one owner's sounds of one tag, playing or waiting on their delay.
    pub fn stop_tag(&mut self, owner: OwnerId, tag: u64) {
        self.voices.retain(|v| !(v.owner == owner && v.spec.tag == tag));
    }

    /// Drops one owner's sounds still waiting on their start delay and its loops (a seek); one-shots already sounding
    /// play out.
    pub fn cancel_pending(&mut self, owner: OwnerId) {
        self.voices.retain(|v| !(v.owner == owner && (v.spec.looping || v.spec.delay_frames > 0)));
    }

    /// Silences everything.
    pub fn clear(&mut self) {
        self.voices.clear();
    }

    /// How many sounds are playing (or waiting on their delay).
    #[must_use]
    pub fn playing(&self) -> usize {
        self.voices.len()
    }

    /// How many are still waiting on their start delay.
    #[must_use]
    pub fn waiting(&self) -> usize {
        self.voices.iter().filter(|v| v.spec.delay_frames > 0).count()
    }

    /// How many loop.
    #[must_use]
    pub fn looping(&self) -> usize {
        self.voices.iter().filter(|v| v.spec.looping).count()
    }

    /// Fills `out` (interleaved stereo) with the next stretch of the mix, soft-clipped. Finished sounds drop out.
    pub fn render(&mut self, out: &mut [f32]) {
        out.fill(0.0);
        let frames = out.len() / 2;
        for voice in &mut self.voices {
            voice.mix_into(out, frames);
        }
        self.voices.retain(|v| !v.done);
        softclip::process(out);
    }
}

impl Voice {
    fn mix_into(&mut self, out: &mut [f32], frames: usize) {
        let mut f = voice_wait(&mut self.spec.delay_frames, frames);
        let n = self.samples.len() / 2;
        if n == 0 {
            self.done = true;
            return;
        }
        let s = &self.samples;
        let volume = self.spec.volume;
        while f < frames {
            if self.position >= n as f64 {
                if !self.spec.looping {
                    self.done = true;
                    return;
                }
                self.position %= n as f64;
            }
            let i = self.position as usize;
            let frac = (self.position - i as f64) as f32;
            // Past the last frame: the start again when looping, else the last frame held.
            let j = if i + 1 < n {
                i + 1
            } else if self.spec.looping {
                0
            } else {
                i
            };
            for c in 0..2 {
                out[2 * f + c] += (s[2 * i + c] * (1.0 - frac) + s[2 * j + c] * frac) * volume;
            }
            self.position += self.spec.rate;
            f += 1;
        }
        if !self.spec.looping && self.position >= n as f64 {
            self.done = true;
        }
    }
}

/// Spends up to `frames` of a start delay; returns the frames spent (where the sound starts in this buffer).
fn voice_wait(delay: &mut usize, frames: usize) -> usize {
    let spent = (*delay).min(frames);
    *delay -= spent;
    spent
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

    fn stereo(frames: &[f32]) -> Samples {
        frames.iter().flat_map(|v| [*v, *v]).collect::<Vec<_>>().into()
    }

    fn left(m: &mut Mixer, frames: usize) -> Vec<f32> {
        let mut out = vec![0.0_f32; frames * 2];
        m.render(&mut out);
        out.iter().step_by(2).copied().collect()
    }

    #[test]
    fn a_rate_of_two_reads_every_other_frame_and_half_reads_between_them() {
        let mut m = Mixer::default();
        m.add_voice(1, stereo(&[0.0, 0.1, 0.2, 0.3]), VoiceSpec { rate: 2.0, ..VoiceSpec::default() });
        assert_eq!(left(&mut m, 3), [0.0, 0.2, 0.0]);
        assert_eq!(m.playing(), 0, "an octave up is half as long");
        m.add_voice(1, stereo(&[0.0, 0.2]), VoiceSpec { rate: 0.5, ..VoiceSpec::default() });
        let out = left(&mut m, 5);
        assert!((out[1] - 0.1).abs() < 1e-6 && (out[2] - 0.2).abs() < 1e-6 && out[4] == 0.0, "{out:?}");
    }

    #[test]
    fn a_start_delay_is_counted_in_output_frames_across_buffers() {
        let mut m = Mixer::default();
        m.add_voice(1, stereo(&[0.5, 0.5]), VoiceSpec { delay_frames: 5, ..VoiceSpec::default() });
        assert_eq!(left(&mut m, 3), [0.0, 0.0, 0.0]);
        assert_eq!(m.waiting(), 1);
        assert_eq!(left(&mut m, 4), [0.0, 0.0, 0.5, 0.5]);
        assert_eq!(m.playing(), 0);
    }

    #[test]
    fn a_loop_wraps_until_stopped_by_its_tag_and_a_seek_cancels_loops_and_waits_only() {
        let mut m = Mixer::default();
        m.add_voice(1, stereo(&[0.1, 0.2]), VoiceSpec { looping: true, tag: 7, ..VoiceSpec::default() });
        let out = left(&mut m, 5);
        assert!(out.iter().zip([0.1, 0.2, 0.1, 0.2, 0.1]).all(|(a, b)| (a - b).abs() < 1e-6), "{out:?}");
        assert_eq!(m.looping(), 1);
        m.add_voice(1, stereo(&[0.1; 8]), VoiceSpec { tag: 8, ..VoiceSpec::default() });
        m.add_voice(2, stereo(&[0.1; 8]), VoiceSpec { tag: 7, ..VoiceSpec::default() });
        m.stop_tag(1, 7);
        assert_eq!(m.playing(), 2, "only owner 1's tag 7");
        m.add_voice(1, stereo(&[0.1; 8]), VoiceSpec { delay_frames: 100, ..VoiceSpec::default() });
        m.add_voice(1, stereo(&[0.1; 8]), VoiceSpec { looping: true, ..VoiceSpec::default() });
        m.cancel_pending(1);
        assert_eq!(m.playing(), 2, "the waiting one and the loop go; the sounding one-shots stay");
        assert_eq!((m.waiting(), m.looping()), (0, 0));
    }

    #[test]
    fn a_bad_rate_plays_at_one_and_an_empty_sound_finishes() {
        let mut m = Mixer::default();
        m.add_voice(1, stereo(&[0.3]), VoiceSpec { rate: f64::NAN, ..VoiceSpec::default() });
        m.add_voice(1, stereo(&[]), VoiceSpec { looping: true, ..VoiceSpec::default() });
        assert_eq!(left(&mut m, 2), [0.3, 0.0]);
        assert_eq!(m.playing(), 0);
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
