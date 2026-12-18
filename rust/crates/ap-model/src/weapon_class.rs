//! Change weapon class (C# `Services/WeaponClassRemap.cs`, AP-BRW-42), pure: `bulletweapon` to `projectileweapon` and
//! the like. A weapon's class is the deffile its GDT header names, held by the root of its derivation chain; derived
//! assets take it from there. The two deffiles share most keys, so most values carry over as they are. A choice the new
//! deffile doesn't offer takes a value the user picks; a key it has no field for is dropped, or kept when asked (APE
//! and the linker ignore it).
//!
//! The family is the root first, then everything derived from it; this module sees only each member's own values
//! (`&Values`, in that order) and answers by position, so the store applies the result as one undo step.

use std::collections::HashMap;

use ap_gdf::{AssetSchema, PropertyDef, PropertyKind};
use ap_gdt::edits::{eq_ignore_case, fold_key};

use crate::query::values_equal;
use crate::record::Values;
use crate::store::is_weapon_type;

/// A choice value the new class doesn't offer, and how many of the family's assets hold it.
#[derive(Debug, Clone, PartialEq)]
pub struct RemapChoice {
    /// The new class's property.
    pub def: PropertyDef,
    /// The value the family holds.
    pub old_value: String,
    /// How many assets hold it.
    pub assets: usize,
}

impl RemapChoice {
    /// What it becomes unless the user picks another: the new class's default, else its first choice.
    #[must_use]
    pub fn suggested(&self) -> &str {
        if !self.def.default.is_empty() || self.def.choices.is_empty() {
            &self.def.default
        } else {
            &self.def.choices[0]
        }
    }
}

/// A key the new class's deffile has no field for, with the value it holds (the first asset's that set it, or the first
/// one that differs from the old default) and how many hold it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemapOrphan {
    pub key: String,
    pub value: String,
    pub assets: usize,
    /// Every one holds the old class's default (APE writes every key, so most do).
    pub at_default: bool,
}

/// What changing a family's class means for its values.
#[derive(Debug, Clone, PartialEq)]
pub struct RemapPlan {
    pub from: String,
    pub to: String,
    /// How many members the plan was made for.
    pub family_len: usize,
    /// How many values (a member's key counts once) carry over as they are.
    pub carried: usize,
    /// Choices the new class lacks, by property label then old value.
    pub choices: Vec<RemapChoice>,
    /// Keys the new class has no field for, those not at the old default first.
    pub orphans: Vec<RemapOrphan>,
    /// How many of the new class's own (non-extension) fields the old class has none for.
    pub new_fields: usize,
}

/// The user's pick for a choice the new class lacks. Matched by key (ignoring case) and old value, not by instance: a
/// redo replans, and its choices are new objects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    pub key: String,
    pub old_value: String,
    pub value: String,
}

/// Every weapon type in `type_names` other than `from`, ordinal ignoring case. `type_names` is the schema registry's
/// (C# `SchemaRegistry.TypeNames`).
pub fn targets<'a>(from: &str, type_names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> =
        type_names.into_iter().filter(|t| is_weapon_type(t) && !eq_ignore_case(t, from)).map(str::to_owned).collect();
    out.sort_by_cached_key(|t| fold_key(t).into_owned());
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Carried,
    Choice,
    Orphan,
}

fn fate(def: Option<&PropertyDef>, value: &str) -> Outcome {
    let Some(def) = def.filter(|d| d.extension.is_empty()) else { return Outcome::Orphan };
    if def.kind == PropertyKind::Choice
        && !def.choices.is_empty()
        && !value.is_empty()
        && !def.choices.iter().any(|c| eq_ignore_case(c, value))
    {
        return Outcome::Choice;
    }
    Outcome::Carried
}

