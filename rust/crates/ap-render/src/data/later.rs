//! Image conversions done behind a provisional image (`DataOptions::provisional_images`): the preview has an
//! uncompressed version to show, and the real conversion (the block encoder, seconds for a large colour map) runs
//! here, one image at a time on a thread of its own, into Apex's cache for the next load to find.
//!
//! One at a time because the install's encoder runs its BC7 rows one at a time whoever calls it (`crate::ispc`): more
//! threads would only wait on each other, and on the worker pool every preview's preparation runs on.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};

use ap_render_data::conversion::{ApexToolsGfxCache, ConversionLog};
use ap_render_data::conversion::images::{self as conv, ImageConversionSettings, IspcCompressor, IspcFormat};
use ap_render_data::io::{DataError, DataResult};

use super::ispc::IspcDll;

/// The largest side of a provisional image's top level: above it one more level is left off (a 4096 x 4096 colour
/// map would be 85 MB uncompressed).
pub(super) const MAX_SIDE: usize = 2048;

/// One image to convert into the cache.
pub(super) struct Job {
    pub(super) cache_file: PathBuf,
    pub(super) label: String,
    pub(super) source: PathBuf,
    pub(super) settings: ImageConversionSettings,
    /// The policy re-converts even when the cache has the file.
    pub(super) reconvert: bool,
}

type Converter = Arc<OnceLock<Result<IspcDll, String>>>;

struct Shared {
    cache: Arc<ApexToolsGfxCache>,
    ispc: Converter,
    install_root: PathBuf,
    /// Cache files waiting or being converted, by folded path: a second ask for one doesn't queue it again.
    pending: Mutex<HashSet<String>>,
    /// Told each time one leaves `pending`.
    left: Condvar,
    /// A cache file was written since [`Later::take_converted`] last asked.
    converted: AtomicBool,
    /// How many provisional images have been handed out.
    made: AtomicU64,
}

/// The queue and its worker (started with the first job).
pub(super) struct Later {
    shared: Arc<Shared>,
    queue: Mutex<Option<Sender<Job>>>,
}

/// The install's converter for the worker: loaded on the first level that needs it, as the foreground's is.
struct Dll<'a>(&'a Shared);

impl IspcCompressor for Dll<'_> {
    fn compress(&self, format: IspcFormat, src: &[u8], width: usize, height: usize, bytes_per_pixel: usize, dst: &mut [u8]) -> DataResult<()> {
        let loaded = self.0.ispc.get_or_init(|| IspcDll::load(&self.0.install_root).map_err(|e| e.to_string()));
        match loaded {
            Ok(dll) => dll.compress(format, src, width, height, bytes_per_pixel, dst),
            Err(reason) => Err(DataError::Unsupported(reason.clone())),
        }
    }
}

impl Later {
    pub(super) fn new(cache: Arc<ApexToolsGfxCache>, ispc: Converter, install_root: PathBuf) -> Later {
        let shared = Shared { cache, ispc, install_root, pending: Mutex::new(HashSet::new()), left: Condvar::new(), converted: AtomicBool::new(false), made: AtomicU64::new(0) };
        Later { shared: Arc::new(shared), queue: Mutex::new(None) }
    }

