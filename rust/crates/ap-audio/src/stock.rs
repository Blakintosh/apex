//! Hearing a stock sound (C# `StockSoundPreview`, AP-SND-21): the stock helper writes one variant to a temp wav and the
//! app's one sound output plays it at full volume, stopping anything this preview was already playing. A variant
//! exported once is kept for the session, so playing it again starts at once. The output cuts a sound at 20 s.
//!
//! The export itself (`sound_export` through the helper) belongs to `ap-stock`; this is the playing, the file naming
//! and the temp folder. 0.4.4 gave this its own output device; it takes a handle on the shared one now.

use std::path::{Path, PathBuf};

use crate::decode::MAX_SECONDS;
use crate::output::NotetrackAudio;

/// The longest the output plays one sound (it decodes no more than this).
pub const MAX_PLAY_SECONDS: u32 = MAX_SECONDS;

/// A wav no bigger than its 44-byte header holds no sound, so an export that small is done again.
const WAV_HEADER_BYTES: u64 = 44;

/// The folder a session exports to: `<temp>/apex-stock-sounds/<pid>`.
#[must_use]
pub fn session_folder(temp: &Path, pid: u32) -> PathBuf {
    temp.join("apex-stock-sounds").join(pid.to_string())
}

/// The file a variant is exported to: `<name>_<zone>_<variant>.wav`, with `name` and `zone` already made safe for a
/// file name (zone `any` when the sound has none).
#[must_use]
pub fn export_file_name(safe_name: &str, safe_zone: &str, variant: u32) -> String {
    format!("{safe_name}_{safe_zone}_{variant}.wav")
}

/// True when `path` is an earlier export that can be played again.
#[must_use]
pub fn already_exported(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() > WAV_HEADER_BYTES)
}

/// The stock sound preview's player.
pub struct StockSoundPreview {
    audio: Box<dyn NotetrackAudio>,
    folder: PathBuf,
}

impl StockSoundPreview {
    /// A preview playing through `audio`, exporting into `folder`.
    #[must_use]
    pub fn new(audio: Box<dyn NotetrackAudio>, folder: PathBuf) -> Self {
        Self { audio, folder }
    }

    /// The export folder (created by the caller when it exports).
    #[must_use]
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Starts a file playing, stopping any other this preview started first. Returns at once.
    pub fn play(&self, path: &Path) {
        self.audio.stop_all();
        self.audio.play(path, 1.0);
    }

    /// Stops what this preview is playing.
    pub fn stop(&self) {
        self.audio.stop_all();
    }

    /// Stops and deletes the export folder. A file the output still holds is left for the system's temp cleaning.
    pub fn close(&self) {
        self.audio.stop_all();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

impl Drop for StockSoundPreview {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<Vec<String>>>);

    impl NotetrackAudio for Log {
        fn play(&self, path: &Path, volume: f32) {
            self.0.lock().unwrap().push(format!("play {} {volume}", path.display()));
        }

        fn stop_all(&self) {
            self.0.lock().unwrap().push("stop".into());
        }
    }

    #[test]
    fn ap_snd_21_play_stops_the_previous_sound_and_plays_at_full_volume() {
        let log = Log::default();
        let preview = StockSoundPreview::new(Box::new(log.clone()), PathBuf::from("nowhere"));
        preview.play(Path::new("a.wav"));
        preview.stop();
        let calls = log.0.lock().unwrap().clone();
        assert_eq!(calls[..3], ["stop", "play a.wav 1", "stop"]);
    }

    #[test]
    fn ap_snd_21_names_and_reuse_of_exports() {
        assert_eq!(export_file_name("wpn_fire", "any", 2), "wpn_fire_any_2.wav");
        assert_eq!(session_folder(Path::new("t"), 7), Path::new("t").join("apex-stock-sounds").join("7"));
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.wav");
        std::fs::write(&p, [0_u8; 44]).unwrap();
        assert!(!already_exported(&p));
        std::fs::write(&p, [0_u8; 45]).unwrap();
        assert!(already_exported(&p));
        assert!(!already_exported(&dir.path().join("missing.wav")));
    }

    #[test]
    fn ap_snd_21_closing_deletes_the_temp_folder() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("apex-stock-sounds").join("1");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("a.wav"), b"x").unwrap();
        {
            let _preview = StockSoundPreview::new(Box::new(Log::default()), folder.clone());
        }
        assert!(!folder.exists());
    }
}
