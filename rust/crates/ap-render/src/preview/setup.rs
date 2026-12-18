//! What an anim preview is set up with, decided apart from any loading so each rule is tested on its own
//! (docs/rust/animation-pane-proposal.md, "Preview setup"): the camera (Auto, First person, Orbit), the weapon whose
//! gun and attachments the clip plays with, and the trail of viewhands tried. Preview choices never touch the GDT.
//!
//! - Camera: Auto looks through the rig only with a usable camera tag *and* convincing first-person evidence (a
//!   weapon naming the clip, or a first-person rig with a viewmodel clip convention). A name alone is weak evidence;
//!   Orbit is the fallback. An explicit First person without a camera tag falls back to Orbit and says why.
//! - Weapon: an explicit choice (a weapon, or None) wins; then a verified reference from the asset that opened the
//!   clip, then direct references from the effective values, then weapons naming a clip on the same skeleton.
//!   Candidates with the same picture are one group; materially different groups tie, and the tie is said ("Choose
//!   weapon") unless the rig fit can break it (`compose`).

use super::weapons::WeaponViewmodel;

/// How a tab's anim preview looks: decided from the evidence, or chosen for this tab.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CameraMode {
    #[default]
    Auto,
    FirstPerson,
    Orbit,
}

impl CameraMode {
    pub const ALL: [CameraMode; 3] = [CameraMode::Auto, CameraMode::FirstPerson, CameraMode::Orbit];

    pub fn label(self) -> &'static str {
        match self {
            CameraMode::Auto => "Auto",
            CameraMode::FirstPerson => "First person",
            CameraMode::Orbit => "Orbit",
        }
    }
}

/// How strongly something says the clip is a first-person viewmodel clip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Strength {
    None,
    Weak,
    Strong,
}

/// Where a weapon association came from, strongest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AssocSource {
    /// Chosen in the preview's setup.
    Explicit,
    /// The asset this clip was opened from names it.
    Opener,
    /// A weapon's effective values name this clip.
    Direct,
    /// A weapon names another clip exported against the same skeleton.
    Sibling,
}

impl AssocSource {
    pub fn label(self) -> &'static str {
        match self {
            AssocSource::Explicit => "chosen for this preview",
            AssocSource::Opener => "opened from it",
            AssocSource::Direct => "names this clip",
            AssocSource::Sibling => "names a clip on the same skeleton",
        }
    }
}

/// What the load found that bears on the camera.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FpEvidence {
    /// The rig has `tag_camera` or `tag_view`.
    pub has_view_tag: bool,
    /// How the weapon drawn was associated, when one was.
    pub weapon: Option<AssocSource>,
    /// Viewhands drawn whose joints sit on the anim skeleton.
    pub hands_fit: bool,
    /// The clip's name follows the viewmodel convention (`vm_…`, `…_vm_…`, `viewmodel`).
    pub vm_name: bool,
}

/// Whether `anim` is named as viewmodel clips are.
pub fn vm_name(anim: &str) -> bool {
    let a = anim.to_ascii_lowercase();
    a.starts_with("vm_") || a.contains("_vm_") || a.contains("viewmodel")
}

impl FpEvidence {
    /// How convincing the evidence is, and the sentence that says so.
    pub fn strength(&self) -> (Strength, &'static str) {
        match self.weapon {
            Some(AssocSource::Explicit | AssocSource::Opener | AssocSource::Direct) => (Strength::Strong, "a weapon plays this clip as a viewmodel anim"),
            Some(AssocSource::Sibling) if self.hands_fit => {
                (Strength::Strong, "a weapon plays clips on this skeleton and the viewhands fit it")
            }
            _ if self.hands_fit && self.vm_name => (Strength::Strong, "viewhands fit the rig and the clip is named as a viewmodel anim"),
            Some(AssocSource::Sibling) => (Strength::Weak, "only a clip on the same skeleton is used by a weapon"),
            _ if self.hands_fit => (Strength::Weak, "viewhands fit, but nothing else marks it as a viewmodel anim"),
            _ if self.vm_name => (Strength::Weak, "only the name suggests a viewmodel anim"),
            _ => (Strength::None, "nothing marks it as a viewmodel anim"),
        }
    }
}

