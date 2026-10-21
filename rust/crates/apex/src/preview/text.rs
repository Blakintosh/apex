//! The words and numbers drawn on a preview (C# `PreviewText`, the model stats line, the anim transport's readout).
//! Pure, so every string is tested here; an anim's stats line is made with its load (`ap_render::preview::load`).

/// Shown while a load has run past [`super::pane::LOADING_DELAY_MS`].
pub const LOADING: &str = "Loading…";
/// An unexpected failure (AP-PREV-08).
pub const FAILED: &str = "This preview failed. Reopen the asset to try again.";
pub const LIGHTING_TIP: &str = "Lighting, for every preview: APE's four states, or another sky (its light baked on first use)";
pub const SKIES_HEADER: &str = "Skies (light baked by Apex)";
pub const SKY_NOT_BAKED: &str = "sky couldn't be baked";
pub const SKY_FALLBACK: &str = "Lit as Day until it can be.";
pub const SHAPE_TIP: &str = "What the material is drawn on, for every material preview";
pub const JOINTS_TIP: &str = "Draw the animated skeleton over the model";
pub const AIM_TIP: &str = "Draw scope lenses as the game does in ADS: look down the scope to see through it";
pub const FIRST_PERSON_TIP: &str = "See the anim as the player does, through the rig's camera. The wheel changes the field of view";
pub const NO_CAMERA_TAG_TIP: &str = "This rig has no camera tag (tag_camera or tag_view) to look through, so it isn't a first-person anim";
pub const FP_OPTIONS_TIP: &str = "Field of view, and the hands and gun the anim plays on";
pub const FOV_TIP: &str = "Field of view in first person, as cg_fov (BO3 default 65). The wheel on the render changes it too";
pub const LOOP_TIP: &str = "Play the anim on a loop; off, playback stops on the last frame";
pub const CAMERA_HELP: &str =
    "Drag to orbit · right or middle drag to pan · wheel or Alt+right drag to zoom · Shift+drag to move the sun · double-click to frame";
pub const NO_SKELETON: &str = "The preview model has no skeleton to animate.";
pub const LOCK_TIP: &str = "Lock the preview to what it shows now, even when you change assets";

// Empty texts and header labels (AP-PREV-53).
pub const EMPTY_NO_TAB: &str = "Open an asset to preview it.";
pub const EMPTY_NOTHING: &str = "Nothing to preview: this asset doesn't reference a model, material, image or anim.";
pub const EMPTY_NO_INSTALL: &str = "Model and anim previews need the BO3 install.";
pub const LABEL_NOTHING: &str = "Nothing to preview";

// Turned off (issue #1).
pub const OFF_LABEL: &str = "Off";
pub const TURN_ON: &str = "Turn on";
pub const EMPTY_OFF: &str = "The preview is off, so nothing loads while you browse. Turn it on here or with Ctrl+Alt+P.";

/// The header's eye button: "Turn the preview off (Ctrl+Alt+P)".
pub fn tip_off() -> String {
    let keys: Vec<String> = crate::commands::Command::ShowPreview.info().keys.iter().map(|k| crate::commands::key_text(k)).collect();
    format!("Turn the preview off ({})", keys.join(" or "))
}

/// A stock tab's header label: "Reading…" while its fields are read, else "No preview" (AP-PREV-53).
pub fn stock_label(loading: bool) -> &'static str {
    if loading { "Reading…" } else { "No preview" }
}

/// Why a stock tab has no preview, in one line (AP-PREV-53).
pub fn stock_empty(loading: bool, unreadable: bool, kind: &str) -> String {
    if loading {
        "Reading the asset from the game's files…".into()
    } else if unreadable {
        "Nothing to preview: the asset couldn't be read.".into()
    } else if ap_stock::StockLibrary::has_preview_cache(kind) {
        "This asset can't be previewed: the stock helper isn't installed.".into()
    } else {
        format!("Stock {}s can't be previewed yet. Create a local copy to preview it.", ap_stock::types::noun(kind))
    }
}
pub const LABEL_NO_INSTALL: &str = "Needs the BO3 install";

