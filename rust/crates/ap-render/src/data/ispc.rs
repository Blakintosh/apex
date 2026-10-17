//! The data layer's handle on the ISPC compressor: [`crate::ispc::Ispc`] loaded from an install root.

use std::path::Path;

use ap_render_data::conversion::images::{IspcCompressor, IspcFormat};
use ap_render_data::io::DataResult;

use crate::ispc::{Ispc, IspcError};

/// `<install>\bin\ispc_texcomp64r.dll`, loaded.
pub struct IspcDll(Ispc);

impl IspcDll {
    /// Loads `<install>\bin\ispc_texcomp64r.dll`; the error says why it can't be used (missing, won't load, an export
    /// missing), which the image errors show.
    pub fn load(install_root: &Path) -> Result<IspcDll, IspcError> {
        Ispc::load(&install_root.join("bin")).map(IspcDll)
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