/// What the camera does, and why (the camera chip's tooltip and the setup flyout's line).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameraDecision {
    pub first_person: bool,
    pub mode: CameraMode,
    pub reason: String,
}

impl CameraDecision {
    /// "Auto · First person", "Orbit", …: the chip's words.
    pub fn label(&self) -> String {
        let shown = if self.first_person { "First person" } else { "Orbit" };
        match self.mode {
            CameraMode::Auto => format!("Auto · {shown}"),
            m if (m == CameraMode::FirstPerson) == self.first_person => shown.to_owned(),
            // First person asked for and unavailable: say both.
            _ => format!("{} → {shown}", self.mode.label()),
        }
    }
}

/// The camera for `mode` given what the load found.
pub fn decide_camera(mode: CameraMode, ev: &FpEvidence) -> CameraDecision {
    let no_tag = "the rig has no camera tag (tag_camera or tag_view)";
    let (first_person, reason) = match mode {
        CameraMode::Orbit => (false, "Orbit, chosen for this tab".to_owned()),
        CameraMode::FirstPerson if ev.has_view_tag => (true, "First person, chosen for this tab".to_owned()),
        CameraMode::FirstPerson => (false, format!("Orbit: {no_tag}")),
        CameraMode::Auto if !ev.has_view_tag => (false, format!("Orbit: {no_tag}")),
        CameraMode::Auto => match ev.strength() {
            (Strength::Strong, why) => (true, format!("First person: {why}")),
            (_, why) => (false, format!("Orbit: {why}")),
        },
    };
    CameraDecision { first_person, mode, reason }
}

/// The weapon the setup asks for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum WeaponPick {
    #[default]
    Auto,
    Weapon(String),
    /// No weapon: hands only (or the anim's own model).
    None,
}

/// A weapon that could play the clip, and how it was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub vm: WeaponViewmodel,
    pub source: AssocSource,
    /// The weapon's fields that name the clip (`reloadAnim`, …).
    pub fields: Vec<String>,
    /// The clip it names (this one, or a sibling).
    pub clip: String,
}

impl Candidate {
    /// "wpn_x reloadAnim, reloadEmptyAnim" / "wpn_x idleAnim → vm_idle (same skeleton)".
    pub fn because(&self) -> String {
        let fields = self.fields.join(", ");
        match self.source {
            AssocSource::Sibling => format!("{} {fields} → {} (same skeleton)", self.vm.weapon, self.clip),
            AssocSource::Explicit => format!("{} (chosen)", self.vm.weapon),
            _ if fields.is_empty() => self.vm.weapon.clone(),
            _ => format!("{} {fields}", self.vm.weapon),
        }
    }

    /// What the candidate puts on screen: same key, same picture.
    pub fn picture(&self) -> String {
        let mut attachments: Vec<String> = self.vm.attachments.iter().map(|a| format!("{}@{}", a.model, a.tag).to_ascii_lowercase()).collect();
        attachments.sort();
        format!(
            "{}|{}|{}|{}",
            self.vm.gun_model.to_ascii_lowercase(),
            self.vm.gun_tag.to_ascii_lowercase(),
            attachments.join(","),
            self.vm.hands.as_deref().unwrap_or("").to_ascii_lowercase()
        )
    }
}

/// Candidates with the same picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub members: Vec<Candidate>,
}

impl Group {
    pub fn lead(&self) -> &Candidate {
        &self.members[0]
    }

    /// "wpn_a (+2 alike)".
    pub fn title(&self) -> String {
        match self.members.len() {
            1 => self.lead().vm.weapon.clone(),
            n => format!("{} (+{} alike)", self.lead().vm.weapon, n - 1),
        }
    }
}

