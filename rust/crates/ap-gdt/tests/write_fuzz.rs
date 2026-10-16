//! Property tests for the splice, as C#'s SaveChecks.FuzzChecks: random GDTs in random conventions (CRLF or LF, tabs
//! or spaces, tight headers, a final newline or not, sorted or unsorted keys, duplicate keys, empty bodies, derived
//! assets), edited at random over several saves. Every save must read back as the model, in order, keep the file's
//! conventions and leave every untouched asset's block byte-identical; a no-op edit set must give the same bytes; a
//! value a GDT can't hold must be refused with nothing written. Deterministic: a fixed seed and a small PRNG.

#![allow(clippy::unwrap_used, reason = "test helpers: an unwrap that fails is a failed test")]

use ap_gdt::edits::{AssetEdit, DiskRef, ValueMap, same_values};
use ap_gdt::encoding::GdtEncoding;
use ap_gdt::layout::{self, Layout};
use ap_gdt::splice;

/// xorshift64*: enough randomness for test cases, and the same cases on every machine.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// A number in `0..n`.
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn range(&mut self, lo: usize, hi: usize) -> usize {
        lo + self.below(hi - lo)
    }
}

const KEYS: &[&str] = &[
    "damage",
    "Damage",
    "clipSize",
    "_under",
    "fx_path",
    "a",
    "b",
    "zz",
    "ammoName",
    "type",
    "filename",
    "mixedCASE",
    "x1",
    "x10",
    "x2",
];

fn value(rng: &mut Rng) -> String {
    match rng.below(12) {
        0 => String::new(),
        1 => "\\\\server\\share\\a\\b.tif".into(),
        2 => "Benét-Mercié ©".into(),
        3 => "v".repeat(rng.range(1000, 40000)),
        4 => "{ } [ ] ( ) '".into(),
        5 => "\t tab and  spaces ".into(),
        6 => (rng.range(0, 2000) as i64 - 1000).to_string(),
        7 => format!("{}.{}", rng.below(100), rng.below(1000)),
        _ => {
            let chars: Vec<char> = "abcXYZ019_-./\\ :;,%$#@!é".chars().collect();
            (0..rng.range(1, 30)).map(|_| chars[rng.below(chars.len())]).collect()
        }
    }
}

fn enc() -> GdtEncoding {
    GdtEncoding::western()
}

/// One asset of the model: what the file must read back as, and what the current save changes.
#[derive(Clone)]
struct Model {
    name: String,
    parent: Option<String>,
    values: ValueMap<String>,
    /// Its index in the file as it is before this save; `None` for an asset new in this save.
    disk: Option<usize>,
    set: ValueMap<Option<String>>,
    touched: bool,
}

struct Conventions {
    eol: &'static str,
    trailing: bool,
}

/// A generated asset: name, parent, and its pairs in file order (duplicates and all).
type FileAsset = (String, Option<String>, Vec<(String, String)>);

fn render(assets: &[FileAsset], rng: &mut Rng) -> (String, Conventions) {
    let eol = if rng.below(4) == 0 { "\n" } else { "\r\n" };
    let trailing = rng.below(5) != 0;
    let spaces = rng.below(4) == 0;
    let (ai, pi) = if spaces { ("    ", "        ") } else { ("\t", "\t\t") };
    let tight = rng.below(5) == 0;
    let mut s = format!("{{{eol}");
    for (name, parent, props) in assets {
        s.push_str(&format!("{ai}\"{name}\""));
        match (parent, tight) {
            (Some(p), true) => s.push_str(&format!(" [\"{p}\"]")),
            (Some(p), false) => s.push_str(&format!(" [ \"{p}\" ]")),
            (None, true) => s.push_str(" (\"fuzz.gdf\")"),
            (None, false) => s.push_str(" ( \"fuzz.gdf\" )"),
        }
        s.push_str(&format!("{eol}{ai}{{{eol}"));
        for (k, v) in props {
            s.push_str(&format!("{pi}\"{k}\" \"{v}\"{eol}"));
        }
        s.push_str(&format!("{ai}}}{eol}"));
    }
    s.push('}');
    if trailing {
        s.push_str(eol);
    }
    (s, Conventions { eol, trailing })
}

