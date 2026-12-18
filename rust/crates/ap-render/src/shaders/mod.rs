//! Shader programs on the device: made from cached DXBC, bound by reflected name, with input layouts per vertex
//! declaration, the engine's code shaders, and `D3DCompile` for custom sources.

mod bindings;
mod code;
mod compiler;
mod layout;
mod program;

/// The DXBC builders other modules' tests use.
#[cfg(test)]
pub(crate) use program::tests as program_tests;

pub use bindings::{ShaderBindings, Table};
pub use code::CodeShader;
pub use compiler::{D3DCompiler, compile_inline};
pub use layout::{GENERIC_STRIDE, LayoutCache, VertexDecl};
pub use program::{ProgramCache, ShaderObject, ShaderProgram, Stage, dxbc_chunks, hull_input_control_points, stage_of, thread_group};
