//! CoreText 字体后端（macOS 完整实现）。其他平台上是空 crate。

#[cfg(target_os = "macos")]
mod backend;

#[cfg(target_os = "macos")]
pub use backend::{CoreTextFonts, DEFAULT_FAMILIES};
