//! Shared by the shader and techset tests: the dumps the C# oracle (`oracle-techsets/Program.cs`) writes, in the same
//! format, so a corpus run compares line for line; and a scratch folder helper for fixture trees.

#![allow(clippy::unwrap_used, clippy::expect_used, reason = "test helpers: a failed unwrap is a failed test")]

#![allow(dead_code, reason = "each test crate uses part of this module")]
#![allow(clippy::disallowed_methods, reason = "tests read fixtures and a BO3 install, read only")]

pub mod compiler;
pub mod dxbc;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use ap_gdf::num::format_r;
use ap_render_data::shaders::{DxbcReflection, ShaderCache, ShaderError, ShaderInputType, ShaderOrigin, reads_constant};
use ap_render_data::techsets::{
    ElementBody, EvaluatedMaterial, GdtBinding, ImageClass, MaterialElementKind, MaterialFields, SamplerDescription,
    StateDescription, Techset, TechsetdefLibrary, TechsetdefTweak, ToolsGfxTechnique, bind_stage, evaluate_material,
};

pub fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures")
}

/// A fresh, empty scratch folder under the target dir for one test. Each test process has its own root (named by its
/// process id): another run of the same test binary (a second agent, a second terminal) shares `target/tmp`, and
/// two runs clearing and filling one fixed folder trip over each other. Roots of runs more than a day old are removed.
pub fn scratch(name: &str) -> PathBuf {
    static STALE: std::sync::Once = std::sync::Once::new();
    let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ap-render-data");
    STALE.call_once(|| {
        let day = std::time::Duration::from_secs(24 * 60 * 60);
        for e in std::fs::read_dir(&base).into_iter().flatten().flatten() {
            let old = e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|age| age > day));
            if old {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    });
    let dir = base.join(format!("run-{}", std::process::id())).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Copies a fixture tree into a scratch folder (tests that edit files work on the copy).
pub fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let target = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_tree(&e.path(), &target);
        } else {
            std::fs::copy(e.path(), target).unwrap();
        }
    }
}

pub fn esc(s: Option<&str>) -> String {
    match s {
        None => "\u{2400}".to_owned(),
        Some(s) => s.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n").replace('\r', "\\r"),
    }
}

pub fn e(s: &str) -> String {
    esc(Some(s))
}

fn b(v: bool) -> &'static str {
    if v { "1" } else { "0" }
}

fn f(v: f32) -> String {
    format_r(f64::from(v))
}

