//! The hand-written schemas Apex shows in mock mode, before (or without) an install's deffiles (C#
//! `SchemaRegistry`'s builders), and the registry lookups over whichever set is active.

use std::sync::Arc;

use crate::ci::CiMap;
use crate::schema::{AssetSchema, PropertyDef, PropertyFileKind, PropertyKind, PropertyTextEditor};

/// The `.gdf` name of `type_name` in `schemas`, or `<type>.gdf` when it has no schema.
pub fn gdf_name(schemas: &CiMap<Arc<AssetSchema>>, type_name: &str) -> String {
    schemas.get(type_name).map_or_else(|| format!("{type_name}.gdf"), |s| s.gdf_name.clone())
}

/// The mock schema set: weapon, projectileweapon, xmodel and material.
pub fn mock_schemas() -> CiMap<Arc<AssetSchema>> {
    let mut m = CiMap::new();
    for s in [weapon(), projectile_weapon(), xmodel(), material()] {
        m.insert(&s.type_name.clone(), Arc::new(s));
    }
    m
}

fn prop(key: &str, label: &str, category: &str, kind: PropertyKind, description: &str) -> PropertyDef {
    PropertyDef::new(key, label, category, kind, description)
}

fn text(key: &str, label: &str, category: &str, description: &str) -> PropertyDef {
    prop(key, label, category, PropertyKind::Text, description)
}

fn with_default(mut p: PropertyDef, default: &str) -> PropertyDef {
    p.default = default.to_owned();
    p
}

fn choice(key: &str, label: &str, category: &str, description: &str, choices: &[&str], default: &str) -> PropertyDef {
    let mut p = prop(key, label, category, PropertyKind::Choice, description);
    p.choices = choices.iter().map(|c| (*c).to_owned()).collect();
    p.default = default.to_owned();
    p
}

fn toggle(key: &str, label: &str, category: &str, description: &str, default: &str) -> PropertyDef {
    with_default(prop(key, label, category, PropertyKind::Toggle, description), default)
}

fn number(
    key: &str,
    label: &str,
    category: &str,
    description: &str,
    range: (f64, f64, f64),
    default: &str,
) -> PropertyDef {
    let mut p = prop(key, label, category, PropertyKind::Number, description);
    (p.min, p.max, p.step) = range;
    p.default = default.to_owned();
    p
}

fn asset_ref(key: &str, label: &str, category: &str, description: &str, ref_type: &str) -> PropertyDef {
    let mut p = prop(key, label, category, PropertyKind::AssetRef, description);
    p.ref_type = ref_type.to_owned();
    p
}

