//! The preview's rendering options (new in the port), for every preview and saved: what it is drawn for (the display
//! or always sRGB) and how bright HDR white is, how much the sky is blurred behind the model, the lighting, what a
//! material is drawn on, and whether a slow load shows the animated loader. They are offered twice from the one state
//! the viewport's own chips read: View › Preview rendering, and the … button of the Preview pane's header, where the
//! blur is a slider. What is behind the model (the sky, a studio or a solid grey) is one of them too: it hides the sky
//! and nothing else, so the lighting, exposure and probes stay the chosen sky's.

use ap_render::assets::shapes::PreviewShape;
use ap_render::environment::Light;
use ap_render::passes::background::{Background, DEFAULT_SHADE, MAX_SHADE};
use ap_render::preview::loader::LoaderLook;
use ap_render_data::lighting::PreviewLightState;
use titanium::prelude::*;

use super::subjects::Kind;
use super::{Hub, pane_view, text};

/// The sky's blur as the menu offers it: the amount (0 to 1) and its name.
pub const BLUR_PRESETS: [(f32, &str); 5] = [(0.0, "Off"), (0.25, "Subtle"), (0.5, "Medium"), (0.75, "Heavy"), (1.0, "Maximum")];

/// A blur amount as whole percents, 0 to 100 (what the slider shows and the file holds).
pub fn blur_percent(amount: f32) -> u32 {
    if amount.is_nan() { 0 } else { (amount.clamp(0.0, 1.0) * 100.0).round() as u32 }
}

/// A saved or dragged blur amount as the renderer takes it: 0 to 1 in whole percents; not a number is none.
pub fn blur_amount(value: f32) -> f32 {
    blur_percent(value) as f32 / 100.0
}

/// "Subtle (25%)": a preset's line in the menu.
pub fn blur_preset_label(amount: f32, name: &str) -> String {
    format!("{name} ({}%)", blur_percent(amount))
}

/// The preset `amount` is, if it is one (the slider can leave it between two).
pub fn blur_preset(amount: f32) -> Option<usize> {
    BLUR_PRESETS.iter().position(|(a, _)| blur_percent(*a) == blur_percent(amount))
}

/// What is behind the model: the lighting state's sky (the default), a neutral studio, or a solid grey.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BackdropKind {
    #[default]
    Skybox,
    Studio,
    Solid,
}

impl BackdropKind {
    pub const ALL: [BackdropKind; 3] = [BackdropKind::Skybox, BackdropKind::Studio, BackdropKind::Solid];

    pub fn label(self) -> &'static str {
        match self {
            BackdropKind::Skybox => text::RENDER_BACKGROUND_SKYBOX,
            BackdropKind::Studio => text::RENDER_BACKGROUND_STUDIO,
            BackdropKind::Solid => text::RENDER_BACKGROUND_SOLID,
        }
    }

    /// What the settings file holds: nothing for the skybox (the default is never written).
    pub fn saved_name(self) -> Option<&'static str> {
        match self {
            BackdropKind::Skybox => None,
            BackdropKind::Studio => Some("Studio"),
            BackdropKind::Solid => Some("Solid"),
        }
    }

    /// A saved name, in any case; one this version doesn't know is the skybox.
    pub fn from_saved(name: Option<&str>) -> BackdropKind {
        let name = name.unwrap_or_default();
        [BackdropKind::Studio, BackdropKind::Solid].into_iter().find(|k| k.saved_name().is_some_and(|n| n.eq_ignore_ascii_case(name))).unwrap_or_default()
    }
}

/// The background as the options keep it: which one, and the Solid grey and the Studio grid, each kept while another
/// background is chosen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Backdrop {
    pub kind: BackdropKind,
    /// The Solid grey's display level, 0 to [`MAX_SHADE`], in whole percents.
    pub shade: f32,
    pub grid: bool,
}