pub fn fnv(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &x in bytes {
        h ^= u64::from(x);
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    format!("{}:{h:016x}", bytes.len())
}

fn defs(d: &[ap_render_data::shaders::ShaderDefine]) -> String {
    e(&d.iter().map(|x| format!("{}={}", x.name, x.value)).collect::<Vec<_>>().join("\u{1f}"))
}

fn binds(list: &[GdtBinding]) -> String {
    e(&list
        .iter()
        .map(|x| format!("{}\u{1f}{}", x.field, x.default.as_deref().unwrap_or("\u{2400}")))
        .collect::<Vec<_>>()
        .join("\u{1e}"))
}

pub fn kind_index(k: MaterialElementKind) -> u32 {
    use MaterialElementKind::*;
    match k {
        Texture => 0,
        Sampler => 1,
        Float1 => 2,
        Float2 => 3,
        Float3 => 4,
        Float4 => 5,
        UInt1 => 6,
        UInt2 => 7,
        UInt3 => 8,
        UInt4 => 9,
        Color => 10,
        Bool => 11,
        Int => 12,
    }
}

fn class_index(c: ImageClass) -> u32 {
    match c {
        ImageClass::Color => 0,
        ImageClass::HdrColor => 1,
        ImageClass::Normal => 2,
        ImageClass::Scalar => 3,
        ImageClass::DualScalar => 4,
        ImageClass::QuadScalar => 5,
        ImageClass::Lut => 6,
    }
}

fn classes(c: &[ImageClass]) -> String {
    c.iter().map(|c| class_index(*c).to_string()).collect::<Vec<_>>().join(",")
}

/// The C# exception a Rust error stands for, and its message.
pub fn error_line(err: &ShaderError) -> String {
    let ty = match err {
        ShaderError::Miss { .. } => "ShaderCacheMissException",
        ShaderError::Compile { .. } => "ShaderCompileException",
        ShaderError::InvalidData(_) | ShaderError::Reflection(_) => "InvalidDataException",
        ShaderError::Io { .. } => "IOException",
    };
    format!("{ty}\t{}", e(&err.to_string()))
}

pub fn dump_techset(out: &mut String, lib: &TechsetdefLibrary, t: &Techset) {
    let _ = writeln!(out, "#T\t{}\t{}", e(&t.name), t.material_type.prefix());
    for file in &t.files {
        let rel = file.strip_prefix(lib.root()).unwrap_or(file).to_string_lossy().replace('\\', "/");
        let _ = writeln!(out, "F\t{}", e(&rel));
    }
    let g = &t.globals;
    let prefixes: Vec<&str> = g.available_prefixes.iter().map(|p| p.prefix()).collect();
    let _ = writeln!(
        out,
        "G\t{}\t{}\t{}\t{:x}\t{}\t{}\t{}\t{}",
        esc(g.category.as_deref()),
        esc(g.display_name.as_deref()),
        esc(g.render_flags_name.as_deref()),
        g.render_flags.0,
        prefixes.join(" "),
        b(g.deprecated),
        b(g.game_only),
        b(g.radiant_only)
    );
    for el in &t.elements {
        match &el.body {
            ElementBody::Texture(x) => {
                let image: Vec<GdtBinding> = x.image.iter().cloned().collect();
                let _ = writeln!(
                    out,
                    "E\tT\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                    e(&el.name),
                    binds(&el.gdt_bindings),
                    binds(&image),
                    esc(x.literal_image.as_deref()),
                    e(&x.semantics.join("\u{1f}")),
                    classes(&x.classes),
                    esc(x.usage.as_deref()),
                    b(x.is_ref)
                );
            }
            ElementBody::Sampler(_) => {
                let _ = writeln!(out, "E\tS\t{}\t{}", e(&el.name), binds(&el.gdt_bindings));
            }
            ElementBody::Constant(c) => {
                let _ = writeln!(
                    out,
                    "E\tC{}\t{}\t{}\t{}",
                    kind_index(el.kind),
                    e(&el.name),
                    binds(&el.gdt_bindings),
                    e(&c.expression_template)
                );
            }
        }
    }
    for q in &t.techniques {
        let slot = q.slot.map_or(-1, |s: ToolsGfxTechnique| s as i32);
        let _ = writeln!(
            out,
            "Q\t{}\t{slot}\t{}\t{}\t{}\t{}",
            e(&q.name),
            esc(q.parent.as_deref()),
            esc(q.state_name.as_deref()),
            esc(q.source.as_deref()),
            defs(&q.technique_defines)
        );
        for st in &q.stages {
            let _ = writeln!(
                out,
                "S\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                st.key,
                st.stage as u32,
                esc(st.decl_name.as_deref()),
                e(&st.source),
                st.entry_point,
                st.target,
                esc(st.vertex_decl.as_deref()),
                defs(&st.defines),
                st.variant_key().define_key().to_file_name()
            );
        }
        if let Some(s) = &q.state {
            let _ = writeln!(out, "ST\t{}", state(s));
        }
    }
}

fn state(s: &StateDescription) -> String {
    let rts: Vec<String> = s
        .blend
        .render_targets
        .iter()
        .map(|r| {
            format!(
                "{},{},{},{},{},{},{},{}",
                b(r.blend_enable),
                r.src_blend as u32,
                r.dest_blend as u32,
                r.blend_op as u32,
                r.src_blend_alpha as u32,
                r.dest_blend_alpha as u32,
                r.blend_op_alpha as u32,
                r.write_mask
            )
        })
        .collect();
    let face = |x: &ap_render_data::techsets::StencilFaceDescription| {
        format!("{},{},{},{}", x.fail_op as u32, x.depth_fail_op as u32, x.pass_op as u32, x.function as u32)
    };
    let d = &s.depth_stencil;
    let r = &s.rasterizer;
    format!(
        "{}\t{}{}|{}|{},{},{},{},{},{},{},{}|{},{},{},{},{},{},{},{},{},{}|{}|{}",
        e(&s.name),
        b(s.blend.alpha_to_coverage),
        b(s.blend.independent_blend),
        rts.join(";"),
        b(d.depth_enable),
        b(d.depth_write),
        d.depth_function as u32,
        b(d.stencil_enable),
        d.stencil_read_mask,
        d.stencil_write_mask,
        face(&d.front_face),
        face(&d.back_face),
        r.fill_mode as u32,
        r.cull_mode as u32,
        b(r.front_counter_clockwise),
        r.depth_bias,
        f(r.depth_bias_clamp),
        f(r.slope_scaled_depth_bias),
        b(r.depth_clip_enable),
        b(r.scissor_enable),
        b(r.multisample_enable),
        b(r.antialiased_line_enable),
        s.stencil_ref,
        polygon_index(s.polygon_offset)
    )
}

fn polygon_index(p: ap_render_data::techsets::PolygonOffset) -> u32 {
    use ap_render_data::techsets::PolygonOffset::*;
    match p {
        None => 0,
        StaticDecal => 1,
        WeaponImpact => 2,
        Shadowmap => 3,
        Tools => 4,
    }
}

pub fn sampler_desc(d: &SamplerDescription) -> String {
    format!(
        "{},{},{},{},{},{},{},{},{},{},{},{},{}",
        d.filter as u32,
        d.address_u as u32,
        d.address_v as u32,
        d.address_w as u32,
        f(d.mip_lod_bias),
        d.max_anisotropy,
        d.comparison as u32,
        f(d.border_color[0]),
        f(d.border_color[1]),
        f(d.border_color[2]),
        f(d.border_color[3]),
        f(d.min_lod),
        f(d.max_lod)
    )
}

pub fn dump_evaluation(out: &mut String, m: &EvaluatedMaterial) {
    let mut names: Vec<&String> = m.constants.keys().collect();
    names.sort();
    for n in names {
        let c = &m.constants[n];
        let values: Vec<String> = c.values.iter().map(|v| format_r(*v)).collect();
        let _ = writeln!(out, "V\t{}\t{}\t{}\t{}", e(&c.name), kind_index(c.kind), e(&c.expression), values.join(","));
    }
    let mut names: Vec<&String> = m.textures.keys().collect();
    names.sort();
    for n in names {
        let x = &m.textures[n];
        let _ = writeln!(
            out,
            "X\t{}\t{}\t{}\t{}\t{}",
            e(&x.name),
            e(&x.image_name),
            b(x.is_default),
            class_index(x.class),
            classes(&x.allowed_classes)
        );
    }
    let mut names: Vec<&String> = m.samplers.keys().collect();
    names.sort();
    for n in names {
        let p = &m.samplers[n];
        let _ = writeln!(out, "P\t{}\t{}\t{}\t{}\t{}", e(&p.name), e(&p.tile), e(&p.filter), p.state_bits, sampler_desc(&p.description));
    }
    for w in &m.warnings {
        let _ = writeln!(out, "VW\t{}", e(w));
    }
}

fn origin(o: ShaderOrigin) -> &'static str {
    match o {
        ShaderOrigin::Ape => "Ape",
        ShaderOrigin::ApexCache => "ApexCache",
        ShaderOrigin::ApexCompiled => "ApexConverted",
    }
}

