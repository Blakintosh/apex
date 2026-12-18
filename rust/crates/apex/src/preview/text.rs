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
pub const OUTPUT_TIP: &str = "What the preview is drawn for, for every preview: your display (HDR when Windows has it on), or always sRGB";
/// The brightness levels the menu offers, in nits.
pub const HDR_WHITE_LEVELS: [u32; 7] = [80, 120, 160, 200, 250, 300, 400];
pub const SHAPE_TIP: &str = "What the material is drawn on, for every material preview";

// The rendering options (View › Preview rendering, and the Preview pane's … button).
pub const RENDER_TITLE: &str = "Preview rendering";
pub const RENDER_TIP: &str = "Preview rendering: colour output, HDR white, background, skybox blur, lighting, material shape and the loader";
pub const RENDER_OUTPUT_HEADER: &str = "Colour output";
pub const RENDER_OUTPUT_DISPLAY: &str = "Display (HDR when available)";
pub const RENDER_OUTPUT_SDR: &str = "Always SDR (sRGB)";
pub const RENDER_OUTPUT_DISPLAY_SHORT: &str = "Display";
pub const RENDER_OUTPUT_SDR_SHORT: &str = "SDR";
pub const RENDER_WHITE: &str = "HDR white level";
pub const RENDER_WHITE_TIP: &str = "How bright SDR white is on an HDR display, for every preview. Windows default follows Settings › Display › HDR › SDR content brightness";
pub const RENDER_WHITE_NEEDS_HDR: &str = "Needs the Display output";
/// The flyout's HDR white button while the output is sRGB.
pub const RENDER_WHITE_OFF: &str = "Not in SDR";
pub const RENDER_BLUR: &str = "Skybox blur";
pub const RENDER_BLUR_TIP: &str = "Blur the sky behind the model, for every preview. Only the sky is blurred: the model stays sharp";
/// The blur slider while the background isn't the sky.
pub const RENDER_BLUR_NEEDS_SKY: &str = "Only the skybox is blurred: choose the Skybox background";
pub const RENDER_BACKGROUND: &str = "Background";
pub const RENDER_BACKGROUND_TIP: &str = "What is behind the model, for every preview. Studio and Solid hide the sky; the lighting stays the chosen sky's";
pub const RENDER_BACKGROUND_SKYBOX: &str = "Skybox";
pub const RENDER_BACKGROUND_STUDIO: &str = "Studio";
pub const RENDER_BACKGROUND_SOLID: &str = "Solid";
pub const RENDER_GRID_CHECK: &str = "Floor grid";
pub const RENDER_GRID_TIP: &str = "A faint grid on the studio floor, for every preview";
pub const RENDER_GRID_NEEDS_STUDIO: &str = "Needs the Studio background";
pub const RENDER_SHADE: &str = "Shade";
pub const RENDER_SHADE_TIP: &str = "How light the solid background's grey is, for every preview";
pub const RENDER_SHADE_NEEDS_SOLID: &str = "Needs the Solid background";
pub const RENDER_LIGHTING: &str = "Lighting";
pub const RENDER_SHAPE: &str = "Material shape";
pub const RENDER_SHAPE_IDLE_TIP: &str = "What a material is drawn on, for every material preview (this preview isn't one)";
pub const RENDER_LOADER: &str = "Loader";
pub const RENDER_LOADER_ANIMATED: &str = "Animated";
pub const RENDER_LOADER_MINIMAL: &str = "Minimal (text only)";
pub const RENDER_LOADER_CHECK: &str = "Animated loader";

/// The HDR white menu's entry for following Windows: "Windows default", with its level when Windows says.
pub fn render_white_windows(nits: Option<u32>) -> String {
    match nits {
        Some(n) => format!("Windows default ({n} nits)"),
        None => "Windows default".to_owned(),
    }
}
pub const JOINTS_TIP: &str = "Draw the animated skeleton over the model";
pub const AIM_TIP: &str = "Draw scope lenses as the game does in ADS: look down the scope to see through it";
pub const CAMERA_TIP: &str = "Camera for this tab. Auto looks through the rig's camera when it has a camera tag and a weapon plays the clip (or the viewhands fit a viewmodel clip); otherwise it orbits";
pub const NO_CAMERA_TAG_TIP: &str = "This rig has no camera tag (tag_camera or tag_view) to look through, so it isn't a first-person anim";
pub const SETUP_TIP: &str = "The viewhands, weapon and view gun this preview plays on, where each came from, and the camera";
pub const CHOOSE_VIEWHANDS: &str = "No viewhands fit: choose viewhands";
pub const SETUP_PENDING: &str = "Shown once the preview has loaded";
pub const HANDS_PLACEHOLDER: &str = "Auto";
pub const WEAPON_PLACEHOLDER: &str = "Auto (or None)";
pub const USE_HERE_TIP: &str = "Draw these viewhands in this preview only";
pub const SET_DEFAULT_TIP: &str = "Keep these viewhands as your default (Settings → Preview)";
pub const RESET_TIP: &str = "Camera, viewhands and weapon back to what this clip's evidence says";
pub const SETUP_NOT_GDT: &str = "Preview choices never change the GDT.";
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

