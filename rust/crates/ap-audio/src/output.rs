//! The one sound output of the app (C# `NAudioNotetrackAudio`, AP-SND-07, AP-SND-10, AP-SND-11, AP-SND-13).
//!
//! 0.4.4 opened one device per user of sound: the notetrack timeline and the stock sound preview each built their own
//! WASAPI stream. Here a [`SoundOutput`] owns the device, the worker and the cache, and each user takes a
//! [`SoundHandle`] from it; a handle's `stop_all` silences only its own sounds. The device opens on the first sound
//! (never for an anim that plays none) and closes when the last clone of the output and its handles are gone.
//!
//! `play` and `stop_all` return at once: decoding and the device live on one serial worker, and a `stop_all` drops
//! the plays still queued behind it (a per-handle generation, checked under the same lock that adds the sound).
//!
//! A [`SoundPlay`] carries the whole description (volume, pitch as a rate, start delay, loop, alias tag). The delay
//! is counted from the moment `play_sound` is called, so time spent decoding is taken off it; it then runs in the
//! mixer, in output frames, where `stop_all`, `stop_tag` and `cancel_pending` reach it. Nothing sleeps or waits on a
//! timer.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use crate::cache::{DecodedSoundCache, Samples};
use crate::decode::{DecodeError, MIX_RATE, decode_file};
use crate::device::{Device, SharedMixer, Stream, SystemDevice};
use crate::mixer::{Mixer, OwnerId, VoiceSpec};

/// Cache bounds (AP-SND-09).
pub const CACHE_BUDGET_BYTES: u64 = 96 * 1024 * 1024;
/// Cache bounds (AP-SND-09).
pub const CACHE_MAX_ENTRIES: usize = 512;
/// A device that can't be opened isn't tried again for this long (AP-SND-11).
pub const DEVICE_RETRY: Duration = Duration::from_secs(5);

/// One sound to play, as the timeline resolved it.
#[derive(Clone, Debug, PartialEq)]
pub struct SoundPlay {
    /// The raw file.
    pub path: PathBuf,
    /// Linear gain (0..1).
    pub volume: f32,
    /// Playback rate from the pitch shift (1 as recorded, 2 an octave up).
    pub rate: f32,
    /// Wait this long after the call before it starts.
    pub delay: Duration,
    /// Sustain until stopped (only during playback; an audition or a step plays it once).
    pub looping: bool,
    /// The alias it plays for ([`tag_of`]), so a stop action finds it; 0 for none.
    pub tag: u64,
}

impl SoundPlay {
    /// `path` once at `volume`, nothing else applied.
    #[must_use]
    pub fn once(path: &Path, volume: f32) -> Self {
        Self { path: path.to_path_buf(), volume, rate: 1.0, delay: Duration::ZERO, looping: false, tag: 0 }
    }
}

