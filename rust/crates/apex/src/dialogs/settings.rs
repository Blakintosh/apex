//! Settings (Tools > Settings…): Apex's own preferences, new in the port (0.4.4 had none). A change is kept as it is made.
//!
//! Preview: the default viewhands an animation's preview draws when nothing else names any, and whether they win over
//! the weapon's `handModel` (ap_render's `hand_candidates` sets the order). A preview's own Viewhands flyout sets the
//! same default (Set as default); its per-tab choices (camera, hands, weapon) stay with the tab and never touch a GDT.

use std::rc::Rc;

use titanium::prelude::*;

use crate::editor::widgets::{kind_dot, suggestions};
use crate::persist::settings;
use crate::workbench::Workbench;

/// The default field's hint.
pub const HANDS_HINT: &str = "Drawn on an animation whose previewModel isn't a usable xmodel, when it fits the anim's skeleton. Set it here or with Set as default in a preview's Viewhands flyout.";

/// The order an animation preview looks for viewhands in, as the switch sets it (ap_render's `choose_hands`).
pub fn hands_order(prefer_default: bool) -> String {
    let (first, second) = if prefer_default { ("your default", "the weapon's handModel") } else { ("the weapon's handModel", "your default") };
    format!(
        "Order: viewhands chosen in that preview, the animation's previewModel, {first}, {second}, the previewModel most anims on its skeleton use, then the last you chose. Hands that don't fit the skeleton are skipped, and the preview says why."
    )
}

/// What the field says about a name typed: `None` when it can be kept. Without an install nothing can be checked, so
/// any name is kept.
pub fn check_hands(name: &str, known: Option<bool>) -> Option<String> {
    (!name.is_empty() && known == Some(false)).then(|| format!("{name} isn't an xmodel in the loaded GDTs."))
}

struct SettingsDialog {
    hands: Entity<RefField>,
    prefer: bool,
    grayscale: bool,
    error: Option<SharedString>,
    document: Option<Entity<crate::document::Document>>,
    _sub: Subscription,
}

impl SettingsDialog {
    fn new(document: Option<Entity<crate::document::Document>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let saved = settings::snapshot(cx);
        let doc = document.clone();
        let source: RefSource = Rc::new(move |q, _, cx| match &doc {
            Some(d) => Task::ready(suggestions(&d.read(cx).store, "xmodel", &q)),
            None => Task::ready(Vec::new()),
        });
        let hands = cx.new(|cx| {
            RefField::with_placeholder(
                "Default viewhands",
                kind_dot("xmodel"),
                "xmodel",
                saved.default_viewhands.clone().unwrap_or_default(),
                "None: the weapon's handModel",
                source,
                window,
                cx,
            )
        });
        let sub = cx.subscribe_in(&hands, window, |this: &mut Self, _, event: &RefEvent, window, cx| {
            if let RefEvent::Commit(name) = event {
                this.set_hands(name.trim(), window, cx);
            }
        });
        SettingsDialog { hands, prefer: saved.prefer_default_viewhands, grayscale: saved.grayscale_text, error: None, document, _sub: sub }
    }

    fn set_hands(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let known = self.document.as_ref().map(|d| d.read(cx).store.find_typed("xmodel", name).is_some());
        self.error = check_hands(name, known).map(Into::into);
        if self.error.is_none() {
            let value = (!name.is_empty()).then(|| name.to_owned());
            keep(cx, move |u| u.default_viewhands = value);
        }
        window.refresh();
        cx.notify();
    }

    fn set_grayscale(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.grayscale = on;
        keep(cx, move |u| u.grayscale_text = on);
        apply_text_smoothing(on, cx);
        window.refresh();
        cx.notify();
    }

    fn set_prefer(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.prefer = on;
        keep(cx, move |u| u.prefer_default_viewhands = on);
        window.refresh();
        cx.notify();
    }
}

/// Grayscale text smoothing, or the platform's (ClearType when Windows has it on). ClearType's colour fringes assume
/// an RGB-stripe LCD, and on an OLED panel they make small text look grainy; browsers draw grayscale too.
pub(crate) fn apply_text_smoothing(grayscale: bool, cx: &mut App) {
    use titanium::actions::gpui::TextRenderingMode;
    cx.set_text_rendering_mode(if grayscale { TextRenderingMode::Grayscale } else { TextRenderingMode::PlatformDefault });
    cx.refresh_windows();
}

