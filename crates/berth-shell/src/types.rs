//! 外壳接口用到的标识与占位类型。

use std::ffi::c_void;
use std::num::NonZeroIsize;
use std::ptr::NonNull;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WindowHandle(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SlotId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PaneId(pub u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowSpec {
    pub title: String,
    pub size_pt: (u32, u32),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RectPx {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// 无障碍快照（P0a 占位：只有当前行）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccessibleSnapshot {
    pub line: String,
}

/// 画布的平台原生视图，供外壳挂进容器。指针在画布存活期间有效。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeView {
    /// `NSView*`
    AppKit(NonNull<c_void>),
    /// `HWND`
    Win32(NonZeroIsize),
    /// `GtkWidget*`
    Gtk(NonNull<c_void>),
}

/// 业务面板（S1b 定形）。
#[derive(Clone, Debug, Default)]
pub struct PanelSpec;

/// 弹层（S1b 定形）。
#[derive(Clone, Debug, Default)]
pub struct PopupSpec;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PopupHandle(pub u32);

/// 系统通知（S2 定形）。
#[derive(Clone, Debug, Default)]
pub struct Notification;

/// 菜单（S1b 定形）。
#[derive(Clone, Debug, Default)]
pub struct MenuSpec;