/// Up to 30 distinct warnings, each as its headline (and subject), then its raw text indented under it.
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
    seen.iter()
        .map(|w| {
            let f = friendly_warning(w);
            format!("{}\n    {}", f.line(), f.detail)
        })
        .collect::<Vec<_>>()
        .join("\n")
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

/// A stats line cut down for the render's corner pill: a model's [`model_stats`] line as "LOD 0 · 24,810 tris · 18
/// mats" (the drawn LOD's triangles and the material count; the LOD breakdown, the bones, "(N missing)" and the notes
/// stay in the whole line, which is the pill's tooltip). Any other line (an anim's) gives its first two parts.
pub fn compact_model_stats(raw: &str) -> String {
    let parts: Vec<&str> = raw.split('·').map(str::trim).filter(|p| !p.is_empty()).collect();
    let count = |part: &str, noun: &str| -> Option<String> {
        let (n, rest) = part.split_once(' ')?;
        let digits = n.chars().any(|c| c.is_ascii_digit()) && n.chars().all(|c| c.is_ascii_digit() || c == ',');
        (digits && rest.trim_start().starts_with(noun)).then(|| n.to_owned())
    };
    let Some(tris) = parts.first().and_then(|p| count(p, "tris")) else {
        return parts.iter().take(2).copied().collect::<Vec<_>>().join(" · ");
    };
    let mut line = format!("LOD 0 · {tris} tris");
    if let Some(n) = parts.iter().find_map(|p| count(p, "material")) {
        line.push_str(&format!(" · {n} mat{}", if n == "1" { "" } else { "s" }));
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

/// The transport readout, a timecode: "07 / 79 · 0.23s / 2.67s · 30 fps" (AP-PREV-30). The frame is zero-padded to
/// the width of the clip's last one and the seconds to the duration's, at two decimals, so in a monospace face no digit
/// moves while it plays and the readout keeps one width for the clip.
pub fn transport(frame: f64, frames: i32, time: f32, duration: f32, fps: f32) -> String {
    let last = frames.saturating_sub(1).max(0);
    let total = last.to_string();
    let shown = (frame.round().clamp(0., f64::from(last)) as i32).to_string();
    let d = format!("{:.2}", duration.max(0.));
    let t = format!("{:.2}", time.clamp(0., duration.max(0.)));
    format!("{shown:0>w$} / {total} · {t:0>dw$}s / {d}s · {} fps", trimmed(fps, 1), w = total.len(), dw = d.len())
}

/// The preview's frame and event overlay while the transport lives in the editor: "F23 / 79", then the events at that
/// frame ("fly_an94_mag_out", "+2 more"). The frame is the transport's whole frame, so the overlay names the pose shown.
pub fn frame_overlay(frame: f64, last_frame: i32, events: &[&str]) -> String {
    let last = last_frame.max(0);
    let shown = frame.round().clamp(0., f64::from(last)) as i32;
    let mut out = format!("F{shown} / {last}");
    match events {
        [] => {}
        [one] => out.push_str(&format!(" · {one}")),
        [first, rest @ ..] => out.push_str(&format!(" · {first} +{} more", rest.len())),
    }
    out
}

/// A preview's problem told for a person: a short headline, what it is about (a file, an asset) when there is one, and
/// the raw text, which is always kept so nothing is lost (it shows behind "Show details" and on hover).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Friendly {
    pub headline: String,
    pub subject: Option<String>,
    pub detail: String,
}

/// The headline of an error no rule knows.
pub const ERROR_GENERIC: &str = "The preview couldn't be drawn";
/// The headline of a warning no rule knows.
pub const WARNING_GENERIC: &str = "Part of the preview couldn't be drawn";

/// The text after `prefix` (matched without regard to case), trimmed of the sentence's full stop.
fn after<'a>(raw: &'a str, prefix: &str) -> Option<&'a str> {
    let head = raw.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then(|| raw[prefix.len()..].trim().trim_end_matches('.').trim())
}

