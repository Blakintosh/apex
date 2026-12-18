//! A notetrack marker (C# `NotetrackMarker`, AP-NOTE-03, AP-NOTE-04, AP-SND-06): where it comes from, which frame it
//! sits on, and whether its sound can be heard in the preview.

use std::path::PathBuf;

/// Where a marker comes from: the xanim file's own notetracks, or an action in the asset's GDT entry. The order is
/// the timeline's tie-break at one frame (exported first).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum NotetrackSource {
    /// An exported notetrack.
    Export,
    /// A GDT entry's action.
    Gdt,
}

/// Whether a marker's sound can be heard in the preview.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundState {
    /// Not a sound action.
    None,
    /// A sound action whose alias is still being looked up.
    Pending,
    /// The alias resolved to at least one raw file on disk.
    Playable,
    /// No alias of that name in share/raw/sound/aliases (stock sounds ship compiled in the game's banks).
    UnknownAlias,
    /// The alias exists but none of its files is under sound_assets.
    NoRawFile,
    /// Its raw files exist but none can be decoded here (only PCM or float WAV plays in the preview).
    Undecodable,
}

/// A sound variant ready to play: the file on disk and everything the preview applies to it (one alias row, with its
/// template's blanks filled in). The one description behind normal playback, Play around and an audition.
#[derive(Clone, Debug, PartialEq)]
pub struct SoundVariant {
    /// The raw file.
    pub path: PathBuf,
    /// Quietest volume (linear 0..1; the CSV's 0..100).
    pub volume_min: f32,
    /// Loudest volume.
    pub volume_max: f32,
    /// Lowest pitch shift in cents (100 a semitone; the CSV's PitchMin), within ±[`PITCH_LIMIT_CENTS`].
    pub pitch_min: f32,
    /// Highest pitch shift in cents.
    pub pitch_max: f32,
    /// The chance (0..1) that a trigger which picked this variant plays it (the CSV's Probability). Not a selection
    /// weight: see `weight`.
    pub chance: f32,
    /// Relative weight among the alias's variants when one is picked. The CSVs have no such column, so a resolved
    /// row weighs 1 (uniform, as the C# preview picked).
    pub weight: f32,
    /// Milliseconds between the trigger and the sound (the CSV's StartDelay), at most [`MAX_START_DELAY_MS`].
    pub start_delay_ms: u32,
    /// The row loops (Looping = looping): it sustains during playback until stopped.
    pub looping: bool,
    /// What the preview leaves out or approximates for this row, for the diagnostics (empty when nothing).
    pub approximations: Vec<&'static str>,
}

/// The widest pitch shift the preview applies, either way (two octaves); a row beyond it is clamped and flagged.
pub const PITCH_LIMIT_CENTS: f32 = 2400.0;
/// The longest start delay the preview applies; a row beyond it is clamped and flagged.
pub const MAX_START_DELAY_MS: u32 = 10_000;

impl SoundVariant {
    /// A variant of `path` at a volume between `volume_min` and `volume_max`, nothing else applied: no pitch shift,
    /// always plays, weight 1, no delay, no loop.
    #[must_use]
    pub fn new(path: impl Into<PathBuf>, volume_min: f32, volume_max: f32) -> Self {
        Self {
            path: path.into(),
            volume_min,
            volume_max,
            pitch_min: 0.0,
            pitch_max: 0.0,
            chance: 1.0,
            weight: 1.0,
            start_delay_ms: 0,
            looping: false,
            approximations: Vec::new(),
        }
    }

    /// The playback rate for a pitch shift in cents (2^(cents/1200)), the shift clamped to the supported range.
    #[must_use]
    pub fn rate_for_cents(cents: f32) -> f32 {
        2_f32.powf(cents.clamp(-PITCH_LIMIT_CENTS, PITCH_LIMIT_CENTS) / 1200.0)
    }

