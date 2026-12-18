//! The output device behind a trait (AP-SND-07, AP-SND-11): the real one is `cpal`'s default output (WASAPI shared
//! mode on Windows) pulling the mix from its callback; a fake one ([`fake`]) lets every rule above it be tested
//! without a sound card.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use cpal::SampleFormat;
use cpal::traits::{DeviceTrait as _, HostTrait as _, StreamTrait as _};

use crate::decode::MIX_RATE;
use crate::mixer::Mixer;

/// The mixer a device pulls from.
pub type SharedMixer = Arc<Mutex<Mixer>>;

/// Why a device could not be opened.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct DeviceError(pub String);

/// Something that opens the output.
pub trait Device: Send {
    /// Opens a stream that plays `mixer` until the returned stream is dropped.
    ///
    /// # Errors
    /// No device, or it refused the format.
    fn open(&mut self, mixer: SharedMixer) -> Result<Box<dyn Stream>, DeviceError>;
}

/// An open stream. Dropping it closes the device.
pub trait Stream {
    /// The stream ended on its own (device unplugged, the default device changed): reopen on the next sound.
    fn is_lost(&self) -> bool;
}

/// The system's default output, through `cpal`.
#[derive(Debug, Default)]
pub struct SystemDevice;

struct CpalStream {
    _stream: cpal::Stream,
    lost: Arc<AtomicBool>,
}

impl Stream for CpalStream {
    fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Relaxed)
    }
}

impl Device for SystemDevice {
    fn open(&mut self, mixer: SharedMixer) -> Result<Box<dyn Stream>, DeviceError> {
        let err = |e: &dyn std::fmt::Display| DeviceError(e.to_string());
        let host = cpal::default_host();
        let device = host.default_output_device().ok_or_else(|| DeviceError("no output device".into()))?;
        let supported = device.default_output_config().map_err(|e| err(&e))?;
        let format = supported.sample_format();
        let config = supported.config();
        let channels = usize::from(config.channels);
        let rate = config.sample_rate.0;
        let lost = Arc::new(AtomicBool::new(false));
        let on_error = {
            let lost = Arc::clone(&lost);
            move |_: cpal::StreamError| lost.store(true, Ordering::Relaxed)
        };
        let mut adapter = Adapter::new(mixer, channels, rate);
        let stream = match format {
            SampleFormat::F32 => {
                device.build_output_stream(&config, move |data: &mut [f32], _| adapter.fill(data), on_error, None)
            }
            SampleFormat::I16 => {
                let mut scratch: Vec<f32> = Vec::new();
                device.build_output_stream(
                    &config,
                    move |data: &mut [i16], _| {
                        scratch.resize(data.len(), 0.0);
                        adapter.fill(&mut scratch);
                        for (o, s) in data.iter_mut().zip(&scratch) {
                            *o = (s.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16;
                        }
                    },
                    on_error,
                    None,
                )
            }
            other => return Err(DeviceError(format!("the device wants {other:?} samples"))),
        }
        .map_err(|e| err(&e))?;
        stream.play().map_err(|e| err(&e))?;
        Ok(Box::new(CpalStream { _stream: stream, lost }))
    }
}

/// Turns the mixer's stereo 44.1 kHz into what a device asks for: its channel count and rate (linear interpolation
/// when the rate differs, which WASAPI's own shared-mode conversion would otherwise do).
pub struct Adapter {
    mixer: SharedMixer,
    channels: usize,
    step: f64,
    phase: f64,
    a: [f32; 2],
    b: [f32; 2],
    pending: Vec<f32>,
    cursor: usize,
    started: bool,
}

const CHUNK_FRAMES: usize = 512;

impl Adapter {
    /// An adapter to `channels` channels at `rate` Hz.
    #[must_use]
    pub fn new(mixer: SharedMixer, channels: usize, rate: u32) -> Self {
        Self {
            mixer,
            channels: channels.max(1),
            step: f64::from(MIX_RATE) / f64::from(rate.max(1)),
            phase: 0.0,
            a: [0.0; 2],
            b: [0.0; 2],
            pending: Vec::new(),
            cursor: 0,
            started: false,
        }
    }

    fn next_source(&mut self) -> [f32; 2] {
        if self.cursor + 2 > self.pending.len() {
            self.pending.resize(CHUNK_FRAMES * 2, 0.0);
            self.mixer.lock().unwrap_or_else(PoisonError::into_inner).render(&mut self.pending);
            self.cursor = 0;
        }
        let frame = [self.pending[self.cursor], self.pending[self.cursor + 1]];
        self.cursor += 2;
        frame
    }

    /// Fills `out` (interleaved, `channels` per frame).
    pub fn fill(&mut self, out: &mut [f32]) {
        if !self.started {
            self.b = self.next_source();
            self.started = true;
        }
        for frame in out.chunks_mut(self.channels) {
            let t = self.phase as f32;
            let l = self.a[0] + (self.b[0] - self.a[0]) * t;
            let r = self.a[1] + (self.b[1] - self.a[1]) * t;
            self.phase += self.step;
            while self.phase >= 1.0 {
                self.a = self.b;
                self.b = self.next_source();
                self.phase -= 1.0;
            }
            match frame {
                [m] => *m = (l + r) * 0.5,
                [left, right, rest @ ..] => {
                    *left = l;
                    *right = r;
                    rest.fill(0.0);
                }
                [] => {}
            }
        }
    }
}

/// A device that plays nothing, for tests of everything above it.
pub mod fake {
    use std::sync::atomic::AtomicUsize;

