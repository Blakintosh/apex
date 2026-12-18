//! Apex's mark (AP-WIN-11): the panther head in the title bar (20 px) and the engraved emblem on the Start page and
//! in empty states (52 px). Two colourings, one for dark surfaces and one for light, handed to the kit, which draws the
//! one for the active theme. The PNGs are generated with their SVG masters by `rust/tools/brand/make_mark.py`.

use titanium::actions::gpui::Global;
use titanium::color::Oklch;
use titanium::mark::{MarkArt, set_app_mark_themed};
use titanium::prelude::*;

/// One colouring of the mark: the title bar's PNG and the emblem's, each at twice the size it is drawn at.
#[derive(Debug, PartialEq, Eq)]
pub struct MarkSet {
    pub name: &'static str,
    small: &'static [u8],
    large: &'static [u8],
}

impl MarkSet {
    fn art(&self) -> MarkArt {
        MarkArt::Png { small: self.small, large: self.large }
    }
}

/// For dark surfaces: a light-slate head with an ice-cyan eye, and an emblem a step lighter than the surface.
pub static DARK: MarkSet = MarkSet {
    name: "dark",
    small: include_bytes!("../assets/brand/mark-dark@2x.png"),
    large: include_bytes!("../assets/brand/emblem-dark@2x.png"),
};

/// For light surfaces: a deep-slate head with a saturated cyan eye, and an emblem a step darker than the surface.
pub static LIGHT: MarkSet = MarkSet {
    name: "light",
    small: include_bytes!("../assets/brand/mark-light@2x.png"),
    large: include_bytes!("../assets/brand/emblem-light@2x.png"),
};

/// The colouring that reads on a surface.
pub fn set_for(base: Oklch) -> &'static MarkSet {
    if base.l < 0.5 { &DARK } else { &LIGHT }
}

/// The sets for the kit's two slots (the dark themes' and the light theme's), given the active theme's kind and its
/// surface. The kit picks the slot by the theme's kind; a Windows contrast theme replaces the palette under any theme,
/// so the active slot takes the set for the surface actually drawn (a white contrast theme over Graphite gets the
/// dark head).
pub fn slots(theme_is_dark: bool, base: Oklch) -> [&'static MarkSet; 2] {
    let here = set_for(base);
    if theme_is_dark { [here, &LIGHT] } else { [&DARK, here] }
}

/// The slots handed to the kit last, so a theme change that keeps them doesn't reload the images.
struct Applied([&'static str; 2]);

impl Global for Applied {}

/// Hands the kit the mark for both kinds of theme, adjusted for the active surface (a no-op when unchanged).
pub fn apply(cx: &mut App) {
    let theme = Theme::get(cx);
    let [dark, light] = slots(theme.id.is_dark(), theme.palette.base);
    let names = [dark.name, light.name];
    if cx.try_global::<Applied>().is_some_and(|a| a.0 == names) {
        return;
    }
    set_app_mark_themed(dark.art(), light.art(), cx);
    cx.set_global(Applied(names));
}

/// Sets the mark now and again on every theme change (the theme commands, Settings, following Windows and its
/// contrast themes all go through `Theme::set`). Call once at start, after `titanium::init`.
pub fn install(cx: &mut App) {
    apply(cx);
    cx.observe_global::<Theme>(apply).detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use titanium::theme::palettes;

    #[test]
    fn ap_win_11_every_theme_gets_the_set_for_its_surface() {
        for id in ThemeId::ALL {
            let palette = palettes().get(&id).expect("every theme is in the token file");
            let expected = if id.is_dark() { &DARK } else { &LIGHT };
            assert_eq!(set_for(palette.base), expected, "{id:?}");
            // Without a contrast theme the kit's slots are the plain pair, whichever theme is active.
            assert_eq!(slots(id.is_dark(), palette.base), [&DARK, &LIGHT], "{id:?}");
        }
        assert_eq!(set_for(palettes()[&ThemeId::Light].base), &LIGHT);
    }

    #[test]
    fn ap_win_11_a_contrast_theme_gets_the_set_for_its_own_surface() {
        let white = Oklch { l: 1.0, c: 0.0, h: 0.0, alpha: 1.0 };
        let black = Oklch { l: 0.0, c: 0.0, h: 0.0, alpha: 1.0 };
        // A white contrast theme over a dark theme: the dark head, in the slot the kit draws.
        assert_eq!(slots(true, white), [&LIGHT, &LIGHT]);
        // A black one over the light theme: the light head.
        assert_eq!(slots(false, black), [&DARK, &DARK]);
    }

    #[test]
    fn ap_win_11_the_marks_are_png_at_twice_their_drawn_size() {
        // 20 px in the title bar and 52 px for the emblem, so a 200% display stays sharp.
        let size = |png: &[u8]| {
            assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
            (u32::from_be_bytes(png[16..20].try_into().unwrap()), u32::from_be_bytes(png[20..24].try_into().unwrap()))
        };
        for set in [&DARK, &LIGHT] {
            assert_eq!(size(set.small), (40, 40), "{}", set.name);
            assert_eq!(size(set.large), (104, 104), "{}", set.name);
        }
    }
}