#[allow(clippy::too_many_lines, reason = "a table of data: one property per entry")]
fn weapon_properties() -> Vec<PropertyDef> {
    let id = "Identity";
    let ammo = "Ammunition";
    let dmg = "Damage & Range";
    let hand = "Handling";
    let fx = "Models & FX";
    let audio = "Audio";
    vec![
        text("displayName", "Display Name", id, "Localized name shown in the HUD and loot tables."),
        choice(
            "weaponClass",
            "Weapon Class",
            id,
            "Broad handling class used by animation and AI systems.",
            &["rifle", "smg", "pistol", "shotgun", "sniper", "launcher", "melee", "special"],
            "rifle",
        ),
        choice(
            "inventoryType",
            "Inventory Slot",
            id,
            "Which inventory slot the weapon occupies.",
            &["primary", "offhand", "item", "altmode"],
            "primary",
        ),
        toggle("usedInCampaign", "Campaign", id, "Weapon is available in Campaign session mode.", "1"),
        toggle("usedInMultiplayer", "Multiplayer", id, "Weapon is available in Multiplayer session mode.", "1"),
        toggle("usedInZombies", "Zombies", id, "Weapon is available in Zombies session mode.", "0"),
        number("clipSize", "Magazine Size", ammo, "Rounds held in a single magazine.", (1.0, 200.0, 1.0), "30"),
        number("maxAmmo", "Max Reserve Ammo", ammo, "Maximum rounds carried in reserve.", (0.0, 999.0, 1.0), "240"),
        number(
            "startAmmo",
            "Starting Ammo",
            ammo,
            "Reserve ammo granted when the weapon is first picked up.",
            (0.0, 999.0, 1.0),
            "120",
        ),
        with_default(
            text(
                "ammoName",
                "Ammo Pool",
                ammo,
                "Shared ammo pool identifier. Weapons with the same pool share reserve ammo.",
            ),
            "bullet_rifle",
        ),
        number(
            "reloadTime",
            "Reload Time",
            ammo,
            "Seconds for a tactical (non-empty) reload.",
            (0.2, 10.0, 0.05),
            "2.1",
        ),
        number(
            "reloadEmptyTime",
            "Reload Time (Empty)",
            ammo,
            "Seconds for a reload from an empty magazine.",
            (0.2, 12.0, 0.05),
            "2.8",
        ),
        toggle(
            "segmentedReload",
            "Segmented Reload",
            ammo,
            "Reload one round at a time (shotgun style) and allow interrupting.",
            "0",
        ),
        number("damage", "Damage", dmg, "Base damage per bullet inside max-damage range.", (1.0, 500.0, 1.0), "40"),
        number(
            "minDamage",
            "Min Damage",
            dmg,
            "Damage per bullet at or beyond min-damage range.",
            (1.0, 500.0, 1.0),
            "25",
        ),
        number(
            "meleeDamage",
            "Melee Damage",
            dmg,
            "Damage dealt by a melee lunge with this weapon.",
            (0.0, 500.0, 5.0),
            "150",
        ),
        number(
            "headShotMultiplier",
            "Headshot Multiplier",
            dmg,
            "Damage multiplier applied on headshots.",
            (0.5, 5.0, 0.1),
            "1.4",
        ),
        number(
            "maxDamageRange",
            "Max Damage Range",
            dmg,
            "Distance (inches) up to which base damage applies.",
            (0.0, 20000.0, 50.0),
            "1500",
        ),
        number(
            "minDamageRange",
            "Min Damage Range",
            dmg,
            "Distance (inches) beyond which min damage applies.",
            (0.0, 30000.0, 50.0),
            "2800",
        ),
        choice(
            "penetrateType",
            "Penetration",
            dmg,
            "How well bullets punch through geometry.",
            &["none", "small", "medium", "large"],
            "medium",
        ),
        choice(
            "impactType",
            "Impact Type",
            dmg,
            "Surface impact effect family used on bullet hits.",
            &["bullet_small", "bullet_large", "bullet_ap", "shotgun", "grenade_bounce", "projectile"],
            "bullet_small",
        ),
        choice(
            "fireType",
            "Fire Mode",
            hand,
            "Trigger behaviour of the weapon.",
            &["Full Auto", "Single Shot", "2-Round Burst", "3-Round Burst", "4-Round Burst"],
            "Full Auto",
        ),
        number("fireTime", "Fire Time", hand, "Seconds between shots. 0.06 ≈ 1000 RPM.", (0.03, 2.0, 0.005), "0.12"),
        number("adsTransInTime", "ADS In Time", hand, "Seconds to enter aim-down-sights.", (0.05, 2.0, 0.01), "0.25"),
        number("adsTransOutTime", "ADS Out Time", hand, "Seconds to leave aim-down-sights.", (0.05, 2.0, 0.01), "0.2"),
        number(
            "hipSpread",
            "Hipfire Spread",
            hand,
            "Base bullet spread in degrees when firing from the hip.",
            (0.0, 20.0, 0.1),
            "4",
        ),
        number(
            "adsSpread",
            "ADS Spread",
            hand,
            "Bullet spread in degrees when aiming down sights.",
            (0.0, 10.0, 0.05),
            "0",
        ),
        number(
            "moveSpeedScale",
            "Move Speed Scale",
            hand,
            "Player movement speed multiplier while holding this weapon.",
            (0.4, 1.5, 0.01),
            "0.95",
        ),
        number(
            "sprintOutTime",
            "Sprint-Out Time",
            hand,
            "Seconds before the weapon can fire after sprinting.",
            (0.0, 1.5, 0.01),
            "0.25",
        ),
        toggle("rechamberBoltAction", "Bolt Action", hand, "Weapon rechambers manually between shots.", "0"),
        toggle("holdBreathToSteady", "Hold Breath", hand, "Player can hold breath to steady the scope.", "0"),
        toggle("isDualWield", "Dual Wield", hand, "Weapon is held akimbo in both hands.", "0"),
        asset_ref("viewModel", "View Model", fx, "First-person xmodel rendered in the player's hands.", "xmodel"),
        asset_ref("worldModel", "World Model", fx, "Third-person / dropped-weapon xmodel.", "xmodel"),
        asset_ref("viewFlashEffect", "View Muzzle Flash", fx, "First-person muzzle flash effect.", "fx"),
        asset_ref("worldFlashEffect", "World Muzzle Flash", fx, "Third-person muzzle flash effect.", "fx"),
        choice(
            "tracerType",
            "Tracer",
            fx,
            "Tracer visual used for fired bullets.",
            &["none", "standard", "wide", "plasma", "explosive"],
            "standard",
        ),
        asset_ref("camoMaterial", "Base Camo", fx, "Default camo material applied to the weapon surfaces.", "material"),
        asset_ref("fireSound", "Fire Sound", audio, "Sound alias played per shot (world).", "sound"),
        asset_ref(
            "fireSoundPlayer",
            "Fire Sound (Player)",
            audio,
            "Sound alias played per shot for the local player.",
            "sound",
        ),
        asset_ref("reloadSound", "Reload Sound", audio, "Sound alias for the reload animation.", "sound"),
        asset_ref(
            "emptyFireSound",
            "Dry-Fire Sound",
            audio,
            "Sound alias when firing with an empty magazine.",
            "sound",
        ),
    ]
}

