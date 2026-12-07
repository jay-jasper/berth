//! DirectWrite 字体后端（Windows 最小实现）。其他平台上是空 crate。

#[cfg(target_os = "windows")]
mod backend;

#[cfg(target_os = "windows")]
pub use backend::{DEFAULT_FAMILIES, DirectWriteFonts, FALLBACK_FAMILIES};
