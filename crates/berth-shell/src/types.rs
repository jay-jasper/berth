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
    /// 系统标题栏、融合或紧凑（界面改版 spec §5.3）。主窗口用这一项；之后开的窗口跟主窗口一样。
    pub title_bar: berth_theme::form::TitleBar,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RectPx {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// 给读屏的快照（docs/07 第 6 节）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccessibleSnapshot {
    /// 光标所在的行。
    pub line: String,
    /// 画面上的各行，行尾空白已裁。
    pub rows: Vec<String>,
    /// 光标：(行, 在这一行文字里的 UTF-16 下标)。
    pub cursor: Option<(u16, u16)>,
    /// 画面上选中的文字，没有为空。
    pub selection: String,
    /// 要播报的新输出（已合并限流）。
    pub new_output: Vec<String>,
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