/// The tag of an alias (case-insensitive, never 0): what [`SoundPlay::tag`] and [`NotetrackAudio::stop_tag`] use.
#[must_use]
pub fn tag_of(alias: &str) -> u64 {
    let mut h: u64 = 0xCBF2_9CE4_8422_2325;
    for b in alias.trim().bytes() {
        h ^= u64::from(b.to_ascii_lowercase());
        h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
    h.max(1)
}

/// Where notetrack sounds go. Every method must return at once; decoding and the device live elsewhere.
pub trait NotetrackAudio {
    /// Plays `path` once at `volume` (0..1), mixed over anything already playing.
    fn play(&self, path: &Path, volume: f32);
    /// Silences everything this user started that is playing or about to play.
    fn stop_all(&self);
    /// Plays a resolved sound. An output that only knows `play` (a test double) hears it at once, unpitched, once.
    fn play_sound(&self, sound: &SoundPlay) {
        self.play(&sound.path, sound.volume);
    }
    /// Silences this user's sounds of one alias tag, playing, delayed or still queued.
    fn stop_tag(&self, _tag: u64) {}
    /// A seek: drops this user's sounds still waiting on their start delay, and its loops. One-shots already
    /// sounding play out.
    fn cancel_pending(&self) {}
}

type Listener = Arc<dyn Fn(&Path) + Send + Sync>;

/// Everything the front end and the worker both touch.
struct Shared {
    mixer: SharedMixer,
    /// Per owner: bumped by `stop_all`; a queued play carries the value it was queued at.
    generations: Mutex<HashMap<OwnerId, u64>>,
    listeners: Mutex<HashMap<OwnerId, Listener>>,
}

enum Command {
    Play { owner: OwnerId, generation: u64, sound: SoundPlay, queued: Instant },
    StopTag { owner: OwnerId, tag: u64 },
    CancelPending { owner: OwnerId },
    Flush(Sender<()>),
    Shutdown,
}

struct Core {
    tx: Sender<Command>,
    shared: Arc<Shared>,
    next_owner: AtomicU64,
    join: Mutex<Option<JoinHandle<()>>>,
}

impl Drop for Core {
    fn drop(&mut self) {
        // Closing the device can take a few milliseconds: on the worker, after anything queued.
        let _ = self.tx.send(Command::Shutdown);
        if let Some(join) = self.join.lock().unwrap_or_else(PoisonError::into_inner).take() {
            let _ = join.join();
        }
    }
}

/// The app's sound output. Cloning shares it.
#[derive(Clone)]
pub struct SoundOutput {
    core: Arc<Core>,
}

impl SoundOutput {
    /// An output on the system's default device (opened on the first sound).
    #[must_use]
    pub fn system() -> Self {
        Self::with_device(SystemDevice)
    }

    /// An output on `device`.
    #[must_use]
    pub fn with_device(device: impl Device + 'static) -> Self {
        Self::with_retry(device, DEVICE_RETRY)
    }

    /// An output that waits `retry` before trying a device that failed to open again.
    #[must_use]
    pub fn with_retry(device: impl Device + 'static, retry: Duration) -> Self {
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            mixer: Arc::new(Mutex::new(Mixer::default())),
            generations: Mutex::new(HashMap::new()),
            listeners: Mutex::new(HashMap::new()),
        });
        // The worker is built on its own thread: a device's stream may not be sent between threads.
        let (worker_shared, mixer) = (Arc::clone(&shared), Arc::clone(&shared.mixer));
        let device: Box<dyn Device> = Box::new(device);
        let join = std::thread::Builder::new()
            .name("apex-audio".into())
            .spawn(move || {
                Worker {
                    rx,
                    shared: worker_shared,
                    slot: DeviceSlot::new(device, mixer, retry),
                    cache: DecodedSoundCache::new(CACHE_BUDGET_BYTES, CACHE_MAX_ENTRIES),
                    failed: HashMap::new(),
                }
                .run();
            })
            .ok();
        Self { core: Arc::new(Core { tx, shared, next_owner: AtomicU64::new(1), join: Mutex::new(join) }) }
    }

    /// A new user of the output. Each handle stops only its own sounds.
    #[must_use]
    pub fn handle(&self) -> SoundHandle {
        let owner = self.core.next_owner.fetch_add(1, Ordering::Relaxed);
        SoundHandle { core: Arc::clone(&self.core), owner }
    }

    /// Waits until the worker has done everything queued so far.
    pub fn flush(&self) {
        let (tx, rx) = mpsc::channel();
        if self.core.tx.send(Command::Flush(tx)).is_ok() {
            let _ = rx.recv();
        }
    }
}

/// One user's view of the [`SoundOutput`].
pub struct SoundHandle {
    core: Arc<Core>,
    owner: OwnerId,
}

impl SoundHandle {
    /// Called (on the worker) each time a play finds a file the decoder can't read: the timeline drops that variant.
    /// A file that failed is reported again on the next play until it changes (AP-SND-10).
    pub fn on_undecodable(&self, listener: impl Fn(&Path) + Send + Sync + 'static) {
        self.core
            .shared
            .listeners
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(self.owner, Arc::new(listener));
    }

    /// Waits until the worker has done everything queued so far (tests, and a shutdown that wants silence first).
    pub fn flush(&self) {
        let (tx, rx) = mpsc::channel();
        if self.core.tx.send(Command::Flush(tx)).is_ok() {
            let _ = rx.recv();
        }
    }

