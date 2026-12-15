//! `ShellHost` / `CanvasHost` / `InputHandler`（docs/06 第 5 节的 P0a 草案）。

use berth_render::sink::FrameSink;

use crate::keys::{KeyInput, MouseInput, ShortcutTable};
use crate::layout::Layout;
use crate::types::{
    AccessibleSnapshot, MenuSpec, NativeView, Notification, PaneId, PanelSpec, PopupHandle,
    PopupSpec, RectPx, SlotId, WindowHandle, WindowSpec,
};

pub trait InputHandler {
    /// 返回 true 表示画面需要重画。
    fn key(&mut self, key: &KeyInput) -> bool;
    fn focus(&mut self, focused: bool) -> bool;
    /// 画布里的鼠标事件。默认不处理。
    fn mouse(&mut self, _ev: &MouseInput) -> bool {
        false
    }
    /// 输入法提交的文字（UTF-8，原样写进 PTY）。
    fn text(&mut self, _text: &str) -> bool {
        false
    }
    /// 预编辑更新；None 表示组合结束（提交或取消）。返回 true 表示要重画。
    fn preedit(&mut self, _p: Option<Preedit>) -> bool {
        false
    }
}

/// 输入法的预编辑串：只在客户端画，不进 term-core、不写 PTY（docs/07 第 1 节）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preedit {
    pub text: String,
    /// 光标在 `text` 里的 char 下标。
    pub cursor: usize,
}

/// 未被输入法消费的按键先交给它；返回 true 表示外壳处理了这个键。
pub type ShortcutFallback = Box<dyn FnMut(&KeyInput) -> bool>;

/// 画布宿主：平台实现，负责 wgpu 上屏、输入、IME、无障碍。
pub trait CanvasHost {
    /// 经 nsh 的外壳由平台决定尺寸，这里只记录（docs/06 差异说明）。
    fn set_size(&mut self, size_px: (u32, u32), scale: f64);
    fn frame_sink(&mut self) -> &mut dyn FrameSink;
    fn set_input_handler(&mut self, h: Box<dyn InputHandler>);
    fn set_ime_cursor_rect(&mut self, rect: RectPx);
    fn set_accessible_text(&mut self, text: AccessibleSnapshot);
    fn request_focus(&mut self);
    /// 把所在窗口提到最前面并激活应用（点了系统通知，S2b）。默认什么都不做。
    fn raise(&mut self) {}
    /// 画布当前是否有键盘焦点（布局重建把它换到另一个容器后，外壳据此把焦点还给它）。
    fn has_focus(&self) -> bool;
    fn raw_shortcut_fallback(&mut self, cb: ShortcutFallback);
    /// 读系统剪贴板里的文字，读到了交给 `done`（可能晚一点才调；没有文字时不调）。
    fn read_clipboard(&self, _done: Box<dyn FnOnce(String)>) {}
    fn write_clipboard(&self, _text: &str) {}
    /// Linux 的主选区（选中即有、中键粘贴）；别的平台没有。
    fn read_primary(&self, _done: Box<dyn FnOnce(String)>) {}
    fn write_primary(&self, _text: &str) {}
    /// 鼠标底下是链接：换成手形指针；`false` 换回来。
    fn set_link_pointer(&mut self, _on: bool) {}
    /// 用系统里对应的程序打开一个地址。调用方已经判过它能不能打开（`berth_ui_model::links::judge`）。
    fn open_url(&self, _uri: &str) {}
    /// 在文件管理器里显示这个文件；不打开它。
    fn reveal(&self, _path: &str) {}
    fn native_view(&self) -> NativeView;
}

pub trait ShellHost: 'static {
    fn open_window(&self, spec: WindowSpec) -> WindowHandle;
    fn close_window(&self, w: WindowHandle);
    fn apply_layout(&self, w: WindowHandle, layout: &Layout);
    fn focus_pane(&self, w: WindowHandle, pane: PaneId);
    fn mount_canvas(&self, w: WindowHandle, slot: SlotId, canvas: Box<dyn CanvasHost>);
    fn unmount_canvas(&self, w: WindowHandle, slot: SlotId);
    fn show_panel(&self, w: WindowHandle, panel: PanelSpec);
    fn show_popup(&self, w: WindowHandle, popup: PopupSpec) -> PopupHandle;
    fn notify(&self, n: Notification);
    fn register_shortcuts(&self, table: &ShortcutTable);
    fn set_menu(&self, menu: &MenuSpec);
    fn post_ui(&self, f: Box<dyn FnOnce() + Send>);
}