/// Changes the settings and tells everything that follows them (open previews reload).
fn keep(cx: &mut App, change: impl FnOnce(&mut ap_files::settings::UiSettings)) {
    if let Some(s) = settings::get(cx) {
        s.update(cx, |s, cx| {
            s.update(change);
            cx.notify();
        });
    }
}

impl Workbench {
    /// Tools > Settings…
    pub(crate) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if titanium::overlay::is_dialog_open(window, cx) {
            return;
        }
        let back = cx.entity();
        let document = self.document.clone();
        let state = cx.new(|cx| SettingsDialog::new(document, window, cx));
        titanium::overlay::open_dialog(window, cx, move |_, cx| {
            let s = state.read(cx);
            let this = state.clone();
            let smooth = state.clone();
            let mut body = vstack()
                .gap(Space::S3)
                .child(text(Text::Subhead, "Preview"))
                .child(
                    Field::new("Default viewhands", s.hands.clone())
                        .error(s.error.clone())
                        .hint(HANDS_HINT),
                )
                .child(Checkbox::new("settings-prefer-default", "Prefer my default over the weapon's handModel", s.prefer).on_toggle(
                    move |on, window, cx| this.update(cx, |s, cx| s.set_prefer(on, window, cx)),
                ))
                .child(text(Text::Caption, hands_order(s.prefer)).fg(Fg::Subtle))
                .child(text(Text::Subhead, "Display"))
                .child(
                    Field::new(
                        "Text smoothing",
                        Checkbox::new("settings-grayscale-text", "Grayscale text smoothing", s.grayscale)
                            .on_toggle(move |on, window, cx| smooth.update(cx, |s, cx| s.set_grayscale(on, window, cx))),
                    )
                    .hint("Sharper on OLED screens. Off uses Windows' ClearType."),
                );
            body = body.child(text(Text::Subhead, "Extensions"));
            let saved = settings::snapshot(cx);
            let installed = s.document.as_ref().map(|d| d.read(cx).installed_extensions.manifests()).unwrap_or_default();
            if installed.is_empty() {
                body = body.child(text(Text::Body, "No extensions found."));
            }
            for (index, manifest) in installed.iter().enumerate() {
                let id = manifest.id.clone();
                let enabled = !saved.disabled_extensions.contains(&id);
                let label = format!("{} ({id})", manifest.display_title());
                body = body.child(Checkbox::new(("extension", index), label, enabled).on_toggle(move |on, window, cx| {
                    keep(cx, |u| {
                        if on {
                            u.disabled_extensions.remove(&id);
                        } else {
                            u.disabled_extensions.insert(id.clone());
                        }
                    });
                    window.refresh();
                }));
            }
            let providers: Vec<_> = installed.iter().filter(|m| m.provides_recoil()).collect();
            if providers.len() > 1 {
                body = body.child(text(Text::Subhead, "Preferred recoil provider"));
                body = body.child(Radio::new("provider-auto", "Automatic", saved.recoil_provider.is_none()).on_pick(|window, cx| {
                    keep(cx, |u| u.recoil_provider = None);
                    window.refresh();
                }));
                for (index, manifest) in providers.iter().enumerate() {
                    let id = manifest.id.clone();
                    let selected = saved.recoil_provider.as_ref() == Some(&id);
                    body = body.child(Radio::new(("provider", index), id.clone(), selected).on_pick(move |window, cx| {
                        keep(cx, |u| u.recoil_provider = Some(id.clone()));
                        window.refresh();
                    }));
                }
            }
            let scroll = vstack().max_height(ListHeight::Tall).scroll("settings-scroll").child(body);
            DialogSpec::message("Settings", scroll, "Close").on_close(super::refocus(&back))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_order_follows_the_switch() {
        let on = hands_order(true);
        assert!(on.find("your default") < on.find("handModel"));
        let off = hands_order(false);
        assert!(off.find("handModel") < off.find("your default"));
        assert!(on.starts_with("Order: viewhands chosen in that preview, the animation's previewModel"));
    }

    #[test]
    fn a_default_viewhands_name_is_kept_when_it_is_empty_unchecked_or_an_xmodel() {
        assert_eq!(check_hands("", Some(false)), None, "empty clears the default");
        assert_eq!(check_hands("hands_a", None), None, "no install: nothing to check against");
        assert_eq!(check_hands("hands_a", Some(true)), None);
        assert_eq!(check_hands("hands_a", Some(false)).as_deref(), Some("hands_a isn't an xmodel in the loaded GDTs."));
    }
}
