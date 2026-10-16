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

/// A sound variant ready to play: the file on disk and its linear volume range (0..1).
#[derive(Clone, Debug, PartialEq)]
pub struct SoundVariant {
    /// The raw file.
    pub path: PathBuf,
    /// Quietest volume.
    pub volume_min: f32,
    /// Loudest volume.
    pub volume_max: f32,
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