/// Candidates grouped by picture, in the order first seen.
pub fn group(candidates: &[Candidate]) -> Vec<Group> {
    let mut groups: Vec<(String, Group)> = Vec::new();
    for c in candidates {
        let key = c.picture();
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, g)) => {
                if !g.members.iter().any(|m| m.vm.weapon.eq_ignore_ascii_case(&c.vm.weapon)) {
                    g.members.push(c.clone());
                }
            }
            None => groups.push((key, Group { members: vec![c.clone()] })),
        }
    }
    groups.into_iter().map(|(_, g)| g).collect()
}

/// The weapon the preview plays the clip with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Association {
    /// This weapon; `alike` are the others with the same picture.
    Chosen { candidate: Candidate, alike: Vec<String>, reason: String },
    /// Materially different weapons tie: the rig fit may break it, else the user chooses.
    Tie { groups: Vec<Group>, reason: String },
    /// No weapon, and why.
    Nothing { reason: String },
}

impl Association {
    pub fn reason(&self) -> &str {
        match self {
            Association::Chosen { reason, .. } | Association::Tie { reason, .. } | Association::Nothing { reason } => reason,
        }
    }
}

/// The weapon for `pick` among `candidates` (any order; each weapon at its strongest source). `explicit` is the picked
/// weapon's own values when the pick names one; `opener` the asset the clip was opened from.
pub fn associate(pick: &WeaponPick, explicit: Option<Candidate>, opener: Option<&str>, candidates: &[Candidate]) -> Association {
    match pick {
        WeaponPick::None => return Association::Nothing { reason: "No weapon, chosen for this preview".into() },
        WeaponPick::Weapon(name) => {
            return match explicit {
                Some(c) => Association::Chosen { reason: format!("{}, chosen for this preview", c.vm.weapon), candidate: c, alike: Vec::new() },
                None => Association::Nothing { reason: format!("{name} isn't a weapon with a gunModel in the loaded GDTs") },
            };
        }
        WeaponPick::Auto => {}
    }
    if let Some(opener) = opener.map(str::trim).filter(|o| !o.is_empty())
        && let Some(c) = candidates.iter().find(|c| c.source <= AssocSource::Direct && c.vm.weapon.eq_ignore_ascii_case(opener))
    {
        let mut c = c.clone();
        c.source = AssocSource::Opener;
        return Association::Chosen { reason: format!("{}: opened from it, and its {} names this clip", c.vm.weapon, c.fields.join(", ")), candidate: c, alike: Vec::new() };
    }
    for (source, what) in [(AssocSource::Direct, "name this clip"), (AssocSource::Sibling, "name clips on the same skeleton")] {
        let of: Vec<Candidate> = candidates.iter().filter(|c| c.source == source).cloned().collect();
        let groups = group(&of);
        match groups.len() {
            0 => continue,
            1 => {
                let g = &groups[0];
                let lead = g.lead().clone();
                let alike: Vec<String> = g.members[1..].iter().map(|m| m.vm.weapon.clone()).collect();
                let reason = match (alike.len(), source) {
                    (0, AssocSource::Direct) => format!("{}: its {} names this clip", lead.vm.weapon, lead.fields.join(", ")),
                    (0, _) => format!("{}: its {} names {}, on the same skeleton", lead.vm.weapon, lead.fields.join(", "), lead.clip),
                    (n, _) => format!("{}: {} weapons {what}, all with the same gun", lead.vm.weapon, n + 1),
                };
                return Association::Chosen { candidate: lead, alike, reason };
            }
            n => {
                let reason = format!("{n} weapons with different guns {what}: choose one");
                return Association::Tie { groups, reason };
            }
        }
    }
    let why = if opener.is_some_and(|o| !o.trim().is_empty()) {
        "No weapon names this clip or a clip on its skeleton (the asset it was opened from doesn't either)"
    } else {
        "No weapon names this clip or a clip on its skeleton"
    };
    Association::Nothing { reason: why.into() }
}

