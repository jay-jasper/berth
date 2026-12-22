//! macOS 宿主视图：自研 NSView + CAMetalLayer 画布。

#[cfg(any(target_os = "macos", test))]
mod a11y;
#[cfg(any(target_os = "macos", test))]
mod focus;
#[cfg(target_os = "macos")]
mod icon;
#[cfg(target_os = "macos")]
mod idle;
pub mod keymap;
#[cfg(target_os = "macos")]
mod view;

#[cfg(target_os = "macos")]
pub use icon::set_dock_icon;
#[cfg(target_os = "macos")]
pub use idle::idle;
#[cfg(target_os = "macos")]
pub use view::new_canvas;