fn random_file(rng: &mut Rng) -> (Vec<u8>, Vec<Model>, Conventions) {
    let mut assets: Vec<FileAsset> = Vec::new();
    for i in 0..rng.below(8) {
        let name = format!("asset_{i}_{}", rng.below(1000));
        let parent = (i > 0 && rng.below(3) == 0).then(|| assets[rng.below(i)].0.clone());
        let mut props: Vec<(String, String)> =
            (0..rng.below(7)).map(|_| (KEYS[rng.below(KEYS.len())].to_string(), value(rng))).collect();
        if rng.below(2) == 0 {
            props.sort_by(|x, y| ap_gdt::edits::ape_key_cmp(&x.0, &y.0));
        }
        assets.push((name, parent, props));
    }
    let (text, conventions) = render(&assets, rng);
    let file = enc().encode(&text).unwrap().into_owned();
    let model = assets
        .into_iter()
        .enumerate()
        .map(|(i, (name, parent, props))| Model {
            name,
            parent,
            values: props.into_iter().collect(),
            disk: Some(i),
            set: ValueMap::new(),
            touched: false,
        })
        .collect();
    (file, model, conventions)
}

fn edit_for(m: &Model, file: &[u8], layout: &Layout) -> Option<AssetEdit> {
    match m.disk {
        None => Some(AssetEdit {
            name: m.name.clone(),
            gdf_type: "fuzz".into(),
            parent: m.parent.clone(),
            full: Some(m.values.clone()),
            ..AssetEdit::default()
        }),
        Some(_) if !m.touched => None,
        Some(d) => {
            let a = &layout.assets[d];
            Some(AssetEdit {
                disk: Some(DiskRef {
                    name: a.name.clone(),
                    parent: a.is_derived.then(|| a.type_or_parent.clone()),
                    body_offset: a.body_start,
                    gdf_type: None,
                }),
                name: m.name.clone(),
                gdf_type: "fuzz".into(),
                parent: m.parent.clone(),
                set: Some(m.set.clone()),
                baseline: Some(layout::read_values(a.body(file), enc())),
                ..AssetEdit::default()
            })
        }
    }
}

/// One random operation on the model; a set value is now and then one a GDT can't hold.
fn random_op(rng: &mut Rng, model: &mut Vec<Model>, deleted: &mut Vec<usize>, tag: &str) {
    let kind = if model.is_empty() { 5 } else { rng.below(8) };
    let i = if model.is_empty() { 0 } else { rng.below(model.len()) };
    match kind {
        0..=2 => {
            let key =
                if rng.below(3) == 0 { format!("new_{}", rng.below(50)) } else { KEYS[rng.below(KEYS.len())].into() };
            let bad = rng.below(40) == 0 || rng.below(40) == 0;
            let v = if bad {
                if rng.below(2) == 0 { "bad \" quote".to_string() } else { "bad\nbreak".to_string() }
            } else {
                value(rng)
            };
            let m = &mut model[i];
            m.values.insert(key.clone(), v.clone());
            m.set.insert(key, Some(v));
            m.touched = true;
        }
        3 => {
            let m = &mut model[i];
            if m.values.is_empty() {
                return;
            }
            let key = m.values.keys().nth(rng.below(m.values.len())).unwrap_or_default().to_string();
            m.values.remove(&key);
            m.set.insert(key, None);
            m.touched = true;
        }
        4 => {
            let old = model[i].name.clone();
            let name = format!("ren_{tag}");
            model[i].name = name.clone();
            model[i].touched = true;
            for d in model.iter_mut().filter(|d| d.parent.as_deref() == Some(old.as_str())) {
                d.parent = Some(name.clone());
                d.touched = true;
            }
        }
        5 => {
            let parent = (!model.is_empty() && rng.below(2) == 0).then(|| model[rng.below(model.len())].name.clone());
            let values = (0..rng.below(5)).map(|_| (KEYS[rng.below(KEYS.len())].to_string(), value(rng))).collect();
            model.push(Model {
                name: format!("new_{tag}"),
                parent,
                values,
                disk: None,
                set: ValueMap::new(),
                touched: true,
            });
        }
        6 => {
            let name = model[i].name.clone();
            if model.iter().any(|d| d.parent.as_deref() == Some(name.as_str())) {
                return;
            }
            let gone = model.remove(i);
            if let Some(d) = gone.disk {
                deleted.push(d);
            }
        }
        _ => {
            // The same value again.
            let m = &mut model[i];
            if let Some((k, v)) = m.values.iter().next().map(|(k, v)| (k.to_string(), v.clone())) {
                m.set.insert(k, Some(v));
                m.touched = true;
            }
        }
    }
}

