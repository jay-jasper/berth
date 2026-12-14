//! Berth 的平台外壳接口（docs/06 第 5 节）：`ShellHost` / `CanvasHost` 草案、布局、快捷键第一道分发、
//! 画布槽位注册表；`nsh` 模块是基于 nsh 的实现。

pub mod form;
pub mod host;
pub mod keys;
pub mod layout;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub mod nsh;
pub mod nsh_view;
pub mod registry;
pub mod review_page;
pub mod types;