impl Default for Backdrop {
    fn default() -> Self {
        Backdrop { kind: BackdropKind::Skybox, shade: shade_amount(DEFAULT_SHADE), grid: false }
    }
}

impl Backdrop {
    /// From the settings file's three keys.
    pub fn from_saved(kind: Option<&str>, shade: Option<f32>, grid: bool) -> Backdrop {
        Backdrop { kind: BackdropKind::from_saved(kind), shade: shade.map_or(Backdrop::default().shade, shade_amount), grid }
    }

    /// What the renderer draws.
    pub fn renderer(&self) -> Background {
        match self.kind {
            BackdropKind::Skybox => Background::Skybox,
            BackdropKind::Studio => Background::Studio { grid: self.grid },
            BackdropKind::Solid => Background::Solid { shade: self.shade },
        }
    }
}

/// A Solid grey as whole percents, 0 to [`MAX_SHADE`] (what the slider shows and the file holds); not a number is the
/// default grey.
pub fn shade_percent(shade: f32) -> u32 {
    let shade = if shade.is_nan() { DEFAULT_SHADE } else { shade };
    (shade.clamp(0.0, MAX_SHADE) * 100.0).round() as u32
}

/// A saved or dragged grey as the renderer takes it: 0 to [`MAX_SHADE`] in whole percents.
pub fn shade_amount(value: f32) -> f32 {
    shade_percent(value) as f32 / 100.0
}

/// The Solid greys the menu offers: the level and its name.
pub const SHADE_PRESETS: [(f32, &str); 4] = [(0.1, "Near black"), (0.25, "Dark grey"), (0.45, "Mid grey"), (0.65, "Light grey")];

/// The loader's colours for the renderer: the theme's, as the kit's own 2D loader draws them.
pub fn loader_look(cx: &App) -> LoaderLook {
    let c = LoaderColors::of(cx);
    LoaderLook { background: c.background, background_lift: c.background_lift, accent: c.accent, accent_lift: c.accent_lift, dot: c.dot, light: c.light }
}

/// The lighting states, then the skies of `store` that can light a preview, as menu lines choosing for every preview.
pub(super) fn light_entries(hub: &WeakEntity<Hub>, current: &Light, store: Option<&ap_model::store::AssetStore>) -> Vec<MenuEntry> {
    let item = |light: Light, label: String| {
        let hub = hub.clone();
        let chosen = light == *current;
        MenuEntry::item(label, move |_, cx| {
            hub.update(cx, |h, cx| h.set_light(light.clone(), cx)).ok();
        })
        .checked(chosen)
    };
    let mut entries: Vec<MenuEntry> = PreviewLightState::ALL.iter().map(|&s| item(Light::Preset(s), pane_view::light_name(&Light::Preset(s)))).collect();
    let skies = store.map(pane_view::skies).unwrap_or_default();
    if !skies.is_empty() {
        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::Header(text::SKIES_HEADER.into()));
        entries.extend(skies.into_iter().map(|(ssi, sky)| item(Light::Ssi(ssi.clone()), ssi).detail(sky)));
    }
    entries
}

/// What a material is drawn on (APE's Shape menu), as menu lines choosing for every material preview.
pub(super) fn shape_entries(hub: &WeakEntity<Hub>, current: PreviewShape) -> Vec<MenuEntry> {
    PreviewShape::ALL
        .iter()
        .map(|&s| {
            let hub = hub.clone();
            MenuEntry::item(s.label(), move |_, cx| {
                hub.update(cx, |h, cx| h.set_shape(s, cx)).ok();
            })
            .checked(s == current)
        })
        .collect()
}

/// The two outputs, as a radio pair.
fn output_entries(hub: &WeakEntity<Hub>, sdr: bool) -> Vec<MenuEntry> {
    [(text::RENDER_OUTPUT_DISPLAY, false), (text::RENDER_OUTPUT_SDR, true)]
        .into_iter()
        .map(|(label, choice)| {
            let hub = hub.clone();
            MenuEntry::item(label, move |_, cx| {
                hub.update(cx, |h, cx| h.set_sdr_output(choice, cx)).ok();
            })
            .radio(choice == sdr)
        })
        .collect()
}

