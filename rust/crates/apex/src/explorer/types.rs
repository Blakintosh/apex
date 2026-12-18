//! Every Black Ops III Mod Tools asset type's visual identity (T-027): its family colour (`Kind::A..F`, or neutral
//! silver `None` for data/progression tables) and its unique 12–14 px mark — either a 1–3 primitive geometric [`Icon`]
//! for the 45 primary types, or a globally unique 2-character micro-code tile for the 73 niche/table outlier types.

use titanium::prelude::*;

/// How an asset type identifies itself in the Explorer tree, tab strip, palette and Start recents.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TypeMark {
    Icon(Icon),
    Code(&'static str),
}

struct TypeSpec {
    kind: Option<Kind>,
    mark: TypeMark,
}

const fn icon(kind: Option<Kind>, icon: Icon) -> TypeSpec {
    TypeSpec { kind, mark: TypeMark::Icon(icon) }
}

const fn code(kind: Option<Kind>, code: &'static str) -> TypeSpec {
    TypeSpec { kind, mark: TypeMark::Code(code) }
}

/// Look up the family colour and unique mark of a BO3 Mod Tools asset type (case-insensitive).
#[allow(clippy::too_many_lines, reason = "one lookup table of all 116 BO3 asset types")]
fn spec_of(type_name: &str) -> Option<TypeSpec> {
    use Kind::{A, B, C, D, E, F};
    Some(match type_name.to_ascii_lowercase().as_str() {
        // ── Row 1: Weapons & Combat (Kind::D — Lime) ─────────────────────────────────────────────────────────────
        "bulletweapon" | "weapon" => icon(Some(D), Icon::Weapon),
        "projectileweapon" => icon(Some(D), Icon::Projectile),
        "grenadeweapon" => icon(Some(D), Icon::Grenade),
        "gasweapon" => icon(Some(D), Icon::Gas),
        "meleeweapon" => icon(Some(D), Icon::Melee),
        "turretweapon" => icon(Some(D), Icon::Turret),
        "dualwieldweapon" => icon(Some(D), Icon::DualWield),
        "cybercomweapon" => icon(Some(D), Icon::Cybercom),
        "attachment" => icon(Some(D), Icon::Attachment),
        "attachmentunique" | "attachment_unique" => icon(Some(D), Icon::AttachmentUnique),
        "weaponcamo" => icon(Some(D), Icon::Camo),
        "killstreak" => icon(Some(D), Icon::Killstreak),
        // Outliers
        "dualwieldprojectileweapon" => code(Some(D), "DP"),
        "attachmentcosmeticvariant" => code(Some(D), "AV"),
        "weaponcamotable" => code(Some(D), "CT"),
        "bullet_penetration" => code(Some(D), "BP"),
        "attackables" => code(Some(D), "AT"),
        "riotshieldweapon" => code(Some(D), "RS"),

        // ── Row 2: Models & World (Kind::A — Sky Blue) ───────────────────────────────────────────────────────────
        "xmodel" => icon(Some(A), Icon::Model),
        "xmodelalias" => icon(Some(A), Icon::ModelAlias),
        "vehicle" => icon(Some(A), Icon::Vehicle),
        "zbarrier" => icon(Some(A), Icon::Barrier),
        "doors" => icon(Some(A), Icon::Door),
        "glass" => icon(Some(A), Icon::Glass),
        "destructibledef" => icon(Some(A), Icon::Destructible),
        "containers" => icon(Some(A), Icon::Container),
        "physpreset" => icon(Some(A), Icon::Physics),
        "scriptbundle" => icon(Some(A), Icon::ScriptBundle),
        // Outliers
        "destructiblepiece" => code(Some(A), "DX"),
        "destructiblecharacterdef" => code(Some(A), "DC"),
        "vehiclecustomsettings" => code(Some(A), "VC"),
        "physconstraints" => code(Some(A), "PC"),
        "ragdollsettings" => code(Some(A), "RG"),

        // ── Row 3: Surfaces & Optics (Kind::B — Violet) ──────────────────────────────────────────────────────────
        "material" => icon(Some(B), Icon::Layers),
        "image" => icon(Some(B), Icon::Image),
        "light" => icon(Some(B), Icon::Light),
        "fog" => icon(Some(B), Icon::Fog),
        "lensflare" => icon(Some(B), Icon::LensFlare),
        "postfxbundle" => icon(Some(B), Icon::PostFx),
        // Outliers
        "lightdescription" => code(Some(B), "LD"),
        "gallery_image" => code(Some(B), "GI"),
        "gallery_imagelist" => code(Some(B), "GL"),
        "customizationcolor" => code(Some(B), "CC"),
        "duprenderbundle" => code(Some(B), "DR"),

        // ── Row 4: Motion & FX (Kind::C — Magenta) ───────────────────────────────────────────────────────────────
        "xanim" => icon(Some(C), Icon::Anim),
        "sanim" => icon(Some(C), Icon::SAnim),
        "xcam" => icon(Some(C), Icon::Camera),
        "fx" => icon(Some(C), Icon::Fx),
        "beam" => icon(Some(C), Icon::Beam),
        "laser" => icon(Some(C), Icon::Laser),
        "tracer" => icon(Some(C), Icon::Tracer),
        // Outliers
        "codfuanims" => code(Some(C), "CF"),
        "turretanims" => code(Some(C), "TA"),
        "flametable" => code(Some(C), "FL"),
        "tagfx" => code(Some(C), "TF"),
        "teamcolorfx" => code(Some(C), "TC"),
        "aifxtable" => code(Some(C), "AF"),
        "entityfximpacts" => code(Some(C), "EI"),
        "entityfxtable" => code(Some(C), "EF"),
        "fxcharacterdef" => code(Some(C), "FC"),
        "impactsfxtable" => code(Some(C), "IF"),
        "playerfxtable" => code(Some(C), "PF"),
        "surfacefxtable" => code(Some(C), "SF"),
        "vehiclefxdef" => code(Some(C), "VF"),

        // ── Row 5: Audio & Tactile (Kind::E — Gold) ──────────────────────────────────────────────────────────────
        "sound" => icon(Some(E), Icon::Sound),
        "mpdialog" => icon(Some(E), Icon::Dialog),
        "rumble" => icon(Some(E), Icon::Rumble),
        "shellshock" => icon(Some(E), Icon::Shellshock),
        // Outliers
        "mpdialog_commander" => code(Some(E), "MC"),
        "mpdialog_player" => code(Some(E), "MP"),
        "mpdialog_scorestreak" => code(Some(E), "MS"),
        "mpdialog_taacom" => code(Some(E), "MT"),
        "entitysoundimpacts" => code(Some(E), "ES"),
        "impactsoundstable" => code(Some(E), "IS"),
        "playersoundstable" => code(Some(E), "PS"),
        "sharedweaponsounds" => code(Some(E), "SW"),
        "surfacesounddef" => code(Some(E), "SS"),
        "vehiclesounddef" => code(Some(E), "VS"),
        "footsteptable" => code(Some(E), "FS"),
        "sentientevents" => code(Some(E), "SE"),

        // ── Row 6a: Characters & AI (Kind::F — Jade) ─────────────────────────────────────────────────────────────
        "character" => icon(Some(F), Icon::Character),
        "aitype" => icon(Some(F), Icon::AiType),
        // Outliers
        "ainames" => code(Some(F), "AN"),
        "aiassassination" => code(Some(F), "AA"),
        "botsettings" => code(Some(F), "BS"),
        "charactercustomizationtable" => code(Some(F), "CK"),
        "characterweaponcustomsettings" => code(Some(F), "CW"),
        "gibcharacterdef" => code(Some(F), "GB"),
        "mpbody" => code(Some(F), "MB"),
        "player_character" => code(Some(F), "PL"),
        "playerbodystyle" => code(Some(F), "PB"),
        "playerbodytype" => code(Some(F), "PT"),
        "playerhead" => code(Some(F), "PH"),
        "playerhelmetstyle" => code(Some(F), "HL"),
        "vehicleriders" => code(Some(F), "VR"),

        // ── Row 6b: Data, Maps & Progression (None — Cool Silver) ────────────────────────────────────────────────
        "maptable" => icon(None, Icon::MapGrid),
        "objective" => icon(None, Icon::Objective),
        "medal" => icon(None, Icon::Medal),
        "emblem" => icon(None, Icon::Emblem),
        // Outliers
        "maptableentry" => code(None, "ME"),
        "maptableloadingimages" => code(None, "ML"),
        "objectivelist" => code(None, "OL"),
        "medalcase" => code(None, "MK"),
        "medalcaseentry" => code(None, "MX"),
        "medaltable" => code(None, "MD"),
        "accolade" => code(None, "AC"),
        "accoladelist" => code(None, "AL"),
        "collectible" => code(None, "CL"),
        "collectiblelist" => code(None, "CI"),
        "locdmgtable" => code(None, "DM"),
        "gamedifficulty" => code(None, "GD"),
        "sitrep" => code(None, "SR"),
        "ssi" => code(None, "SI"),
        "aimtable" => code(None, "AM"),
        "bonuszmdata" => code(None, "BZ"),
        "cgmediatable" => code(None, "CG"),
        "killcam" => code(None, "KC"),
        "trainingsimrating" => code(None, "TR"),
        "trainingsimratinglist" => code(None, "TL"),

        _ => return None,
    })
}

