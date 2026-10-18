//! Binding a technique's shader variants to an evaluated material the way APE does (C# `TechniqueBinder`,
//! `MaterialConstantBuffer`, materials.md §3): everything by name through reflection. Material SRVs are those bound
//! below t18 and material samplers below s12, each contiguous from 0; the one non-code constant buffer is `$Globals`
//! at b0, built from the elements its used variables name.

use std::sync::Arc;

use super::evaluator::{EvaluatedMaterial, EvaluatedSampler, EvaluatedTexture};
use super::techset::{TechniqueDefinition, TechniqueStage};
use crate::shaders::{
    DxbcReflection, ShaderBinary, ShaderCache, ShaderConstantBuffer, ShaderError, ShaderInputType, ShaderResourceBinding,
    ShaderVariableType,
};

/// The first SRV slot code owns (t18 and up).
pub const FIRST_CODE_SRV_SLOT: i32 = 18;
/// The first sampler slot code owns (s12 and up).
pub const FIRST_CODE_SAMPLER_SLOT: i32 = 12;
/// The constant buffer the compiler gives material parameters.
pub const GLOBALS_NAME: &str = "$Globals";

/// The engine's buffers, and Apex's preview state (`ApexPreviewConstBuffer`, read by shaders written for the preview).
const CODE_CONSTANT_BUFFERS: [&str; 6] = [
    "CodeSceneConstBuffer",
    "CodeObjectConstBuffer",
    "CodeObjectBonesConstBuffer",
    "CodeSSAOConstBuffer",
    "CodePostFxConstBuffer",
    "ApexPreviewConstBuffer",
];

/// A material SRV slot and the texture element bound to it.
#[derive(Clone, Debug)]
pub struct TextureSlot {
    pub binding: ShaderResourceBinding,
    pub texture: EvaluatedTexture,
}

/// A material sampler slot and the sampler element bound to it.
#[derive(Clone, Debug)]
pub struct SamplerSlot {
    pub binding: ShaderResourceBinding,
    pub sampler: EvaluatedSampler,
}

/// One stage of a technique bound to a material: its DXBC, reflection, `$Globals` bytes, SRVs and samplers.
#[derive(Clone, Debug)]
pub struct StageBinding {
    pub stage: TechniqueStage,
    pub binary: Arc<ShaderBinary>,
    pub reflection: DxbcReflection,
    /// The material constant buffer's contents (`$Globals`, b0), or `None` when the stage has none.
    pub material_constants: Option<Vec<u8>>,
    /// Material SRVs (bound below t18), in bind-point order.
    pub textures: Vec<TextureSlot>,
    /// Material samplers (bound below s12), in bind-point order.
    pub samplers: Vec<SamplerSlot>,
    /// What makes APE reject the material (a missing element, non-contiguous slots, ...).
    pub errors: Vec<String>,
}

/// Loads and binds every stage of `technique`.
pub fn bind_technique(
    shaders: &ShaderCache,
    technique: &TechniqueDefinition,
    material: &EvaluatedMaterial,
) -> Result<Vec<StageBinding>, ShaderError> {
    technique.stages.iter().map(|s| bind_stage(shaders.load(&s.variant_key())?, s, material)).collect()
}

/// Binds one loaded stage.
pub fn bind_stage(
    binary: Arc<ShaderBinary>,
    stage: &TechniqueStage,
    material: &EvaluatedMaterial,
) -> Result<StageBinding, ShaderError> {
    let refl = binary.reflection()?.clone();
    let mut errors = Vec::new();
    let key = &stage.key;

    let mut constants = None;
    for cb in &refl.constant_buffers {
        if CODE_CONSTANT_BUFFERS.contains(&cb.name.as_str()) || cb.kind != 0 {
            continue;
        }
        if cb.name != GLOBALS_NAME {
            errors.push(format!("{key}: unexpected constant buffer '{}'", cb.name));
            continue;
        }
        if let Some(slot) = refl.find_binding(&cb.name).filter(|s| s.bind_point != 0) {
            errors.push(format!("{key}: $Globals is at b{}, expected b0", slot.bind_point));
        }
        let (bytes, missing) = build_constant_buffer(cb, material);
        errors.extend(missing.iter().map(|m| format!("{key}: Can't find constant param name '{m}'")));
        constants = Some(bytes);
    }

    let (mut textures, mut samplers) = (Vec::new(), Vec::new());
    let mut ordered: Vec<&ShaderResourceBinding> = refl.bindings.iter().collect();
    ordered.sort_by_key(|b| b.bind_point);
    for b in ordered {
        if b.kind.is_srv() && b.bind_point < FIRST_CODE_SRV_SLOT {
            if b.bind_point as usize != textures.len() {
                errors.push(format!("{key}: texture '{}' at t{} breaks contiguous material slots", b.name, b.bind_point));
            }
            match material.textures.get(&b.name) {
                Some(t) => textures.push(TextureSlot { binding: b.clone(), texture: t.clone() }),
                None => errors.push(format!("{key}: no Texture element named '{}'", b.name)),
            }
        } else if b.kind == ShaderInputType::Sampler && b.bind_point < FIRST_CODE_SAMPLER_SLOT {
            if b.bind_point as usize != samplers.len() {
                errors.push(format!("{key}: sampler '{}' at s{} breaks contiguous material slots", b.name, b.bind_point));
            }
            match material.samplers.get(&b.name) {
                Some(s) => samplers.push(SamplerSlot { binding: b.clone(), sampler: s.clone() }),
                None => errors.push(format!("{key}: no Sampler element named '{}'", b.name)),
            }
        }
    }

    Ok(StageBinding {
        stage: stage.clone(),
        binary,
        reflection: refl,
        material_constants: constants,
        textures,
        samplers,
        errors,
    })
}

/// Builds a material constant buffer (the shader's `$Globals`) from its reflection, as
/// `Material_BuildDefaultConstantBuffer` (0x140452250) does: zero-filled; each *used* variable takes the element of
/// its name: BOOL 0 or 1, INT and UINT `(int)(v + 0.5)`, anything else the first rows×cols components as f32 at the
/// variable's offset. The second list holds the used variables with no element (APE fails the material).
pub fn build_constant_buffer(buffer: &ShaderConstantBuffer, material: &EvaluatedMaterial) -> (Vec<u8>, Vec<String>) {
    let mut bytes = vec![0u8; usize::try_from(buffer.size).unwrap_or(0)];
    let mut missing = Vec::new();
    for v in buffer.variables.iter().filter(|v| v.is_used) {
        let Some(c) = material.constants.get(&v.name) else {
            missing.push(v.name.clone());
            continue;
        };
        let count = (usize::from(v.rows) * usize::from(v.columns)).max(1).min(usize::try_from(v.size / 4).unwrap_or(0));
        let Ok(offset) = usize::try_from(v.start_offset) else { continue };
        for i in 0..count {
            let x = c.values.get(i).copied().unwrap_or(0.0);
            let word = match v.kind {
                ShaderVariableType::Bool => u32::from(x != 0.0).to_le_bytes(),
                ShaderVariableType::Int | ShaderVariableType::UInt => ((x + 0.5) as i32).to_le_bytes(),
                _ => (x as f32).to_le_bytes(),
            };
            // A layout that runs past the buffer is cut off (the C# threw on it).
            if let Some(dst) = bytes.get_mut(offset + i * 4..offset + i * 4 + 4) {
                dst.copy_from_slice(&word);
            }
        }
    }
    (bytes, missing)
}