/// How bright HDR white is: Windows' own level, or one of the fixed ones. They can be chosen only while the output is
/// the display's (with sRGB chosen there is no HDR to set the white of, and each line says so).
fn white_entries(hub: &WeakEntity<Hub>, sdr: bool, white: Option<u32>, windows: Option<u32>) -> Vec<MenuEntry> {
    let level = |label: String, nits: Option<u32>| {
        let hub = hub.clone();
        MenuEntry::item(label, move |_, cx| {
            hub.update(cx, |h, cx| h.set_hdr_white(nits, cx)).ok();
        })
        .radio(nits == white)
        .disabled(sdr.then_some(text::RENDER_WHITE_NEEDS_HDR))
    };
    let mut entries = vec![level(text::render_white_windows(windows), None)];
    entries.extend(text::HDR_WHITE_LEVELS.iter().map(|&n| level(format!("{n} nits"), Some(n))));
    entries
}

fn blur_entries(hub: &WeakEntity<Hub>, blur: f32) -> Vec<MenuEntry> {
    let mut entries: Vec<MenuEntry> = BLUR_PRESETS
        .iter()
        .map(|&(amount, name)| {
            let hub = hub.clone();
            MenuEntry::item(blur_preset_label(amount, name), move |_, cx| {
                hub.update(cx, |h, cx| h.set_skybox_blur(amount, cx)).ok();
            })
            .radio(blur_preset(blur) == blur_preset(amount))
        })
        .collect();
    // The slider left it between two presets: the menu still says what is on.
    if blur_preset(blur).is_none() {
        entries.push(MenuEntry::item(blur_preset_label(blur, "Custom"), |_, _| {}).radio(true));
    }
    entries
}

impl Hub {
    /// Changes what is behind the model, for every preview, saved: the background, and the Solid grey and the
    /// Studio grid. The shade slider calls this as it is dragged: the file is written a second after the last change
    /// (AP-SET-04).
    pub(crate) fn update_backdrop(&mut self, change: impl FnOnce(&mut Backdrop), cx: &mut Context<Self>) {
        let old = self.shared.borrow().backdrop;
        let mut new = old;
        change(&mut new);
        new.shade = shade_amount(new.shade);
        if new == old {
            return;
        }
        self.shared.borrow_mut().backdrop = new;
        if let Some(s) = crate::persist::settings::get(cx) {
            s.update(cx, |s, _| {
                s.update(|u| {
                    u.preview_background = new.kind.saved_name().map(str::to_owned);
                    if new.shade != old.shade {
                        u.preview_background_shade = Some(new.shade);
                    }
                    u.preview_studio_grid = new.grid;
                })
            });
        }
        self.push_options(cx);
    }
}

/// A change to the background from a menu line or a control.
fn set_backdrop(hub: &WeakEntity<Hub>, change: impl FnOnce(&mut Backdrop) + 'static, cx: &mut App) {
    hub.update(cx, |h, cx| h.update_backdrop(change, cx)).ok();
}

/// "Dark grey (25%)": a grey's line in the menu.
pub fn shade_preset_label(shade: f32, name: &str) -> String {
    format!("{name} ({}%)", shade_percent(shade))
}

/// The preset `shade` is, if it is one.
pub fn shade_preset(shade: f32) -> Option<usize> {
    SHADE_PRESETS.iter().position(|(s, _)| shade_percent(*s) == shade_percent(shade))
}

