//! The data layer's handle on the ISPC compressor: [`crate::ispc::Ispc`] loaded from an install root.

use std::path::Path;

use ap_render_data::conversion::images::{IspcCompressor, IspcFormat};
use ap_render_data::io::DataResult;

use crate::ispc::Ispc;

/// `<install>\bin\ispc_texcomp64r.dll`, loaded.
pub struct IspcDll(Ispc);

impl IspcDll {
    /// Loads `<install>\bin\ispc_texcomp64r.dll`; `None` when it isn't there or can't be loaded.
    pub fn load(install_root: &Path) -> Option<IspcDll> {
        Ispc::load(&install_root.join("bin")).ok().map(IspcDll)
    }
}

impl IspcCompressor for IspcDll {
    fn compress(
        &self,
        format: IspcFormat,
        src: &[u8],
        width: usize,
        height: usize,
        bytes_per_pixel: usize,
        dst: &mut [u8],
    ) -> DataResult<()> {
        self.0.compress(format, src, width, height, bytes_per_pixel, dst)
    }
}