/// One viewhands candidate the load looked at, and what became of it (the setup flyout's trail).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandsTrial {
    pub name: String,
    /// Where it came from ("handModel of wpn_x", "your default", …).
    pub via: String,
    pub outcome: HandsOutcome,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HandsOutcome {
    Used,
    /// Drawn even though its joints don't fit, since nothing fitted.
    UsedMisfit(String),
    /// Joints off the anim skeleton.
    Misfit(String),
    /// Shares no comparable joint chains with the anim skeleton.
    Unrelated,
    NotAnXmodel,
    CouldNotDraw,
    /// A candidate above already won.
    NotReached,
}

impl HandsTrial {
    /// "used", "skipped: joints off … by 2.1 in (j_wrist_le)", …
    pub fn outcome_text(&self) -> String {
        match &self.outcome {
            HandsOutcome::Used => "used".into(),
            HandsOutcome::UsedMisfit(why) => format!("used, though {why}"),
            HandsOutcome::Misfit(why) => format!("skipped: {why}"),
            HandsOutcome::Unrelated => "skipped: no matching joint chains on the anim skeleton".into(),
            HandsOutcome::NotAnXmodel => "skipped: not an xmodel in the loaded GDTs".into(),
            HandsOutcome::CouldNotDraw => "skipped: couldn't be loaded or drawn".into(),
            HandsOutcome::NotReached => "not needed".into(),
        }
    }
}

/// Everything the setup flyout shows about a composed preview, from the load.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SetupReport {
    pub evidence: FpEvidence,
    /// The weapon used, how it was found and why.
    pub weapon: Option<(String, AssocSource)>,
    pub weapon_reason: String,
    /// Weapons with the same picture as the one used.
    pub alike: Vec<String>,
    /// A tie the rig fit couldn't break: each group's title and why it is a candidate.
    pub tie: Vec<(String, String)>,
    /// Every candidate the user can pick: (weapon, why it is one).
    pub candidates: Vec<(String, String)>,
    /// The view gun drawn and where it came from.
    pub gun: Option<(String, String)>,
    /// The viewhands drawn and where they came from.
    pub hands: Option<(String, String)>,
    pub hands_trail: Vec<HandsTrial>,
    /// Viewhands known to suit this skeleton, for the picker: (xmodel, why).
    pub compatible_hands: Vec<(String, String)>,
    /// A part that disagrees with another ("gun_x is not wpn_y's gunModel").
    pub mismatch: Vec<String>,
}