pub fn dump_bindings(out: &mut String, shaders: &ShaderCache, t: &Techset, fields: &dyn MaterialFields, slots_only: bool) {
    let m = evaluate_material(t, fields, None);
    for q in &t.techniques {
        if slots_only && q.slot.is_none() {
            continue;
        }
        for st in &q.stages {
            let r = shaders.load(&st.variant_key()).and_then(|binary| {
                let bound = bind_stage(binary.clone(), st, &m)?;
                Ok((binary, bound))
            });
            match r {
                Ok((binary, bound)) => {
                    let tex: Vec<String> = bound
                        .textures
                        .iter()
                        .map(|x| format!("{}:{}={}", x.binding.bind_point, x.binding.name, x.texture.image_name))
                        .collect();
                    let smp: Vec<String> = bound
                        .samplers
                        .iter()
                        .map(|x| format!("{}:{}={}", x.binding.bind_point, x.binding.name, x.sampler.state_bits))
                        .collect();
                    let _ = writeln!(
                        out,
                        "B\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                        e(&q.name),
                        st.key,
                        origin(binary.origin),
                        binary.code_key.to_file_name(),
                        bound.material_constants.as_deref().map_or("\u{2400}".to_owned(), fnv),
                        e(&tex.join(";")),
                        e(&smp.join(";")),
                        e(&bound.errors.join("\u{1f}"))
                    );
                }
                Err(err) => {
                    let _ = writeln!(out, "B!\t{}\t{}\t{}", e(&q.name), st.key, error_line(&err));
                }
            }
        }
    }
}

