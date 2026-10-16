//! What a weapon's recoil preview draws (C# `WeaponPreviewSource.Resolve`, AP-PREV-60): from the weapon's values as
//! they are in the session (its own, else the nearest ancestor's, else the deffile default) — the view gun and its
//! attachments, the hands, the hip pose (`idleAnim`) and the ADS pose (`adsUpAnim`), and the timing — or the one
//! sentence saying why there is no gun to draw. Pure: the store is read through the closures it is given.

use std::collections::HashMap;

use ap_render::preview::weapons::WeaponViewmodel;

/// The weapon's `fireTime`, `adsTransInTime` and `adsTransOutTime`, in seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timing {
    pub fire_time: f32,
    pub ads_in: f32,
    pub ads_out: f32,
}

/// What to load.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub viewmodel: WeaponViewmodel,
    pub hands: Option<String>,
    pub idle_anim: String,
    pub idle_fields: HashMap<String, String>,
    pub ads_anim: Option<String>,
    pub ads_fields: Option<HashMap<String, String>>,
    pub timing: Timing,
    /// What the preview does without (no ADS anim), for the line under it.
    pub notes: Vec<String>,
    /// Everything above as text: an edit that leaves it the same reloads nothing.
    pub key: String,
}

/// A plan, or why there is no gun to draw; the timing either way (Fire works without a gun).
#[derive(Clone, Debug, PartialEq)]
pub struct Resolution {
    pub plan: Option<Plan>,
    pub problem: Option<String>,
    pub timing: Timing,
}

/// A positive number of seconds, else `fallback`.
pub fn seconds(value: &str, fallback: f32) -> f32 {
    value.trim().parse::<f32>().ok().filter(|s| s.is_finite() && *s > 0.0).unwrap_or(fallback)
}

/// The cadence: the extension's own `wtFireTimeMs` (ms) when the weapon or an ancestor sets it finite and > 0, else
/// the weapon's `fireTime` (AP-PREV-62).
pub fn fire_time_of(extension_ms: Option<&str>, fire_time: f32) -> f32 {
    extension_ms.and_then(|ms| ms.trim().parse::<f32>().ok()).filter(|v| v.is_finite() && *v > 0.0).map_or(fire_time, |v| v / 1000.0)
}

/// The weapon's plan. `value` is a key as the game sees it; `is_xmodel` says whether a name is an xmodel in a loaded
/// GDT; `anim` gives an xanim's values when it is in one.
pub fn resolve(
    weapon: &str,
    value: &dyn Fn(&str) -> String,
    is_xmodel: &dyn Fn(&str) -> bool,
    anim: &dyn Fn(&str) -> Option<HashMap<String, String>>,
) -> Resolution {
    let v = |k: &str| value(k).trim().to_owned();
    let timing = Timing { fire_time: seconds(&v("fireTime"), 0.1), ads_in: seconds(&v("adsTransInTime"), 0.0), ads_out: seconds(&v("adsTransOutTime"), 0.0) };
    let fail = |problem: String| Resolution { plan: None, problem: Some(problem), timing };
    let gun = v("gunModel");
    if gun.is_empty() {
        return fail("No gun to draw: set gunModel to see it.".into());
    }
    if !is_xmodel(&gun) {
        return fail(format!("No gun to draw: gunModel is {gun}, which isn't in a loaded GDT."));
    }
    let idle = v("idleAnim");
    if idle.is_empty() {
        return fail("No gun to draw: set idleAnim, the anim the gun is held in at hip.".into());
    }
    let Some(idle_fields) = anim(&idle) else {
        return fail(format!("No gun to draw: idleAnim is {idle}, which isn't in a loaded GDT."));
    };
    let mut notes = Vec::new();
    let ads = v("adsUpAnim");
    let ads_fields = if ads.is_empty() {
        notes.push("No adsUpAnim: ADS keeps the hip pose.".to_owned());
        None
    } else {
        let f = anim(&ads);
        if f.is_none() {
            notes.push(format!("adsUpAnim {ads} isn't in a loaded GDT: ADS keeps the hip pose."));
        }
        f
    };
    let viewmodel = WeaponViewmodel::from_values(weapon, &gun, &|k: &str| value(k), "gunModel");
    let hands = v("handModel");
    let mut plan = Plan {
        viewmodel,
        hands: (!hands.is_empty()).then_some(hands),
        idle_anim: idle,
        idle_fields,
        ads_anim: ads_fields.is_some().then_some(ads),
        ads_fields,
        timing,
        notes,
        key: String::new(),
    };
    plan.key = key_of(&plan);
    Resolution { plan: Some(plan), problem: None, timing }
}

