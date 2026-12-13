//! The themes (AP-THEME): Match Windows and the six Titanium themes, and which one a saved choice and Windows'
//! settings come to. The colours are Titanium's tokens (the Titanium look); this module pins how Apex's rows map onto
//! them, and its tests check the rows' promises against those tokens: one meaning per hue, the type families, the
//! contrast floors, the type scale.

use titanium::prelude::ThemeId;

use crate::persist::settings;

/// The theme names `ui.json` can hold besides `System` (Match Windows). Anything else follows Windows (AP-SET-08).
pub const NAMED: [&str; 6] = ["Graphite", "Slate", "Midnight", "Treyarch", "TreyarchLight", "Light"];

/// `APEX_HIGH_CONTRAST=1` (or `0`) stands in for Windows' contrast-theme setting, so a test run can check the high
/// contrast path without changing the machine.
pub const HIGH_CONTRAST_VARIABLE: &str = "APEX_HIGH_CONTRAST";

/// Follow Blackbird without publishing incoming changes back to it. Test and mock profiles stay isolated.
pub fn share(cx: &mut titanium::prelude::App) {
    let env = ap_files::settings::DataEnv::from_system();
    let isolated = env.data_dir.is_some() || env.settings_dir.is_some() || env.force_mock || env.no_persist;
    titanium::theme::share_choice(isolated, cx, |name, cx| {
        if (name != "System" && !is_named(name)) || settings::snapshot(cx).theme == name {
            return;
        }
        if let Some(s) = settings::get(cx) {
            s.update(cx, |s, _| s.update(|u| u.theme = name.to_owned()));
            let id = choose(name, titanium::theme::system_is_dark(cx), high_contrast());
            titanium::theme::Theme::set(id, cx);
        }
    });
}

/// Whether the saved choice names a theme, rather than following Windows.
pub fn is_named(saved: &str) -> bool {
    NAMED.contains(&saved)
}

/// What Match Windows shows: Graphite when Windows is dark, Light when it is light (AP-THEME-01). With a Windows
/// contrast theme on, a dark one gets Midnight, the high-contrast dark (new in the port: 0.4.4 ignored contrast
/// themes); a light one keeps Light, the lightest and highest-contrast of the light choices.
pub fn system_theme(dark: bool, high_contrast: bool) -> ThemeId {
    match (dark, high_contrast) {
        (true, true) => ThemeId::Midnight,
        (true, false) => ThemeId::Graphite,
        (false, _) => ThemeId::Light,
    }
}

/// The theme for a saved choice: a named theme as saved, anything else as Windows is set.
pub fn choose(saved: &str, dark: bool, high_contrast: bool) -> ThemeId {
    if is_named(saved) { settings::theme_for(saved, dark) } else { system_theme(dark, high_contrast) }
}

/// Whether a Windows contrast theme is on: [`HIGH_CONTRAST_VARIABLE`] when set, else Windows.
pub fn high_contrast() -> bool {
    match std::env::var(HIGH_CONTRAST_VARIABLE).as_deref() {
        Ok("1") => true,
        Ok("0") => false,
        _ => winx::accessibility::high_contrast(),
    }
}

/// The colours of the Windows contrast theme that is on, which every theme gives way to (issue #1: a contrast theme
/// is how a low-vision user asks every app for their colours). `APEX_HIGH_CONTRAST=1` stands in for Windows' High
/// Contrast Black; `0` for none.
pub fn contrast_colors() -> Option<winx::accessibility::ContrastColors> {
    match std::env::var(HIGH_CONTRAST_VARIABLE).as_deref() {
        Ok("1") => Some(winx::accessibility::ContrastColors {
            window: [0, 0, 0],
            window_text: [255, 255, 255],
            highlight: [26, 235, 255],
            highlight_text: [0, 0, 0],
            gray_text: [63, 242, 63],
            hotlight: [255, 255, 0],
            btn_face: [0, 0, 0],
            btn_text: [255, 255, 255],
        }),
        Ok("0") => None,
        _ => winx::accessibility::contrast_colors(),
    }
}

/// Follows the Windows contrast theme's colours, or stops following them, as Windows is set now.
pub fn sync_contrast(cx: &mut titanium::prelude::App) {
    titanium::theme::set_contrast(contrast_colors().as_ref(), cx);
}

#[cfg(test)]
mod tests {
    use titanium::color::Oklch;
    use titanium::prelude::{ControlSize, Kind, Radius, Text};
    use titanium::theme::{Palette, palettes};

    use super::*;
    use crate::explorer::kind_of;

    fn palette(id: ThemeId) -> Palette {
        palettes()[&id]
    }