fn eol_counts(b: &[u8]) -> (usize, usize) {
    let crlf = b.windows(2).filter(|w| w == b"\r\n").count();
    (crlf, b.iter().filter(|&&c| c == b'\n').count() - crlf)
}

fn check_save(
    after: &[u8],
    model: &[Model],
    untouched_blocks: &[Vec<u8>],
    conv: &Conventions,
    what: &str,
) -> Result<(), String> {
    let layout = Layout::scan(after, enc());
    let names: Vec<&str> = layout.assets.iter().map(|a| a.name.as_str()).collect();
    let want: Vec<&str> = model.iter().map(|m| m.name.as_str()).collect();
    if names != want {
        return Err(format!("{what}: asset order {names:?} vs {want:?}"));
    }
    for (s, m) in layout.assets.iter().zip(model) {
        let values = layout::read_values(s.body(after), enc());
        let parent_ok = match &m.parent {
            Some(p) => s.is_derived && s.type_or_parent == *p,
            None => !s.is_derived,
        };
        if !same_values(&values, &m.values) || !parent_ok {
            return Err(format!("{what}: {} doesn't read back as the model", m.name));
        }
    }
    let (crlf, lf) = eol_counts(after);
    if (conv.eol == "\n" && crlf > 0) || (conv.eol == "\r\n" && lf > 0) || after.ends_with(b"\n") != conv.trailing {
        return Err(format!("{what}: conventions changed (eol {:?}, trailing {})", conv.eol, conv.trailing));
    }
    for block in untouched_blocks {
        if !layout.assets.iter().any(|s| s.block(after) == block.as_slice()) {
            return Err(format!("{what}: an untouched block changed"));
        }
    }
    Ok(())
}

