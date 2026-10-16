//! The Create local copy plan (AP-LIB-11, C# `StockCloneViewModel.ApplyPlan`): the helper's dependency tree grouped as
//! the dialog lists it, with what a copy does with each asset, the summary line, the folders the source files go to and
//! the notes. Pure: the dialog hands it the helper's `deps` answer and the origin, and draws what comes back.

use std::collections::HashSet;

use ap_model::query::group_thousands as n0;
use ap_stock::types::dxgi_format_name;
use ap_stock::{StockClass, StockDepNode, StockDeps, StockOrigin};
use serde_json::Value;

/// How many members of one group are listed before "…and N more".
pub const GROUP_MEMBERS: usize = 300;
/// A tree of this many assets or fewer opens its copy groups at once.
pub const OPEN_ALL: usize = 60;

/// One row of the dependency tree: a group of assets, or one.
#[derive(Clone, Debug, PartialEq)]
pub struct DepRow {
    pub level: u8,
    pub kind: String,
    pub name: String,
    pub meta: String,
    pub zone: String,
    pub class: StockClass,
    pub action: &'static str,
    pub tip: String,
    pub is_group: bool,
}

/// A top-level row and, for a group, its members.
#[derive(Clone, Debug, PartialEq)]
pub struct TopRow {
    pub row: DepRow,
    pub members: Vec<DepRow>,
    /// Starts open: a group of copies in a small tree.
    pub open: bool,
}

/// Everything the dialog shows about the plan.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub rows: Vec<TopRow>,
    pub keep_allowed: bool,
    pub overrides_stock: bool,
    /// The line under the name options: why the name can or cannot stay.
    pub name_note: String,
    /// "(yours overrides stock in this map)" or "(no clash in this map)"; empty when the name can't be kept.
    pub keep_suffix: String,
    /// The helper's proposed prefix for a new name.
    pub prefix: String,
    pub has_camo: bool,
    pub copies: usize,
    pub summary: String,
    pub count_text: String,
    pub create_label: String,
    pub notes: Vec<String>,
    pub source_folders: Vec<String>,
}

pub fn class_label(class: StockClass) -> &'static str {
    match class {
        StockClass::Copy => "Copy, editable",
        StockClass::UseShipped => "Use shipped",
        StockClass::Rebuilt => "Rebuilt by linker",
        StockClass::Local => "Already local",
        StockClass::Embedded => "Part of the model",
        StockClass::Unsupported => "Unsupported in v1",
        StockClass::Missing | StockClass::Carried => "Not found",
    }
}

fn class_order(class: StockClass) -> u8 {
    match class {
        StockClass::Copy => 0,
        StockClass::Rebuilt => 1,
        StockClass::UseShipped => 2,
        StockClass::Local => 3,
        StockClass::Unsupported => 4,
        _ => 5,
    }
}

fn kind_order(kind: &str) -> u8 {
    match kind {
        "xmodel" => 0,
        "material" => 1,
        "image" => 2,
        "weapon" => 3,
        "attachmentunique" => 4,
        "xanim" => 8,
        _ => 5,
    }
}

fn group_title(kind: &str, class: StockClass) -> String {
    match kind {
        "xmodel" => "Models".to_owned(),
        "xanim" => "Animations".to_owned(),
        "material" => "Materials".to_owned(),
        "image" => if class == StockClass::Copy { "Textures for these materials" } else { "Shared textures" }.to_owned(),
        "techniqueset" => "Techsets".to_owned(),
        "attachmentunique" => "Attachment uniques".to_owned(),
        "attachment" => "Attachments".to_owned(),
        "attachmentcosmeticvariant" => "Cosmetic variants".to_owned(),
        "weaponcamo" => "Camos".to_owned(),
        "fx" => "Effects".to_owned(),
        "soundalias" => "Sound aliases".to_owned(),
        "weapon" => "Weapons".to_owned(),
        other if !other.is_empty() => {
            let mut chars = other.chars();
            let first: String = chars.next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
            format!("{first}{}s", chars.as_str())
        }
        _ => "Other".to_owned(),
    }
}

fn int(facts: &Value, key: &str) -> i64 {
    facts.get(key).and_then(Value::as_i64).unwrap_or(0)
}

