//! Apex's sound: what plays when a notetrack marker is passed, and the one output everything plays through.
//!
//! * [`timeline`]: the trigger rules (AP-SND-01 to AP-SND-04), pure, tested against goldens from the C#.
//! * [`aliases`]: the soundalias CSV index and a marker's sound state (AP-SND-05, AP-SND-06).
//! * [`decode`], [`cache`], [`mixer`], [`softclip`]: WAV to stereo 44.1 kHz float, the LRU of decoded sounds, the mix
//!   and its soft clip (AP-SND-08, AP-SND-09, AP-SND-12).
//! * [`device`], [`output`]: the one shared output over a device trait (WASAPI through `cpal`; a fake for tests)
//!   (AP-SND-07, AP-SND-10, AP-SND-11, AP-SND-13).
//! * [`marker`], [`notes`]: the marker model, the GDT notetrack layout and the action picker's groups (AP-NOTE).
//! * [`stock`]: playing a stock sound's exported wav (AP-SND-21).

pub mod aliases;
pub mod cache;
pub mod decode;
pub mod device;
pub mod marker;
pub mod mixer;
pub mod notes;
pub mod output;
pub mod softclip;
pub mod stock;
pub mod timeline;

pub use aliases::{SoundAliasIndex, SoundResolution};
pub use marker::{MAX_START_DELAY_MS, NotetrackMarker, NotetrackSource, PITCH_LIMIT_CENTS, SoundState, SoundVariant};
pub use output::{NotetrackAudio, SoundHandle, SoundOutput, SoundPlay, tag_of};
pub use timeline::{Chooser, NotetrackTimeline, SeededChooser, SoundOutcome, SoundStarted, TriggerState, marker_key};