pub fn dump_reflection(out: &mut String, dxbc: &[u8], r: &DxbcReflection) {
    let _ = writeln!(out, "R\t{}\t{}\t{}\t{}", r.major_version, r.minor_version, r.program_type, fnv(dxbc));
    for x in &r.bindings {
        let _ = writeln!(
            out,
            "b\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            e(&x.name),
            x.kind.raw(),
            x.dimension,
            x.bind_point,
            x.bind_count,
            x.flags,
            x.return_type,
            x.num_samples
        );
    }
    for c in &r.constant_buffers {
        let _ = writeln!(out, "c\t{}\t{}\t{}", e(&c.name), c.size, c.kind);
        for v in &c.variables {
            let _ = writeln!(
                out,
                "v\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                e(&v.name),
                v.start_offset,
                v.size,
                b(v.is_used),
                v.type_class,
                v.kind.raw(),
                v.rows,
                v.columns,
                v.elements
            );
        }
    }
    for (tag, list) in [("i", &r.inputs), ("o", &r.outputs)] {
        for x in list {
            let _ = writeln!(
                out,
                "{tag}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                e(&x.semantic_name),
                x.semantic_index,
                x.system_value,
                x.component_type,
                x.register,
                x.mask,
                x.read_write_mask
            );
        }
    }
    for x in r.bindings.iter().filter(|x| x.kind == ShaderInputType::CBuffer) {
        let mut mask: u64 = 0;
        for vec4 in 0..16u32 {
            for comp in 0..4u32 {
                if reads_constant(dxbc, x.bind_point as u32, vec4, comp) {
                    mask |= 1 << (vec4 * 4 + comp);
                }
            }
        }
        let _ = writeln!(out, "k\t{}\t{}\t{mask:016x}", e(&x.name), x.bind_point);
    }
}

fn tweak(t: &TechsetdefTweak) -> String {
    let range = t.range.map_or("\u{2400}".to_owned(), |r| {
        format!("{}\u{1f}{}\u{1f}{}", format_r(r.min), format_r(r.max), format_r(r.step))
    });
    [
        e(&t.element),
        e(&t.category),
        esc(t.title.as_deref()),
        format_r(t.sort_index),
        e(&t.fields.join("\u{1f}")),
        esc(t.default.as_deref()),
        range,
    ]
    .join("\t")
}