/// The plan for `family` (its root first) moving from `from` to `to`.
#[must_use]
pub fn plan(family: &[&Values], from: &AssetSchema, to: &AssetSchema) -> RemapPlan {
    let mut carried = 0;
    // First seen first: ties in the final sorts keep this order.
    let mut choices: Vec<RemapChoice> = Vec::new();
    let mut choice_at: HashMap<(String, String), usize> = HashMap::new();
    let mut orphans: Vec<RemapOrphan> = Vec::new();
    let mut orphan_at: HashMap<String, usize> = HashMap::new();
    for values in family {
        for (key, value) in values.iter() {
            let def = to.find(key);
            match fate(def, value) {
                Outcome::Orphan => {
                    let at_default = values_equal(value, from.find(key).map_or("", |d| d.default.as_str()));
                    match orphan_at.get(fold_key(key).as_ref()) {
                        Some(&i) => {
                            let o = &mut orphans[i];
                            if o.at_default && !at_default {
                                o.value = value.clone();
                            }
                            o.assets += 1;
                            o.at_default = o.at_default && at_default;
                        }
                        None => {
                            orphan_at.insert(fold_key(key).into_owned(), orphans.len());
                            orphans.push(RemapOrphan {
                                key: key.to_owned(),
                                value: value.clone(),
                                assets: 1,
                                at_default,
                            });
                        }
                    }
                }
                Outcome::Choice => {
                    let Some(def) = def else { continue };
                    match choice_at.get(&(fold_key(key).into_owned(), value.clone())) {
                        Some(&i) => choices[i].assets += 1,
                        None => {
                            choice_at.insert((fold_key(key).into_owned(), value.clone()), choices.len());
                            choices.push(RemapChoice { def: def.clone(), old_value: value.clone(), assets: 1 });
                        }
                    }
                }
                Outcome::Carried => carried += 1,
            }
        }
    }
    choices.sort_by_cached_key(|c| (fold_key(&c.def.label).into_owned(), fold_key(&c.old_value).into_owned()));
    orphans.sort_by_cached_key(|o| (o.at_default, fold_key(&o.key).into_owned()));
    // Both sorts are stable, as `OrderBy` is: choices tie only on label and old value ignoring case, and keep their
    // first-seen order then.
    RemapPlan {
        from: from.type_name.clone(),
        to: to.type_name.clone(),
        family_len: family.len(),
        carried,
        choices,
        orphans,
        new_fields: to.properties.iter().filter(|p| p.extension.is_empty() && from.find(&p.key).is_none()).count(),
    }
}

/// Each family member's values in the new class: carried as they are, a choice the new class lacks replaced by `picks`
/// (its suggested value when none was picked), a key it has no field for dropped unless `keep_orphans`. Only members
/// whose values change are in the result, as `(position in family, new values)`.
#[must_use]
pub fn apply(
    plan: &RemapPlan,
    family: &[&Values],
    to: &AssetSchema,
    picks: &[Pick],
    keep_orphans: bool,
) -> Vec<(usize, Values)> {
    let mut result = Vec::new();
    for (at, values) in family.iter().enumerate() {
        let mut changed: Option<Values> = None;
        for (key, value) in values.iter() {
            let def = to.find(key);
            match fate(def, value) {
                Outcome::Orphan if !keep_orphans => {
                    changed.get_or_insert_with(|| (*values).clone()).remove(key);
                }
                Outcome::Choice => {
                    let Some(def) = def else { continue };
                    let matches_choice = |c: &&RemapChoice| eq_ignore_case(&c.def.key, key) && c.old_value == *value;
                    let Some(choice) = plan.choices.iter().find(matches_choice) else { continue };
                    let pick = picks
                        .iter()
                        .find(|p| eq_ignore_case(&p.key, &def.key) && p.old_value == *value)
                        .map_or_else(|| choice.suggested(), |p| p.value.as_str());
                    changed.get_or_insert_with(|| (*values).clone()).insert(key, pick.to_owned());
                }
                _ => {}
            }
        }
        if let Some(new_values) = changed {
            result.push((at, new_values));
        }
    }
    result
}

#[cfg(test)]
mod tests;
