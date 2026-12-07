//! Linux 宿主视图：GtkWidget + 回读纹理画布。

pub mod keymap;
#[cfg(target_os = "linux")]
mod widget;

#[cfg(target_os = "linux")]
pub use widget::new_canvas;
