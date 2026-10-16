//! The renderer's shader plumbing on a real D3D11 device (WARP when the machine has no hardware adapter): the
//! `D3DCompile` bridge a custom source is compiled with (AP-RND-28), reflection and by-name binding (AP-RND-30), and
//! the device choice a frame is drawn on (AP-RND-01). No install needed.

#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use ap_render::gpu::{GpuTexture, TextureData};
use ap_render::shaders::{D3DCompiler, ShaderBindings, ShaderProgram, Stage, compile_inline};
use ap_render_data::shaders::{COMPILE_FLAGS, CompileInput, IncludedFile, ShaderCompiler, ShaderDefine, ShaderIncludes};
use viewport::{Gpu, GpuOptions};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM;

fn warp() -> Gpu {
    Gpu::create(GpuOptions { force_warp: true, ..GpuOptions::default() }).expect("a WARP device")
}

/// An in-memory include folder that records what the compiler asked for.
#[derive(Default)]
struct Files {
    files: HashMap<String, String>,
    opened: Vec<(String, Option<PathBuf>)>,
}

impl ShaderIncludes for Files {
    fn open(&mut self, file_name: &str, parent: Option<&Path>) -> Result<IncludedFile, String> {
        self.opened.push((file_name.to_owned(), parent.map(Path::to_path_buf)));
        match self.files.get(file_name) {
            Some(text) => Ok(IncludedFile { path: PathBuf::from(format!("C:/raw/shaders_stable_toolsgfx/{file_name}")), bytes: text.clone().into_bytes() }),
            None => Err(format!("no include '{file_name}' under the include root")),
        }
    }
}

fn compile(source: &str, macros: &[ShaderDefine], flags: u32, files: &mut Files) -> Result<Vec<u8>, String> {
    let input = CompileInput { source: source.as_bytes(), source_name: Path::new("C:/raw/shaders_stable_toolsgfx/test.hlsl"), entry_point: "ps", profile: "ps_5_0", macros, flags };
    D3DCompiler.compile(&input, files).map(|o| o.bytecode).map_err(|f| f.log.unwrap_or_default())
}

const PS: &str = "#include \"common.hlsli\"\n#ifndef TOOLSGFX\n#error TOOLSGFX is not defined\n#endif\nfloat4 ps(float4 p : SV_Position) : SV_Target { return COLOR + float4(USING_HLSL, 0, 0, 0); }\n";

#[test]
fn ap_rnd_28_a_custom_source_compiles_with_the_implicit_macros_and_its_includes() {
    assert_eq!(COMPILE_FLAGS, 8, "PACK_MATRIX_ROW_MAJOR, as APE compiles");
    let mut files = Files::default();
    files.files.insert("common.hlsli".into(), "#include \"inner.hlsli\"\n#define COLOR INNER\n".into());
    files.files.insert("inner.hlsli".into(), "#define INNER float4(1, 0, 0, 1)\n".into());
    let macros = [ShaderDefine::new("TOOLSGFX", "1"), ShaderDefine::new("USING_HLSL", "1")];
    let dxbc = compile(PS, &macros, COMPILE_FLAGS, &mut files).expect("compiles");
    assert_eq!(&dxbc[..4], b"DXBC");
    // The include bridge: the source's include has no parent; the nested one names the file that included it.
    assert_eq!(files.opened[0], ("common.hlsli".to_owned(), None));
    assert_eq!(files.opened[1].0, "inner.hlsli");
    assert_eq!(files.opened[1].1.as_deref(), Some(Path::new("C:/raw/shaders_stable_toolsgfx/common.hlsli")));
    // And the bytecode is a pixel shader the device takes.
    let gpu = warp();
    let program = ShaderProgram::create(gpu.device(), &dxbc, "test").expect("a pixel shader");
    assert_eq!(program.stage, Stage::Pixel);
}

#[test]
fn ap_rnd_28_the_implicit_macros_matter_and_a_failure_carries_the_compilers_log() {
    let mut files = Files::default();
    files.files.insert("common.hlsli".into(), "#define COLOR float4(1, 0, 0, 1)\n#define USING_HLSL 1\n".into());
    let err = compile(PS, &[], COMPILE_FLAGS, &mut files).expect_err("TOOLSGFX is required");
    assert!(err.contains("TOOLSGFX is not defined"), "{err}");
}

