//! macOS 宿主视图：自研 NSView + CAMetalLayer 画布。

mod focus;
pub mod keymap;
#[cfg(target_os = "macos")]
mod view;

#[cfg(target_os = "macos")]
pub use view::new_canvas;