/// The library's answers, in ap-gdf's oracle format.
pub fn dump_library(lib: &TechsetdefLibrary) -> String {
    let mut out = String::new();
    let categories = lib.material_categories().unwrap();
    for c in &categories {
        let _ = writeln!(out, "C\t{}", e(c));
        for t in lib.material_types_in(c).unwrap() {
            let _ = writeln!(out, "T\t{}\t{}", e(c), e(&t));
        }
    }
    for c in &categories {
        for t in lib.material_types_in(c).unwrap() {
            for w in lib.tweaks_of(&t).unwrap().iter() {
                let _ = writeln!(out, "W\t{}\t{}", e(&t), tweak(w));
            }
        }
    }
    for (field, w) in lib.tweak_union().unwrap().iter() {
        let _ = writeln!(out, "U\t{}\t{}", e(field), tweak(w));
    }
    out
}

/// Unescapes one dump field (`␀` is `None`).
pub fn unesc(s: &str) -> Option<String> {
    if s == "\u{2400}" {
        return None;
    }
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some(o) => out.push(o),
            None => {}
        }
    }
    Some(out)
}

/// The lines that differ between two dumps, as a short report (the first `limit` differences, with line numbers).
pub fn diff(want: &str, got: &str, limit: usize) -> Vec<String> {
    let (w, g): (Vec<&str>, Vec<&str>) = (want.lines().collect(), got.lines().collect());
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while (i < w.len() || j < g.len()) && out.len() < limit {
        if i < w.len() && j < g.len() && w[i] == g[j] {
            i += 1;
            j += 1;
            continue;
        }
        // Resync: the nearest line of each side that the other has within a short window.
        let ahead = (1..50).find_map(|k| {
            if i + k < w.len() && j < g.len() && w[i + k] == g[j] {
                Some((k, 0))
            } else if j + k < g.len() && i < w.len() && g[j + k] == w[i] {
                Some((0, k))
            } else {
                None
            }
        });
        match ahead {
            Some((dw, dg)) => {
                for k in 0..dw {
                    out.push(format!("C# {}: {}", i + k + 1, w[i + k]));
                }
                for k in 0..dg {
                    out.push(format!("Rust {}: {}", j + k + 1, g[j + k]));
                }
                i += dw;
                j += dg;
            }
            None => {
                if i < w.len() {
                    out.push(format!("C# {}: {}", i + 1, w[i]));
                }
                if j < g.len() {
                    out.push(format!("Rust {}: {}", j + 1, g[j]));
                }
                i += 1;
                j += 1;
            }
        }
    }
    out
}

/// A field map in the evaluator's terms, from `(key, value)` pairs (later pairs replace earlier ones).
pub fn field_map(pairs: impl IntoIterator<Item = (String, String)>) -> HashMap<String, String> {
    pairs.into_iter().collect()
}

/// Writes an APE shader cache entry under `ape` (a `v14\f8` folder) for `key`: a deps file naming only the source,
/// and the blob holding `dxbc`.
pub fn write_ape_shader(ape: &Path, key: &ap_render_data::shaders::ShaderVariantKey, dxbc: &[u8]) {
    use ap_render_data::shaders::{CacheHash, ShaderDependency, ShaderDepsFile, seeded};
    let lz4 = |payload: &[u8]| {
        let mut out = (payload.len() as u32).to_le_bytes().to_vec();
        out.extend_from_slice(&lz4_flex::block::compress(payload));
        out
    };
    let deps = ShaderDepsFile {
        root: ShaderDependency { path: key.source.clone(), signature: CacheHash::ZERO },
        includes: Vec::new(),
        code_hash: seeded(dxbc),
    };
    let folder = ape.join(key.cache_folder());
    std::fs::create_dir_all(&folder).unwrap();
    let stem = format!("{}_{}_", key.entry_point(), key.profile());
    std::fs::write(folder.join(format!("{stem}{}_deps.lz4", key.define_key().to_file_name())), lz4(&deps.serialize().unwrap())).unwrap();
    let mut payload = (dxbc.len() as u32).to_le_bytes().to_vec();
    payload.extend_from_slice(dxbc);
    std::fs::write(folder.join(format!("{stem}{}.lz4", deps.code_hash.to_file_name())), lz4(&payload)).unwrap();
}
