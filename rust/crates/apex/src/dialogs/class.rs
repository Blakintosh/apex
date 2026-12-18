//! Change weapon class… (AP-BRW-42): a weapon's class is the deffile its root asset's GDT header names, and its
//! derived assets take it from there, so the root and every asset derived from it change together. The dialog says
//! from what to what, what the new class can't hold as it is (a pick per choice it doesn't offer, the keys it has no
//! field for), and has one button. The change is one undo step in the store; nothing touches the session until Change.

use ap_model::query::group_thousands;
use ap_model::record::RecordId;
use ap_model::store::UNKNOWN_TYPE;
use ap_model::weapon_class::{self, Pick, RemapPlan};
use titanium::prelude::*;

use crate::clock;
use crate::document::Document;
use crate::workbench::Workbench;

/// The class a weapon of `from` most often goes to (a bullet weapon to a projectile one), else the first.
pub fn default_target(from: &str, targets: &[String]) -> usize {
    let want = |t: &str| targets.iter().position(|x| x.eq_ignore_ascii_case(t));
    let preferred = match from.to_lowercase().as_str() {
        "bulletweapon" => want("projectileweapon"),
        "projectileweapon" => want("bulletweapon"),
        "dualwieldweapon" => want("bulletweapon"),
        "dualwieldprojectileweapon" => want("projectileweapon"),
        _ => None,
    };
    preferred.unwrap_or(0)
}

/// "1 value carries over" / "2 values carry over".
fn count(n: usize, one: &str, many: &str) -> String {
    format!("{} {}", group_thousands(n), if n == 1 { one } else { many })
}

/// Who changes: the asset and the derived assets with it; or, opened on a derived asset, the root it takes its class
/// from.
pub fn intro(opened: &str, root: &str, family: &[String]) -> String {
    let kids = family.len().saturating_sub(1);
    let derived = match kids {
        0 => String::new(),
        1 => format!(" Its derived asset, {}, takes the new class with it.", family[1]),
        2..=3 => format!(" Its {kids} derived assets take the new class with it: {}.", family[1..].join(", ")),
        _ => format!(" Its {kids} derived assets take the new class with it."),
    };
    if opened != root {
        let together = if kids == 1 {
            " The two change together.".to_owned()
        } else {
            format!(" {root} and its {kids} derived assets change together.")
        };
        return format!(
            "{opened} takes its class from {root}, the asset it derives from, so the class changes there.{together}"
        );
    }
    format!("{root} becomes a different kind of weapon.{derived}")
}

struct ClassDialog {
    document: Entity<Document>,
    bench: WeakEntity<Workbench>,
    root: RecordId,
    from: String,
    family_len: usize,
    intro: String,
    targets: Vec<String>,
    target_at: usize,
    target_field: Entity<ChoiceField>,
    plan: Option<RemapPlan>,
    /// One field per choice the new class lacks, and the value it holds.
    choices: Vec<(Entity<ChoiceField>, String)>,
    keep: bool,
    _subs: Vec<Subscription>,
    _choice_subs: Vec<Subscription>,
}

impl ClassDialog {
    #[allow(clippy::too_many_arguments, reason = "everything the dialog is made of")]
    fn new(
        document: Entity<Document>,
        bench: WeakEntity<Workbench>,
        opened: RecordId,
        root: RecordId,
        targets: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (from, intro_text, family_len) = {
            let store = &document.read(cx).store;
            let family: Vec<String> =
                store.family_of(root).iter().map(|&r| store.record(r).name().to_owned()).collect();
            (
                store.record(root).type_name().to_owned(),
                intro(store.record(opened).name(), store.record(root).name(), &family),
                family.len(),
            )
        };
        let target_at = default_target(&from, &targets);
        let options: Vec<ChoiceOption> = targets.iter().map(|t| ChoiceOption::new(t.clone())).collect();
        let target_field = cx.new(|cx| {
            let mut f = ChoiceField::new("New class", options, Some(target_at), window, cx);
            f.set_boxed(true, cx);
            f
        });
        let sub = cx.subscribe_in(&target_field, window, |this: &mut Self, _, ChoiceEvent::Pick(i), window, cx| {
            this.target_at = *i;
            this.replan(window, cx);
        });
        let mut dialog = ClassDialog {
            document,
            bench,
            root,
            from,
            family_len,
            intro: intro_text,
            targets,
            target_at,
            target_field,
            plan: None,
            choices: Vec::new(),
            keep: false,
            _subs: vec![sub],
            _choice_subs: Vec::new(),
        };
        dialog.replan(window, cx);
        dialog
    }