/// The asset kind's family colour: weapons (D), models (A), surfaces (B), motion/FX (C), audio (E), characters/AI (F),
/// or `None` (cool silver) for data/progression tables and unknown types.
pub fn kind_of(type_name: &str) -> Option<Kind> {
    spec_of(type_name).and_then(|s| s.kind)
}

/// The asset type's geometric vector icon when it has one; `None` for outlier types that wear a 2-character [`code_of`]
/// tile, or `Some(Icon::Tag)` for unrecognized custom types.
pub fn icon_of(type_name: &str) -> Option<Icon> {
    match spec_of(type_name) {
        Some(TypeSpec { mark: TypeMark::Icon(i), .. }) => Some(i),
        Some(TypeSpec { mark: TypeMark::Code(_), .. }) => None,
        None => Some(Icon::Tag),
    }
}

/// The asset type's 2-character micro-code tile for niche/table Mod Tools types without a dedicated geometric icon.
pub fn code_of(type_name: &str) -> Option<&'static str> {
    match spec_of(type_name) {
        Some(TypeSpec { mark: TypeMark::Code(c), .. }) => Some(c),
        _ => None,
    }
}

/// The asset type's text fallback glyph in the palette (AP-PAL-05); `"◈"` for a type it doesn't name.
pub fn glyph_of(type_name: &str) -> &'static str {
    match type_name.to_ascii_lowercase().as_str() {
        "weapon" | "bulletweapon" | "projectileweapon" | "grenadeweapon" | "gasweapon" | "riotshieldweapon" | "meleeweapon" => "⌖",
        "attachment" | "attachmentunique" | "attachment_unique" => "⊕",
        "weaponcamo" => "◒",
        "xmodel" | "xmodelalias" => "◇",
        "material" => "▨",
        "image" => "▦",
        "xanim" => "⌁",
        "fx" => "✺",
        "sound" => "◉",
        "character" => "♟",
        "vehicle" => "⬢",
        "zbarrier" => "▤",
        _ => "◈",
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    /// Every active BO3 Mod Tools `.awi` asset type (116 types, excluding `*_old` and `*_bkp` backups).
    const ALL_BO3_TYPES: &[&str] = &[
        "accolade",
        "accoladelist",
        "aiassassination",
        "aifxtable",
        "aimtable",
        "ainames",
        "aitype",
        "attachment",
        "attachmentcosmeticvariant",
        "attachmentunique",
        "attackables",
        "beam",
        "bonuszmdata",
        "botsettings",
        "bullet_penetration",
        "bulletweapon",
        "cgmediatable",
        "character",
        "charactercustomizationtable",
        "characterweaponcustomsettings",
        "codfuanims",
        "collectible",
        "collectiblelist",
        "containers",
        "customizationcolor",
        "cybercomweapon",
        "destructiblecharacterdef",
        "destructibledef",
        "destructiblepiece",
        "doors",
        "dualwieldprojectileweapon",
        "dualwieldweapon",
        "duprenderbundle",
        "emblem",
        "entityfximpacts",
        "entityfxtable",
        "entitysoundimpacts",
        "flametable",
        "fog",
        "footsteptable",
        "fxcharacterdef",
        "gallery_image",
        "gallery_imagelist",
        "gamedifficulty",
        "gasweapon",
        "gibcharacterdef",
        "glass",
        "grenadeweapon",
        "image",
        "impactsfxtable",
        "impactsoundstable",
        "killcam",
        "killstreak",
        "laser",
        "lensflare",
        "light",
        "lightdescription",
        "locdmgtable",
        "maptable",
        "maptableentry",
        "maptableloadingimages",
        "material",
        "medal",
        "medalcase",
        "medalcaseentry",
        "medaltable",
        "meleeweapon",
        "mpbody",
        "mpdialog",
        "mpdialog_commander",
        "mpdialog_player",
        "mpdialog_scorestreak",
        "mpdialog_taacom",
        "objective",
        "objectivelist",
        "physconstraints",
        "physpreset",
        "player_character",
        "playerbodystyle",
        "playerbodytype",
        "playerfxtable",
        "playerhead",
        "playerhelmetstyle",
        "playersoundstable",
        "postfxbundle",
        "projectileweapon",
        "ragdollsettings",
        "rumble",
        "sanim",
        "scriptbundle",
        "sentientevents",
        "sharedweaponsounds",
        "shellshock",
        "sitrep",
        "ssi",
        "surfacefxtable",
        "surfacesounddef",
        "tagfx",
        "teamcolorfx",
        "tracer",
        "trainingsimrating",
        "trainingsimratinglist",
        "turretanims",
        "turretweapon",
        "vehicle",
        "vehiclecustomsettings",
        "vehiclefxdef",
        "vehicleriders",
        "vehiclesounddef",
        "weaponcamo",
        "weaponcamotable",
        "xanim",
        "xcam",
        "xmodel",
        "xmodelalias",
        "zbarrier",
    ];

    #[test]
    #[allow(clippy::panic, reason = "test fails with the missing or colliding type name")]
    fn every_bo3_mod_tools_type_has_a_globally_unique_mark() {
        assert_eq!(ALL_BO3_TYPES.len(), 116);
        let mut seen: HashMap<TypeMark, &str> = HashMap::new();
        for &ty in ALL_BO3_TYPES {
            let spec = spec_of(ty).unwrap_or_else(|| panic!("{ty} is missing from explorer::types::spec_of"));
            if let TypeMark::Code(c) = spec.mark {
                assert_eq!(c.len(), 2, "{ty}: code {c:?} must be 2 ASCII characters");
                assert!(c.bytes().all(|b| b.is_ascii_uppercase()), "{ty}: code {c:?} must be uppercase ASCII");
            }
            if let Some(prev) = seen.insert(spec.mark, ty) {
                panic!("collision: {ty} and {prev} share mark {:?}", spec.mark);
            }
        }
        // Stock/engine types outside `.awi` also carry unique marks.
        for extra in ["fx", "sound"] {
            let spec = spec_of(extra).unwrap_or_else(|| panic!("{extra} missing"));
            assert!(seen.insert(spec.mark, extra).is_none(), "{extra} collides");
        }
    }

    #[test]
    fn unknown_types_fall_back_to_tag_and_no_code() {
        assert_eq!(icon_of("some_future_type"), Some(Icon::Tag));
        assert_eq!(code_of("some_future_type"), None);
        assert_eq!(kind_of("some_future_type"), None);
    }
}
