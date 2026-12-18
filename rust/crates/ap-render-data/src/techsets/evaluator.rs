//! Evaluating a techset's elements against one material's GDT fields (C# `MaterialEvaluator`, materials.md §2.4).
//!
//! `<field, default>` expands to the GDT string (the default only when it is empty). A Color field becomes
//! `float4(r, g, b, a)`. A float or uint element without `value` becomes `floatN(x, y, z, w)`, where an axis may name
//! another float1 element. Then [`expression::evaluate`](super::expression::evaluate) runs the result.
//!
//! Pass the material's GDT fields over the `material` deffile's defaults (`colorTint` "1 1 1 1", `filterColor`
//! "aniso2x (mip linear)", ...): a GDT stores only the values that differ. A missing numeric field evaluates as 0 and
//! is reported in [`EvaluatedMaterial::warnings`].

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use ap_gdf::ci::eq_ignore_case;
use ap_gdf::num::{Style, format_r, parse_double};

use super::elements::{ElementBody, ImageClass, MaterialElement, MaterialElementKind};
use super::expression::{ExpressionScope, evaluate};
use super::refs::gdt_refs;
use super::samplers::{SamplerDescription, filter_bits, sampler_from_bits, tile_bits};
use super::syntax::{TsValue, ValueKind};
use super::techset::Techset;

/// An evaluated constant element.
#[derive(Clone, Debug, PartialEq)]
pub struct EvaluatedConstant {
    pub name: String,
    pub kind: MaterialElementKind,
    /// The GDT-expanded expression that was evaluated.
    pub expression: String,
    /// The components (as many as the element has; Color 4).
    pub values: Vec<f64>,
}

impl EvaluatedConstant {
    pub fn x(&self) -> f64 {
        self.values.first().copied().unwrap_or(0.0)
    }

    /// The components as f32, zero-padded to 4.
    pub fn as_float4(&self) -> [f32; 4] {
        std::array::from_fn(|i| self.values.get(i).copied().unwrap_or(0.0) as f32)
    }

    /// The first component as APE rounds it for an INT or UINT variable: `(int)(v + 0.5)`.
    pub fn as_int(&self) -> i32 {
        (self.x() + 0.5) as i32
    }
}

/// An evaluated texture element: which image to bind, and how.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvaluatedTexture {
    pub name: String,
    /// The image asset (a GDT image, or a `$builtin` such as `$white_diffuse`).
    pub image_name: String,
    /// The GDT value was empty and the techsetdef default was used.
    pub is_default: bool,
    /// The first semantic's class, which picks an sRGB or linear view.
    pub class: ImageClass,
    /// Every class the element's `semantic` list accepts.
    pub allowed_classes: Vec<ImageClass>,
}

impl EvaluatedTexture {
    /// An engine built-in image (the name starts with `$`).
    pub fn is_builtin(&self) -> bool {
        self.image_name.starts_with('$')
    }
}

/// An evaluated sampler element.
#[derive(Clone, Debug, PartialEq)]
pub struct EvaluatedSampler {
    pub name: String,
    pub tile: String,
    pub filter: String,
    /// The ToolsGfx sampler state bits (`tile | filter`).
    pub state_bits: u32,
    pub description: SamplerDescription,
}

/// Every element of a techset evaluated against one material. Shader `$Globals` variables, SRVs and samplers look
/// their element up by name.
#[derive(Clone, Debug)]
pub struct EvaluatedMaterial {
    pub constants: HashMap<String, EvaluatedConstant>,
    pub textures: HashMap<String, EvaluatedTexture>,
    pub samplers: HashMap<String, EvaluatedSampler>,
    /// Non-fatal problems (unknown GDT values, expression errors, fallbacks used), in the order they arose.
    pub warnings: Vec<String>,
}

/// Image metrics for `<texture>.width`-style expressions.
pub trait TextureMetrics {
    /// The width, height or depth (or denormAdd, denormMul) of the image bound to a texture element.
    fn property(&self, texture: &EvaluatedTexture, property: &str) -> Option<f64>;
}

/// The GDT fields of a material: exact lookups first, then ignoring case (as the C#'s plain dictionary did).
pub trait MaterialFields {
    fn field(&self, name: &str) -> Option<&str>;
}

impl MaterialFields for HashMap<String, String> {
    fn field(&self, name: &str) -> Option<&str> {
        self.get(name).or_else(|| self.iter().find(|(k, _)| eq_ignore_case(k, name)).map(|(_, v)| v)).map(String::as_str)
    }
}

impl MaterialFields for ap_gdf::CiMap<String> {
    fn field(&self, name: &str) -> Option<&str> {
        self.get(name).map(String::as_str)
    }
}