    /// One line of the settings applied, for the diagnostics ("vol 40–80% · pitch −200..+200 ct · 90% chance · delay
    /// 25 ms · loops"), then what is approximated.
    #[must_use]
    pub fn describe(&self) -> String {
        let pct = |v: f32| (v * 100.0).round() as i32;
        let mut parts = vec![if (self.volume_max - self.volume_min).abs() < 1e-6 {
            format!("vol {}%", pct(self.volume_min))
        } else {
            format!("vol {}\u{2013}{}%", pct(self.volume_min), pct(self.volume_max))
        }];
        if self.pitch_min != 0.0 || self.pitch_max != 0.0 {
            parts.push(format!("pitch {:+}..{:+} ct", self.pitch_min.round() as i32, self.pitch_max.round() as i32));
        }
        if self.chance < 1.0 {
            parts.push(format!("{}% chance", pct(self.chance)));
        }
        if self.start_delay_ms > 0 {
            parts.push(format!("delay {} ms", self.start_delay_ms));
        }
        if self.looping {
            parts.push("loops".to_owned());
        }
        if !self.approximations.is_empty() {
            parts.push(format!("approximate: {}", self.approximations.join(", ")));
        }
        parts.join("  \u{b7}  ")
    }
}

/// One marker on the notetrack timeline. `label` is how APE names it (the export notetrack's name, or the GDT
/// category entry such as "Sound note 2"); `action` and `param` are the GDT action and its first parameter (`None`
/// for export notetracks).
#[derive(Clone, Debug, PartialEq)]
pub struct NotetrackMarker {
    /// The frame it sits on.
    pub frame: i32,
    /// APE's name for it.
    pub label: String,
    /// Where it comes from.
    pub source: NotetrackSource,
    /// The GDT action.
    pub action: Option<String>,
    /// The action's first parameter.
    pub param: Option<String>,
    /// Whether its sound can be heard.
    pub sound_state: SoundState,
    /// The GDT entry's note id (`customnote3`, `fx_startupnote0`…); `None` for an exported notetrack.
    pub id: Option<String>,
    /// The playable variants, when `sound_state` is [`SoundState::Playable`].
    pub variants: Vec<SoundVariant>,
}

impl NotetrackMarker {
    /// A marker with no action, no sound and no variants.
    #[must_use]
    pub fn new(frame: i32, label: impl Into<String>, source: NotetrackSource) -> Self {
        Self {
            frame,
            label: label.into(),
            source,
            action: None,
            param: None,
            sound_state: SoundState::None,
            id: None,
            variants: Vec::new(),
        }
    }

    /// The alias a sound action plays (its first parameter), or `None`.
    #[must_use]
    pub fn sound_alias(&self) -> Option<&str> {
        if self.sound_state == SoundState::None { None } else { self.param.as_deref() }
    }

    /// A sound action of any state.
    #[must_use]
    pub fn is_sound(&self) -> bool {
        self.sound_state != SoundState::None
    }

    /// A sound that can't be heard in the preview (no alias, no raw file, or a file it can't decode).
    #[must_use]
    pub fn is_silent(&self) -> bool {
        matches!(self.sound_state, SoundState::UnknownAlias | SoundState::NoRawFile | SoundState::Undecodable)
    }

    /// The note's one name, wherever Apex shows it: an entry note's action and first parameter ("Sound · wpn_fire",
    /// or just "Show Weapon"). An exported note reads the same way when the game knows its prefix (`sndnt#wpn_raise`
    /// is "Sound · wpn_raise", `rmbnt#…` a Rumble), and by its own name otherwise.
    #[must_use]
    pub fn name(&self) -> String {
        if self.source == NotetrackSource::Export {
            return match export_kind(&self.label) {
                Some(kind) => {
                    let rest = self.label.split_once('#').map_or("", |(_, r)| r);
                    format!("{kind} \u{b7} {rest}")
                }
                None => self.label.clone(),
            };
        }
        let action = self.action.as_deref().unwrap_or(&self.label);
        match self.param.as_deref() {
            Some(p) if !p.is_empty() => format!("{} \u{b7} {p}", self.action.as_deref().unwrap_or("")),
            _ => action.to_owned(),
        }
    }

