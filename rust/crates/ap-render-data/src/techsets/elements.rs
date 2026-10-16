//! The material elements a techset declares (C# `MaterialElements`): textures, samplers and constants, each bound to
//! the material's GDT fields. Shader resources and `$Globals` variables bind to elements by name.

use ap_gdf::ci::lower_char;

use super::syntax::{TsFields, TsValue};
use std::sync::Arc;

/// The kind of a material element (its techsetdef element type).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MaterialElementKind {
    Texture,
    Sampler,
    Float1,
    Float2,
    Float3,
    Float4,
    UInt1,
    UInt2,
    UInt3,
    UInt4,
    Color,
    Bool,
    Int,
}

impl MaterialElementKind {
    /// The constant kind a techsetdef element type names (`float3`, `Color`, ...), or `None`.
    pub fn of_constant_type(ty: &str) -> Option<MaterialElementKind> {
        use MaterialElementKind::*;
        Some(match ty {
            "float1" => Float1,
            "float2" => Float2,
            "float3" => Float3,
            "float4" => Float4,
            "uint1" => UInt1,
            "uint2" => UInt2,
            "uint3" => UInt3,
            "uint4" => UInt4,
            "Color" => Color,
            "Bool" => Bool,
            "Int" => Int,
            _ => return None,
        })
    }
}

/// An image class (materials.md §3.2): it picks the image cache's `Texture_<class>_...` folder and whether the view
/// is sRGB. The values follow APE's semantic table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImageClass {
    /// sRGB colour (colorMap, diffuseMap, effectMap, specularMap, 2d).
    Color,
    /// Linear HDR colour (HDR, Eye Caustic, Custom).
    HdrColor,
    /// A two-channel normal map; the shader rebuilds Z.
    Normal,
    /// One channel (specularMask, glossMap, occlusionMap, revealMap, thicknessMap, One Channel).
    Scalar,
    /// Two channels.
    DualScalar,
    /// Four channels (multipleMask).
    QuadScalar,
    /// A lookup table (LutTpage).
    Lut,
}

impl ImageClass {
    /// The class of an image `semantic` string, or `None` when unknown.
    pub fn from_semantic(semantic: &str) -> Option<ImageClass> {
        let s: String = semantic.trim().chars().map(lower_char).collect();
        Some(match s.as_str() {
            "colormap" | "diffusemap" | "effectmap" | "specularmap" | "2d" => ImageClass::Color,
            "hdr" | "eye caustic" | "custom" => ImageClass::HdrColor,
            "normalmap" => ImageClass::Normal,
            "specularmask" | "glossmap" | "occlusionmap" | "revealmap" | "thicknessmap" | "one channel" => {
                ImageClass::Scalar
            }
            "two channel" => ImageClass::DualScalar,
            "multiplemask" => ImageClass::QuadScalar,
            "luttpage" => ImageClass::Lut,
            _ => return None,
        })
    }

    /// The token in image cache folder names (`color`, `hdrcolor`, ...).
    pub fn cache_token(self) -> &'static str {
        match self {
            ImageClass::Color => "color",
            ImageClass::HdrColor => "hdrcolor",
            ImageClass::Normal => "normal",
            ImageClass::Scalar => "scalar",
            ImageClass::DualScalar => "dualscalar",
            ImageClass::QuadScalar => "quadscalar",
            ImageClass::Lut => "lut",
        }
    }
}

/// A `<field[, default]>` GDT binding.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct GdtBinding {
    /// The material asset's GDT field.
    pub field: String,
    /// What is used when the GDT value is empty (e.g. `$white_diffuse`).
    pub default: Option<String>,
}

/// A `Texture` element: `image = Image(<field, $default>)`, `semantic`, `usage`.
#[derive(Clone, Debug)]
pub struct TextureElement {
    /// The image binding (a GDT field and default image), or `None` for a literal image name.
    pub image: Option<GdtBinding>,
    /// The literal image name when the element reads no GDT field.
    pub literal_image: Option<String>,
    /// The `semantic` strings (the image semantics it accepts).
    pub semantics: Vec<String>,
    /// The image classes it accepts ([`ImageClass::Color`] when no semantic is known).
    pub classes: Vec<ImageClass>,
    pub usage: Option<String>,
    /// The techsetdef `ref` flag.
    pub is_ref: bool,
}

/// A `Sampler` element: `tile` and `filter` strings (usually GDT fields), as fields or positional arguments.
#[derive(Clone, Debug)]
pub struct SamplerElement {
    pub(crate) args: Vec<Arc<TsValue>>,
}

/// A constant element (`float1`..`float4`, `uint1`..`uint4`, `Color`, `Bool`, `Int`).
#[derive(Clone, Debug)]
pub struct ConstantElement {
    /// The value expression with GDT references unexpanded (for display and debugging).
    pub expression_template: String,
}

/// What kind of element, with what it holds.
#[derive(Clone, Debug)]
pub enum ElementBody {
    Texture(TextureElement),
    Sampler(SamplerElement),
    Constant(ConstantElement),
}

/// A material element.
#[derive(Clone, Debug)]
pub struct MaterialElement {
    /// The name shader resources and `$Globals` variables bind to.
    pub name: String,
    pub kind: MaterialElementKind,
    /// Every GDT field the element reads.
    pub gdt_bindings: Vec<GdtBinding>,
    pub body: ElementBody,
    pub(crate) fields: TsFields,
}

impl MaterialElement {
    /// The number of components a constant produces (Color is 4, Bool and Int 1); 0 for a texture or sampler.
    pub fn components(&self) -> usize {
        use MaterialElementKind::*;
        match self.kind {
            Texture | Sampler => 0,
            Float1 | UInt1 | Bool | Int => 1,
            Float2 | UInt2 => 2,
            Float3 | UInt3 => 3,
            Float4 | UInt4 | Color => 4,
        }
    }

    /// A Color element: its GDT colour strings are rewritten to `float4(r, g, b, a)`.
    pub fn is_color(&self) -> bool {
        self.kind == MaterialElementKind::Color
    }

    pub fn as_texture(&self) -> Option<&TextureElement> {
        match &self.body {
            ElementBody::Texture(t) => Some(t),
            _ => None,
        }
    }

    pub fn as_constant(&self) -> Option<&ConstantElement> {
        match &self.body {
            ElementBody::Constant(c) => Some(c),
            _ => None,
        }
    }
}