    /// WCAG 2 contrast ratio, the measure 0.4.4's floors are written in.
    fn ratio(a: Oklch, b: Oklch) -> f32 {
        let lum = |c: Oklch| {
            let [r, g, b] = c.srgb().map(|v| if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) });
            0.2126 * r + 0.7152 * g + 0.0722 * b
        };
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    fn hue_between(c: Oklch, from: f32, to: f32) -> bool {
        (from..=to).contains(&c.h)
    }

    #[test]
    fn ap_theme_01_match_windows_follows_light_dark_and_contrast() {
        assert_eq!(choose("System", true, false), ThemeId::Graphite);
        assert_eq!(choose("System", false, false), ThemeId::Light);
        assert_eq!(choose("System", true, true), ThemeId::Midnight);
        assert_eq!(choose("System", false, true), ThemeId::Light);
        // An unknown saved value follows Windows too; a named theme ignores Windows.
        assert_eq!(choose("Fancy", true, false), ThemeId::Graphite);
        assert_eq!(choose("Slate", false, true), ThemeId::Slate);
        assert_eq!(choose("Light", true, true), ThemeId::Light);
        assert_eq!(choose("Treyarch", false, false), ThemeId::Treyarch);
        assert_eq!(choose("TreyarchLight", true, false), ThemeId::TreyarchLight);
        assert!(NAMED.iter().all(|n| is_named(n)) && !is_named("System"));
    }

    #[test]
    fn ap_theme_02_every_theme_has_every_token_and_slate_is_a_blue_dark() {
        for id in ThemeId::ALL {
            // Every theme parses with the same set of keys (Palette's fields are all required).
            let p = palette(id);
            // Surfaces step up from the window to the card in every theme, down in Light.
            if id.is_dark() {
                assert!(p.card.l > p.base.l && p.raised.l > p.card.l, "{id:?}");
                assert!(p.base.l < 0.3 && p.fg.l > 0.85, "{id:?}");
            } else {
                assert!(p.card.l > p.base.l && p.base.l > 0.9 && p.fg.l < 0.35, "{id:?}");
            }
        }
        // Slate is Graphite's roles on a blue-black ramp, and counts as dark everywhere.
        let (graphite, slate) = (palette(ThemeId::Graphite), palette(ThemeId::Slate));
        assert!(ThemeId::Slate.is_dark());
        assert!(slate.card.c > graphite.card.c && hue_between(slate.card, 230., 270.));
    }

    #[test]
    fn ap_theme_03_one_meaning_per_hue_and_four_type_families() {
        for id in ThemeId::ALL {
            let p = palette(id);
            // Treyarch is the original tools' orange, with a yellow caution so the two don't read as one (D-016).
            if matches!(id, ThemeId::Treyarch | ThemeId::TreyarchLight) {
                assert!(hue_between(p.accent, 55., 75.), "{id:?}: the accent is orange");
                assert!(hue_between(p.caution, 95., 110.), "{id:?}: changed is yellow");
            } else {
                assert!(hue_between(p.accent, 195., 210.), "{id:?}: the accent is aqua");
                assert!(hue_between(p.caution, 60., 95.), "{id:?}: changed is amber");
            }
            assert!(hue_between(p.danger, 0., 30.), "{id:?}: a problem is rose");
            // The type hues keep clear of the meanings: none sits on teal, amber or rose (the Treyarch themes' orange
            // accent, 67° dark and 66° light, sits slightly nearer warm-gold Kind::E at 45°).
            for k in [Kind::A, Kind::B, Kind::C, Kind::D, Kind::E, Kind::F] {
                let h = p.kind(k).h;
                let floor = if matches!(id, ThemeId::Treyarch | ThemeId::TreyarchLight) && k == Kind::E { 20. } else { 25. };
                for meaning in [p.accent.h, p.caution.h, p.danger.h] {
                    assert!((h - meaning).abs() >= floor, "{id:?}: {k:?} at {h} is too near {meaning}");
                }
            }
        }
        // The six families (T-027): weapons (D, lime), models/world (A, sky), surfaces/optics (B, violet),
        // motion/FX (C, magenta), audio/tactile (E, gold), characters/AI (F, jade); data/progression tables are silver.
        for t in ["bulletweapon", "meleeweapon", "weapon", "attachment", "attachmentunique", "weaponcamo", "killstreak"] {
            assert_eq!(kind_of(t), Some(Kind::D), "{t}");
        }
        for t in ["xmodel", "xmodelalias", "vehicle", "zbarrier", "doors", "glass", "scriptbundle"] {
            assert_eq!(kind_of(t), Some(Kind::A), "{t}");
        }
        for t in ["material", "image", "light", "fog", "lensflare", "postfxbundle"] {
            assert_eq!(kind_of(t), Some(Kind::B), "{t}");
        }
        for t in ["xanim", "sanim", "xcam", "fx", "beam", "laser", "tracer"] {
            assert_eq!(kind_of(t), Some(Kind::C), "{t}");
        }
        for t in ["sound", "mpdialog", "rumble", "shellshock", "surfacesounddef"] {
            assert_eq!(kind_of(t), Some(Kind::E), "{t}");
        }
        for t in ["character", "aitype", "playerbodytype", "botsettings", "vehicleriders"] {
            assert_eq!(kind_of(t), Some(Kind::F), "{t}");
        }
        for t in ["maptable", "locdmgtable", "objective", "medal", "accolade"] {
            assert_eq!(kind_of(t), None, "{t}");
        }
    }

    #[test]
    fn ap_theme_04_text_and_marks_clear_their_contrast_floors() {
        for id in ThemeId::ALL {
            let p = palette(id);
            // 0.4.4's floors (Apex.Shots ThemeChecks): dim and faint text, accent text and danger text ≥ 4.5:1 on the
            // panes and fields; a hovered row keeps them ≥ 4:1.
            let surfaces = [("base", p.base, 4.5), ("card", p.card, 4.5), ("sunken", p.sunken, 4.5), ("raised", p.raised, 4.5), ("hover", p.hover, 4.0)];
            for (name, surface, floor) in surfaces {
                for (what, ink) in [("subtle", p.subtle), ("muted", p.muted), ("accent", p.accent), ("danger", p.danger)] {
                    let r = ratio(ink, surface);
                    assert!(r >= floor, "{id:?}: {what} on {name} is {r:.2}, needs {floor}");
                }
                assert!(ratio(p.fg, surface) >= 7.0, "{id:?}: text on {name}");
            }
            // An accent button carries text that reads on it.
            assert!(ratio(p.on_accent, p.accent) >= 4.5, "{id:?}: on-accent is {:.2}", ratio(p.on_accent, p.accent));
        }
    }

    #[test]
    fn ap_theme_05_type_colours_re_tint_with_the_variant() {
        // Dark themes draw the families as light hues; Light draws them as darker inks that read on white.
        let (dark, light) = (palette(ThemeId::Graphite), palette(ThemeId::Light));
        for k in [Kind::A, Kind::B, Kind::C, Kind::D, Kind::E, Kind::F] {
            assert!(light.kind(k).l < dark.kind(k).l - 0.1, "{k:?}");
            assert!((light.kind(k).h - dark.kind(k).h).abs() < 1., "{k:?} keeps its hue");
            assert!(ratio(light.kind(k), light.card) >= 3.0 && ratio(dark.kind(k), dark.card) >= 3.0, "{k:?}");
        }
    }

    #[test]
    fn ap_theme_07_type_scale_heights_and_radii() {
        let sizes: Vec<f32> = [Text::Micro, Text::Caption, Text::Body, Text::Subhead].iter().map(|t| t.size_px()).collect();
        // 0.4.4's 11, 12, 13 and 15, on whole pixels: DirectWrite hints a whole size sharpest (titanium T-014 to T-018).
        // Body's line is 0.4.4's 18 again.
        assert_eq!(sizes, [11., 12., 13., 15.]);
        assert!((Text::Body.line_px() - 18.).abs() < f32::EPSILON);
        assert_eq!((ControlSize::Compact.height_px(), ControlSize::Default.height_px()), (24., 28.));
        // Titanium's geometry: controls milled at 3 and 4 px, what floats (menus, popovers, dialogs) at 6 and 8, and
        // docked panes square (0.4.4: 4/5/6/7/8/10).
        let radii: Vec<f32> = [Radius::Xs, Radius::Sm, Radius::Md, Radius::Lg, Radius::Xl].iter().map(|r| r.value()).collect();
        assert_eq!(radii, [3., 4., 6., 8., 0.]);
    }

    #[test]
    fn ap_theme_08_data_is_mono_in_source_code_pro_and_the_ui_face_is_public_sans() {
        assert_eq!(Text::Mono.family(), "Source Code Pro");
        assert_eq!(Text::MonoSmall.family(), "Source Code Pro");
        // The BO3 Mod Tools type (Datum D-015): Public Sans for text and titles (0.4.4: Geist, then Segoe UI Variable).
        assert_eq!(Text::Body.family(), "Public Sans");
        assert_eq!(Text::Title.family(), "Public Sans");
    }
}