    fn generation(&self) -> u64 {
        self.core
            .shared
            .generations
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&self.owner)
            .copied()
            .unwrap_or(0)
    }
}

impl NotetrackAudio for SoundHandle {
    fn play(&self, path: &Path, volume: f32) {
        self.play_sound(&SoundPlay::once(path, volume));
    }

    fn play_sound(&self, sound: &SoundPlay) {
        let _ = self.core.tx.send(Command::Play {
            owner: self.owner,
            generation: self.generation(),
            sound: sound.clone(),
            queued: Instant::now(),
        });
    }

    fn stop_tag(&self, tag: u64) {
        // Now for what is sounding, and again on the worker after the plays queued before this call.
        self.core.shared.mixer.lock().unwrap_or_else(PoisonError::into_inner).stop_tag(self.owner, tag);
        let _ = self.core.tx.send(Command::StopTag { owner: self.owner, tag });
    }

    fn cancel_pending(&self) {
        self.core.shared.mixer.lock().unwrap_or_else(PoisonError::into_inner).cancel_pending(self.owner);
        let _ = self.core.tx.send(Command::CancelPending { owner: self.owner });
    }

    fn stop_all(&self) {
        let shared = &self.core.shared;
        let mut generations = shared.generations.lock().unwrap_or_else(PoisonError::into_inner);
        *generations.entry(self.owner).or_insert(0) += 1;
        shared.mixer.lock().unwrap_or_else(PoisonError::into_inner).stop_owner(self.owner);
    }
}

impl Drop for SoundHandle {
    fn drop(&mut self) {
        self.stop_all();
        let shared = &self.core.shared;
        shared.listeners.lock().unwrap_or_else(PoisonError::into_inner).remove(&self.owner);
        shared.generations.lock().unwrap_or_else(PoisonError::into_inner).remove(&self.owner);
    }
}

/// The device and its back-off: opened when a sound needs it, reopened after it is lost, left alone for `retry`
/// after a failed open.
pub struct DeviceSlot {
    device: Box<dyn Device>,
    mixer: SharedMixer,
    stream: Option<Box<dyn Stream>>,
    failed_at: Option<Instant>,
    retry: Duration,
}

impl DeviceSlot {
    /// A closed slot.
    #[must_use]
    pub fn new(device: Box<dyn Device>, mixer: SharedMixer, retry: Duration) -> Self {
        Self { device, mixer, stream: None, failed_at: None, retry }
    }

    /// True when a stream is open (opening one if needed and allowed at `now`).
    pub fn ensure(&mut self, now: Instant) -> bool {
        if let Some(stream) = &self.stream {
            if !stream.is_lost() {
                return true;
            }
            // Unplugged or the default changed: close it; what was playing on it is gone.
            self.stream = None;
            self.mixer.lock().unwrap_or_else(PoisonError::into_inner).clear();
        }
        if self.failed_at.is_some_and(|t| now.saturating_duration_since(t) < self.retry) {
            return false;
        }
        match self.device.open(Arc::clone(&self.mixer)) {
            Ok(stream) => {
                self.stream = Some(stream);
                self.failed_at = None;
                true
            }
            Err(_) => {
                self.failed_at = Some(now);
                false
            }
        }
    }

    /// Closes the stream.
    pub fn close(&mut self) {
        self.stream = None;
        self.mixer.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }
}

/// The mixer's view of a play, `elapsed` after it was asked for (taken off its start delay).
fn voice_spec(sound: &SoundPlay, elapsed: Duration) -> VoiceSpec {
    let wait = sound.delay.saturating_sub(elapsed);
    VoiceSpec {
        volume: sound.volume,
        rate: f64::from(sound.rate),
        delay_frames: (wait.as_secs_f64() * f64::from(MIX_RATE)).round() as usize,
        looping: sound.looping,
        tag: sound.tag,
    }
}

type Stamp = (u64, Option<SystemTime>);

fn stamp_of(path: &Path) -> Stamp {
    std::fs::metadata(path).map(|m| (m.len(), m.modified().ok())).unwrap_or((0, None))
}