#[test]
fn ap_rnd_28_a_missing_include_fails_with_the_resolvers_message() {
    let mut files = Files::default();
    let err = compile(PS, &[ShaderDefine::new("TOOLSGFX", "1")], COMPILE_FLAGS, &mut files).expect_err("no common.hlsli");
    assert!(err.contains("no include 'common.hlsli'"), "{err}");
    assert_eq!(files.opened.len(), 1);
}

#[test]
fn ap_rnd_28_the_row_major_flag_changes_how_matrices_are_packed() {
    let source = "float4x4 m;\nfloat4 ps(float4 p : SV_Position) : SV_Target { return mul(p, m); }\n";
    let row = compile(source, &[], COMPILE_FLAGS, &mut Files::default()).expect("row major");
    let column = compile(source, &[], 0, &mut Files::default()).expect("column major");
    assert_ne!(row, column);
}

const BOTH: &str = "cbuffer cb9 : register(b9) { float4 gTint; };\nTexture2D gColor : register(t3);\nSamplerState gSamp : register(s2);\n\
float4 vs(float4 p : POSITION) : SV_Position { return p; }\n\
float4 ps(float4 p : SV_Position) : SV_Target { return gColor.Sample(gSamp, p.xy) * gTint; }\n";

fn program(gpu: &Gpu, entry: &str, profile: &str) -> Rc<ShaderProgram> {
    let dxbc = compile_inline(BOTH, entry, profile).expect("compiles");
    Rc::new(ShaderProgram::create(gpu.device(), &dxbc, entry).expect("a program"))
}

#[test]
fn ap_rnd_30_resources_are_found_by_reflected_name_and_registers() {
    let gpu = warp();
    let ps = program(&gpu, "ps", "ps_5_0");
    let find = |name: &str| ps.reflection.bindings.iter().find(|b| b.name == name).unwrap_or_else(|| panic!("no binding {name}"));
    assert_eq!(find("cb9").bind_point, 9);
    assert_eq!(find("gColor").bind_point, 3);
    assert_eq!(find("gSamp").bind_point, 2);
}

#[test]
fn ap_rnd_30_bindings_take_names_a_stage_declares_and_ignore_the_rest() {
    let gpu = warp();
    let (vs, ps) = (program(&gpu, "vs", "vs_5_0"), program(&gpu, "ps", "ps_5_0"));
    let bindings = ShaderBindings::new(&[vs, ps]).expect("a pipeline");
    assert!(bindings.uses("gColor"));
    assert!(!bindings.uses("gMissing"));
    assert_eq!(bindings.unassigned(), ["cb9", "gColor", "gSamp"]);
    // A name no stage declares is a no-op, so engine code can offer every code resource.
    assert!(!bindings.try_set_resource("gMissing", None).expect("ignored"));
    let tex = GpuTexture::from_data(gpu.device(), &TextureData::single_2d(DXGI_FORMAT_R8G8B8A8_UNORM, 1, 1, &[255; 4]), None, "t").expect("a texture");
    assert!(bindings.try_set_resource("gColor", tex.srv.as_ref()).expect("set"));
    assert_eq!(bindings.unassigned(), ["cb9", "gSamp"]);
    // Two vertex shaders in one pipeline aren't a pipeline.
    let vs2 = program(&gpu, "vs", "vs_5_0");
    assert!(ShaderBindings::new(&[vs2.clone(), vs2]).is_err());
}

#[test]
fn ap_rnd_01_the_render_device_is_a_working_direct3d_11_device() {
    let gpu = warp();
    assert!(gpu.is_warp());
    // Anything the renderer makes needs feature level 11.
    assert!(gpu.feature_level() >= 0xb000);
    let dxbc = compile_inline(BOTH, "ps", "ps_5_0").expect("compiles");
    assert!(ShaderProgram::create(gpu.device(), &dxbc, "ps").is_ok());
}