    fn target(&self) -> &str {
        &self.targets[self.target_at]
    }

    /// The plan for the chosen class, and a pick per choice it lacks starting at the class's default.
    fn replan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.target().to_owned();
        self.plan = self.document.read(cx).store.plan_class_change(self.root, &target);
        self.choices.clear();
        self._choice_subs.clear();
        if let Some(plan) = self.plan.clone() {
            for (i, choice) in plan.choices.iter().enumerate() {
                let suggested = choice.suggested().to_owned();
                let options: Vec<ChoiceOption> =
                    choice.def.choices.iter().map(|c| ChoiceOption::new(c.clone())).collect();
                let at = choice.def.choices.iter().position(|c| *c == suggested);
                let label = format!("New value for {} (was {})", choice.def.label, choice.old_value);
                let field = cx.new(|cx| {
                    let mut f = ChoiceField::new(label, options, at, window, cx);
                    f.set_boxed(true, cx);
                    f
                });
                self._choice_subs.push(cx.subscribe_in(
                    &field,
                    window,
                    move |this: &mut Self, _, ChoiceEvent::Pick(k), window, cx| {
                        if let Some(plan) = &this.plan
                            && let Some(value) = plan.choices.get(i).and_then(|c| c.def.choices.get(*k)).cloned()
                            && let Some(slot) = this.choices.get_mut(i)
                        {
                            slot.1 = value;
                        }
                        window.refresh();
                        cx.notify();
                    },
                ));
                self.choices.push((field, suggested));
            }
        }
        window.refresh();
        cx.notify();
    }

    fn picks(&self) -> Vec<Pick> {
        let Some(plan) = &self.plan else { return Vec::new() };
        plan.choices
            .iter()
            .zip(&self.choices)
            .map(|(c, (_, value))| Pick {
                key: c.def.key.clone(),
                old_value: c.old_value.clone(),
                value: value.clone(),
            })
            .collect()
    }

    fn action_label(&self) -> String {
        if self.family_len == 1 { "Change class".to_owned() } else { format!("Change {} assets", self.family_len) }
    }

    #[allow(
        clippy::too_many_lines,
        reason = "one section per kind of thing the new class can't hold, read top to bottom"
    )]
    fn body(&self, state: &Entity<Self>) -> Stack {
        let mut body = vstack().gap(Space::S4).child(text(Text::Body, self.intro.clone()).fg(Fg::Muted));
        let target = self.target().to_owned();
        body = body.child(
            hstack()
                .gap(Space::S3)
                .align(Align::Center)
                .child(Field::new(
                    "From",
                    panel(Surface::Raised)
                        .border(Border::Default)
                        .radius(Radius::Sm)
                        .pad(Space::S2)
                        .child(text(Text::Mono, self.from.clone()).fg(Fg::Muted)),
                ))
                .child(text(Text::Body, "→").fg(Fg::Subtle))
                .child(Field::new("To", self.target_field.clone())),
        );
        let Some(plan) = &self.plan else {
            return body.child(text(Text::Body, format!("Apex has no deffile for {target}.")).intent(Intent::Danger));
        };
        let mut summary = vstack()
            .gap(Space::S1)
            .child(text(Text::Caption, count(plan.carried, "value carries over", "values carry over")).fg(Fg::Muted));
        if !plan.choices.is_empty() {
            summary = summary.child(
                text(Text::Caption, count(plan.choices.len(), "needs a new value", "need a new value"))
                    .intent(Intent::Caution),
            );
        }
        let orphans = plan.orphans.len();
        summary = summary.child(
            text(
                Text::Caption,
                format!("{} {} in {target}", group_thousands(orphans), if orphans == 1 { "isn't" } else { "aren't" }),
            )
            .fg(Fg::Muted),
        );
        let new_fields = plan.new_fields;
        summary = summary.child(
            text(
                Text::Caption,
                format!(
                    "{} new, at {}",
                    group_thousands(new_fields),
                    if new_fields == 1 { "its default" } else { "their defaults" }
                ),
            )
            .fg(Fg::Muted),
        );
        body = body.child(panel(Surface::Sunken).radius(Radius::Sm).pad(Space::S3).child(summary));
        if plan.choices.is_empty() && plan.orphans.is_empty() {
            return body.child(text(Text::Body, "Every value carries over as it is.").fg(Fg::Muted));
        }
        let mut details = vstack().scroll("class-details").max_height(ListHeight::Medium).gap(Space::S4);
        if !plan.choices.is_empty() {
            let mut rows = vstack().gap(Space::S2);
            for (c, (field, _)) in plan.choices.iter().zip(&self.choices) {
                let holders = if self.family_len > 1 {
                    if c.assets == 1 { "in 1 asset".to_owned() } else { format!("in {} assets", c.assets) }
                } else {
                    String::new()
                };
                rows = rows.child(
                    hstack()
                        .gap(Space::S3)
                        .align(Align::Center)
                        .child(
                            vstack()
                                .width(Width::FieldShort)
                                .child(text(Text::Body, c.def.label.clone()).truncate())
                                .child(text(Text::Micro, c.def.key.clone()).fg(Fg::Subtle)),
                        )
                        .child(
                            hstack()
                                .grow()
                                .gap(Space::S2)
                                .child(text(Text::MonoSmall, c.old_value.clone()).fg(Fg::Muted).strike())
                                .child(text(Text::Micro, holders).fg(Fg::Subtle)),
                        )
                        .child(text(Text::Body, "→").fg(Fg::Subtle))
                        .child(vstack().width(Width::FieldShort).child(field.clone())),
                );
            }
            details = details.child(
                vstack()
                    .gap(Space::S2)
                    .child(text(Text::BodyStrong, "Needs a new value"))
                    .child(
                        text(
                            Text::Caption,
                            format!("{target} doesn't offer these. Each starts at {target}'s default."),
                        )
                        .fg(Fg::Subtle),
                    )
                    .child(rows),
            );
        }
        if !plan.orphans.is_empty() {
            let set: Vec<_> = plan.orphans.iter().filter(|o| !o.at_default).collect();
            let defaults = plan.orphans.len() - set.len();
            let note = if plan.orphans.len() == 1 {
                "1 value its deffile has no field for".to_owned()
            } else {
                format!("{} values its deffile has no field for", group_thousands(plan.orphans.len()))
            };
            let mut section = vstack()
                .gap(Space::S2)
                .child(text(Text::BodyStrong, format!("Not in {target}")))
                .child(text(Text::Caption, note).fg(Fg::Subtle));
            if !set.is_empty() {
                let mut list = vstack().gap(Space::S1);
                for o in &set {
                    let holders = if self.family_len > 1 {
                        if o.assets == 1 { "1 asset".to_owned() } else { format!("{} assets", o.assets) }
                    } else {
                        String::new()
                    };
                    list = list.child(
                        hstack()
                            .gap(Space::S3)
                            .child(vstack().grow().child(text(Text::MonoSmall, o.key.clone()).truncate()))
                            .child(
                                vstack().grow().child(text(Text::MonoSmall, o.value.clone()).fg(Fg::Muted).truncate()),
                            )
                            .child(text(Text::Micro, holders).fg(Fg::Subtle)),
                    );
                }
                section = section
                    .child(panel(Surface::Card).border(Border::Default).radius(Radius::Sm).pad(Space::S2).child(list));
            }
            if defaults > 0 {
                let line = if set.is_empty() {
                    format!("All {} are at {}'s defaults.", group_thousands(defaults), self.from)
                } else {
                    format!("and {} more at {}'s defaults", group_thousands(defaults), self.from)
                };
                section = section.child(text(Text::Caption, line).fg(Fg::Subtle));
            }
            let toggle = state.clone();
            section = section.child(
                Checkbox::new(
                    "keep-orphans",
                    "Keep them in the GDT anyway (APE and the linker ignore them)",
                    self.keep,
                )
                .on_toggle(move |_, window, cx| {
                    toggle.update(cx, |s, cx| {
                        s.keep = !s.keep;
                        cx.notify();
                    });
                    window.refresh();
                }),
            );
            details = details.child(section);
        }
        body.child(details)
    }
}