/// "name → proposed" when the helper proposes another name.
fn proposed_name(node: &StockDepNode) -> String {
    match &node.naming {
        Some(n) if !n.proposed.is_empty() && n.proposed != node.name => format!("{} → {}", node.name, n.proposed),
        _ => node.name.clone(),
    }
}

fn member_row(level: u8, node: &StockDepNode) -> DepRow {
    let mut meta = String::new();
    match &node.facts {
        Some(facts) if facts.is_object() => {
            let (w, h) = (int(facts, "width"), int(facts, "height"));
            if w > 0 {
                let format = dxgi_format_name(i32::try_from(int(facts, "format")).unwrap_or(0));
                meta = format!("{w}×{h} · {format}");
            }
        }
        _ => {
            if !node.reason.is_empty() && matches!(node.class, StockClass::Unsupported | StockClass::Missing) {
                meta.clone_from(&node.reason);
            }
        }
    }
    let name = if node.class == StockClass::Copy { proposed_name(node) } else { node.name.clone() };
    DepRow {
        level,
        kind: node.kind(),
        name,
        meta,
        zone: node.zone.clone(),
        class: node.class,
        action: class_label(node.class),
        tip: node.reason.clone(),
        is_group: false,
    }
}

fn zones_of(members: &[&StockDepNode]) -> String {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for zone in members.iter().map(|m| m.zone.as_str()).filter(|z| !z.is_empty()) {
        match counts.iter_mut().find(|(z, _)| *z == zone) {
            Some((_, n)) => *n += 1,
            None => counts.push((zone, 1)),
        }
    }
    counts.sort_by_key(|c| std::cmp::Reverse(c.1));
    match counts.as_slice() {
        [] => String::new(),
        [(only, _)] => (*only).to_owned(),
        [(first, _), rest @ ..] => format!("{first} +{}", rest.len()),
    }
}

fn root_meta(root: &StockDepNode, deps: &StockDeps) -> String {
    if root.kind() == "xmodel"
        && let Some(lods) = root.facts.as_ref().and_then(|f| f.get("lods")).and_then(Value::as_array).filter(|l| !l.is_empty())
    {
        return format!("{} LODs", lods.len());
    }
    if root.kind() == "weapon" {
        let copied = deps.nodes.iter().filter(|n| n.kind() == "attachmentunique" && n.class == StockClass::Copy).count();
        return format!("{} attachment uniques copied", n0(copied));
    }
    String::new()
}

