//! What a call to the stock library can come back with.

/// Why a stock call failed. The first kind is the one the callers show: the helper's own message, or Apex's words for a
/// helper that is missing, stopped, or answered something this Apex doesn't read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StockError {
    /// The helper answered with an error, or went away before it answered.
    #[error("{message}")]
    Helper {
        message: String,
        /// The manifest of what a failed `extract` had already written (`error.data.manifest`): `undo` with it takes
        /// that back. None when the helper wrote nothing or doesn't say.
        manifest: Option<String>,
    },
    /// The helper did not become ready (or a wait ran out) in time. The words are .NET's, as 0.4.4 showed them.
    #[error("The operation has timed out.")]
    Timeout,
    /// The call's cancel token fired.
    #[error("The operation was canceled.")]
    Cancelled,
}

impl StockError {
    pub fn helper(message: impl Into<String>) -> Self {
        Self::Helper { message: message.into(), manifest: None }
    }

    /// The failed extract's manifest, when the helper named one.
    pub fn manifest(&self) -> Option<&str> {
        match self {
            Self::Helper { manifest, .. } => manifest.as_deref(),
            _ => None,
        }
    }

    /// The words an older helper answers with for a method it lacks; the sound view tells the user to update it
    /// (AP-SND-18).
    pub fn is_unknown_method(&self) -> bool {
        self.to_string().to_lowercase().contains("unknown method")
    }
}