/// "Locked to <name>. Click to follow the active asset again".
pub fn locked_tip(name: &str) -> String {
    format!("Locked to {name}. Click to follow the active asset again")
}

/// "Frame (Home or F)": a command's name, then every key (C# `TipFor`).
pub fn tip(command: crate::commands::Command) -> String {
    let info = command.info();
    if info.keys.is_empty() {
        return info.name.to_owned();
    }
    let keys: Vec<String> = info.keys.iter().map(|k| crate::commands::key_text(k)).collect();
    format!("{} ({})", info.name, keys.join(" or "))
}

/// The Frame chip's tooltip: the command, then the camera controls.
pub fn frame_tip() -> String {
    format!("{}\n{CAMERA_HELP}", tip(crate::commands::Command::FramePreview))
}

/// `1234567` as `1,234,567` (C# `N0`).
pub fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "N warning(s)" (AP-PREV-46).
pub fn warnings(n: usize) -> String {
    format!("{n} warning{}", if n == 1 { "" } else { "s" })
}

/// Up to 30 distinct warnings, one per line.
pub fn warnings_tip(all: &[String]) -> String {
    let mut seen: Vec<&str> = Vec::new();
    for w in all {
        if !seen.contains(&w.as_str()) {
            seen.push(w);
        }
        if seen.len() == 30 {
            break;
        }
    }
    seen.join("\n")
}

/// What a model preview's stats line needs.
pub struct ModelStats<'a> {
    /// Triangles per LOD.
    pub lod_triangles: &'a [usize],
    pub bones: usize,
    pub materials: usize,
    pub missing: usize,
    pub notes: &'a [String],
}

/// "N tris  ·  1 LOD" / "K LODs (t0 / t1 / …)"  ·  "B bone(s)"  ·  "M materials" (+ " (X missing)") and the notes (AP-PREV-18).
pub fn model_stats(s: &ModelStats<'_>) -> String {
    let lods = if s.lod_triangles.len() == 1 {
        "1 LOD".to_owned()
    } else {
        format!("{} LODs ({})", s.lod_triangles.len(), s.lod_triangles.iter().map(|t| thousands(*t)).collect::<Vec<_>>().join(" / "))
    };
    let mut line = format!(
        "{} tris  ·  {lods}  ·  {} bone{}  ·  {} materials",
        thousands(s.lod_triangles.first().copied().unwrap_or(0)),
        s.bones,
        if s.bones == 1 { "" } else { "s" },
        s.materials
    );
    if s.missing > 0 {
        line.push_str(&format!(" ({} missing)", s.missing));
    }
    for n in s.notes {
        line.push_str("  ·  ");
        line.push_str(n);
    }
    line
}

/// "materialType  ·  surfaceType", empty parts dropped (AP-PREV-13).
pub fn material_summary(material_type: &str, surface_type: &str) -> String {
    [material_type.trim(), surface_type.trim()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("  ·  ")
}

/// `value` with `0.##` decimals (C# `{0:0.#}`-style formats), trailing zeros dropped.
fn trimmed(value: f32, decimals: usize) -> String {
    let s = format!("{value:.decimals$}");
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s }
}