struct Worker {
    rx: Receiver<Command>,
    shared: Arc<Shared>,
    slot: DeviceSlot,
    cache: DecodedSoundCache,
    /// When each file that failed to decode was last seen failing (size, write time).
    failed: HashMap<String, Stamp>,
}

impl Worker {
    fn run(mut self) {
        while let Ok(command) = self.rx.recv() {
            match command {
                Command::Play { owner, generation, sound, queued } => self.start(owner, generation, &sound, queued),
                Command::StopTag { owner, tag } => {
                    self.shared.mixer.lock().unwrap_or_else(PoisonError::into_inner).stop_tag(owner, tag);
                }
                Command::CancelPending { owner } => {
                    self.shared.mixer.lock().unwrap_or_else(PoisonError::into_inner).cancel_pending(owner);
                }
                Command::Flush(done) => {
                    let _ = done.send(());
                }
                Command::Shutdown => break,
            }
        }
        self.slot.close();
    }

    fn current(&self, owner: OwnerId, generation: u64) -> bool {
        self.shared.generations.lock().unwrap_or_else(PoisonError::into_inner).get(&owner).copied().unwrap_or(0)
            == generation
    }

    fn start(&mut self, owner: OwnerId, generation: u64, sound: &SoundPlay, queued: Instant) {
        if !self.current(owner, generation) {
            return; // a stop_all came after this play was queued
        }
        let Some(samples) = self.decoded(owner, &sound.path) else { return };
        if !self.current(owner, generation) {
            return;
        }
        if !self.slot.ensure(Instant::now()) {
            return;
        }
        // Checked under the lock stop_all takes, so a stop can't slip between the check and the add.
        let generations = self.shared.generations.lock().unwrap_or_else(PoisonError::into_inner);
        if generations.get(&owner).copied().unwrap_or(0) == generation {
            let spec = voice_spec(sound, queued.elapsed());
            self.shared.mixer.lock().unwrap_or_else(PoisonError::into_inner).add_voice(owner, samples, spec);
        }
    }

    fn report(&self, owner: OwnerId, path: &Path) {
        let listener = self.shared.listeners.lock().unwrap_or_else(PoisonError::into_inner).get(&owner).cloned();
        if let Some(listener) = listener {
            listener(path);
        }
    }