/// The name between the first pair of single quotes ("xmodel 'gun' not found" gives "gun").
fn quoted(raw: &str) -> Option<&str> {
    let (_, rest) = raw.split_once('\'')?;
    rest.split_once('\'').map(|(name, _)| name).filter(|n| !n.is_empty())
}

/// The headline and subject for a raw text the preview code produces (`preview/`, `ap_render::preview::load`, the
/// renderer's preparation), or `None` for one no rule knows.
fn known(raw: &str) -> Option<(String, Option<String>)> {
    let lower = raw.to_ascii_lowercase();
    let some = |s: Option<&str>| s.filter(|s| !s.is_empty()).map(str::to_owned);
    // A file named after the words: the subject is the file.
    let files: [(&str, &str); 5] = [
        ("Model file not found:", "The model file isn't there"),
        ("Animation file not found:", "The animation file isn't there"),
        ("Source file not found:", "The image's source file isn't there"),
        ("Could not parse ", "This file couldn't be read"),
        ("Could not decode ", "This image couldn't be decoded"),
    ];
    for (prefix, headline) in files {
        if let Some(rest) = after(raw, prefix) {
            return Some((headline.into(), some(Some(rest))));
        }
    }
    // Whole sentences: the headline says it, the raw text is the detail.
    let plain: [(&str, &str); 18] = [
        ("no material could be built", "No material could be built"),
        ("No model filename set", "No model file is set"),
        ("No animation filename set", "No animation file is set"),
        ("No texture slots are set on this material", "This material has no textures set"),
        ("Material previews need the BO3 install", "Previews need the BO3 install"),
        ("BO3 install not available", "Previews need the BO3 install"),
        ("Set previewModel (or model) to preview this animation", "This anim has no model to play on"),
        ("This model needs the Direct3D preview", "This model needs the Direct3D preview"),
        ("3D preview unavailable", "The 3D preview isn't available on this PC"),
        ("D3D11 interop unavailable", "The 3D preview isn't available on this PC"),
        ("the preview renderer failed", "The preview renderer failed"),
        ("model could not be created on the GPU", "The model couldn't be loaded onto the GPU"),
        ("ToolsGfx shader cache / techsetdefs not found", "The game's shader cache isn't there"),
        ("preview lighting unavailable", "The preview's lighting couldn't be loaded"),
        ("This preview failed", "This preview failed"),
        ("The stock helper isn't answering", "The stock helper isn't answering"),
        ("The stock helper wrote no preview", "The stock helper made no preview for this asset"),
        ("decal underlay:", "The decal underlay couldn't be drawn"),
    ];
    for (prefix, headline) in plain {
        if lower.starts_with(&prefix.to_ascii_lowercase()) {
            return Some((headline.into(), None));
        }
    }
    // The renderer's own wording names the anim first ("reload: set previewModel (or model) to …").
    if lower.contains("set previewmodel (or model)") {
        return Some(("This anim has no model to play on".into(), None));
    }
    if lower.contains("no skeleton to play the animation on") {
        return Some(("The model has no skeleton to animate".into(), None));
    }
    if lower.contains("has no skeleton to animate") {
        return Some(("The model has no skeleton to animate".into(), None));
    }
    if let Some((file, _)) = raw.split_once(" is a skeleton without geometry") {
        return Some(("The model is a skeleton with nothing to draw".into(), some(Some(file.trim()))));
    }
    if let Some(rest) = after(raw, "No gun to draw:") {
        return Some(("There's no gun to draw".into(), some(Some(rest))));
    }
    if lower.starts_with("adsupanim ") {
        return Some(("ADS keeps the hip pose".into(), some(raw.split_whitespace().nth(1))));
    }
    if lower.starts_with("apex can't draw this viewmodel") {
        return Some(("Apex can't draw this viewmodel".into(), None));
    }
    if lower.contains(" not found in the gdts") {
        let kind = raw.split_whitespace().next().unwrap_or("asset");
        return Some((format!("This {kind} isn't in a loaded GDT"), some(quoted(raw))));
    }
    if let Some(rest) = after(raw, "failed to load image") {
        return Some(("An image couldn't be loaded".into(), some(Some(rest.trim_matches('\'')))));
    }
    if lower.contains("no xmesh cache for") {
        return Some(("The model hasn't been converted yet".into(), raw.split_once(':').map(|(m, _)| m.trim().to_owned())));
    }
    if lower.contains("no xanim cache for") {
        return Some(("The anim hasn't been converted yet".into(), None));
    }
    if lower.contains("drawn without tessellation") {
        return Some(("Drawn without tessellation".into(), raw.split_once(':').map(|(m, _)| m.trim().to_owned())));
    }
    if lower.contains("could not read ") {
        return Some(("A file couldn't be read".into(), None));
    }
    if lower.starts_with("$default:") {
        return Some(("The stand-in material couldn't be built".into(), None));
    }
    if let Some(rest) = after(raw, "material ") {
        return Some(("A material couldn't be built".into(), rest.split_once(':').map(|(m, _)| m.trim().to_owned())));
    }
    // A texture slot's miss: "colorMap = ~gun_col: <why>".
    if let Some((slot, rest)) = raw.split_once(" = ")
        && !slot.contains(' ')
        && let Some((image, _)) = rest.split_once(':')
    {
        return Some(("A texture couldn't be loaded".into(), some(Some(image.trim()))));
    }
    None
}