/// Works the plan out of the helper's `deps` answer for `origin`.
#[allow(clippy::too_many_lines, reason = "the plan is one pass over the walk: rows, then the summary and notes it implies")]
pub fn plan(deps: &StockDeps, origin: &StockOrigin) -> Plan {
    let Some(root) = deps.root_node() else {
        return Plan {
            rows: Vec::new(),
            keep_allowed: true,
            overrides_stock: false,
            name_note: String::new(),
            keep_suffix: String::new(),
            prefix: deps.prefix.clone(),
            has_camo: false,
            copies: 0,
            summary: String::new(),
            count_text: String::new(),
            create_label: "Create local copy".to_owned(),
            notes: Vec::new(),
            source_folders: Vec::new(),
        };
    };
    let naming = root.naming.as_ref();
    let keep_allowed = naming.is_none_or(|n| n.keep_allowed);
    let overrides_stock = naming.is_some_and(|n| n.overrides_stock);
    let keep_suffix = if keep_allowed {
        if overrides_stock { "(yours overrides stock in this map)" } else { "(no clash in this map)" }.to_owned()
    } else {
        String::new()
    };
    let name_note = match naming.map(|n| n.why.as_str()).filter(|w| !w.is_empty()) {
        Some(why) if keep_allowed => {
            let mut chars = why.chars();
            let first: String = chars.next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
            format!("{first}{}.", chars.as_str())
        }
        Some(why) => format!("Can't keep it: {why}. Copies get a prefix instead."),
        None => String::new(),
    };
    let has_camo = deps.nodes.iter().any(|n| n.options.iter().any(|o| o == "clear"));

    let nodes: Vec<&StockDepNode> = deps.nodes.iter().filter(|n| n.id != deps.root && n.class != StockClass::Embedded).collect();
    let mut rows = vec![TopRow {
        row: DepRow {
            level: 0,
            kind: root.kind(),
            name: proposed_name(root),
            meta: root_meta(root, deps),
            zone: root.zone.clone(),
            class: root.class,
            action: class_label(root.class),
            tip: root.reason.clone(),
            is_group: false,
        },
        members: Vec::new(),
        open: false,
    }];
    // Groups by (kind, class), copies first, then the helper's order of usefulness, then by kind.
    let mut keys: Vec<(String, StockClass)> = Vec::new();
    for n in &nodes {
        let key = (n.kind(), n.class);
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys.sort_by(|a, b| {
        class_order(a.1).cmp(&class_order(b.1)).then(kind_order(&a.0).cmp(&kind_order(&b.0))).then_with(|| a.0.cmp(&b.0))
    });
    let open_all = nodes.len() <= OPEN_ALL;
    for (kind, class) in keys {
        let mut members: Vec<&StockDepNode> = nodes.iter().copied().filter(|n| n.kind() == kind && n.class == class).collect();
        members.sort_by_key(|m| m.name.to_uppercase());
        if members.len() == 1 {
            rows.push(TopRow { row: member_row(1, members[0]), members: Vec::new(), open: false });
            continue;
        }
        let first = members[0];
        let meta = format!(
            "{} · {}{}",
            n0(members.len()),
            members.iter().take(2).map(|m| m.name.as_str()).collect::<Vec<_>>().join(", "),
            if members.len() > 2 { " …" } else { "" }
        );
        let mut children: Vec<DepRow> = members.iter().take(GROUP_MEMBERS).map(|m| member_row(2, m)).collect();
        if members.len() > GROUP_MEMBERS {
            children.push(DepRow {
                level: 2,
                kind: kind.clone(),
                name: format!("…and {} more", n0(members.len() - GROUP_MEMBERS)),
                meta: String::new(),
                zone: String::new(),
                class,
                action: class_label(class),
                tip: String::new(),
                is_group: false,
            });
        }
        rows.push(TopRow {
            row: DepRow {
                level: 1,
                kind: kind.clone(),
                name: group_title(&kind, class),
                meta,
                zone: zones_of(&members),
                class,
                action: class_label(class),
                tip: first.reason.clone(),
                is_group: true,
            },
            members: children,
            open: class == StockClass::Copy && open_all,
        });
    }

    let copies = deps.nodes.iter().filter(|n| n.class == StockClass::Copy).count();
    let shipped = deps.count(StockClass::UseShipped);
    let rebuilt = deps.count(StockClass::Rebuilt);
    let local = deps.count(StockClass::Local);
    let odd = deps.count(StockClass::Unsupported) + deps.count(StockClass::Missing);
    let images = deps.nodes.iter().filter(|n| n.class == StockClass::Copy && n.kind() == "image").count();
    let meshes = deps.count(StockClass::Embedded);
    let mut parts = vec![format!("Copies {}", n0(copies))];
    if shipped > 0 {
        parts.push(format!("uses {} shipped", n0(shipped)));
    }
    if rebuilt > 0 {
        parts.push(format!("{} rebuilt", n0(rebuilt)));
    }
    if local > 0 {
        parts.push(format!("{} already local", n0(local)));
    }
    if odd > 0 {
        parts.push(format!("{} unsupported in v1", n0(odd)));
    }
    let mut writes = Vec::new();
    if meshes > 0 {
        writes.push(format!("{} xmodel_export", n0(meshes)));
    }
    if images > 0 {
        writes.push(format!("{} PNG", n0(images)));
    }
    writes.push(format!("{} GDT entries", n0(copies)));
    let summary = format!("{} · writes {}", parts.join(" · "), writes.join(", "));
    let mut notes = Vec::new();
    if images > 0 {
        notes.push(
            "Textures come out at the size the game ships them and are compressed again when you link. Normal maps get their Z rebuilt. Original LOD source files and smoothing groups can't be recovered."
                .to_owned(),
        );
    }
    if let Some(lost) = origin.description.as_ref().map(|d| d.unrecoverable.len()).filter(|n| *n > 0) {
        notes.push(format!("{} field{} can't be recovered from the stock zone and keep their defaults.", n0(lost), if lost == 1 { "" } else { "s" }));
    }
    Plan {
        rows,
        keep_allowed,
        overrides_stock,
        name_note,
        keep_suffix,
        prefix: deps.prefix.clone(),
        has_camo,
        copies,
        summary,
        count_text: format!("{} assets found by walking the dependencies", n0(nodes.len() + 1)),
        create_label: if copies == 1 { "Create local copy".to_owned() } else { format!("Create {} local assets", n0(copies)) },
        notes,
        source_folders: source_folders(deps, root, origin),
    }
}

/// Where the source files of a copy go (relative to the install).
fn source_folders(deps: &StockDeps, root: &StockDepNode, origin: &StockOrigin) -> Vec<String> {
    let zone = if root.zone.is_empty() { origin.zone() } else { root.zone.as_str() };
    let proposed = root.naming.as_ref().map(|n| n.proposed.as_str()).filter(|p| !p.is_empty()).unwrap_or(&root.name);
    let name = proposed.split_once('/').filter(|(head, _)| !head.is_empty()).map_or(proposed, |(_, tail)| tail);
    let copies = |kind: &str| deps.nodes.iter().any(|n| n.class == StockClass::Copy && n.kind() == kind);
    let mut out = Vec::new();
    if copies("xmodel") {
        out.push(format!("model_export\\stock\\{zone}\\{name}\\"));
    }
    if copies("image") {
        out.push(format!("texture_assets\\stock\\{zone}\\{name}\\"));
    }
    if copies("weapon") {
        out.push("share\\raw\\accuracy\\".to_owned());
    }
    out
}

/// The rows the list shows now: every top row, and under an open group its members.
#[cfg(test)]
pub fn flatten<'a>(rows: &'a [TopRow], open: &HashSet<usize>) -> Vec<&'a DepRow> {
    let mut out = Vec::new();
    for (i, top) in rows.iter().enumerate() {
        out.push(&top.row);
        if top.row.is_group && open.contains(&i) {
            out.extend(top.members.iter());
        }
    }
    out
}