fn weapon() -> AssetSchema {
    AssetSchema::new("weapon", "weapon.gdf", weapon_properties())
}

/// The mock's second weapon class, so Change weapon class has somewhere to go: the weapon's fields less the
/// bullet-only ones, other impact types and classes, and a few of its own.
fn projectile_weapon() -> AssetSchema {
    let set = |mut p: PropertyDef, choices: &[&str], default: &str| {
        p.choices = choices.iter().map(|c| (*c).to_owned()).collect();
        p.default = default.to_owned();
        p
    };
    let mut props = Vec::new();
    for p in weapon_properties() {
        match p.key.as_str() {
            "penetrateType" | "tracerType" | "rechamberBoltAction" | "holdBreathToSteady" => {}
            "weaponClass" => {
                props.push(set(p, &["rocketlauncher", "grenade", "pistol", "rifle", "special"], "rocketlauncher"))
            }
            "impactType" => props.push(set(
                p,
                &["rocket_explode", "grenade_explode", "grenade_bounce", "projectile_dud", "bolt"],
                "rocket_explode",
            )),
            "fireType" => props.push(set(p, &["Full Auto", "Single Shot", "3-Round Burst"], "Single Shot")),
            _ => props.push(p),
        }
    }
    props.push(number(
        "projectileSpeed",
        "Projectile Speed",
        "Projectile",
        "Launch speed of the projectile, in inches per second.",
        (0.0, 20000.0, 50.0),
        "1000",
    ));
    props.push(asset_ref(
        "projectileModel",
        "Projectile Model",
        "Projectile",
        "The xmodel the projectile is drawn with in flight.",
        "xmodel",
    ));
    props.push(choice(
        "guidedMissileType",
        "Missile Guidance",
        "Projectile",
        "How the projectile steers after launch.",
        &["None", "Sidewinder", "Javelin", "HeatSeeking"],
        "None",
    ));
    AssetSchema::new("projectileweapon", "projectileweapon.gdf", props)
}

fn xmodel() -> AssetSchema {
    let mut skin =
        text("skinOverride", "Skin Override", "Source", "Optional material remap list applied at convert time.");
    skin.text_editor = PropertyTextEditor::Lines;
    let mut props = vec![
        text("filename", "Source File", "Source", "Path to the exported model file, relative to model_export."),
        number("scale", "Scale", "Source", "Uniform scale applied at conversion time.", (0.01, 10.0, 0.01), "1"),
        skin,
        choice(
            "physicsPreset",
            "Physics Preset",
            "Collision",
            "Physics preset used for dynamic simulation.",
            &["default", "none", "wood", "metal", "glass", "cloth", "rubble"],
            "default",
        ),
        choice(
            "BulletCollisionLOD",
            "Bullet Collision",
            "Collision",
            "LOD used for bullet collision tests.",
            &["None", "High", "Medium", "Low", "Lowest", "LOD4", "LOD5", "LOD6", "LOD7", "Custom"],
            "None",
        ),
        toggle("playerCollision", "Player Collision", "Collision", "Players collide with this model.", "1"),
        toggle("castsShadow", "Casts Shadow", "Collision", "Model casts dynamic shadows.", "1"),
    ];
    props.extend(xmodel_lods());
    AssetSchema::new("xmodel", "xmodel.gdf", props)
}