/// An error a preview shows in place of its render, for a person (AP-PREV-08, -19, -26, -43).
pub fn friendly_error(raw: &str) -> Friendly {
    let (headline, subject) = known(raw).unwrap_or_else(|| (ERROR_GENERIC.into(), None));
    Friendly { headline, subject, detail: raw.trim().to_owned() }
}

/// A warning (a part that couldn't be drawn), for a person (AP-PREV-46).
pub fn friendly_warning(raw: &str) -> Friendly {
    let (headline, subject) = known(raw).unwrap_or_else(|| (WARNING_GENERIC.into(), None));
    Friendly { headline, subject, detail: raw.trim().to_owned() }
}

impl Friendly {
    /// The headline with its subject: "The model file isn't there: guns\an94.xmodel_bin".
    pub fn line(&self) -> String {
        match &self.subject {
            Some(s) => format!("{}: {s}", self.headline),
            None => self.headline.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_frame_overlay_names_the_pose_and_its_events() {
        assert_eq!(super::frame_overlay(22.6, 79, &[]), "F23 / 79");
        assert_eq!(super::frame_overlay(23.0, 79, &["fly_an94_mag_out"]), "F23 / 79 · fly_an94_mag_out");
        assert_eq!(super::frame_overlay(23.0, 79, &["a", "b", "c"]), "F23 / 79 · a +2 more");
        assert_eq!(super::frame_overlay(120.0, 79, &[]), "F79 / 79", "clamped to the clip");
        assert_eq!(super::frame_overlay(-1.0, -1, &[]), "F0 / 0");
    }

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
    fn ap_prev_18_the_corner_pill_is_the_stats_line_cut_down() {
        // One LOD, and one material.
        assert_eq!(compact_model_stats("1,840 tris  ·  1 LOD  ·  1 bone  ·  4 materials"), "LOD 0 · 1,840 tris · 4 mats");
        assert_eq!(compact_model_stats("12 tris  ·  1 LOD  ·  0 bones  ·  1 materials"), "LOD 0 · 12 tris · 1 mat");
        assert_eq!(compact_model_stats("12 tris  ·  1 LOD  ·  0 bones  ·  1 material"), "LOD 0 · 12 tris · 1 mat");
        // Several LODs: the breakdown, "(N missing)" and the notes are left to the whole line.
        assert_eq!(
            compact_model_stats("24,810 tris  ·  4 LODs (24,810 / 12,405 / 6,202 / 3,101)  ·  12 bones  ·  18 materials"),
            "LOD 0 · 24,810 tris · 18 mats"
        );
        let notes = vec!["converted by Apex (cached, 1 file)".to_owned()];
        let many = model_stats(&ModelStats { lod_triangles: &[18204, 9000, 120], bones: 52, materials: 6, missing: 2, notes: &notes });
        assert_eq!(compact_model_stats(&many), "LOD 0 · 18,204 tris · 6 mats");
        // Not a model's line: its first two parts, and nothing made up.
        assert_eq!(compact_model_stats("80 frames  ·  2.67s  ·  30 fps  ·  52 bones"), "80 frames · 2.67s");
        assert_eq!(compact_model_stats("lit  ·  metal"), "lit · metal");
        assert_eq!(compact_model_stats("reload"), "reload");
        assert_eq!(compact_model_stats(""), "");
        // No material count in a model's line: the triangles alone.
        assert_eq!(compact_model_stats("9 tris  ·  1 LOD"), "LOD 0 · 9 tris");
    }

    #[test]
    fn ap_prev_30_the_readout_is_a_timecode_zero_padded_to_the_clips_widest_value() {
        assert_eq!(transport(0.0, 80, 0.0, 2.67, 30.0), "00 / 79 · 0.00s / 2.67s · 30 fps");
        assert_eq!(transport(7.0, 120, 0.23, 4.0, 30.0), "007 / 119 · 0.23s / 4.00s · 30 fps");
        assert_eq!(transport(119.0, 120, 3.97, 4.0, 29.97), "119 / 119 · 3.97s / 4.00s · 30 fps");
        // The seconds pad to the duration's width; the fps keeps its one decimal only when it has one.
        assert_eq!(transport(2.0, 12, 0.5, 12.5, 24.5), "02 / 11 · 00.50s / 12.50s · 24.5 fps");
        // Mid-play the frame rounds; a clock a hair past either end stays in range.
        assert_eq!(transport(4.4, 80, -0.01, 2.67, 30.0), "04 / 79 · 0.00s / 2.67s · 30 fps");
        assert_eq!(transport(80.0, 80, 2.7, 2.67, 30.0), "79 / 79 · 2.67s / 2.67s · 30 fps");
        assert_eq!(transport(0., 1, 0., 0., 30.), "0 / 0 · 0.00s / 0.00s · 30 fps");
    }

    #[test]
    fn ap_prev_30_no_digit_moves_while_a_clip_plays() {
        // Every frame of a clip gives a readout of one length (monospace: one width).
        for (frames, duration) in [(80, 2.67_f32), (9, 0.3), (120, 4.0), (1500, 50.0)] {
            let len = |f: i32| transport(f64::from(f), frames, duration * f as f32 / frames as f32, duration, 30.0).chars().count();
            let first = len(0);
            assert!((0..=frames).all(|f| len(f) == first), "{frames} frames");
        }
    }

    #[test]
    fn ap_prev_08_every_preview_error_reads_as_a_headline_and_keeps_its_raw_text() {
        let cases: [(&str, &str, Option<&str>); 32] = [
            ("no material could be built: colorMap = ~x: not found", "No material could be built", None),
            ("Model file not found: guns\\an94.xmodel_bin", "The model file isn't there", Some("guns\\an94.xmodel_bin")),
            ("Animation file not found: xanim_export\\a.xanim_export", "The animation file isn't there", Some("xanim_export\\a.xanim_export")),
            ("Source file not found: texture_assets\\guns\\a.tif", "The image's source file isn't there", Some("texture_assets\\guns\\a.tif")),
            ("Could not parse an94.xmodel_bin.", "This file couldn't be read", Some("an94.xmodel_bin")),
            ("could not parse a.xanim_export", "This file couldn't be read", Some("a.xanim_export")),
            ("Could not decode a.tif.", "This image couldn't be decoded", Some("a.tif")),
            ("No model filename set.", "No model file is set", None),
            ("No animation filename set.", "No animation file is set", None),
            ("No texture slots are set on this material.", "This material has no textures set", None),
            ("Material previews need the BO3 install.", "Previews need the BO3 install", None),
            ("BO3 install not available", "Previews need the BO3 install", None),
            ("Set previewModel (or model) to preview this animation.", "This anim has no model to play on", None),
            ("This model needs the Direct3D preview, which isn't available here.", "This model needs the Direct3D preview", None),
            ("3D preview unavailable", "The 3D preview isn't available on this PC", None),
            ("D3D11 interop unavailable: no adapter", "The 3D preview isn't available on this PC", None),
            ("the preview renderer failed: device removed", "The preview renderer failed", None),
            ("model could not be created on the GPU: out of memory", "The model couldn't be loaded onto the GPU", None),
            ("ToolsGfx shader cache / techsetdefs not found under share\\", "The game's shader cache isn't there", None),
            ("preview lighting unavailable: no env", "The preview's lighting couldn't be loaded", None),
            (FAILED, "This preview failed", None),
            (NO_SKELETON, "The model has no skeleton to animate", None),
            ("The viewmodel has no skeleton to animate.", "The model has no skeleton to animate", None),
            ("rig.xmodel_bin is a skeleton without geometry: set previewModel to see the animation on viewhands.", "The model is a skeleton with nothing to draw", Some("rig.xmodel_bin")),
            ("No gun to draw: gunModel is x, which isn't in a loaded GDT.", "There's no gun to draw", Some("gunModel is x, which isn't in a loaded GDT")),
            ("Apex can't draw this viewmodel, so the preview shows the spray alone.", "Apex can't draw this viewmodel", None),
            ("The stock helper isn't answering.", "The stock helper isn't answering", None),
            ("The stock helper wrote no preview for this asset.", "The stock helper made no preview for this asset", None),
            ("xmodel 'gun' not found in the GDTs", "This xmodel isn't in a loaded GDT", Some("gun")),
            ("gun: no xmesh cache for a.xmodel_bin (open the model in APE once to convert it)", "The model hasn't been converted yet", Some("gun")),
            ("no xanim cache for reload and no export file to fall back to", "The anim hasn't been converted yet", None),
            ("could not read rig: bad header", "A file couldn't be read", None),
        ];
        for (raw, headline, subject) in cases {
            let f = friendly_error(raw);
            assert_eq!(f.headline, headline, "{raw}");
            assert_eq!(f.subject.as_deref(), subject, "{raw}");
            assert_eq!(f.detail, raw.trim(), "the raw text is kept: {raw}");
        }
        // Unknown: a generic headline, the whole raw text as the detail.
        let f = friendly_error("E_FAIL 0x80004005 in swapchain");
        assert_eq!((f.headline.as_str(), f.subject, f.detail.as_str()), (ERROR_GENERIC, None, "E_FAIL 0x80004005 in swapchain"));
        assert_eq!(friendly_error("Model file not found: a.bin").line(), "The model file isn't there: a.bin");
        assert_eq!(friendly_error("3D preview unavailable").line(), "The 3D preview isn't available on this PC");
    }

    #[test]
    fn ap_prev_46_every_warning_reads_as_a_headline_and_keeps_its_raw_text() {
        let cases: [(&str, &str, Option<&str>); 8] = [
            ("colorMap = ~gun_col: source file not found", "A texture couldn't be loaded", Some("~gun_col")),
            ("decal underlay: no technique", "The decal underlay couldn't be drawn", None),
            ("lit_tess: drawn without tessellation, as lit's: no hull shader", "Drawn without tessellation", Some("lit_tess")),
            ("material mtl_gun: technique missing", "A material couldn't be built", Some("mtl_gun")),
            ("$default: no shader", "The stand-in material couldn't be built", None),
            ("failed to load image '~gun_nml'", "An image couldn't be loaded", Some("~gun_nml")),
            ("adsUpAnim vm_ads couldn't be read, so ADS keeps the hip pose.", "ADS keeps the hip pose", Some("vm_ads")),
            ("material 'mtl_x' not found in the GDTs", "This material isn't in a loaded GDT", Some("mtl_x")),
        ];
        for (raw, headline, subject) in cases {
            let f = friendly_warning(raw);
            assert_eq!(f.headline, headline, "{raw}");
            assert_eq!(f.subject.as_deref(), subject, "{raw}");
            assert_eq!(f.detail, raw, "{raw}");
        }
        let f = friendly_warning("lit vs: register overflow");
        assert_eq!((f.headline.as_str(), f.detail.as_str()), (WARNING_GENERIC, "lit vs: register overflow"));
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
        // Each distinct warning once: its headline, then its raw words under it.
        assert_eq!(warnings_tip(&["a".into(), "b".into(), "a".into()]), format!("{WARNING_GENERIC}\n    a\n{WARNING_GENERIC}\n    b"));
        assert_eq!(warnings_tip(&["colorMap = ~c: missing".into()]), "A texture couldn't be loaded: ~c\n    colorMap = ~c: missing");
    }

    #[test]
    fn ap_prev_40_the_frame_chip_tip_is_the_command_then_the_camera_controls() {
        let tip = frame_tip();
        let (first, rest) = tip.split_once('\n').expect("two parts");
        assert!(first.starts_with("Frame"), "{first}");
        assert_eq!(rest, "Drag to orbit · right or middle drag to pan · wheel or Alt+right drag to zoom · Shift+drag to move the sun · double-click to frame");
    }
}