#[test]
fn ap_data_21_random_gdts_and_edits_read_back_as_the_model_with_conventions_kept() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ 1234);
    let (mut saves, mut ops, mut refusals) = (0, 0, 0);
    let mut failures = Vec::new();
    for it in 0..400 {
        let (mut file, mut model, conv) = random_file(&mut rng);
        for round in 0..3 {
            let layout = Layout::scan(&file, enc());
            for (i, m) in model.iter_mut().enumerate() {
                m.disk = Some(i);
                m.set = ValueMap::new();
                m.touched = false;
            }
            let mut deleted = Vec::new();
            for o in 0..rng.range(1, 6) {
                ops += 1;
                random_op(&mut rng, &mut model, &mut deleted, &format!("{it}_{round}_{o}"));
            }
            // A bad value may have been overwritten, removed or deleted with its asset since: what counts is the end.
            let invalid = model.iter().any(|m| m.values.iter().any(|(_, v)| v.contains('"') || v.contains('\n')));
            let mut edits: Vec<AssetEdit> = model.iter().filter_map(|m| edit_for(m, &file, &layout)).collect();
            for &d in &deleted {
                let a = &layout.assets[d];
                edits.push(AssetEdit {
                    disk: Some(DiskRef {
                        name: a.name.clone(),
                        parent: None,
                        body_offset: a.body_start,
                        gdf_type: None,
                    }),
                    delete: true,
                    name: a.name.clone(),
                    baseline: Some(layout::read_values(a.body(&file), enc())),
                    ..AssetEdit::default()
                });
            }
            let untouched: Vec<Vec<u8>> = model
                .iter()
                .filter(|m| !m.touched)
                .filter_map(|m| m.disk.map(|d| layout.assets[d].block(&file).to_vec()))
                .collect();

            let what = format!("f{it} r{round}");
            let result = match splice::splice(&file, &edits, false, enc()) {
                Ok(r) => r,
                Err(e) => {
                    failures.push(format!("{what}: verification failed: {e}"));
                    break;
                }
            };
            if invalid {
                refusals += 1;
                if result.bytes.is_some() || result.problems.is_empty() {
                    failures.push(format!("{what}: an invalid value was not refused cleanly"));
                }
                break; // the session holds a value it can't save; start a new file
            }
            let Some(after) = result.bytes else {
                failures.push(format!("{what}: {:?} {:?}", result.problems, result.conflicts));
                break;
            };
            if let Err(e) = check_save(&after, &model, &untouched, &conv, &what) {
                failures.push(e);
                break;
            }
            saves += 1;
            file = after;
        }
        if failures.len() >= 5 {
            break;
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
    assert!(saves > 600 && refusals > 10 && ops > 1500, "saves {saves}, refusals {refusals}, ops {ops}");
}

#[test]
fn ap_data_21_a_no_op_edit_set_gives_identical_bytes() {
    let mut rng = Rng(0xA5A5_5A5A_0F0F_F0F0);
    for it in 0..300 {
        let (file, _, _) = random_file(&mut rng);
        let layout = Layout::scan(&file, enc());
        let r = splice::splice(&file, &[], false, enc()).unwrap();
        assert_eq!(r.bytes.as_deref(), Some(file.as_slice()), "f{it}: empty edit set");
        // Every asset "edited": same name and parent, a key that isn't there removed, and every key that is written
        // once set to its own value (a duplicate set to the last one's value would rightly change the earlier one).
        let edits: Vec<AssetEdit> = layout
            .assets
            .iter()
            .map(|a| {
                let (props, _) = layout::scan_props(&file, a, enc());
                let mut set = ValueMap::new();
                set.insert("absent_key", None);
                for p in &props {
                    if props.iter().filter(|q| ap_gdt::edits::eq_ignore_case(&q.key, &p.key)).count() == 1 {
                        set.insert(p.key.clone(), Some(p.value.clone()));
                    }
                }
                AssetEdit {
                    disk: Some(DiskRef {
                        name: a.name.clone(),
                        parent: None,
                        body_offset: a.body_start,
                        gdf_type: None,
                    }),
                    name: a.name.clone(),
                    gdf_type: if a.is_derived { String::new() } else { a.type_or_parent.clone() },
                    parent: a.is_derived.then(|| a.type_or_parent.clone()),
                    set: Some(set),
                    baseline: Some(layout::read_values(a.body(&file), enc())),
                    ..AssetEdit::default()
                }
            })
            .collect();
        let r = splice::splice(&file, &edits, false, enc()).unwrap();
        assert_eq!(r.bytes.as_deref(), Some(file.as_slice()), "f{it}: same-value edits");
        assert!(!r.changed);
        assert_eq!(r.placed.len(), layout.assets.len());
    }
}

#[test]
fn ap_data_21_one_value_changed_changes_only_its_bytes() {
    let mut rng = Rng(0x1234_5678_9ABC_DEF0);
    let mut checked = 0;
    for it in 0..300 {
        let (file, _, _) = random_file(&mut rng);
        let layout = Layout::scan(&file, enc());
        if layout.assets.is_empty() {
            continue;
        }
        let a = &layout.assets[rng.below(layout.assets.len())];
        let (props, _) = layout::scan_props(&file, a, enc());
        let Some(p) =
            props.iter().find(|p| props.iter().filter(|q| ap_gdt::edits::eq_ignore_case(&q.key, &p.key)).count() == 1)
        else {
            continue;
        };
        let new = format!("{}_apex", p.value);
        let mut set = ValueMap::new();
        set.insert(p.key.clone(), Some(new.clone()));
        let edit = AssetEdit {
            disk: Some(DiskRef { name: a.name.clone(), parent: None, body_offset: a.body_start, gdf_type: None }),
            name: a.name.clone(),
            gdf_type: if a.is_derived { String::new() } else { a.type_or_parent.clone() },
            parent: a.is_derived.then(|| a.type_or_parent.clone()),
            set: Some(set),
            ..AssetEdit::default()
        };
        let out = splice::splice(&file, &[edit], false, enc()).unwrap().bytes.unwrap();
        let mut want = file[..p.value_start].to_vec();
        want.extend_from_slice(&enc().encode(&new).unwrap());
        want.extend_from_slice(&file[p.value_end..]);
        assert_eq!(out, want, "f{it}");
        checked += 1;
    }
    assert!(checked > 100, "{checked}");
}