    /// Queues `job` unless its cache file is queued already. A worker that can't be started drops the job: the image
    /// stays provisional and converts the next time it is asked for.
    pub(super) fn convert(&self, job: Job) {
        self.shared.made.fetch_add(1, Ordering::AcqRel);
        let key = job.cache_file.to_string_lossy().to_lowercase();
        if !self.shared.pending.lock().unwrap_or_else(PoisonError::into_inner).insert(key.clone()) {
            return;
        }
        let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        if queue.is_none() {
            let (tx, rx) = channel::<Job>();
            let shared = self.shared.clone();
            let started = std::thread::Builder::new().name("apex-image-convert".into()).spawn(move || {
                for job in rx {
                    let key = job.cache_file.to_string_lossy().to_lowercase();
                    // A panic in one conversion must not end the worker (or the process): the image stays provisional.
                    let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let dll = Dll(&shared);
                        let convert = || conv::convert_face(&job.source, &job.settings, 0, &dll);
                        shared.cache.get_or_convert(&job.cache_file, &job.label, convert, job.reconvert, &ConversionLog::new()).is_ok()
                    }));
                    if done.unwrap_or(false) {
                        shared.converted.store(true, Ordering::Release);
                    }
                    shared.pending.lock().unwrap_or_else(PoisonError::into_inner).remove(&key);
                    shared.left.notify_all();
                }
            });
            if started.is_ok() {
                *queue = Some(tx);
            }
        }
        let sent = queue.as_ref().is_some_and(|tx| tx.send(job).is_ok());
        if !sent {
            self.shared.pending.lock().unwrap_or_else(PoisonError::into_inner).remove(&key);
        }
    }

    /// How many provisional images have been handed out so far.
    pub(super) fn made(&self) -> u64 {
        self.shared.made.load(Ordering::Acquire)
    }

    /// Waits until nothing is waiting or being converted, `limit` at most; whether that came.
    pub(super) fn wait_idle(&self, limit: std::time::Duration) -> bool {
        let pending = self.shared.pending.lock().unwrap_or_else(PoisonError::into_inner);
        let (pending, _) = self.shared.left.wait_timeout_while(pending, limit, |p| !p.is_empty()).unwrap_or_else(PoisonError::into_inner);
        pending.is_empty()
    }

    /// Whether a cache file was written since the last ask.
    pub(super) fn take_converted(&self) -> bool {
        self.shared.converted.swap(false, Ordering::AcqRel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ap_render_data::conversion::images::{ImageConversionSettings, UNCOMPRESSED};

    /// A square opaque image with gradients, as a 24-bit bitmap under a `.png` name: the decoder picks its reader by
    /// the name and the system's imaging component reads the file by what it holds.
    fn image_file(dir: &std::path::Path, name: &str, side: u16) -> PathBuf {
        let side = u32::from(side);
        let row = (side * 3).div_ceil(4) * 4;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"BM");
        bytes.extend_from_slice(&(54 + row * side).to_le_bytes());
        bytes.extend_from_slice(&[0; 4]);
        bytes.extend_from_slice(&54u32.to_le_bytes());
        bytes.extend_from_slice(&40u32.to_le_bytes());
        bytes.extend_from_slice(&side.to_le_bytes());
        bytes.extend_from_slice(&side.to_le_bytes());
        bytes.extend_from_slice(&[1, 0, 24, 0]);
        bytes.extend_from_slice(&[0; 24]);
        for y in 0..side {
            let start = bytes.len();
            for x in 0..side {
                bytes.extend_from_slice(&[(x * 3) as u8, (y * 5) as u8, (x ^ y) as u8]);
            }
            bytes.resize(start + row as usize, 0);
        }
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn levels(payload: &[u8]) -> (u32, Vec<(u32, u32)>) {
        let word = |at: usize| u32::from_le_bytes(payload[at..at + 4].try_into().unwrap());
        let (dxgi, count) = (word(0), word(8));
        let mut at = 12;
        let mut out = Vec::new();
        for _ in 0..count {
            let (w, h, bpp) = (word(at), word(at + 4), word(at + 8));
            out.push((w, h));
            at += 12 + (w as usize * h as usize * bpp as usize).div_ceil(8);
        }
        (dxgi, out)
    }

    #[test]
    fn a_provisional_image_is_the_uncompressed_conversion_with_its_top_level_capped() {
        let dir = tempfile::tempdir().unwrap();
        let source = image_file(dir.path(), "c.png", 64);
        let settings = ImageConversionSettings::default();
        // Under the cap: exactly what converting with compression off gives.
        let provisional = conv::convert_face_provisional(&source, &settings, 2048).unwrap();
        let uncompressed = conv::convert_face(&source, &ImageConversionSettings { compression: UNCOMPRESSED, ..settings }, 0, &conv::NoIspc).unwrap();
        assert!(provisional == uncompressed);
        let (dxgi, sizes) = levels(&provisional);
        assert_eq!(dxgi, 29, "a colour map is sRGB RGBA8 uncompressed");
        assert_eq!(sizes.first(), Some(&(64, 64)));
        assert_eq!(sizes.last(), Some(&(1, 1)));
        // Over it: the levels above the cap are left off.
        let (_, capped) = levels(&conv::convert_face_provisional(&source, &settings, 16).unwrap());
        assert_eq!(capped.first(), Some(&(16, 16)));
        // The real conversion of the same image needs the encoder; the provisional one never does.
        assert!(conv::convert_face(&source, &settings, 0, &conv::NoIspc).is_err());
    }

    #[test]
    fn a_queued_image_is_converted_into_the_cache_once_and_said_so() {
        let dir = tempfile::tempdir().unwrap();
        let source = image_file(dir.path(), "c.png", 16);
        let cache = Arc::new(ApexToolsGfxCache::new(dir.path().join("cache")));
        let later = Later::new(cache, Arc::default(), dir.path().to_path_buf());
        // Uncompressed settings, so the worker needs no encoder DLL.
        let settings = ImageConversionSettings { compression: UNCOMPRESSED, ..ImageConversionSettings::default() };
        let cache_file = dir.path().join("cache").join("images").join("c.lz4");
        let job = || Job { cache_file: cache_file.clone(), label: "c".into(), source: source.clone(), settings, reconvert: false };
        assert!(later.made() == 0 && !later.take_converted());
        later.convert(job());
        later.convert(job());
        assert_eq!(later.made(), 2, "each provisional image handed out counts");
        assert!(later.wait_idle(std::time::Duration::from_secs(20)), "the worker never finished");
        assert!(std::fs::metadata(&cache_file).is_ok_and(|m| m.len() > 4));
        assert!(later.take_converted());
        assert!(!later.take_converted(), "said once");
    }
}