impl Workbench {
    /// Change weapon class… for the family `id` belongs to.
    pub(crate) fn open_change_class(&mut self, id: RecordId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(document) = self.document.clone() else { return };
        if titanium::overlay::is_dialog_open(window, cx) || self.placement_blocked(cx) {
            return;
        }
        let (root, targets, problem) = {
            let store = &document.read(cx).store;
            let rec = store.record(id);
            let name = rec.name().to_owned();
            if !rec.is_live() {
                return;
            }
            let unknown = rec.type_name().eq_ignore_ascii_case(UNKNOWN_TYPE);
            if unknown {
                (
                    None,
                    Vec::new(),
                    Some(format!(
                        "Can't change {name}'s class: Apex doesn't know it, because its parent isn't in any loaded GDT."
                    )),
                )
            } else if !ap_model::store::is_weapon_type(rec.type_name()) {
                (
                    None,
                    Vec::new(),
                    Some(format!(
                        "{name} is a {}, not a weapon: only weapons have a class to change.",
                        rec.type_name()
                    )),
                )
            } else if let Some(root) = store.root_of(id) {
                let root_type = store.record(root).type_name().to_owned();
                let names = store.schema_type_names();
                let targets = weapon_class::targets(&root_type, names.iter().map(String::as_str));
                if targets.is_empty() {
                    let rn = store.record(root).name().to_owned();
                    (
                        None,
                        Vec::new(),
                        Some(format!(
                            "There's no other weapon class to change {rn} to: the deffiles Apex loaded have no weapon type besides {root_type}."
                        )),
                    )
                } else {
                    (Some(root), targets, None)
                }
            } else {
                let parent = rec.parent().unwrap_or_default().to_owned();
                (
                    None,
                    Vec::new(),
                    Some(format!(
                        "Can't change {name}'s class: it comes from {parent}'s chain, and part of that chain isn't in any loaded GDT."
                    )),
                )
            }
        };
        if let Some(text) = problem {
            self.alert("Can't change the class", text, window, cx);
            return;
        }
        let Some(root) = root else { return };
        let bench = cx.weak_entity();
        let back = cx.entity();
        let state = cx.new(|cx| ClassDialog::new(document, bench, id, root, targets, window, cx));
        titanium::overlay::open_dialog(window, cx, move |_, cx| {
            let s = state.read(cx);
            let body = s.body(&state);
            let label = s.action_label();
            let state = state.clone();
            let mut spec = DialogSpec::new("Change weapon class", body, Verb::new(label), move |window, cx| {
                let Some((root, to, picks, keep, bench)) = state.update(cx, |s, _| {
                    s.plan.is_some().then(|| (s.root, s.target().to_owned(), s.picks(), s.keep, s.bench.clone()))
                }) else {
                    return;
                };
                titanium::overlay::close_dialog(window, cx);
                bench.update(cx, |b, cx| b.apply_class_change(root, to, picks, keep, window, cx)).ok();
            })
            .width(Width::Dialog560)
            .on_close(super::refocus(&back))
            .status(text(Text::Caption, "Ctrl+Z takes it back until you save.").fg(Fg::Subtle));
            if s.plan.is_none() {
                spec = spec.blocked(Some(format!("Apex has no deffile for {}.", s.target()).into()));
            }
            spec
        });
    }