    use super::{Arc, AtomicBool, Device, DeviceError, Mutex, Ordering, PoisonError, SharedMixer, Stream};

    #[derive(Default)]
    struct State {
        attempts: AtomicUsize,
        opens: AtomicUsize,
        closes: AtomicUsize,
        fail: AtomicBool,
        lost: AtomicBool,
        mixer: Mutex<Option<SharedMixer>>,
    }

    /// Counts how it is opened, fails or loses its stream on demand, and renders what the mixer holds as a device
    /// callback would. Clones share one state, so a test keeps one while the output owns the other.
    #[derive(Clone, Default)]
    pub struct FakeDevice {
        state: Arc<State>,
    }

    struct FakeStream {
        state: Arc<State>,
    }

    impl Stream for FakeStream {
        fn is_lost(&self) -> bool {
            self.state.lost.load(Ordering::Relaxed)
        }
    }

    impl Drop for FakeStream {
        fn drop(&mut self) {
            self.state.closes.fetch_add(1, Ordering::Relaxed);
        }
    }

    impl FakeDevice {
        /// A device that opens fine.
        #[must_use]
        pub fn new() -> Self {
            Self::default()
        }

        /// Times an open was tried.
        #[must_use]
        pub fn attempts(&self) -> usize {
            self.state.attempts.load(Ordering::Relaxed)
        }

        /// Times an open succeeded.
        #[must_use]
        pub fn opens(&self) -> usize {
            self.state.opens.load(Ordering::Relaxed)
        }

        /// Times a stream was closed.
        #[must_use]
        pub fn closes(&self) -> usize {
            self.state.closes.load(Ordering::Relaxed)
        }

        /// Makes opens fail (or succeed again).
        pub fn set_failing(&self, failing: bool) {
            self.state.fail.store(failing, Ordering::Relaxed);
        }

        /// The open stream ends on its own, as an unplugged device does.
        pub fn lose(&self) {
            self.state.lost.store(true, Ordering::Relaxed);
        }

        /// What the device would play next, `frames` stereo frames of it; `None` while no stream is open.
        #[must_use]
        pub fn render(&self, frames: usize) -> Option<Vec<f32>> {
            let mixer = self.state.mixer.lock().unwrap_or_else(PoisonError::into_inner).clone()?;
            let mut out = vec![0.0; frames * 2];
            mixer.lock().unwrap_or_else(PoisonError::into_inner).render(&mut out);
            Some(out)
        }
    }

    impl Device for FakeDevice {
        fn open(&mut self, mixer: SharedMixer) -> Result<Box<dyn Stream>, DeviceError> {
            self.state.attempts.fetch_add(1, Ordering::Relaxed);
            if self.state.fail.load(Ordering::Relaxed) {
                return Err(DeviceError("no device".into()));
            }
            self.state.opens.fetch_add(1, Ordering::Relaxed);
            // A new stream starts alive; `lose` flips the flag it shares.
            self.state.lost.store(false, Ordering::Relaxed);
            *self.state.mixer.lock().unwrap_or_else(PoisonError::into_inner) = Some(mixer);
            Ok(Box::new(FakeStream { state: Arc::clone(&self.state) }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mixer_with(samples: Vec<f32>) -> SharedMixer {
        let m = Arc::new(Mutex::new(Mixer::default()));
        m.lock().unwrap().add(1, samples.into(), 1.0);
        m
    }

    #[test]
    fn ap_snd_07_the_adapter_passes_44100_stereo_straight_through() {
        let src: Vec<f32> = (0..16).map(|i| i as f32 * 0.01).collect();
        let mut a = Adapter::new(mixer_with(src.clone()), 2, 44_100);
        let mut out = vec![0.0; 16];
        a.fill(&mut out);
        // The first frame is the interpolation seed (silence); the rest follow one frame behind.
        assert_eq!(&out[2..8], &src[..6]);
    }

    #[test]
    fn ap_snd_07_the_adapter_maps_to_mono_and_surround_layouts() {
        let mut mono = Adapter::new(mixer_with(vec![0.2; 64]), 1, 44_100);
        let mut out = vec![9.0; 8];
        mono.fill(&mut out);
        assert!((out[4] - 0.2).abs() < 1e-6);
        let mut six = Adapter::new(mixer_with(vec![0.2; 64]), 6, 44_100);
        let mut out = vec![9.0; 12];
        six.fill(&mut out);
        assert_eq!(&out[8..12], &[0.0; 4]);
    }

    #[test]
    fn ap_snd_07_the_adapter_resamples_to_the_device_rate() {
        // 44.1 kHz in, 88.2 kHz out: twice the frames for the same sound.
        let mut a = Adapter::new(mixer_with(vec![0.5; 2000]), 2, 88_200);
        let mut out = vec![0.0; 1000];
        a.fill(&mut out);
        assert!(out[200..].iter().all(|s| (s - 0.5).abs() < 1e-6));
    }
}