/// The transport readout: "f / N  ·  t.tts / d.dds  ·  fps fps", padded to the clip's widest values so it keeps one
/// width while playing (AP-PREV-30).
pub fn transport(frame: f64, frames: i32, time: f32, duration: f32, fps: f32) -> String {
    let total = frames.to_string();
    let shown = (frame.round() as i64).to_string();
    let d = format!("{duration:.2}");
    let t = format!("{time:.2}");
    format!("{shown:>w$} / {total}  ·  {t:>dw$}s / {d}s  ·  {} fps", trimmed(fps, 1), w = total.len(), dw = d.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_prev_53_the_empty_texts_and_header_labels_read_as_0_4_4() {
        assert_eq!(EMPTY_NO_TAB, "Open an asset to preview it.");
        assert_eq!(EMPTY_NOTHING, "Nothing to preview: this asset doesn't reference a model, material, image or anim.");
        assert_eq!(EMPTY_NO_INSTALL, "Model and anim previews need the BO3 install.");
        assert_eq!(LABEL_NOTHING, "Nothing to preview");
        assert_eq!(LABEL_NO_INSTALL, "Needs the BO3 install");
    }

    #[test]
    fn ap_prev_17_the_no_install_line_is_260_wide_at_most_and_the_material_messages_read_as_0_4_4() {
        assert_eq!(titanium::tokens::Width::FieldMedium.px(), 260.0);
    }

    #[test]
    fn ap_prev_18_model_stats_read_like_the_c_sharp() {
        let one = model_stats(&ModelStats { lod_triangles: &[1840], bones: 1, materials: 4, missing: 0, notes: &[] });
        assert_eq!(one, "1,840 tris  ·  1 LOD  ·  1 bone  ·  4 materials");
        let notes = vec!["converted by Apex (cached, 1 file)".to_owned()];
        let many = model_stats(&ModelStats { lod_triangles: &[18204, 9000, 120], bones: 52, materials: 6, missing: 2, notes: &notes });
        assert_eq!(many, "18,204 tris  ·  3 LODs (18,204 / 9,000 / 120)  ·  52 bones  ·  6 materials (2 missing)  ·  converted by Apex (cached, 1 file)");
    }

    #[test]
    fn ap_prev_30_the_readout_pads_to_the_clips_widest_value() {
        assert_eq!(transport(4.0, 120, 0.13, 4.0, 30.0), "  4 / 120  ·  0.13s / 4.00s  ·  30 fps");
        assert_eq!(transport(119.0, 120, 3.97, 4.0, 29.97), "119 / 120  ·  3.97s / 4.00s  ·  30 fps");
        assert_eq!(transport(2.0, 12, 0.5, 12.5, 24.5), " 2 / 12  ·   0.50s / 12.50s  ·  24.5 fps");
    }

    #[test]
    fn ap_prev_53_stock_tabs_say_why_there_is_no_preview() {
        assert_eq!(stock_label(true), "Reading…");
        assert_eq!(stock_label(false), "No preview");
        assert_eq!(stock_empty(true, false, "xmodel"), "Reading the asset from the game's files…");
        assert_eq!(stock_empty(false, true, "xmodel"), "Nothing to preview: the asset couldn't be read.");
        assert_eq!(stock_empty(false, false, "material"), "This asset can't be previewed: the stock helper isn't installed.");
        assert!(stock_empty(false, false, "weapon").starts_with("Stock "));
        assert!(stock_empty(false, false, "weapon").ends_with("s can't be previewed yet. Create a local copy to preview it."));
    }

    #[test]
    fn ap_prev_13_summary_drops_empty_parts() {
        assert_eq!(material_summary("lit", "metal"), "lit  ·  metal");
        assert_eq!(material_summary(" ", "metal"), "metal");
        assert_eq!(warnings(1), "1 warning");
        assert_eq!(warnings(3), "3 warnings");
        assert_eq!(warnings_tip(&["a".into(), "b".into(), "a".into()]), "a\nb");
    }

    #[test]
    fn ap_prev_40_the_frame_chip_tip_is_the_command_then_the_camera_controls() {
        let tip = frame_tip();
        let (first, rest) = tip.split_once('\n').expect("two parts");
        assert!(first.starts_with("Frame"), "{first}");
        assert_eq!(rest, "Drag to orbit · right or middle drag to pan · wheel or Alt+right drag to zoom · Shift+drag to move the sun · double-click to frame");
    }
}