/// The xmodel's LOD slots as the linker reads them (case-sensitive GDT keys), then the shared LOD settings.
#[allow(clippy::too_many_lines, reason = "a table of data: one property per entry")]
fn xmodel_lods() -> Vec<PropertyDef> {
    // file key, force-rigid key, autogen key, autogen percent key, label, the percent xmodel.gdf defaults to
    let slots = [
        ("mediumLod", "forceMediumLodRigid", "autogenMediumLod", "autogenMediumLodPercent", "Medium", "50"),
        ("lowLod", "forceLowLodRigid", "autogenLowLod", "autogenLowLodPercent", "Low", "25"),
        ("lowestLod", "forceLowestLodRigid", "autogenLowestLod", "autogenLowestLodPercent", "Lowest", "13"),
        ("lod4File", "forceLod4Rigid", "autogenLod4", "autogenLod4Percent", "LOD 4", "13"),
        ("lod5File", "forceLod5Rigid", "autogenLod5", "autogenLod5Percent", "LOD 5", "13"),
        ("lod6File", "forceLod6Rigid", "autogenLod6", "autogenLod6Percent", "LOD 6", "13"),
        ("lod7File", "forceLod7Rigid", "autogenLod7", "autogenLod7Percent", "LOD 7", "13"),
    ];
    let lods = "LODs";
    let sub = |mut p: PropertyDef, s: &str| {
        p.subgroup = s.to_owned();
        p
    };
    let mut out = Vec::new();
    for (file, rigid, auto, pct, label, pct_default) in slots {
        let s = format!("{label} LOD");
        let lower = label.to_lowercase();
        out.push(sub(
            toggle(
                auto,
                "Auto-Generate",
                lods,
                &format!("Generate the {lower} LOD from the previous LOD instead of using a model file."),
                "0",
            ),
            &s,
        ));
        let mut percent = number(
            pct,
            "Auto-Generate Percent",
            lods,
            &format!("Percentage of the previous LOD's faces kept in the generated {lower} LOD."),
            (0.0, 100.0, 1.0),
            pct_default,
        );
        percent.is_integer = true;
        out.push(sub(percent, &s));
        let mut f = text(file, "Source File", lods, &format!("Exported model used for the {lower} level of detail."));
        f.file_kind = PropertyFileKind::Model;
        f.relative_root = "model_export/".to_owned();
        out.push(sub(f, &s));
        out.push(sub(
            toggle(rigid, "Force Rigid", lods, &format!("Treat the {lower} LOD as a rigid (unskinned) model."), "0"),
            &s,
        ));
    }
    let lod_choices = ["Auto", "None", "Medium", "Low", "Lowest", "LOD4", "LOD5", "LOD6", "LOD7"];
    let dist = "Distance";
    let prio = "Auto-Generate Priorities";
    out.push(sub(
        choice("dropLOD", "Drop LOD", lods, "The LOD from which the model stops being drawn.", &lod_choices, "Auto"),
        dist,
    ));
    out.push(sub(
        choice(
            "ShadowLOD",
            "Shadow LOD",
            lods,
            "The LOD from which the model stops casting shadows.",
            &lod_choices,
            "Auto",
        ),
        dist,
    ));
    out.push(sub(
        number(
            "LODBiasPercent",
            "LOD Bias",
            lods,
            "Distance bias applied when selecting LODs (scales switch distances by 2^-bias).",
            (-10.0, 10.0, 0.1),
            "0",
        ),
        dist,
    ));
    out.push(sub(
        number(
            "LODBiasOffsetCP",
            "LOD Bias Offset (Campaign)",
            lods,
            "Extra LOD bias in campaign.",
            (-10.0, 10.0, 0.1),
            "0",
        ),
        dist,
    ));
    out.push(sub(
        number(
            "LODBiasOffsetMP",
            "LOD Bias Offset (Multiplayer)",
            lods,
            "Extra LOD bias in multiplayer.",
            (-10.0, 10.0, 0.1),
            "0",
        ),
        dist,
    ));
    out.push(sub(
        toggle(
            "customAutogenParams",
            "Custom Auto-Generate Priorities",
            lods,
            "Use the priorities below when generating LODs instead of the defaults.",
            "0",
        ),
        prio,
    ));
    out.push(sub(
        number(
            "lodPositionPriority",
            "Position Priority",
            lods,
            "How strongly auto-generated LODs preserve vertex positions.",
            (0.0, 100.0, 0.01),
            "12",
        ),
        prio,
    ));
    out.push(sub(
        number(
            "lodNormalPriority",
            "Normal Priority",
            lods,
            "How strongly auto-generated LODs preserve normals.",
            (0.0, 100.0, 0.001),
            "1.54",
        ),
        prio,
    ));
    out.push(sub(
        number(
            "LodUvPriority",
            "UV Priority",
            lods,
            "How strongly auto-generated LODs preserve UVs.",
            (0.0, 100.0, 0.001),
            "3.5",
        ),
        prio,
    ));
    out.push(sub(
        number(
            "LodColorPriority",
            "Color Priority",
            lods,
            "How strongly auto-generated LODs preserve vertex colours.",
            (0.0, 100.0, 0.001),
            "0.008",
        ),
        prio,
    ));
    out
}