/// The groups that start open.
pub fn initially_open(rows: &[TopRow]) -> HashSet<usize> {
    rows.iter().enumerate().filter(|(_, r)| r.open).map(|(i, _)| i).collect()
}

/// The words of a dependency walk or copy that failed (the helper's own, trimmed).
pub fn failure(message: &str, manifest: bool) -> String {
    if manifest { format!("{message} Part of the copy was written; Undo takes it back.") } else { message.to_owned() }
}

/// Whether `prefix` is a name prefix the helper takes: letters, digits and underscores, not empty.
pub fn prefix_valid(prefix: &str) -> bool {
    let p = prefix.trim();
    !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn deps() -> StockDeps {
        StockDeps::parse(&json!({
            "root": 1,
            "prefix": "zm_guns_",
            "nodes": [
                {"id": 1, "type": "WEAPON", "name": "ar_standard", "class": "copy", "zone": "zm_levelcommon",
                 "naming": {"keep_allowed": true, "overrides_stock": true, "why": "the map has no weapon of that name", "proposed": "ar_standard"}},
                {"id": 2, "type": "XMODEL", "name": "viewmodel_a", "class": "copy", "zone": "zm_a", "facts": {"lods": ["a", "b"]}},
                {"id": 3, "type": "XMODEL", "name": "worldmodel_a", "class": "copy", "zone": "zm_a"},
                {"id": 4, "type": "IMAGE", "name": "tex_c", "class": "copy", "zone": "zm_a", "facts": {"width": 512, "height": 256, "format": 82}},
                {"id": 5, "type": "IMAGE", "name": "$white", "class": "use_shipped"},
                {"id": 6, "type": "XMODELMESH", "name": "mesh", "class": "embedded"},
                {"id": 7, "type": "SOUND_ALIAS", "name": "snd", "class": "unsupported", "reason": "no sound copy in v1"},
                {"id": 8, "type": "WEAPONCAMO", "name": "camo", "class": "copy", "options": ["clear"]}
            ]
        }))
        .unwrap()
    }

    fn origin() -> StockOrigin {
        StockOrigin::new("WEAPON", "ar_standard", vec!["zm_levelcommon".into()])
    }

    #[test]
    fn ap_lib_11_the_plan_groups_by_kind_and_class_copies_first_and_opens_small_trees() {
        let p = plan(&deps(), &origin());
        let titles: Vec<_> = p.rows.iter().map(|r| (r.row.level, r.row.name.as_str(), r.row.action)).collect();
        assert_eq!(
            titles,
            [
                (0, "ar_standard", "Copy, editable"),
                (1, "Models", "Copy, editable"),
                (1, "tex_c", "Copy, editable"),
                (1, "camo", "Copy, editable"),
                (1, "$white", "Use shipped"),
                (1, "snd", "Unsupported in v1"),
            ]
        );
        assert!(p.rows[1].open && p.rows[1].row.is_group, "a small tree opens its copy groups");
        assert_eq!(p.rows[1].row.meta, "2 · viewmodel_a, worldmodel_a");
        assert_eq!(p.rows[1].row.zone, "zm_a");
        assert_eq!(p.rows[2].members.len(), 0, "a single member is a row, not a group");
    }

    #[test]
    fn ap_lib_11_the_summary_counts_copies_and_what_gets_written() {
        let p = plan(&deps(), &origin());
        assert_eq!(p.copies, 5);
        assert_eq!(
            p.summary,
            "Copies 5 · uses 1 shipped · 1 unsupported in v1 · writes 1 xmodel_export, 1 PNG, 5 GDT entries"
        );
        assert_eq!(p.create_label, "Create 5 local assets");
        assert_eq!(p.count_text, "7 assets found by walking the dependencies");
        assert!(p.has_camo);
        assert_eq!(p.source_folders, ["model_export\\stock\\zm_levelcommon\\ar_standard\\", "texture_assets\\stock\\zm_levelcommon\\ar_standard\\", "share\\raw\\accuracy\\"]);
        assert_eq!(p.notes.len(), 1);
    }

    #[test]
    fn ap_lib_11_one_copy_reads_create_local_copy_and_an_image_names_its_size_and_format() {
        let one = StockDeps::parse(&json!({"root": 1, "nodes": [{"id": 1, "type": "XMODEL", "name": "m", "class": "copy"}]})).unwrap();
        assert_eq!(plan(&one, &origin()).create_label, "Create local copy");
        let p = plan(&deps(), &origin());
        let image = p.rows.iter().find(|r| r.row.name == "tex_c");
        assert_eq!(image.map(|r| r.row.meta.as_str()), Some("512×256 · BC5"));
        let single = StockDeps::parse(&json!({"root": 1, "nodes": [
            {"id": 1, "type": "WEAPON", "name": "w", "class": "copy"},
            {"id": 2, "type": "IMAGE", "name": "t", "class": "copy", "facts": {"width": 64, "height": 64, "format": 82}}]})).unwrap();
        assert_eq!(plan(&single, &origin()).rows[1].row.meta, "64×64 · BC5", "BC5_TYPELESS is BC5");
    }

    #[test]
    fn ap_lib_11_the_name_note_says_why_the_name_can_or_cannot_stay() {
        let p = plan(&deps(), &origin());
        assert!(p.keep_allowed);
        assert_eq!(p.keep_suffix, "(yours overrides stock in this map)");
        assert_eq!(p.name_note, "The map has no weapon of that name.");
        assert_eq!(p.prefix, "zm_guns_");
        let blocked = StockDeps::parse(&json!({"root": 1, "nodes": [{"id": 1, "type": "WEAPON", "name": "w", "class": "copy",
            "naming": {"keep_allowed": false, "must_rename": true, "why": "the game ships a weapon of that name", "proposed": "zm_w"}}]})).unwrap();
        let p = plan(&blocked, &origin());
        assert!(!p.keep_allowed);
        assert_eq!(p.keep_suffix, "");
        assert_eq!(p.name_note, "Can't keep it: the game ships a weapon of that name. Copies get a prefix instead.");
        assert_eq!(p.rows[0].row.name, "w → zm_w");
    }

    #[test]
    fn ap_lib_11_flattening_shows_members_of_open_groups_only() {
        let p = plan(&deps(), &origin());
        let mut open = initially_open(&p.rows);
        assert_eq!(flatten(&p.rows, &open).len(), 8);
        open.clear();
        assert_eq!(flatten(&p.rows, &open).len(), 6);
    }

    #[test]
    fn ap_lib_11_a_prefix_is_letters_digits_and_underscores() {
        assert!(prefix_valid("zm_guns_"));
        assert!(!prefix_valid(""));
        assert!(!prefix_valid("zm guns"));
        assert!(!prefix_valid("zm-guns"));
        assert_eq!(failure("It failed.", true), "It failed. Part of the copy was written; Undo takes it back.");
    }
}
