//! The error that every graphics call returns.
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphicsError(pub String);
impl GraphicsError {
    pub fn new(message: impl fmt::Display) -> Self {
        Self(message.to_string())
    }
}
impl fmt::Display for GraphicsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for GraphicsError {}
pub type GraphicsResult<T> = Result<T, GraphicsError>;
pub fn error(message: impl fmt::Display) -> GraphicsError {
    GraphicsError::new(message)
}
/// An error with everything that caused it, on one line.
pub fn error_chain(e: &dyn std::error::Error) -> String {
    let mut text = e.to_string();
    let mut source = e.source();
    while let Some(e) = source {
        text.push_str(&format!(": {e}"));
        source = e.source();
    }
    text
}
/// What to tell the person when no graphics device can be used.
pub(crate) fn no_device(reason: impl fmt::Display) -> GraphicsError {
    let help = if cfg!(target_os = "linux") {
        "Install a Vulkan or OpenGL driver; Mesa has them for most hardware, and one that needs no graphics card"
    } else {
        "Update the graphics driver"
    };
    let chosen = ["WGPU_BACKEND", "WGPU_ADAPTER_NAME"]
        .into_iter()
        .filter(|name| std::env::var_os(name).is_some())
        .map(|name| format!(", or unset {name}"))
        .collect::<String>();
    error(format!(
        "no graphics device can be used on this computer. {help}{chosen}. ({reason})"
    ))
}