    /// One line for the hover tip: the name first, then its frame and where it lives, and why a sound is silent.
    #[must_use]
    pub fn describe(&self) -> String {
        let place = if self.source == NotetrackSource::Export { "exported in the xanim" } else { &self.label };
        let why = match self.sound_state {
            SoundState::UnknownAlias => "  \u{b7}  silent: no alias of that name in share/raw/sound/aliases",
            SoundState::NoRawFile => {
                "  \u{b7}  silent: no raw file under sound_assets (it plays from the game's sound banks)"
            }
            SoundState::Undecodable => {
                "  \u{b7}  silent: its raw file can't be decoded here (the preview plays PCM WAV)"
            }
            SoundState::Pending => "  \u{b7}  looking up the alias",
            SoundState::None | SoundState::Playable => "",
        };
        format!("{}  \u{b7}  frame {}  \u{b7}  {place}{why}", self.name(), self.frame)
    }
}

/// The action an exported note's prefix stands for in game (`sndnt#` a Sound, `rmbnt#` a Rumble), or `None`.
#[must_use]
pub fn export_kind(label: &str) -> Option<&'static str> {
    let starts =
        |p: &str| label.len() >= p.len() && label.is_char_boundary(p.len()) && label[..p.len()].eq_ignore_ascii_case(p);
    if starts("sndnt#") {
        Some("Sound")
    } else if starts("rmbnt#") {
        Some("Rumble")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gdt(action: &str, param: Option<&str>) -> NotetrackMarker {
        let mut m = NotetrackMarker::new(3, "Sound note 2", NotetrackSource::Gdt);
        m.action = Some(action.into());
        m.param = param.map(Into::into);
        m
    }

    #[test]
    fn ap_note_04_an_entry_note_is_action_dot_param_or_just_the_action() {
        assert_eq!(gdt("Sound", Some("wpn_fire")).name(), "Sound \u{b7} wpn_fire");
        assert_eq!(gdt("Show Weapon", None).name(), "Show Weapon");
    }

    #[test]
    fn ap_note_04_an_export_reads_by_its_prefix_else_its_own_name() {
        let n = |l: &str| NotetrackMarker::new(1, l, NotetrackSource::Export).name();
        assert_eq!(n("sndnt#wpn_raise"), "Sound \u{b7} wpn_raise");
        assert_eq!(n("SNDNT#x"), "Sound \u{b7} x");
        assert_eq!(n("rmbnt#light"), "Rumble \u{b7} light");
        assert_eq!(n("reload_end"), "reload_end");
    }

    #[test]
    fn a_variant_describes_what_is_applied_and_rates_follow_cents() {
        let mut v = SoundVariant::new("a.wav", 0.4, 0.8);
        assert_eq!(v.describe(), "vol 40\u{2013}80%");
        v.pitch_min = -200.0;
        v.pitch_max = 200.0;
        v.chance = 0.9;
        v.start_delay_ms = 25;
        v.looping = true;
        v.approximations.push("fades not applied");
        assert_eq!(
            v.describe(),
            "vol 40\u{2013}80%  \u{b7}  pitch -200..+200 ct  \u{b7}  90% chance  \u{b7}  delay 25 ms  \u{b7}  loops  \u{b7}  approximate: fades not applied"
        );
        assert!((SoundVariant::rate_for_cents(1200.0) - 2.0).abs() < 1e-6);
        assert!((SoundVariant::rate_for_cents(-1200.0) - 0.5).abs() < 1e-6);
        assert!((SoundVariant::rate_for_cents(0.0) - 1.0).abs() < 1e-6);
        assert!((SoundVariant::rate_for_cents(99_999.0) - 4.0).abs() < 1e-5, "clamped to two octaves");
    }

    #[test]
    fn ap_snd_06_the_tooltip_says_why_a_sound_is_silent() {
        let mut m = gdt("Sound", Some("a"));
        m.sound_state = SoundState::UnknownAlias;
        assert_eq!(
            m.describe(),
            "Sound \u{b7} a  \u{b7}  frame 3  \u{b7}  Sound note 2  \u{b7}  silent: no alias of that name in share/raw/sound/aliases"
        );
        assert!(m.is_silent() && m.is_sound());
        m.sound_state = SoundState::Playable;
        assert!(!m.is_silent());
        assert_eq!(m.sound_alias(), Some("a"));
        let e = NotetrackMarker::new(2, "x", NotetrackSource::Export);
        assert_eq!(e.describe(), "x  \u{b7}  frame 2  \u{b7}  exported in the xanim");
    }
}