/// Evaluates every element of `techset` against a material's fields.
pub fn evaluate_material(techset: &Techset, fields: &dyn MaterialFields, metrics: Option<&dyn TextureMetrics>) -> EvaluatedMaterial {
    let mut ctx = Context {
        techset,
        fields,
        metrics,
        evaluating: HashSet::new(),
        out: EvaluatedMaterial {
            constants: HashMap::new(),
            textures: HashMap::new(),
            samplers: HashMap::new(),
            warnings: Vec::new(),
        },
    };
    for e in &techset.elements {
        match e.kind {
            MaterialElementKind::Texture => ctx.texture(e),
            MaterialElementKind::Sampler => ctx.sampler(e),
            _ => ctx.constant(e),
        }
    }
    ctx.out
}

struct Context<'a> {
    techset: &'a Techset,
    fields: &'a dyn MaterialFields,
    metrics: Option<&'a dyn TextureMetrics>,
    evaluating: HashSet<String>,
    out: EvaluatedMaterial,
}

impl Context<'_> {
    fn warn(&mut self, message: String) {
        self.out.warnings.push(message);
    }

    /// A binding's GDT value, or its default when the value is empty: (text, used the default).
    fn expand(&mut self, field: &str, fallback: Option<&str>, element: &str) -> (String, bool) {
        let raw = self.fields.field(field);
        let v = raw.map_or("", str::trim);
        if !v.is_empty() {
            return (v.to_owned(), false);
        }
        if let Some(f) = fallback {
            return (f.to_owned(), true);
        }
        if raw.is_none() {
            self.warn(format!("{element}: GDT field '{field}' is missing (no default)"));
        }
        (String::new(), false)
    }

    fn texture(&mut self, e: &MaterialElement) {
        let ElementBody::Texture(t) = &e.body else { return };
        let (image, is_default) = match &t.image {
            Some(b) => self.expand(&b.field, b.default.as_deref(), &e.name),
            None => (t.literal_image.clone().unwrap_or_default(), false),
        };
        if image.is_empty() {
            self.warn(format!("{}: no image", e.name));
        }
        self.out.textures.insert(
            e.name.clone(),
            EvaluatedTexture {
                name: e.name.clone(),
                image_name: image,
                is_default,
                class: t.classes[0],
                allowed_classes: t.classes.clone(),
            },
        );
    }

    fn sampler(&mut self, e: &MaterialElement) {
        let mut tile = self.sampler_string(e, "tile", 0);
        let mut filter = self.sampler_string(e, "filter", 1);
        let tile_b = tile_bits(&tile).unwrap_or_else(|| {
            self.warn(format!("{}: unknown tile '{tile}', using 'tile both'", e.name));
            tile = "tile both".into();
            0
        });
        let filter_b = filter_bits(&filter).unwrap_or_else(|| {
            self.warn(format!("{}: unknown filter '{filter}', using 'linear (mip linear)'", e.name));
            filter = "linear (mip linear)".into();
            18
        });
        let bits = tile_b | filter_b;
        self.out.samplers.insert(
            e.name.clone(),
            EvaluatedSampler { name: e.name.clone(), tile, filter, state_bits: bits, description: sampler_from_bits(bits, 0.0) },
        );
    }

    fn sampler_string(&mut self, e: &MaterialElement, key: &str, arg: usize) -> String {
        let ElementBody::Sampler(s) = &e.body else { return String::new() };
        let Some(v) = e.fields.first(key).or_else(|| s.args.get(arg)).cloned() else { return String::new() };
        match v.kind {
            ValueKind::GdtRef => self.expand(&v.text, v.ref_default.as_ref().map(|d| d.text.as_str()), &e.name).0,
            ValueKind::String => self.expand_template(&v.text, false, &e.name, false),
            _ => v.text.clone(),
        }
    }

    fn constant(&mut self, c: &MaterialElement) {
        if self.out.constants.contains_key(&c.name) {
            return;
        }
        if !self.evaluating.insert(c.name.clone()) {
            self.warn(format!("{}: recursive constant reference", c.name));
            return;
        }
        let expr = self.build_expression(c);
        let values = match expr {
            Ok(expr) => {
                let values = evaluate(&expr, Some(self)).unwrap_or_else(|e| {
                    self.warn(format!("{}: {e}; using 0", c.name));
                    vec![0.0]
                });
                self.evaluating.remove(&c.name);
                (expr, values)
            }
            Err(e) => {
                // An unquoted constructor (`value = float3( ... )`) can't be expanded. The C# threw out of the whole
                // evaluation, failing every element of the material (ap_rnd_fix_constant_call_value).
                self.evaluating.remove(&c.name);
                self.warn(format!("{}: {e}; using 0", c.name));
                (String::new(), vec![0.0])
            }
        };
        let (expr, values) = values;
        let n = c.components();
        let sized = (0..n)
            .map(|i| {
                if values.len() == 1 && n > 1 && c.is_color() {
                    values[0]
                } else {
                    values.get(i).copied().unwrap_or(0.0)
                }
            })
            .collect();
        self.out
            .constants
            .insert(c.name.clone(), EvaluatedConstant { name: c.name.clone(), kind: c.kind, expression: expr, values: sized });
    }

    fn build_expression(&mut self, c: &MaterialElement) -> Result<String, String> {
        if let Some(value) = c.fields.first("value").cloned() {
            return self.value_expression(&value, c.is_color(), &c.name);
        }
        let mut axes = Vec::new();
        for axis in ["x", "y", "z", "w"].iter().take(c.components()) {
            axes.push(match c.fields.first(axis).cloned() {
                Some(v) => self.axis_expression(&v, &c.name)?,
                None => "0".to_owned(),
            });
        }
        // uint elements are evaluated in doubles too; the cbuffer writer rounds per variable type.
        Ok(format!("float{}( {} )", c.components(), axes.join(", ")))
    }

    fn value_expression(&mut self, v: &TsValue, color: bool, element: &str) -> Result<String, String> {
        match v.kind {
            ValueKind::GdtRef => {
                let (s, _) = self.expand(&v.text, v.ref_default.as_ref().map(|d| d.text.as_str()), element);
                Ok(wrap(&s, color))
            }
            ValueKind::String => Ok(self.expand_template(&v.text, color, element, true)),
            ValueKind::Ident => Ok(v.text.clone()),
            ValueKind::Call => Err(format!("unsupported value {v} (quote the expression)")),
        }
    }

    fn axis_expression(&mut self, v: &TsValue, element: &str) -> Result<String, String> {
        match v.kind {
            ValueKind::GdtRef => {
                let (s, _) = self.expand(&v.text, v.ref_default.as_ref().map(|d| d.text.as_str()), element);
                Ok(wrap(&s, false))
            }
            ValueKind::String => Ok(format!("({})", self.expand_template(&v.text, false, element, true))),
            ValueKind::Ident => {
                let number = v.text.trim_end_matches(['f', 'F']);
                if parse_double(number, Style::Float).is_some() {
                    return Ok(number.to_owned());
                }
                // An axis may name another float1 element; its x is inlined.
                if let Some(other) = self.techset.element(&v.text).filter(|e| e.as_constant().is_some()) {
                    let name = other.name.clone();
                    self.constant(other);
                    if let Some(ev) = self.out.constants.get(&name) {
                        return Ok(format_r(ev.x()));
                    }
                }
                Ok(v.text.clone())
            }
            ValueKind::Call => Err(format!("unsupported axis value {v} (quote the expression)")),
        }
    }

    /// Replaces every `<field[, default]>` inside a quoted expression.
    fn expand_template(&mut self, template: &str, color: bool, element: &str, numeric: bool) -> String {
        let mut out = String::new();
        let mut last = 0;
        for r in gdt_refs(template) {
            out.push_str(&template[last..r.start]);
            let default = r.default.as_deref().map(str::trim);
            let (value, _) = self.expand(&r.field, default, element);
            if numeric {
                out.push_str(&wrap(&value, color));
            } else {
                out.push_str(&value);
            }
            last = r.end;
        }
        out.push_str(&template[last..]);
        out
    }
}