/// The backgrounds as a radio list, the Studio grid, and the Solid greys (each choosable only with its background).
fn backdrop_entries(hub: &WeakEntity<Hub>, b: Backdrop) -> Vec<MenuEntry> {
    let mut entries: Vec<MenuEntry> = BackdropKind::ALL
        .iter()
        .map(|&kind| {
            let hub = hub.clone();
            MenuEntry::item(kind.label(), move |_, cx| set_backdrop(&hub, move |b| b.kind = kind, cx)).radio(kind == b.kind)
        })
        .collect();
    entries.push(MenuEntry::Separator);
    let grid = {
        let hub = hub.clone();
        let on = !b.grid;
        MenuEntry::item(text::RENDER_GRID_CHECK, move |_, cx| set_backdrop(&hub, move |b| b.grid = on, cx))
            .checked(b.grid)
            .disabled((b.kind != BackdropKind::Studio).then_some(text::RENDER_GRID_NEEDS_STUDIO))
    };
    entries.push(grid);
    entries.push(MenuEntry::Header(text::RENDER_SHADE.into()));
    let solid = b.kind == BackdropKind::Solid;
    entries.extend(SHADE_PRESETS.iter().map(|&(shade, name)| {
        let hub = hub.clone();
        MenuEntry::item(shade_preset_label(shade, name), move |_, cx| set_backdrop(&hub, move |b| b.shade = shade, cx))
            .radio(shade_preset(b.shade) == shade_preset(shade))
            .disabled((!solid).then_some(text::RENDER_SHADE_NEEDS_SOLID))
    }));
    // The slider left it between two greys: the menu still says which.
    if shade_preset(b.shade).is_none() {
        entries.push(MenuEntry::item(shade_preset_label(b.shade, "Custom"), |_, _| {}).radio(true).disabled((!solid).then_some(text::RENDER_SHADE_NEEDS_SOLID)));
    }
    entries
}

fn loader_entries(hub: &WeakEntity<Hub>, animated: bool) -> Vec<MenuEntry> {
    [(text::RENDER_LOADER_ANIMATED, true), (text::RENDER_LOADER_MINIMAL, false)]
        .into_iter()
        .map(|(label, choice)| {
            let hub = hub.clone();
            MenuEntry::item(label, move |_, cx| {
                hub.update(cx, |h, cx| h.set_loader_animated(choice, cx)).ok();
            })
            .radio(choice == animated)
        })
        .collect()
}

/// What the options are now, read once for a menu or the flyout.
struct Now {
    sdr: bool,
    white: Option<u32>,
    /// What Windows shows SDR white at on the current preview's display, when its last HDR frame said.
    windows: Option<u32>,
    blur: f32,
    backdrop: Backdrop,
    light: Light,
    shape: PreviewShape,
    animated: bool,
}

fn now(hub: &Hub, cx: &App) -> Now {
    let s = hub.shared.borrow();
    Now {
        sdr: s.sdr_output,
        white: s.hdr_white,
        windows: hub.current.as_ref().and_then(|p| p.read(cx).windows_white),
        blur: s.skybox_blur,
        backdrop: s.backdrop,
        light: s.light.clone(),
        shape: s.shape,
        animated: s.loader_animated,
    }
}

/// View › Preview rendering: the options as a menu. Empty before the window's hub exists.
pub fn menu(cx: &App) -> Vec<MenuEntry> {
    let Some(entity) = super::hub(cx) else { return Vec::new() };
    let hub = entity.read(cx);
    let weak = entity.downgrade();
    let n = now(hub, cx);
    let store = hub.document.as_ref().map(|d| &d.read(cx).store);
    let mut entries = vec![MenuEntry::Header(text::RENDER_OUTPUT_HEADER.into())];
    entries.extend(output_entries(&weak, n.sdr));
    entries.push(MenuEntry::submenu(text::RENDER_WHITE, white_entries(&weak, n.sdr, n.white, n.windows)));
    entries.push(MenuEntry::Separator);
    entries.push(MenuEntry::submenu(text::RENDER_BACKGROUND, backdrop_entries(&weak, n.backdrop)));
    // Only the sky is blurred: behind another background each line says so.
    let no_sky = (n.backdrop.kind != BackdropKind::Skybox).then_some(text::RENDER_BLUR_NEEDS_SKY);
    entries.push(MenuEntry::submenu(text::RENDER_BLUR, blur_entries(&weak, n.blur).into_iter().map(|e| e.disabled(no_sky)).collect()));
    entries.push(MenuEntry::submenu(text::RENDER_LIGHTING, light_entries(&weak, &n.light, store)));
    entries.push(MenuEntry::submenu(text::RENDER_SHAPE, shape_entries(&weak, n.shape)));
    entries.push(MenuEntry::Separator);
    entries.push(MenuEntry::submenu(text::RENDER_LOADER, loader_entries(&weak, n.animated)));
    entries
}