    fn decoded(&mut self, owner: OwnerId, path: &Path) -> Option<Samples> {
        let key = path.to_string_lossy().into_owned();
        // A file that failed is tried again once it changes (re-exported); until then it is reported again, so a
        // timeline built since still hears that it is silent.
        if let Some(cached) = self.cache.get(&key) {
            if cached.is_some() {
                return cached;
            }
            if self.failed.get(&key.to_lowercase()) == Some(&stamp_of(path)) {
                self.report(owner, path);
                return None;
            }
        }
        let samples = match decode_file(path) {
            Ok(samples) => Some(samples),
            Err(DecodeError::Transient(_)) => return None, // locked or briefly missing: try again next time
            Err(DecodeError::Undecodable(_)) => None,
        };
        self.cache.add(&key, samples.clone());
        if samples.is_none() {
            if self.failed.len() >= CACHE_MAX_ENTRIES {
                self.failed.clear();
            }
            self.failed.insert(key.to_lowercase(), stamp_of(path));
            self.report(owner, path);
        } else {
            self.failed.remove(&key.to_lowercase());
        }
        samples
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;
    use std::sync::atomic::AtomicUsize;

    use super::*;
    use crate::device::fake::FakeDevice;

    fn write_wav(path: &Path, samples: &[i16]) {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 44_100,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for s in samples {
            w.write_sample(*s).unwrap();
        }
        w.finalize().unwrap();
    }

    fn setup() -> (tempfile::TempDir, FakeDevice, SoundOutput) {
        let dir = tempfile::tempdir().unwrap();
        let device = FakeDevice::new();
        let output = SoundOutput::with_device(device.clone());
        (dir, device, output)
    }

    #[test]
    fn ap_snd_07_the_device_opens_on_the_first_sound_not_before() {
        let (dir, device, output) = setup();
        let handle = output.handle();
        handle.flush();
        assert_eq!(device.attempts(), 0);
        write_wav(&dir.path().join("a.wav"), &[16384; 100]);
        handle.play(&dir.path().join("a.wav"), 1.0);
        handle.flush();
        assert_eq!(device.opens(), 1);
        let heard = device.render(100).unwrap();
        assert!((heard[0] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn ap_snd_fix_one_output() {
        // 0.4.4 opened a device for the notetrack timeline and another for the stock preview. Both are handles on one
        // output now: one device, both heard, and one's stop leaves the other playing.
        let (dir, device, output) = setup();
        let timeline = output.handle();
        let stock = output.handle();
        write_wav(&dir.path().join("a.wav"), &[8192; 4000]);
        write_wav(&dir.path().join("b.wav"), &[8192; 4000]);
        timeline.play(&dir.path().join("a.wav"), 1.0);
        stock.play(&dir.path().join("b.wav"), 1.0);
        stock.flush();
        assert_eq!(device.opens(), 1);
        assert_eq!(device.attempts(), 1);
        let both = device.render(10).unwrap();
        assert!((both[0] - 0.5).abs() < 1e-6); // 0.25 + 0.25
        stock.stop_all();
        let only_timeline = device.render(10).unwrap();
        assert!((only_timeline[0] - 0.25).abs() < 1e-6);
        // The output closes with its last user.
        drop((timeline, stock, output));
        assert_eq!(device.closes(), 1);
    }

    #[test]
    fn ap_snd_13_stop_all_drops_plays_still_queued() {
        let (dir, device, output) = setup();
        let handle = output.handle();
        write_wav(&dir.path().join("a.wav"), &[8192; 100]);
        // A play queued before the stop carries the old generation, however late the worker gets to it.
        let before = handle.generation();
        handle.stop_all();
        let _ = handle.core.tx.send(Command::Play {
            owner: handle.owner,
            generation: before,
            sound: SoundPlay::once(&dir.path().join("a.wav"), 1.0),
            queued: Instant::now(),
        });
        handle.flush();
        assert_eq!(device.attempts(), 0);
        // A play after the stop is heard.
        handle.play(&dir.path().join("a.wav"), 1.0);
        handle.flush();
        assert_eq!(device.opens(), 1);
    }

    #[test]
    fn a_delayed_sound_waits_its_delay_and_a_seek_or_a_stop_cancels_it_before_it_starts() {
        let (dir, device, output) = setup();
        let handle = output.handle();
        let wav = dir.path().join("a.wav");
        write_wav(&wav, &[16384; 4000]);
        let delayed = SoundPlay { delay: Duration::from_millis(500), ..SoundPlay::once(&wav, 1.0) };
        handle.play_sound(&delayed);
        handle.flush();
        // 500 ms is 22 050 frames; however long the decode took (under 400 ms), the first 2 000 are silent.
        assert!(device.render(2000).unwrap().iter().all(|s| *s == 0.0));
        assert!(device.render(30_000).unwrap().iter().any(|s| s.abs() > 0.1), "then it plays");
        for cancel in ["seek", "tag", "stop"] {
            handle.play_sound(&SoundPlay { tag: 5, ..delayed.clone() });
            handle.flush();
            match cancel {
                "seek" => handle.cancel_pending(),
                "tag" => handle.stop_tag(5),
                _ => handle.stop_all(),
            }
            assert!(device.render(30_000).unwrap().iter().all(|s| *s == 0.0), "{cancel} cancels it");
        }
    }

    #[test]
    fn a_loop_sustains_until_its_alias_is_stopped_and_a_stop_queued_behind_a_play_still_reaches_it() {
        let (dir, device, output) = setup();
        let handle = output.handle();
        let wav = dir.path().join("a.wav");
        write_wav(&wav, &[16384; 100]);
        let tag = tag_of("Loop_A");
        assert_eq!(tag, tag_of(" loop_a "));
        handle.play_sound(&SoundPlay { looping: true, tag, ..SoundPlay::once(&wav, 1.0) });
        // Asked for before the worker has added it: the stop is queued behind the play and still silences it.
        handle.stop_tag(tag);
        handle.flush();
        assert!(device.render(500).unwrap().iter().all(|s| *s == 0.0));
        handle.play_sound(&SoundPlay { looping: true, tag, ..SoundPlay::once(&wav, 1.0) });
        handle.play_sound(&SoundPlay { rate: 2.0, ..SoundPlay::once(&wav, 1.0) });
        handle.flush();
        assert!(device.render(5000).unwrap()[9000..].iter().all(|s| (s - 0.5).abs() < 1e-6), "only the loop is left");
        handle.stop_tag(tag_of("other"));
        assert!(device.render(10).unwrap().iter().all(|s| (s - 0.5).abs() < 1e-6), "another alias's stop leaves it");
        handle.cancel_pending();
        assert!(device.render(10).unwrap().iter().all(|s| *s == 0.0), "a seek ends loops");
    }

    #[test]
    fn ap_snd_10_an_undecodable_file_is_reported_each_play_and_retried_once_it_changes() {
        let (dir, _device, output) = setup();
        let handle = output.handle();
        let reported = Arc::new(AtomicUsize::new(0));
        let r = Arc::clone(&reported);
        handle.on_undecodable(move |_| {
            r.fetch_add(1, Ordering::Relaxed);
        });
        let path = dir.path().join("bad.wav");
        std::fs::File::create(&path).unwrap().write_all(b"not a wav").unwrap();
        handle.play(&path, 1.0);
        handle.play(&path, 1.0);
        handle.flush();
        assert_eq!(reported.load(Ordering::Relaxed), 2);
        // Re-exported: it plays now.
        write_wav(&path, &[8192; 100]);
        handle.play(&path, 1.0);
        handle.flush();
        assert_eq!(reported.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn ap_snd_10_a_missing_file_is_not_cached_and_is_tried_again() {
        let (dir, device, output) = setup();
        let handle = output.handle();
        let reported = Arc::new(AtomicUsize::new(0));
        let r = Arc::clone(&reported);
        handle.on_undecodable(move |_| {
            r.fetch_add(1, Ordering::Relaxed);
        });
        let path = dir.path().join("later.wav");
        handle.play(&path, 1.0);
        handle.flush();
        assert_eq!(reported.load(Ordering::Relaxed), 0);
        write_wav(&path, &[8192; 100]);
        handle.play(&path, 1.0);
        handle.flush();
        assert!(device.render(1).is_some());
        assert_eq!(device.opens(), 1);
    }

    #[test]
    fn ap_snd_11_a_lost_device_is_reopened_on_the_next_sound() {
        let (dir, device, output) = setup();
        let handle = output.handle();
        write_wav(&dir.path().join("a.wav"), &[8192; 100]);
        handle.play(&dir.path().join("a.wav"), 1.0);
        handle.flush();
        assert_eq!(device.opens(), 1);
        device.lose();
        handle.play(&dir.path().join("a.wav"), 1.0);
        handle.flush();
        assert_eq!(device.opens(), 2);
        assert_eq!(device.closes(), 1);
    }

    #[test]
    fn ap_snd_11_a_device_that_cannot_open_is_left_alone_for_the_retry_interval() {
        let device = FakeDevice::new();
        device.set_failing(true);
        let mixer: SharedMixer = Arc::new(Mutex::new(Mixer::default()));
        let mut slot = DeviceSlot::new(Box::new(device.clone()), mixer, Duration::from_secs(5));
        let t0 = Instant::now();
        assert!(!slot.ensure(t0));
        assert!(!slot.ensure(t0 + Duration::from_secs(4)));
        assert_eq!(device.attempts(), 1);
        device.set_failing(false);
        assert!(!slot.ensure(t0 + Duration::from_secs(4)));
        assert!(slot.ensure(t0 + Duration::from_secs(5)));
        assert_eq!(device.attempts(), 2);
    }

    #[test]
    fn ap_snd_03_dropping_the_output_closes_the_device_and_nothing_plays_after() {
        let (dir, device, output) = setup();
        let handle = output.handle();
        write_wav(&dir.path().join("a.wav"), &[8192; 100]);
        handle.play(&dir.path().join("a.wav"), 1.0);
        handle.flush();
        drop(handle);
        drop(output);
        assert_eq!(device.closes(), 1);
    }
}