/// A GDT value as expression text: a colour "r g b a" becomes `float4( r, g, b, a )` (missing parts 0;
/// `Techset_GdtColorToFloat4`); an empty number becomes 0; a value with a space is parenthesised.
fn wrap(value: &str, color: bool) -> String {
    if color {
        let parts: Vec<&str> = value.split([' ', '\t', ',']).filter(|p| !p.is_empty()).collect();
        let comps: Vec<&str> = (0..4).map(|i| parts.get(i).copied().unwrap_or("0")).collect();
        return format!("float4( {} )", comps.join(", "));
    }
    if value.is_empty() {
        return "0".to_owned();
    }
    if value.contains(' ') {
        let mut s = String::new();
        let _ = write!(s, "({value})");
        return s;
    }
    value.to_owned()
}

impl ExpressionScope for Context<'_> {
    fn resolve_name(&mut self, name: &str) -> Option<Vec<f64>> {
        let element = self.techset.element(name).filter(|e| e.as_constant().is_some())?;
        self.constant(element);
        self.out.constants.get(name).map(|v| v.values.clone())
    }

    fn resolve_texture_property(&mut self, texture: &str, property: &str) -> Option<f64> {
        let metrics = self.metrics?;
        if !self.out.textures.contains_key(texture)
            && let Some(te) = self.techset.element(texture).filter(|e| e.as_texture().is_some())
        {
            self.texture(te);
        }
        let t = self.out.textures.get(texture)?;
        metrics.property(t, property)
    }
}