    fn apply_class_change(
        &mut self,
        root: RecordId,
        to: String,
        picks: Vec<Pick>,
        keep: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.placement_blocked(cx) {
            return;
        }
        let now = clock::now();
        match self.edit(cx, |s| s.change_class(root, &to, &picks, keep, now)) {
            Some(Ok(text)) => {
                self.follow_store(cx);
                self.set_note(text.into(), cx);
            }
            Some(Err(text)) if !text.is_empty() => self.alert("Can't change the class", text, window, cx),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn targets(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn ap_brw_42_a_bullet_weapon_defaults_to_a_projectile_one() {
        let t = targets(&["dualwieldweapon", "grenadeweapon", "projectileweapon"]);
        assert_eq!(default_target("bulletweapon", &t), 2);
        assert_eq!(default_target("meleeweapon", &t), 0, "no preference: the first");
        let t = targets(&["bulletweapon", "dualwieldweapon"]);
        assert_eq!(default_target("DualWieldWeapon", &t), 0);
        assert_eq!(default_target("projectileweapon", &t), 0);
    }

    #[test]
    fn ap_brw_42_the_intro_says_who_changes() {
        let alone = intro("gun", "gun", &["gun".into()]);
        assert_eq!(alone, "gun becomes a different kind of weapon.");
        let one = intro("gun", "gun", &["gun".into(), "gun_up".into()]);
        assert_eq!(
            one,
            "gun becomes a different kind of weapon. Its derived asset, gun_up, takes the new class with it."
        );
        let three = intro("gun", "gun", &["gun".into(), "a".into(), "b".into(), "c".into()]);
        assert!(three.ends_with("Its 3 derived assets take the new class with it: a, b, c."));
        let many = intro("gun", "gun", &["gun".into(), "a".into(), "b".into(), "c".into(), "d".into()]);
        assert!(many.ends_with("Its 4 derived assets take the new class with it."));
        let from_child = intro("gun_up", "gun", &["gun".into(), "gun_up".into()]);
        assert_eq!(
            from_child,
            "gun_up takes its class from gun, the asset it derives from, so the class changes there. The two change together."
        );
    }

    #[test]
    fn ap_brw_42_counts_say_one_or_many() {
        assert_eq!(count(1, "value carries over", "values carry over"), "1 value carries over");
        assert_eq!(count(1204, "value carries over", "values carry over"), "1,204 values carry over");
    }
}