fn key_of(p: &Plan) -> String {
    let mut s = format!("{}|{}|{}|{}", p.viewmodel.weapon, p.viewmodel.gun_model, p.viewmodel.gun_tag, p.hands.as_deref().unwrap_or(""));
    for a in &p.viewmodel.attachments {
        s.push_str(&format!("|{}@{}", a.model, a.tag));
    }
    s.push_str(&format!("|{}|{}", p.idle_anim, p.ads_anim.as_deref().unwrap_or("")));
    for fields in [Some(&p.idle_fields), p.ads_fields.as_ref()].into_iter().flatten() {
        let mut sorted: Vec<_> = fields.iter().collect();
        sorted.sort_by_key(|(k, _)| k.to_ascii_lowercase());
        for (k, v) in sorted {
            s.push_str(&format!("|{k}={v}"));
        }
    }
    s.push_str(&format!("|{}|{}|{}|{}", p.notes.join(","), p.timing.fire_time, p.timing.ads_in, p.timing.ads_out));
    s
}

/// The caption: "<composition> · hip <idle> · ADS <ads>", plus the orbit note for a rig with no camera tag (AP-PREV-61).
pub fn caption(description: &str, idle: &str, ads: Option<&str>, has_view_tag: bool) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !description.is_empty() {
        parts.push(description.to_owned());
    }
    parts.push(format!("hip {idle}"));
    if let Some(a) = ads {
        parts.push(format!("ADS {a}"));
    }
    if !has_view_tag {
        parts.push("no camera tag on the rig, so the camera orbits".to_owned());
    }
    parts.join(" · ")
}

/// Said in the gun's place when the renderer can't draw it (why is in the tooltip); Fire still works (AP-PREV-44).
pub const CANT_DRAW: &str = "Apex can't draw this viewmodel, so the preview shows the spray alone.";

#[cfg(test)]
mod tests {
    use super::*;

    fn values(pairs: &[(&str, &str)]) -> impl Fn(&str) -> String + use<> {
        let map: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_ascii_lowercase(), (*v).to_owned())).collect();
        move |k: &str| map.get(&k.to_ascii_lowercase()).cloned().unwrap_or_default()
    }

    #[test]
    fn ap_prev_60_each_missing_piece_says_why_there_is_no_gun() {
        let xm = |n: &str| n == "gun_view";
        let anims = |n: &str| (n == "vm_idle" || n == "vm_ads").then(HashMap::new);
        let r = resolve("w", &values(&[]), &xm, &anims);
        assert_eq!(r.problem.as_deref(), Some("No gun to draw: set gunModel to see it."));
        assert_eq!(r.timing, Timing { fire_time: 0.1, ads_in: 0.0, ads_out: 0.0 });
        let r = resolve("w", &values(&[("gunModel", "nope")]), &xm, &anims);
        assert_eq!(r.problem.as_deref(), Some("No gun to draw: gunModel is nope, which isn't in a loaded GDT."));
        let r = resolve("w", &values(&[("gunModel", "gun_view")]), &xm, &anims);
        assert_eq!(r.problem.as_deref(), Some("No gun to draw: set idleAnim, the anim the gun is held in at hip."));
        let r = resolve("w", &values(&[("gunModel", "gun_view"), ("idleAnim", "x")]), &xm, &anims);
        assert_eq!(r.problem.as_deref(), Some("No gun to draw: idleAnim is x, which isn't in a loaded GDT."));
    }

    #[test]
    fn ap_prev_60_ads_notes_timing_and_an_unchanged_key() {
        let xm = |_: &str| true;
        let anims = |n: &str| (n == "vm_idle").then(HashMap::new);
        let base = [("gunModel", "gun_view"), ("idleAnim", "vm_idle"), ("fireTime", "0.08"), ("adsTransInTime", "0.25"), ("adsTransOutTime", "-1")];
        let r = resolve("w", &values(&base), &xm, &anims);
        let plan = r.plan.expect("plan");
        assert_eq!(plan.notes, vec!["No adsUpAnim: ADS keeps the hip pose."]);
        assert_eq!(plan.timing, Timing { fire_time: 0.08, ads_in: 0.25, ads_out: 0.0 });
        let mut with_ads = base.to_vec();
        with_ads.push(("adsUpAnim", "vm_gone"));
        let r2 = resolve("w", &values(&with_ads), &xm, &anims).plan.expect("plan");
        assert_eq!(r2.notes, vec!["adsUpAnim vm_gone isn't in a loaded GDT: ADS keeps the hip pose."]);
        assert_eq!(r2.ads_anim, None);
        assert_ne!(plan.key, r2.key);
        assert_eq!(resolve("w", &values(&base), &xm, &anims).plan.expect("plan").key, plan.key);
    }

    #[test]
    fn ap_prev_62_the_extension_fire_time_wins_when_set() {
        assert_eq!(fire_time_of(Some("50"), 0.1), 0.05);
        assert_eq!(fire_time_of(Some("0"), 0.1), 0.1);
        assert_eq!(fire_time_of(Some("nan"), 0.1), 0.1);
        assert_eq!(fire_time_of(None, 0.2), 0.2);
    }

    #[test]
    fn ap_prev_61_the_caption_names_hip_ads_and_the_orbit() {
        assert_eq!(caption("viewhands_a + gun_view", "vm_idle", Some("vm_ads"), true), "viewhands_a + gun_view · hip vm_idle · ADS vm_ads");
        assert_eq!(caption("", "vm_idle", None, false), "hip vm_idle · no camera tag on the rig, so the camera orbits");
    }
}