/// The one-line provenance of the weapon (the flyout's caption under "Weapon").
pub fn weapon_line(report: &SetupReport) -> String {
    match &report.weapon {
        Some((w, source)) => {
            let alike = match report.alike.len() {
                0 => String::new(),
                n => format!(" (+{n} alike)"),
            };
            format!("{w}{alike} · {}", source.label())
        }
        None if !report.tie.is_empty() => "Choose weapon".into(),
        None => "None".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::weapons::ViewmodelAttachment;

    fn vm(weapon: &str, gun: &str) -> WeaponViewmodel {
        WeaponViewmodel { weapon: weapon.into(), gun_model: gun.into(), gun_tag: "tag_weapon".into(), attachments: Vec::new(), via: String::new(), hands: None }
    }

    fn cand(weapon: &str, gun: &str, source: AssocSource) -> Candidate {
        Candidate { vm: vm(weapon, gun), source, fields: vec!["reloadAnim".into()], clip: "vm_reload".into() }
    }

    /// The chosen candidate, its alikes and the reason (`None` for a tie or nothing).
    fn chosen(a: Association) -> Option<(Candidate, Vec<String>, String)> {
        match a {
            Association::Chosen { candidate, alike, reason } => Some((candidate, alike, reason)),
            _ => None,
        }
    }

    fn ev(tag: bool, weapon: Option<AssocSource>, fit: bool, name: bool) -> FpEvidence {
        FpEvidence { has_view_tag: tag, weapon, hands_fit: fit, vm_name: name }
    }

    #[test]
    fn auto_looks_through_only_with_a_camera_tag_and_strong_evidence() {
        let auto = |e: FpEvidence| decide_camera(CameraMode::Auto, &e);
        assert!(auto(ev(true, Some(AssocSource::Direct), false, false)).first_person, "a weapon naming the clip");
        assert!(auto(ev(true, Some(AssocSource::Opener), false, false)).first_person);
        assert!(auto(ev(true, Some(AssocSource::Sibling), true, false)).first_person, "a sibling's weapon and fitting hands");
        assert!(auto(ev(true, None, true, true)).first_person, "a first-person rig with the viewmodel convention");
        assert!(!auto(ev(true, None, false, true)).first_person, "a name alone is weak");
        assert!(!auto(ev(true, Some(AssocSource::Sibling), false, false)).first_person, "a sibling alone is weak");
        assert!(!auto(ev(true, None, true, false)).first_person, "fitting hands alone are weak");
        let no_tag = auto(ev(false, Some(AssocSource::Direct), true, true));
        assert!(!no_tag.first_person && no_tag.reason.contains("camera tag"), "{}", no_tag.reason);
        assert_eq!(auto(ev(true, Some(AssocSource::Direct), false, false)).label(), "Auto · First person");
        assert_eq!(auto(ev(true, None, false, true)).label(), "Auto · Orbit");
    }

    #[test]
    fn an_explicit_camera_wins_but_first_person_needs_a_tag() {
        let e = ev(true, None, false, false);
        assert!(decide_camera(CameraMode::FirstPerson, &e).first_person);
        assert_eq!(decide_camera(CameraMode::FirstPerson, &e).label(), "First person");
        let orbit = decide_camera(CameraMode::Orbit, &ev(true, Some(AssocSource::Direct), true, true));
        assert!(!orbit.first_person);
        assert_eq!(orbit.label(), "Orbit");
        let untagged = decide_camera(CameraMode::FirstPerson, &ev(false, Some(AssocSource::Direct), true, true));
        assert!(!untagged.first_person);
        assert_eq!(untagged.label(), "First person → Orbit");
        assert!(untagged.reason.contains("camera tag"));
    }

    #[test]
    fn the_viewmodel_naming_convention() {
        assert!(vm_name("vm_ar_an94_reload") && vm_name("t7_vm_idle") && vm_name("ViewModel_fire"));
        assert!(!vm_name("ai_zombie_walk") && !vm_name("pb_stand_idle"));
    }

    #[test]
    fn an_explicit_weapon_or_none_wins_over_every_reference() {
        let refs = [cand("wpn_a", "gun_a", AssocSource::Direct)];
        let picked = cand("wpn_b", "gun_b", AssocSource::Explicit);
        let (c, _, _) = chosen(associate(&WeaponPick::Weapon("wpn_b".into()), Some(picked), None, &refs)).expect("chosen");
        assert_eq!(c.vm.weapon, "wpn_b");
        assert!(matches!(associate(&WeaponPick::None, None, None, &refs), Association::Nothing { .. }));
        let missing = associate(&WeaponPick::Weapon("wpn_gone".into()), None, None, &refs);
        assert!(matches!(&missing, Association::Nothing { reason } if reason.contains("wpn_gone")), "{missing:?}");
    }

    #[test]
    fn the_opener_wins_only_when_it_really_names_the_clip() {
        let refs = [cand("wpn_a", "gun_a", AssocSource::Direct), cand("wpn_b", "gun_b", AssocSource::Direct)];
        let (c, _, _) = chosen(associate(&WeaponPick::Auto, None, Some("WPN_B"), &refs)).expect("chosen");
        assert_eq!((c.vm.weapon.as_str(), c.source), ("wpn_b", AssocSource::Opener));
        // Opened from a weapon that doesn't name it: no verified reference, so the references tie as before.
        assert!(matches!(associate(&WeaponPick::Auto, None, Some("wpn_c"), &refs), Association::Tie { .. }));
        // A sibling reference from the opener is not a verified reference to this clip.
        let sib = [cand("wpn_s", "gun_s", AssocSource::Sibling)];
        let (c, _, _) = chosen(associate(&WeaponPick::Auto, None, Some("wpn_s"), &sib)).expect("chosen");
        assert_eq!(c.source, AssocSource::Sibling);
    }

    #[test]
    fn shared_clips_with_the_same_picture_are_one_choice_and_different_guns_tie() {
        // Three variants of one weapon share the reload: one picture.
        let same = [cand("wpn_a", "gun_a", AssocSource::Direct), cand("wpn_a_upgraded", "GUN_A", AssocSource::Direct), cand("wpn_a_dw", "gun_a", AssocSource::Direct)];
        let (c, alike, reason) = chosen(associate(&WeaponPick::Auto, None, None, &same)).expect("chosen");
        assert_eq!(c.vm.weapon, "wpn_a");
        assert_eq!(alike, ["wpn_a_upgraded", "wpn_a_dw"]);
        assert!(reason.contains("3 weapons"), "{reason}");
        // An attachment changes the picture.
        let mut scoped = cand("wpn_a_scoped", "gun_a", AssocSource::Direct);
        scoped.vm.attachments.push(ViewmodelAttachment { model: "scope".into(), tag: "tag_scope".into() });
        let tie = associate(&WeaponPick::Auto, None, None, &[same[0].clone(), scoped]);
        assert!(matches!(&tie, Association::Tie { groups, reason } if groups.len() == 2 && reason.contains("choose")), "{tie:?}");
    }

    #[test]
    fn direct_references_beat_siblings_and_nothing_says_why() {
        let refs = [cand("wpn_sib", "gun_s", AssocSource::Sibling), cand("wpn_a", "gun_a", AssocSource::Direct)];
        let (c, _, _) = chosen(associate(&WeaponPick::Auto, None, None, &refs)).expect("chosen");
        assert_eq!(c.vm.weapon, "wpn_a");
        let sib = associate(&WeaponPick::Auto, None, None, &refs[..1]);
        assert!(matches!(&sib, Association::Chosen { reason, .. } if reason.contains("same skeleton")), "{sib:?}");
        let none = associate(&WeaponPick::Auto, None, None, &[]);
        assert!(matches!(&none, Association::Nothing { reason } if reason.starts_with("No weapon")));
    }

    #[test]
    fn groups_keep_each_weapon_once_and_hands_change_the_picture() {
        let mut b = cand("wpn_b", "gun_a", AssocSource::Direct);
        b.vm.hands = Some("hands_b".into());
        let gs = group(&[cand("wpn_a", "gun_a", AssocSource::Direct), cand("wpn_a", "gun_a", AssocSource::Sibling), b]);
        assert_eq!(gs.len(), 2);
        assert_eq!(gs[0].members.len(), 1);
        assert_eq!(gs[0].title(), "wpn_a");
    }

    #[test]
    fn the_hands_trail_says_what_became_of_each() {
        let t = |o: HandsOutcome| HandsTrial { name: "h".into(), via: "v".into(), outcome: o }.outcome_text();
        assert_eq!(t(HandsOutcome::Used), "used");
        assert!(t(HandsOutcome::Misfit("joints off".into())).starts_with("skipped: joints off"));
        assert!(t(HandsOutcome::UsedMisfit("joints off".into())).starts_with("used, though"));
        assert!(t(HandsOutcome::NotAnXmodel).contains("not an xmodel"));
    }

    #[test]
    fn the_weapon_line_names_the_weapon_its_source_and_alikes() {
        let mut r = SetupReport { weapon: Some(("wpn_a".into(), AssocSource::Direct)), alike: vec!["wpn_b".into()], ..SetupReport::default() };
        assert_eq!(weapon_line(&r), "wpn_a (+1 alike) · names this clip");
        r.weapon = None;
        r.tie = vec![("wpn_a".into(), "x".into())];
        assert_eq!(weapon_line(&r), "Choose weapon");
        r.tie.clear();
        assert_eq!(weapon_line(&r), "None");
    }
}
