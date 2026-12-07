//! fontconfig + FreeType 字体后端（Linux 最小实现）。其他平台上是空 crate。

#[cfg(target_os = "linux")]
mod backend;

#[cfg(target_os = "linux")]
pub use backend::{DEFAULT_FAMILIES, FontconfigFonts};
