//! The engine ("code") shader variants the preview frame runs, as ToolsGfx looks them up in its cache: source plus
//! an ordered define list, with no implicit `TOOLSGFX` (C# `CodeShaderKeys`). Every key was matched against the DXBC
//! SHA-1 of the RenderDoc capture draws.

use ap_render_data::shaders::{ShaderDefine, ShaderStage, ShaderVariantKey};

fn k(source: &str, stage: ShaderStage, defines: &[&str]) -> ShaderVariantKey {
    ShaderVariantKey::new(source, stage, ShaderDefine::parse_list(defines.iter().copied()))
}

use ShaderStage::{Compute as Cs, Pixel as Ps, Vertex as Vs};

/// One code shader of the frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CodeShader {
    HemiAoPrepareDepth,
    HemiAoRenderInterleaved,
    HemiAoRender,
    HemiAoBlurUpsample,
    LightCulling,
    DeferredLighting,
    OitClear,
    OitResolve,
    SkinBlurVs,
    SkinHBlurPs,
    SkinVBlurPs,
    ExposureLogVs,
    ExposureLogPs,
    ExposurePs,
    TonemapVs,
    TonemapPs,
    SmaaEdgeVs,
    SmaaEdgePs,
    SmaaWeightsVs,
    SmaaWeightsPs,
    SmaaBlendVs,
    SmaaBlendPs,
    DepthToAlphaVs,
    DepthToAlphaPs,
}

impl CodeShader {
    pub const ALL: [CodeShader; 24] = [
        CodeShader::HemiAoPrepareDepth,
        CodeShader::HemiAoRenderInterleaved,
        CodeShader::HemiAoRender,
        CodeShader::HemiAoBlurUpsample,
        CodeShader::LightCulling,
        CodeShader::DeferredLighting,
        CodeShader::OitClear,
        CodeShader::OitResolve,
        CodeShader::SkinBlurVs,
        CodeShader::SkinHBlurPs,
        CodeShader::SkinVBlurPs,
        CodeShader::ExposureLogVs,
        CodeShader::ExposureLogPs,
        CodeShader::ExposurePs,
        CodeShader::TonemapVs,
        CodeShader::TonemapPs,
        CodeShader::SmaaEdgeVs,
        CodeShader::SmaaEdgePs,
        CodeShader::SmaaWeightsVs,
        CodeShader::SmaaWeightsPs,
        CodeShader::SmaaBlendVs,
        CodeShader::SmaaBlendPs,
        CodeShader::DepthToAlphaVs,
        CodeShader::DepthToAlphaPs,
    ];

    pub fn key(self) -> ShaderVariantKey {
        match self {
            CodeShader::HemiAoPrepareDepth => k("ssao_hemi_ao_prepare_depth_buffers1_inc_compute.hlsl", Cs, &["USE_MAX_DEPTH"]),
            CodeShader::HemiAoRenderInterleaved => k("ssao_hemi_ao_render_compute.hlsl", Cs, &["INTERLEAVE_RESULT"]),
            CodeShader::HemiAoRender => k("ssao_hemi_ao_render_compute.hlsl", Cs, &[]),
            CodeShader::HemiAoBlurUpsample => {
                k("ssao_hemi_ao_blur_and_upsample_compute.hlsl", Cs, &["COMBINE_LOWER_RESOLUTIONS", "BLEND_WITH_HIGHER_RESOLUTION"])
            }
            CodeShader::LightCulling => k("light_culling.hlsl", Cs, &[]),
            CodeShader::DeferredLighting => k("ToolsGfx/deferred_lighting.hlsl", Cs, &[]),
            CodeShader::OitClear => k("oit_compute_uav_clear.hlsl", Cs, &[]),
            CodeShader::OitResolve => k("oit_compute.hlsl", Cs, &[]),
            // SSS Blur: both passes run skin_vblur_ps.hlsl's VS.
            CodeShader::SkinBlurVs => k("skin_vblur_ps.hlsl", Vs, &[]),
            CodeShader::SkinHBlurPs => k("skin_hblur_ps.hlsl", Ps, &[]),
            CodeShader::SkinVBlurPs => k("skin_vblur_ps.hlsl", Ps, &[]),
            CodeShader::ExposureLogVs => k("bloom_downsample.hlsl", Vs, &["USE_LOG_DOWNSAMPLE"]),
            CodeShader::ExposureLogPs => k("bloom_downsample.hlsl", Ps, &["USE_LOG_DOWNSAMPLE"]),
            CodeShader::ExposurePs => k("bloom_downsample.hlsl", Ps, &[]),
            CodeShader::TonemapVs => k("tonemap_lut.hlsl", Vs, &[]),
            CodeShader::TonemapPs => k("tonemap_lut.hlsl", Ps, &[]),
            CodeShader::SmaaEdgeVs => k("antialias_edge_detection.hlsl", Vs, &[]),
            CodeShader::SmaaEdgePs => k("antialias_edge_detection.hlsl", Ps, &[]),
            CodeShader::SmaaWeightsVs => k("antialias_blend_weights.hlsl", Vs, &[]),
            CodeShader::SmaaWeightsPs => k("antialias_blend_weights.hlsl", Ps, &[]),
            CodeShader::SmaaBlendVs => k("antialias.hlsl", Vs, &[]),
            CodeShader::SmaaBlendPs => k("antialias.hlsl", Ps, &[]),
            CodeShader::DepthToAlphaVs => k("depth_test_to_alpha.hlsl", Vs, &[]),
            CodeShader::DepthToAlphaPs => k("depth_test_to_alpha.hlsl", Ps, &[]),
        }
    }
}