fn material() -> AssetSchema {
    let maps = "Maps";
    let surface = "Surface";
    let tiling = "Tiling";
    AssetSchema::new(
        "material",
        "material.gdf",
        vec![
            asset_ref("colorMap", "Color Map", maps, "Albedo texture.", "image"),
            asset_ref("normalMap", "Normal Map", maps, "Tangent-space normal map.", "image"),
            asset_ref("glossMap", "Gloss Map", maps, "Gloss / roughness texture.", "image"),
            asset_ref("occlusionMap", "Occlusion Map", maps, "Baked ambient occlusion texture.", "image"),
            choice(
                "materialType",
                "Material Type",
                surface,
                "Shading model family.",
                &["lit", "lit_alphatest", "unlit", "effect", "decal", "sky"],
                "lit",
            ),
            choice(
                "surfaceType",
                "Surface Type",
                surface,
                "Physical surface response — footsteps, impacts, decals.",
                &["dirt", "metal", "wood", "glass", "concrete", "flesh", "snow", "water"],
                "concrete",
            ),
            choice(
                "blendFunc",
                "Blend Mode",
                surface,
                "How the material blends with the framebuffer.",
                &["opaque", "blend", "add", "multiply", "screen"],
                "opaque",
            ),
            number("uvScale", "UV Scale", tiling, "Texture coordinate scale.", (0.05, 16.0, 0.05), "1"),
            toggle("clampU", "Clamp U", tiling, "Clamp instead of tile along U.", "0"),
            toggle("clampV", "Clamp V", tiling, "Clamp instead of tile along V.", "0"),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_set_shapes() {
        let m = mock_schemas();
        assert_eq!(m.len(), 4);
        let w = &m.get("WEAPON").unwrap().properties;
        assert_eq!(w.len(), 42);
        let pw = m.get("projectileweapon").unwrap();
        assert_eq!(pw.properties.len(), 41);
        assert!(pw.find("tracerType").is_none());
        assert_eq!(pw.find("fireType").unwrap().default, "Single Shot");
        let x = m.get("xmodel").unwrap();
        assert_eq!(x.properties.len(), 7 + 7 * 4 + 10);
        assert_eq!(x.find("autogenLowLodPercent").unwrap().subgroup, "Low LOD");
        assert!(x.find("lod4File").unwrap().description.contains("lod 4"));
        assert_eq!(m.get("material").unwrap().properties.len(), 10);
        assert_eq!(gdf_name(&m, "Material"), "material.gdf");
        assert_eq!(gdf_name(&m, "fx"), "fx.gdf");
    }
}
