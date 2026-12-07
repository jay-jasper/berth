//! Windows 宿主视图：子 HWND + DX12 画布。

pub mod keymap;
#[cfg(target_os = "windows")]
mod window;

#[cfg(target_os = "windows")]
pub use window::new_canvas;