/// One line of the flyout: what it sets on the left, the control on the right.
fn row(label: &'static str, tip: &'static str, control: impl IntoElement) -> impl IntoElement {
    hstack().gap(Space::S2).align(Align::Center).min_height(ControlSize::Compact).child(text(Text::Body, label).fg(Fg::Muted).tooltip(tip)).child(spacer()).child(control)
}

/// The … button's panel in the Preview pane's header: the same options, the blur as a slider that follows the drag.
#[allow(clippy::too_many_lines, reason = "one flyout, top to bottom")]
pub(super) fn flyout(entity: &Entity<Hub>, cx: &App) -> AnyElement {
    let hub = entity.read(cx);
    let weak = entity.downgrade();
    let n = now(hub, cx);
    let store = hub.document.as_ref().map(|d| &d.read(cx).store);
    let material = hub.current.as_ref().is_some_and(|p| p.read(cx).kind == Kind::Material);

    let output = {
        let hub = weak.clone();
        Segmented::new("preview-opt-output", text::RENDER_OUTPUT_HEADER, vec![text::RENDER_OUTPUT_DISPLAY_SHORT.into(), text::RENDER_OUTPUT_SDR_SHORT.into()], usize::from(n.sdr))
            .compact()
            .on_pick(move |i, _, cx| {
                hub.update(cx, |h, cx| h.set_sdr_output(i == 1, cx)).ok();
            })
    };
    let white_label = match (n.sdr, n.white) {
        (true, _) => text::RENDER_WHITE_OFF.to_owned(),
        (false, Some(nits)) => format!("{nits} nits"),
        (false, None) => text::render_white_windows(n.windows),
    };
    let white = MenuButton::new("preview-opt-white", white_label, white_entries(&weak, n.sdr, n.white, n.windows)).outlined().size(ControlSize::Compact).accessible_name(text::RENDER_WHITE);
    let set_blur = {
        let hub = weak.clone();
        move |change: SliderChange, _: &mut Window, cx: &mut App| {
            let (SliderChange::Moved(percent) | SliderChange::Released(percent)) = change;
            hub.update(cx, |h, cx| h.set_skybox_blur(percent / 100.0, cx)).ok();
        }
    };
    let blur = blur_percent(n.blur);
    let background = {
        let hub = weak.clone();
        let labels = BackdropKind::ALL.iter().map(|k| SharedString::from(k.label())).collect();
        let chosen = BackdropKind::ALL.iter().position(|k| *k == n.backdrop.kind).unwrap_or_default();
        Segmented::new("preview-opt-background", text::RENDER_BACKGROUND, labels, chosen).compact().on_pick(move |i, _, cx| {
            let kind = BackdropKind::ALL.get(i).copied().unwrap_or_default();
            set_backdrop(&hub, move |b| b.kind = kind, cx);
        })
    };
    // The chosen background's own setting, under it, and only that one: the sky's blur, the Studio's grid, or the
    // Solid grey. A setting of a background that isn't showing would be a dead control.
    let backdrop_detail = match n.backdrop.kind {
        BackdropKind::Skybox => Some(
            vstack()
                .gap(Space::S1_5)
                .child(
                    hstack()
                        .align(Align::Center)
                        .child(text(Text::Body, text::RENDER_BLUR).fg(Fg::Muted).tooltip(text::RENDER_BLUR_TIP))
                        .child(spacer())
                        .child(text(Text::MonoSmall, format!("{blur}%")).fg(Fg::Subtle)),
                )
                .child(hstack().child(Slider::new("preview-opt-blur", text::RENDER_BLUR, 0., 100., 1., blur as f32).large_step(25.).on_change(set_blur)))
                .into_any_element(),
        ),
        BackdropKind::Studio => {
            let hub = weak.clone();
            let grid = Checkbox::new("preview-opt-grid", text::RENDER_GRID_CHECK, n.backdrop.grid).tooltip(text::RENDER_GRID_TIP).on_toggle(move |on, _, cx| {
                set_backdrop(&hub, move |b| b.grid = on, cx);
            });
            Some(hstack().child(grid).child(spacer()).into_any_element())
        }
        BackdropKind::Solid => {
            let hub = weak.clone();
            let shade = shade_percent(n.backdrop.shade);
            let set_shade = move |change: SliderChange, _: &mut Window, cx: &mut App| {
                let (SliderChange::Moved(percent) | SliderChange::Released(percent)) = change;
                set_backdrop(&hub, move |b| b.shade = percent / 100.0, cx);
            };
            Some(
                vstack()
                    .gap(Space::S1_5)
                    .child(
                        hstack()
                            .align(Align::Center)
                            .child(text(Text::Body, text::RENDER_SHADE).fg(Fg::Muted).tooltip(text::RENDER_SHADE_TIP))
                            .child(spacer())
                            .child(text(Text::MonoSmall, format!("{shade}%")).fg(Fg::Subtle)),
                    )
                    .child(hstack().child(Slider::new("preview-opt-shade", text::RENDER_SHADE, 0., (MAX_SHADE * 100.).round(), 1., shade as f32).large_step(5.).on_change(set_shade)))
                    .into_any_element(),
            )
        }
    };
    let lighting = MenuButton::new("preview-opt-lighting", pane_view::light_name(&n.light), light_entries(&weak, &n.light, store)).outlined().size(ControlSize::Compact).accessible_name(text::RENDER_LIGHTING);
    let shape = MenuButton::new("preview-opt-shape", n.shape.label(), shape_entries(&weak, n.shape)).outlined().size(ControlSize::Compact).accessible_name(text::RENDER_SHAPE);
    let loader = {
        let hub = weak.clone();
        Checkbox::new("preview-opt-loader", text::RENDER_LOADER_CHECK, n.animated).on_toggle(move |on, _, cx| {
            hub.update(cx, |h, cx| h.set_loader_animated(on, cx)).ok();
        })
    };
    vstack()
        .gap(Space::S1_5)
        .child(text(Text::BodyStrong, text::RENDER_TITLE))
        .child(row(text::RENDER_OUTPUT_HEADER, text::OUTPUT_TIP, output))
        .child(row(text::RENDER_WHITE, text::RENDER_WHITE_TIP, white))
        .child(divider())
        .child(row(text::RENDER_BACKGROUND, text::RENDER_BACKGROUND_TIP, background))
        .children(backdrop_detail)
        .child(divider())
        .child(row(text::RENDER_LIGHTING, text::LIGHTING_TIP, lighting))
        .child(row(text::RENDER_SHAPE, if material { text::SHAPE_TIP } else { text::RENDER_SHAPE_IDLE_TIP }, shape))
        .child(divider())
        .child(hstack().child(loader).child(spacer()))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_blur_presets_are_the_five_the_menu_names() {
        let lines: Vec<String> = BLUR_PRESETS.iter().map(|&(a, n)| blur_preset_label(a, n)).collect();
        assert_eq!(lines, ["Off (0%)", "Subtle (25%)", "Medium (50%)", "Heavy (75%)", "Maximum (100%)"]);
        assert_eq!(BLUR_PRESETS[0].0, 0.0, "off is the renderer's untouched frame");
    }

    #[test]
    fn a_blur_amount_is_whole_percents_between_none_and_all() {
        assert_eq!((blur_percent(0.0), blur_percent(0.374), blur_percent(1.0)), (0, 37, 100));
        assert_eq!((blur_percent(-2.0), blur_percent(9.0), blur_percent(f32::NAN)), (0, 100, 0), "a damaged file's number is clamped");
        assert_eq!((blur_amount(0.374), blur_amount(7.0), blur_amount(f32::NAN)), (0.37, 1.0, 0.0));
        // The slider's percents come back as the amount they were.
        for percent in 0..=100u32 {
            assert_eq!(blur_percent(blur_amount(percent as f32 / 100.0)), percent);
        }
    }

    #[test]
    fn the_menu_marks_the_preset_the_slider_is_on_and_none_between_two() {
        assert_eq!(blur_preset(0.0), Some(0));
        assert_eq!(blur_preset(0.25), Some(1));
        assert_eq!(blur_preset(0.251), Some(1), "the same whole percent");
        assert_eq!(blur_preset(1.0), Some(4));
        assert_eq!(blur_preset(0.37), None);
        assert_eq!(blur_preset_label(0.37, "Custom"), "Custom (37%)");
    }

    #[test]
    fn the_background_defaults_to_the_skybox_and_reads_back_from_the_file() {
        let d = Backdrop::default();
        assert_eq!((d.kind, d.renderer()), (BackdropKind::Skybox, Background::Skybox), "the sky, APE's frame, unless chosen");
        assert_eq!(Backdrop::from_saved(None, None, false), d, "a file without the keys");
        assert_eq!(BackdropKind::from_saved(Some("studio")), BackdropKind::Studio, "any case");
        assert_eq!(BackdropKind::from_saved(Some("Solid")), BackdropKind::Solid);
        assert_eq!(BackdropKind::from_saved(Some("Mirror")), BackdropKind::Skybox, "a name this version doesn't know");
        assert_eq!(BackdropKind::from_saved(Some("Skybox")), BackdropKind::Skybox);
        // Every kind writes the name it reads back from; the default writes none.
        for kind in BackdropKind::ALL {
            assert_eq!(BackdropKind::from_saved(kind.saved_name()), kind);
        }
        assert_eq!(BackdropKind::Skybox.saved_name(), None);
        // Each background draws its own setting, and keeps the other's for when it comes back.
        let b = Backdrop::from_saved(Some("Studio"), Some(0.4), true);
        assert_eq!(b.renderer(), Background::Studio { grid: true });
        assert_eq!(Backdrop { kind: BackdropKind::Solid, ..b }.renderer(), Background::Solid { shade: 0.4 });
    }

    #[test]
    fn a_shade_is_whole_percents_up_to_the_lightest_grey() {
        assert_eq!((shade_percent(0.0), shade_percent(0.374), shade_percent(MAX_SHADE)), (0, 37, 70));
        assert_eq!((shade_percent(-1.0), shade_percent(9.0)), (0, 70), "a damaged file's number is clamped");
        assert_eq!(shade_percent(f32::NAN), shade_percent(DEFAULT_SHADE), "not a number is the default grey");
        assert_eq!(Backdrop::from_saved(Some("Solid"), Some(f32::NAN), false).shade, Backdrop::default().shade);
        assert_eq!(Backdrop::from_saved(Some("Solid"), Some(3.0), false).shade, 0.7);
        for percent in 0..=70u32 {
            assert_eq!(shade_percent(shade_amount(percent as f32 / 100.0)), percent, "the slider's percents come back");
        }
        // The menu's greys are inside the range, named with their percents, and found again from the slider.
        let lines: Vec<String> = SHADE_PRESETS.iter().map(|&(s, n)| shade_preset_label(s, n)).collect();
        assert_eq!(lines, ["Near black (10%)", "Dark grey (25%)", "Mid grey (45%)", "Light grey (65%)"]);
        assert!(SHADE_PRESETS.iter().all(|(s, _)| *s <= MAX_SHADE));
        assert_eq!(shade_preset(DEFAULT_SHADE), Some(1), "the default grey is a preset");
        assert_eq!(shade_preset(0.33), None);
    }

    #[test]
    fn the_loader_is_the_same_numbers_in_the_renderer_and_in_the_kit() {
        use ap_render::preview::loader as render;
        use titanium::loader_canvas as kit;
        for width in [120.0, 299.0, 300.0, 900.0] {
            assert_eq!(render::dot_pitch(width), kit::dot_pitch(width), "{width}");
        }
        assert_eq!((render::DOT_RADIUS, render::MAX_NODES, render::MAX_EDGES), (kit::DOT_RADIUS, kit::MAX_NODES, kit::MAX_EDGES));
        for scale in [1.0, 1.25, 1.5, 2.0] {
            assert_eq!(render::hairline(scale), kit::hairline(scale));
        }
        for a in 0..64u32 {
            for b in 0..12u32 {
                assert_eq!(render::hash(a, b), kit::hash(a, b), "({a}, {b})");
                assert_eq!(render::dot_centre(a, b, 16.0), kit::dot_centre(a, b, 16.0));
            }
        }
        // The constellation, node for node and edge for edge, at any size and moment: the 2D loader hands over to the
        // viewport's without a node moving.
        for extent in [(180.0, 120.0), (640.0, 400.0), (1280.0, 720.0), (2560.0, 1440.0)] {
            for time in [0.0, 1.5, 37.25, 3599.0] {
                let (rn, re) = render::constellation(extent, time);
                let (kn, ke) = kit::constellation(extent, time);
                assert_eq!(rn.len(), kn.len());
                assert!(rn.iter().zip(&kn).all(|(r, k)| (r.x, r.y, r.radius, r.glow) == (k.x, k.y, k.radius, k.glow)), "{extent:?} {time}");
                assert_eq!(re.len(), ke.len());
                assert!(re.iter().zip(&ke).all(|(r, k)| (r.a, r.b, r.alpha, r.pulse) == (k.a, k.b, k.alpha, k.pulse)), "{extent:?} {time}");
            }
        }
        // The vignette and the mist, in a dark theme and a light one, and the dots on them.
        let dark = render::LoaderLook::default();
        let light = render::LoaderLook { background: [0.9, 0.92, 0.94], background_lift: [0.96, 0.97, 0.98], dot: [0.45, 0.48, 0.55], light: true, ..dark };
        let tints = render::light_tints(&ap_render::environment::Light::default());
        for look in [dark, light] {
            let colors = kit::LoaderColors { background: look.background, background_lift: look.background_lift, accent: look.accent, accent_lift: look.accent_lift, dot: look.dot, light: look.light };
            assert_eq!(render::tints_of(&look, tints), kit::tints_of(&colors, tints));
            for y in (0..600).step_by(37) {
                for x in (0..900).step_by(41) {
                    let at = (x as f32, y as f32);
                    let (r, k) = (render::backdrop(at, (900.0, 600.0), 12.5, &look, tints), kit::backdrop_color(at, (900.0, 600.0), 12.5, &colors, tints));
                    assert_eq!(r, k, "{at:?}");
                    let n = (at.0 / 900.0, at.1 / 600.0);
                    assert_eq!(render::dot_alpha(n, r.1), kit::dot_alpha(n, k.1));
                    assert_eq!(render::network_fade(n), kit::network_fade(n));
                }
            }
        }
    }

    #[test]
    fn the_loader_waits_as_long_as_loading_ever_did() {
        assert_eq!(ap_render::preview::loader::DEBOUNCE.as_millis(), u128::from(super::super::pane::LOADING_DELAY_MS));
    }
}
