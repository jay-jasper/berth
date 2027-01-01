//! 基于 nsh 的 `ShellHost`（`NshShellHost`）。
//!
//! 线程：`NshShellHost`、槽位注册表、所有画布都在 UI 线程（macOS / Linux 是主线程，Windows 是 nsh 的
//! `nsh-ui` 线程）。根组件 `BerthRoot` 跑在 nsh 的 engine 线程。UI 线程改布局时写全局状态并经
//! `futures_channel` 唤醒 engine 上的任务（nsh 的任务可以被任意线程唤醒）。
//!
//! 每个 `term.surface` 原生组件只是一个容器；画布归注册表所有，按 `slot` 属性挂进容器，所以布局重建时
//! 画布不随 nsh 元素销毁。

use berth_i18n::tr;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::pin::Pin;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::{Mutex, Once};

use futures_channel::mpsc::{UnboundedSender, unbounded};
use futures_core::Stream;
use nsh_base::{h_resizable, resizable_panel, v_resizable};
use nsh_core::element::desktop::window;
use nsh_core::prelude::*;

use crate::form::{CANCEL, CARET, Dropped, Form, Item as FormItem, Submit};
use crate::host::{CanvasHost, ShellHost};
use crate::keys::{KeyRoute, ShortcutId, ShortcutStyle, ShortcutTable, route_key};
use crate::layout::{Axis, Layout, LayoutTree};
use crate::registry::{ContainerId, SlotRegistry};
use crate::review_page::{
    BodyRow, FileRow, Header as ReviewHeader, Page as ReviewPage, ReviewAction, ReviewBase,
    SendButton, Tone, line_text,
};
use crate::types::{
    MenuSpec, Notification, PaneId, PanelSpec, PopupHandle, PopupSpec, SlotId, WindowHandle,
    WindowSpec,
};

pub mod appearance;
pub mod brand;
pub mod chat_view;
mod chrome;
mod controls;
mod dialog;
pub mod file_find;
mod hover;
mod icon_paths;
pub mod icons;
pub mod key_record;
mod landing;
mod lights;
#[cfg(target_os = "macos")]
mod macos;
pub mod menus;
#[cfg(target_os = "macos")]
mod native_controls;
mod palette;

/// macOS 表单里用的 AppKit 控件（`native_controls` 注册）。
const NATIVE_SWITCH: &str = "berth.switch";
const NATIVE_SEGMENTED: &str = "berth.segmented";
const NATIVE_POPUP: &str = "berth.popup";
const NATIVE_SLIDER: &str = "berth.slider";
const NATIVE_BUTTON: &str = "berth.button";

/// 一行：左边说明，右边控件（macOS「系统设置」的一行）。
/// 设置页头下面的分组跳转：每组一颗次要胶囊（组名 + 灰色项数），点了滚到那一组；⌘1–5 跳前五组。
fn anchor_row(anchors: &[(String, usize)], refs: &[nsh_core::element::ElementRef]) -> AnyElement {
    if anchors.len() < 2 {
        return view().into_element();
    }
    let options = nsh_core::element::KeyOptions {
        when: nsh_core::keymap::When::Always,
        over_focused: nsh_core::keymap::OverFocused::Always,
        ..Default::default()
    };
    let mut row = view().flex_row().flex_wrap().gap(px(6.0)).pt(px(10.0));
    for (i, ((title, n), r)) in anchors.iter().zip(refs.iter().copied()).enumerate() {
        let go = move || r.reveal(nsh_core::RevealOptions::default());
        if i < 5 {
            nsh_core::element::on_key_with(&format!("mod+{}", i + 1), options, move |_| go());
        }
        row = row.child(
            view()
                .h(px(24.0))
                .px(px(12.0))
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .rounded(px(99.0))
                .bg(tok("hover"))
                .border(px(0.5))
                .border_color(tok("stroke.subtle"))
                .focusable(true)
                .label(title.clone())
                .child(text(title.clone()).text_size(px(11.5)))
                .child(
                    text(n.to_string())
                        .text_size(px(10.0))
                        .text_color(tok("fg.tertiary")),
                )
                .on_press(move |_: &()| go()),
        );
    }
    row.into_element()
}

/// 现代输入框按「输入框大小」的数值：字号、行高、多行框上下内边距、小标签行顶上的空、工具栏上下内边距、
/// 工具栏按钮高、执行按钮边长、工具栏字号。
#[derive(Clone, Copy)]
struct ComposerMetrics {
    font: f32,
    line: f32,
    area_py: f32,
    chips_pt: f32,
    bar_py: f32,
    tool_h: f32,
    send: f32,
    tool_font: f32,
}

fn composer_metrics() -> ComposerMetrics {
    use berth_theme::form::ComposerSize;
    match appearance::look().form.composer_size {
        ComposerSize::Compact => ComposerMetrics {
            font: 12.5,
            line: 17.0,
            area_py: 3.0,
            chips_pt: 5.0,
            bar_py: 2.0,
            tool_h: 20.0,
            send: 20.0,
            tool_font: 11.0,
        },
        ComposerSize::Regular => ComposerMetrics {
            font: 13.0,
            line: 19.0,
            area_py: 4.0,
            chips_pt: 6.0,
            bar_py: 3.0,
            tool_h: 22.0,
            send: 22.0,
            tool_font: 11.5,
        },
        ComposerSize::Large => ComposerMetrics {
            font: 14.0,
            line: 21.0,
            area_py: 6.0,
            chips_pt: 8.0,
            bar_py: 5.0,
            tool_h: 24.0,
            send: 26.0,
            tool_font: 12.5,
        },
    }
}

/// 现代输入框底部的工具栏（照 Warp）：放哪几样照外观的 `composer.tools`（终端 / Agent 切换、@ 文件、
/// / 命令、执行按钮），中间一句状态或按键提示。`agent`：None = 这里不给切（远程窗口）。
/// `typing`：输入框有焦点时，工具栏的快捷键（⌘I 切换、⌘⇧O 选文件）归它。
fn composer_bar(
    handle: u32,
    area: nsh_core::element::ElementRef,
    status: Option<(String, bool)>,
    agent: Option<bool>,
    typing: bool,
) -> AnyElement {
    let tools = appearance::look().form.composer_tools.clone();
    let m = composer_metrics();
    // 贴边、无框：工具栏和输入行之间不再画线（整个输入框只有顶上一条）。
    let divided = !matches!(
        appearance::look().form.composer_style,
        berth_theme::form::ComposerStyle::Warp | berth_theme::form::ComposerStyle::Bare
    );
    let has = |t: &str| tools.iter().any(|x| x == t);
    let motion = if appearance::motion_on() { 160.0 } else { 0.0 };
    // 点完工具栏把焦点还给输入框：回车、↑ 接着归输入框。
    let back = move || area.focus();
    let toggle = move |to: bool| {
        form_submit(
            handle,
            if to {
                crate::form::SH_MODE_AGENT
            } else {
                crate::form::SH_MODE_SHELL
            },
        );
        back();
    };
    if typing {
        let options = nsh_core::element::KeyOptions {
            when: nsh_core::keymap::When::Always,
            over_focused: nsh_core::keymap::OverFocused::Always,
            ..Default::default()
        };
        if let Some(on) = agent {
            nsh_core::element::on_key_with("mod+i", options, move |_| toggle(!on));
        }
        // 别的平台 Ctrl+Shift+O 是「打开文件」：选文件的快捷键只在 macOS 上给。
        if cfg!(target_os = "macos") {
            nsh_core::element::on_key_with("mod+shift+o", options, move |_| pick_path_into(area));
        }
    }
    let mut bar = view()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .px(px(8.0))
        .py(px(m.bar_py))
        .border_t(px(if divided { 0.5 } else { 0.0 }))
        .border_color(tok("stroke.subtle"));
    // 终端 / Agent：分段胶囊（每个 pane 各记各的），选中的一格浮起来，颜色过渡。
    if let (Some(on), true) = (agent, has("mode")) {
        let mut seg = view()
            .flex_row()
            .flex_none()
            .p(px(2.0))
            .mr(px(4.0))
            .rounded(px(99.0))
            .bg(tok("hover"));
        for (mode, label) in [
            (false, tr!("›_ 终端").to_string()),
            (true, tr!("✦ Agent").to_string()),
        ] {
            let current = mode == on;
            let tip = format!("{label}  {}", kbd("⌘I", "Ctrl+I"));
            seg = seg.child(
                view()
                    .h(px(m.tool_h - 2.0))
                    .px(px(10.0))
                    .flex_row()
                    .items_center()
                    .rounded(px(99.0))
                    .bg(appearance::tok_alpha(
                        "bg.panel",
                        if current { 1.0 } else { 0.0 },
                    ))
                    .transition_all()
                    .duration(motion)
                    .focusable(true)
                    .label(tip.clone())
                    .tooltip(icons::tip(tip))
                    .child(
                        text(label)
                            .text_size(px(m.tool_font))
                            .font_weight(if current {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(tok(if current {
                                "fg.primary"
                            } else {
                                "fg.secondary"
                            })),
                    )
                    .on_press(move |_: &()| toggle(mode)),
            );
        }
        bar = bar.child(seg);
    }
    let tool = |label: String, key: &str, on: Box<dyn Fn()>| {
        let tip = format!("{label}  {key}").trim_end().to_string();
        view()
            .h(px(m.tool_h))
            .px(px(9.0))
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .rounded(px(99.0))
            .hover(|s| s.bg(tok("hover")))
            .transition_all()
            .duration(motion)
            .focusable(true)
            .label(tip.clone())
            .tooltip(icons::tip(tip))
            .child(
                text(label)
                    .text_size(px(m.tool_font))
                    .text_color(tok("fg.secondary")),
            )
            .on_press(move |_: &()| on())
    };
    if has("file") {
        bar = bar.child(tool(
            tr!("@ 文件").to_string(),
            kbd("⌘⇧O", ""),
            Box::new(move || pick_path_into(area)),
        ));
    }
    if has("commands") {
        bar = bar.child(tool(
            tr!("/ 命令").to_string(),
            kbd("⌘⇧P", "Ctrl+Shift+P"),
            Box::new(move || sidebar_action(handle, SidebarAction::OpenPalette)),
        ));
    }
    let (note, error) = status.unwrap_or_default();
    bar = bar.child(view().flex_1().min_w(px(0.0)).px(px(6.0)).child(
        text(note).text_size(px(10.5)).text_color(tok(if error {
            "status.error"
        } else {
            "fg.tertiary"
        })),
    ));
    if has("send") {
        let tip = format!("{}  {}", tr!("执行"), kbd("↩", "Enter"));
        bar = bar.child(
            view()
                .w(px(m.send))
                .h(px(m.send))
                .flex_none()
                .flex_row()
                .items_center()
                .justify_center()
                .rounded(px(m.send / 2.0))
                .bg(tok("accent"))
                .hover(|s| s.opacity(0.85))
                .transition_all()
                .duration(motion)
                .focusable(true)
                .label(tip.clone())
                .tooltip(icons::tip(tip))
                .child(text("↩").text_color(tok("fg.on_accent")))
                .on_press(move |_: &()| {
                    form_submit(handle, crate::form::SH_SEND);
                    back();
                }),
        );
    }
    bar.into_element()
}

/// 快捷键的写法：macOS 用符号，别的平台写 Ctrl（空 = 那个平台没有这个快捷键）。
fn kbd(mac: &'static str, other: &'static str) -> &'static str {
    if cfg!(target_os = "macos") {
        mac
    } else {
        other
    }
}

/// 「@ 文件」：系统的选文件框，选了就把路径（有空白、引号的加引号）插进输入框。
fn pick_path_into(area: nsh_core::element::ElementRef) {
    sidebar_view::run_rooted(move || {
        spawn(async move {
            if let Ok(Some(p)) = nsh_core::file_dialog::FileDialog::new().open_file().await
                && let Some(t) = crate::form::path_text(&p)
            {
                area.insert_text(format!("{t} "));
            }
        })
    });
}

fn labeled_row(label: String, control: AnyElement) -> AnyElement {
    view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(view().flex_1().child(text(label)))
        .child(control)
        .into_element()
}
pub mod rail_view;
pub mod sidebar_view;
#[cfg(target_os = "macos")]
mod uiqueue;
pub use appearance::{Appearance, set_appearance};
use appearance::{fs_small, hex, metrics, tok};
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
use windows as platform;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as platform;

/// 原生组件的名字。
pub const SURFACE_COMPONENT: &str = "term.surface";

type Setup = Box<dyn FnOnce(&NshShellHost) + Send>;
/// 外壳快捷键的处理器。
/// 外壳快捷键：`SlotId` 是按下它时有焦点的画布（多窗口时据此知道作用在哪个窗口）。
pub type ShortcutHandler = Box<dyn FnMut(ShortcutId, SlotId)>;

static SETUP: Mutex<Option<Setup>> = Mutex::new(None);
/// 配置警告有几条：侧栏底部的「⚠ 配置 N」（界面重做 spec §5.1；不再写进状态文字）。
static CONFIG_WARNINGS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// 任意线程调用：配置警告的条数变了就重画侧栏。
pub fn set_config_warnings(n: usize) {
    if CONFIG_WARNINGS.swap(n, std::sync::atomic::Ordering::Relaxed) != n {
        wake_engine();
    }
}

pub(super) fn config_warnings() -> usize {
    CONFIG_WARNINGS.load(std::sync::atomic::Ordering::Relaxed)
}
static TITLE: Mutex<String> = Mutex::new(String::new());
/// 开窗口时用的标题栏样式（启动时由配置定，改了要重开）。
static TITLE_BAR: Mutex<berth_theme::form::TitleBar> =
    Mutex::new(berth_theme::form::TitleBar::System);
/// 开窗口时的造型（面板、侧栏在哪边）：启动时定。
static OPEN_FORM: Mutex<Option<berth_theme::Form>> = Mutex::new(None);
/// 每个窗口的布局（S1b：多窗口）。主窗口是 `WindowHandle(0)`。
static LAYOUTS: Mutex<BTreeMap<u32, Layout>> = Mutex::new(BTreeMap::new());
/// 主窗口之外打开着的窗口：handle → 标题。
static EXTRA_WINDOWS: Mutex<BTreeMap<u32, String>> = Mutex::new(BTreeMap::new());
static NEXT_WINDOW: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
static WINDOW_CLOSED_HANDLER: Mutex<Option<WindowClosedHandler>> = Mutex::new(None);

/// 用户关掉了一个（主窗口之外的）窗口；在 engine 线程上调用。
pub type WindowClosedHandler = std::sync::Arc<dyn Fn(WindowHandle) + Send + Sync>;

pub fn set_window_closed_handler(h: Box<dyn Fn(WindowHandle) + Send + Sync>) {
    *WINDOW_CLOSED_HANDLER.lock().expect("window handler lock") = Some(std::sync::Arc::from(h));
}

/// 用户拖完了一条分隔条：(窗口, 哪一层（从根往下第几个孩子）, 那一层各孩子的尺寸)。在 engine 线程上调用。
pub type ResizeHandler = std::sync::Arc<dyn Fn(WindowHandle, Vec<usize>, Vec<f32>) + Send + Sync>;

static RESIZE_HANDLER: Mutex<Option<ResizeHandler>> = Mutex::new(None);

pub fn set_resize_handler(h: ResizeHandler) {
    *RESIZE_HANDLER.lock().expect("resize handler lock") = Some(h);
}

fn resized(handle: u32, path: Vec<usize>, sizes: Vec<f32>) {
    let h = RESIZE_HANDLER.lock().expect("resize handler lock").clone();
    if let Some(h) = h {
        h(WindowHandle(handle), path, sizes);
    }
}

fn window_closed(handle: u32) {
    let prefs = {
        let mut p = PREFS_WINDOW.lock().expect("prefs lock");
        let was = p.as_ref().is_some_and(|(h, _)| *h == handle);
        if was {
            *p = None;
            PREFS_FOCUSED.store(false, std::sync::atomic::Ordering::Relaxed);
        }
        was
    };
    let removed = EXTRA_WINDOWS
        .lock()
        .expect("windows lock")
        .remove(&handle)
        .is_some()
        | forget_review(handle)
        | prefs;
    LAYOUTS.lock().expect("layout lock").remove(&handle);
    SIDEBAR.lock().expect("sidebar lock").remove(&handle);
    HEADERS.lock().expect("header lock").remove(&handle);
    // 只在 engine 线程上登记过；别的线程上这是空表，不要紧。
    HOVERS.with(|m| m.borrow_mut().remove(&handle));
    forget_form(handle);
    if removed {
        let h = WINDOW_CLOSED_HANDLER
            .lock()
            .expect("window handler lock")
            .clone();
        if let Some(h) = h {
            h(WindowHandle(handle));
        }
        wake_engine();
    }
}
// --- 设置窗口（spec §5.9）：单独的一个窗口，里面只有设置的表单 ------------------------------

/// 开着的设置窗口：(handle, 标题)。同时只有一个。
static PREFS_WINDOW: Mutex<Option<(u32, String)>> = Mutex::new(None);
/// 设置窗口现在有没有焦点（菜单的「关闭」在它上面时关它，不去关终端的标签）。
static PREFS_FOCUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 设置窗口要提到前面的次数（变了就聚焦）。
static PREFS_RAISE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 任意线程：这是不是设置窗口（那里改了就存，没有「取消 / 保存」）。
pub fn is_prefs_window(w: WindowHandle) -> bool {
    PREFS_WINDOW
        .lock()
        .expect("prefs lock")
        .as_ref()
        .is_some_and(|(h, _)| *h == w.0)
}

/// 现在有焦点的主窗口 / 普通窗口（菜单的动作作用在它上面）；u32::MAX = 都没有。
static FOCUSED_WINDOW: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);

/// 有焦点的普通窗口（没有：None，比如焦点在设置窗口或别的应用）。
pub fn focused_window() -> Option<WindowHandle> {
    match FOCUSED_WINDOW.load(std::sync::atomic::Ordering::Relaxed) {
        u32::MAX => None,
        h => Some(WindowHandle(h)),
    }
}

/// 在窗口的内容里调用：记下它得到 / 失去焦点。
fn track_focus(handle: u32) {
    use std::sync::atomic::Ordering::Relaxed;
    nsh_core::element::desktop::current_window().on_focus_change(move |f| {
        if f {
            FOCUSED_WINDOW.store(handle, Relaxed);
        } else {
            let _ = FOCUSED_WINDOW.compare_exchange(handle, u32::MAX, Relaxed, Relaxed);
        }
    });
}

/// 任意线程：设置窗口有焦点吗。
pub fn prefs_focused() -> bool {
    PREFS_FOCUSED.load(std::sync::atomic::Ordering::Relaxed)
}

/// 任意线程：开设置窗口（已经开着就返回它）。表单照旧用 `set_form(这个 handle, …)` 给。
pub fn open_prefs_window(title: String) -> WindowHandle {
    let mut p = PREFS_WINDOW.lock().expect("prefs lock");
    if let Some((h, _)) = p.as_ref() {
        // 已经开着：提到前面。
        PREFS_RAISE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        wake_engine();
        return WindowHandle(*h);
    }
    let n = NEXT_WINDOW.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    *p = Some((n, title));
    drop(p);
    wake_engine();
    WindowHandle(n)
}

/// 任意线程：关掉设置窗口（不调用关闭回调）。
pub fn close_prefs_window() {
    let gone = PREFS_WINDOW.lock().expect("prefs lock").take();
    PREFS_FOCUSED.store(false, std::sync::atomic::Ordering::Relaxed);
    if let Some((h, _)) = gone {
        forget_form(h);
        wake_engine();
    }
}

fn prefs_window(
    handle: u32,
    title: String,
    forms: Signal<Forms>,
    raise: Signal<u64>,
) -> AnyElement {
    let title_text = title.clone();
    window()
        .id(format!("p{handle}"))
        .title(title)
        // 设置窗口：没有最小化、缩放，Esc 关，不进程序坞（macOS 偏好设置的窗口）。
        .kind(nsh_core::desktop::WindowKind::Dialog)
        .default_size(nsh_core::geometry::size(px(760.0), px(560.0)))
        .attributes(chrome::prefs_attributes())
        .on_open_change(move |e| {
            if !e.open {
                window_closed(handle);
            }
        })
        .content(move || {
            let me = nsh_core::element::desktop::current_window();
            me.focus();
            PREFS_FOCUSED.store(true, std::sync::atomic::Ordering::Relaxed);
            me.on_focus_change(|f| PREFS_FOCUSED.store(f, std::sync::atomic::Ordering::Relaxed));
            let seen = Rc::new(Cell::new(raise.get()));
            vec![
                dynamic(move || {
                    let n = raise.get();
                    if n != seen.get() {
                        seen.set(n);
                        nsh_core::element::desktop::current_window().focus();
                    }
                    view().into_element()
                }),
                // 标题区：和内容一个颜色，能拖动窗口；系统的窗口按钮在左边。
                view()
                    .h(px(metrics().title_area))
                    .flex_none()
                    .w_full()
                    .items_center()
                    .justify_center()
                    .window_drag(true)
                    .bg(|| AdaptiveColor::from(tok("bg.panel")))
                    .child(
                        text(title_text.clone())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(|| AdaptiveColor::from(tok("fg.secondary"))),
                    )
                    .into_element(),
                view()
                    .flex_1()
                    .bg(|| AdaptiveColor::from(tok("bg.panel")))
                    .text_color(|| AdaptiveColor::from(tok("fg.primary")))
                    .into_element(),
                dynamic(move || prefs_form_for(&forms.get(), handle)),
            ]
        })
        .into_element()
}

// --- 审查窗口（S3b）：没有画布、没有布局；内容由它自己的信号驱动 -------------------------

/// 打开着的审查窗口：handle → 标题。
static REVIEW_WINDOWS: Mutex<BTreeMap<u32, String>> = Mutex::new(BTreeMap::new());
static REVIEW_PAGES: Mutex<BTreeMap<u32, ReviewPage>> = Mutex::new(BTreeMap::new());

/// 文件的一行：字，与着色的区间（字节起止、0xRRGGBB）。
pub type FileLine = (String, Vec<(u32, u32, u32)>);

/// 文件标签的内容（工作区与标签页规格 5.6）：只看。每行是着好色的几段（字、0xRRGGBB）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileView {
    pub path: String,
    /// 每行：字，与着色的区间（字节起止、0xRRGGBB）。
    pub lines: Vec<FileLine>,
    /// 打开时滚到这一行（从 1 数）。
    pub scroll_to: Option<u32>,
    /// 上面的一行说明（打不开的原因、截断了几行）。
    pub note: Option<String>,
}

/// 各窗口显示着的文件，与每个窗口的文件换过几次（大文件不在每次唤醒时整份比较、复制；一个窗口换了不重建别的窗口）。
static FILES: Mutex<BTreeMap<u32, std::sync::Arc<FileView>>> = Mutex::new(BTreeMap::new());
static FILES_GEN: Mutex<BTreeMap<u32, u64>> = Mutex::new(BTreeMap::new());

/// 任意线程：换窗口 `w` 内容区盖着的文件（None = 不盖）。
pub fn set_file(w: WindowHandle, f: Option<FileView>) {
    let mut files = FILES.lock().expect("files lock");
    if f.is_none() && !files.contains_key(&w.0) {
        return;
    }
    match f {
        Some(f) => files.insert(w.0, std::sync::Arc::new(f)),
        None => files.remove(&w.0),
    };
    drop(files);
    FILE_JUMP.lock().expect("files lock").remove(&w.0);
    *FILES_GEN
        .lock()
        .expect("files lock")
        .entry(w.0)
        .or_insert(0) += 1;
    wake_engine();
}

/// 各窗口文件标签里查找 / 跳行的结果：(跳到的行下标, 说明, 上次查的字)。换了文件就清掉。
static FILE_JUMP: Mutex<BTreeMap<u32, (usize, String, String)>> = Mutex::new(BTreeMap::new());

/// engine 线程：文件标签的输入框回车了。`:行号` 跳过去；别的字找下一处。
fn file_find(handle: u32, query: &str) {
    let Some(f) = file_of(handle) else { return };
    let last = FILE_JUMP.lock().expect("files lock").get(&handle).cloned();
    let hit = match file_find::jump(query) {
        Some(n) => Some((n.min(f.lines.len().max(1)) - 1, String::new())),
        None => {
            // 同一个词再按回车：从上一处往后找。
            let after = last.as_ref().filter(|l| l.2 == query).map(|l| l.0);
            match file_find::next_match(&f.lines, query, after) {
                Some((i, k, n)) => Some((i, tr!("第 {k} / {n} 处", k = k, n = n).to_string())),
                None => Some((last.map_or(0, |l| l.0), tr!("没找到").to_string())),
            }
        }
    };
    if let Some((line, note)) = hit {
        FILE_JUMP
            .lock()
            .expect("files lock")
            .insert(handle, (line, note, query.to_string()));
        *FILES_GEN
            .lock()
            .expect("files lock")
            .entry(handle)
            .or_insert(0) += 1;
        wake_engine();
    }
}

fn file_of(handle: u32) -> Option<std::sync::Arc<FileView>> {
    FILES.lock().expect("files lock").get(&handle).cloned()
}
/// 输入框里的文字：handle → (输入框 key → 文字)。页面重建时据此找回，不随重建丢失。
static REVIEW_INPUTS: Mutex<BTreeMap<u32, BTreeMap<String, String>>> = Mutex::new(BTreeMap::new());
/// 「提到前面」的次数：每次加一，窗口看到变化就把自己聚焦。
static REVIEW_RAISE: Mutex<BTreeMap<u32, u64>> = Mutex::new(BTreeMap::new());
static REVIEW_HANDLER: Mutex<Option<ReviewHandler>> = Mutex::new(None);

/// 审查窗口里的点击与输入；在 engine 线程上调用（实现方自己 `post_ui` 回 UI 线程）。
pub type ReviewHandler = std::sync::Arc<dyn Fn(WindowHandle, ReviewAction) + Send + Sync>;

pub fn set_review_handler(h: Box<dyn Fn(WindowHandle, ReviewAction) + Send + Sync>) {
    *REVIEW_HANDLER.lock().expect("review handler lock") = Some(std::sync::Arc::from(h));
}

fn review_action(handle: u32, a: ReviewAction) {
    let h = REVIEW_HANDLER.lock().expect("review handler lock").clone();
    if let Some(h) = h {
        h(WindowHandle(handle), a);
    }
}

/// 任意线程：关掉一个审查窗口（不调用关闭回调）。
pub fn close_review_window(w: WindowHandle) {
    forget_review(w.0);
    wake_engine();
}

/// 任意线程：替换审查窗口的内容（没变就什么也不做）。
pub fn set_review(w: WindowHandle, page: ReviewPage) {
    let mut pages = REVIEW_PAGES.lock().expect("review lock");
    if pages.get(&w.0) == Some(&page) {
        return;
    }
    pages.insert(w.0, page);
    drop(pages);
    wake_engine();
}

/// 去掉一个审查窗口的全部状态；它原来开着时返回 true。
fn forget_review(handle: u32) -> bool {
    let was = REVIEW_WINDOWS
        .lock()
        .expect("review lock")
        .remove(&handle)
        .is_some();
    REVIEW_PAGES.lock().expect("review lock").remove(&handle);
    REVIEW_INPUTS.lock().expect("review lock").remove(&handle);
    REVIEW_RAISE.lock().expect("review lock").remove(&handle);
    was
}

fn input_text(handle: u32, key: &str) -> Option<String> {
    REVIEW_INPUTS
        .lock()
        .expect("review lock")
        .get(&handle)
        .and_then(|m| m.get(key).cloned())
}

fn set_input_text(handle: u32, key: &str, text: Option<String>) {
    let mut all = REVIEW_INPUTS.lock().expect("review lock");
    let m = all.entry(handle).or_default();
    match text {
        Some(t) => {
            m.insert(key.to_owned(), t);
        }
        None => {
            m.remove(key);
        }
    }
}

static STATUS: Mutex<String> = Mutex::new(String::new());
static WAKE: Mutex<Option<UnboundedSender<()>>> = Mutex::new(None);

/// 系统通知（S2b）：任意线程排队，engine 任务里调 nsh 的通知接口。
enum NoticeOp {
    Show {
        id: String,
        title: String,
        body: String,
    },
    Close(String),
}
static NOTICES: Mutex<Vec<NoticeOp>> = Mutex::new(Vec::new());
/// 用户点了通知：参数是通知的 id。在 engine 线程上调用。
type NoticeHandler = std::sync::Arc<dyn Fn(String) + Send + Sync>;
static NOTICE_HANDLER: Mutex<Option<NoticeHandler>> = Mutex::new(None);

/// 任意线程：弹一个系统通知（同 id 的替换旧的）。只在 macOS 上弹（Windows / Linux：S2b 先不弹）；
/// 没有 bundle id 的进程 nsh 自己不弹。
pub fn show_notice(id: String, title: String, body: String) {
    if cfg!(target_os = "macos") {
        NOTICES
            .lock()
            .expect("notice lock")
            .push(NoticeOp::Show { id, title, body });
        wake_notices();
    }
}

/// 任意线程：撤掉一个弹过的系统通知。
pub fn close_notice(id: String) {
    if cfg!(target_os = "macos") {
        NOTICES
            .lock()
            .expect("notice lock")
            .push(NoticeOp::Close(id));
        wake_notices();
    }
}

pub fn set_notice_handler(h: Box<dyn Fn(String) + Send + Sync>) {
    *NOTICE_HANDLER.lock().expect("notice handler lock") = Some(std::sync::Arc::from(h));
}

/// 系统的外观变了（强调色 0xRRGGBB、是不是深色）：交给外壳（「系统」主题跟着变，原生风格 spec §2）。
type SystemLookHandler = std::sync::Arc<dyn Fn(Option<u32>, bool) + Send + Sync>;
static SYSTEM_LOOK_HANDLER: Mutex<Option<SystemLookHandler>> = Mutex::new(None);

pub fn set_system_look_handler(h: Box<dyn Fn(Option<u32>, bool) + Send + Sync>) {
    *SYSTEM_LOOK_HANDLER.lock().expect("system look lock") = Some(std::sync::Arc::from(h));
}

/// 系统现在要不要少些动效（「减少动态效果」）：engine 线程上读到后记在这里。
pub(crate) static REDUCE_MOTION: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// 通知任务的唤醒端（与外壳状态的唤醒分开：等权限的回答时不挡界面更新）。
static NOTICE_WAKE: Mutex<Option<UnboundedSender<()>>> = Mutex::new(None);

fn wake_notices() {
    if let Some(tx) = NOTICE_WAKE.lock().expect("notice wake lock").as_ref() {
        let _ = tx.unbounded_send(());
    }
}

static SIDEBAR: Mutex<BTreeMap<u32, Sidebar>> = Mutex::new(BTreeMap::new());
static SIDEBAR_HANDLER: Mutex<Option<SidebarHandler>> = Mutex::new(None);

/// 状态环（S2a）：决定状态字符的颜色。`Plain` 是没有 agent 状态的 pane。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ring {
    Plain,
    Idle,
    Working,
    Attention,
    Done,
    Error,
}

/// 侧栏的一行（S1b 计划 3；S2a 加状态环与消息）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SidebarRow {
    pub id: String,
    pub label: String,
    /// 普通 pane「●」或「✕ 3」；agent pane 是状态环字符。
    pub status: String,
    pub ring: Ring,
    /// agent 的最新消息（已截断），行尾灰色显示。
    pub msg: String,
    /// 鼠标停在这一行时显示的（当前目录）；空 = 不显示。
    pub hint: String,
    pub unread: bool,
    pub selected: bool,
    /// 显示在同一个窗口的另一栏里（分屏）。
    pub beside: bool,
    /// 闲着、能休眠的 agent：给一个「休」。
    pub can_rest: bool,
    /// 这个 pane 挂着的 Feed 请求（S2b）。
    pub cards: Vec<FeedCard>,
    /// 里面的程序正在监听的端口（S6d）：(端口, 悬停提示)。点了用浏览器打开。
    pub ports: Vec<(u16, String)>,
    /// 交给它的、还没做完的活（编排）；空 = 没有。
    pub tasks: String,
    /// 它的浏览器标签页的地址；空 = 没开过。有的话给一个「拾取」（Design Mode）。
    pub browser: String,
    /// 哪种 agent（`claude`、`codex`、`gemini`……）；空 = shell。
    pub agent: String,
    /// 行的颜色（0–5，侧栏的彩条）：没改过时照名字散列（`row_color_index`）。
    pub color: u8,
    /// 切到它的快捷键（「⌘1」）；空 = 没有。
    pub shortcut: String,
}

/// Feed 卡片上的一个按钮（S2b）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeedChoice {
    Allow,
    AllowAlways,
    Deny,
    /// 单选提问的一个选项（label）。
    Answer(String),
    /// 多个问题、多选、要填字的：开表单在窗口里答。
    Form,
}

/// 侧栏 pane 行下方的一张 Feed 卡片（S2b）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeedCard {
    pub id: u64,
    pub title: String,
    pub summary: String,
    pub buttons: Vec<(String, FeedChoice)>,
}

/// 收件箱面板的一行（S2b）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InboxRow {
    pub id: u64,
    pub title: String,
    pub body: String,
    pub unread: bool,
}

/// 侧栏的 worktree 行（S3c）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeLine {
    pub id: String,
    /// 「feat/x · 待审查 — 备注」
    pub title: String,
    /// 主 checkout（没有「删除」）。
    pub main: bool,
    /// 新建 / 目录的状况：(文字, 是不是错误)。
    pub progress: Option<(String, bool)>,
    pub notes: Vec<String>,
    /// 等批准的仓库命令：(`[种类] 命令全文`, 哈希)。非空时挂审批卡片；「批准并运行」把这里的哈希
    /// 原样带回去——批准的就是卡片上画着的这几条。
    pub pending: Vec<(String, String)>,
    pub can_retry: bool,
    /// 分支的 PR（S6d）：(文字, 地址, 有失败的 check)。
    pub pr: Option<(String, String, bool)>,
    /// 分支名、工作区状态（给人看的）、备注；title 是三者拼好的。
    pub branch: String,
    pub status: String,
    pub comment: String,
    /// 它的工作区的放手程度（0 谨慎、1 常规、2 放手，ADE F4）。
    pub level: u32,
}

/// 内容区顶栏（界面改版 spec §6）：当前 pane 的信息。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaneHeader {
    /// agent 在请求权限（不是问问题、要登录）：顶栏出批准按钮。
    pub permission: bool,
    pub pane: String,
    pub label: String,
    pub agent: String,
    pub ring: Ring,
    /// 状态的字（「等批准」等）；空 = 不显示。
    pub status: String,
    pub branch: String,
    /// 窗口当前工作区的标签（空 = 还没有工作区，只显示 pane 的名字）与当前的那个。
    pub tabs: Vec<TabChip>,
    pub active_tab: String,
    /// 没提交的改动（顶栏「看改动」的角标和文件菜单用）。
    pub changes: Vec<ChangedFile>,
}

/// 一个改了的文件：路径、加了几行、删了几行。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedFile {
    pub path: String,
    pub insertions: u32,
    pub deletions: u32,
}

/// 标签右键菜单里的一项。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabWhat {
    Left,
    Right,
    Rename,
    Close,
    CloseOthers,
    CopyPath,
}

/// 标签栏上的一个标签。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabChip {
    pub id: String,
    pub title: String,
    pub icon: TabIcon,
    /// agent 的状态字；空 = 不显示。
    pub status: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TabIcon {
    Terminal { agent: String, ring: Ring },
    Review,
    File,
}

static HEADERS: Mutex<BTreeMap<u32, PaneHeader>> = Mutex::new(BTreeMap::new());
/// 各窗口开着的右栏（界面重做 spec §5.6）。
static RAILS: Mutex<BTreeMap<u32, rail_view::RailData>> = Mutex::new(BTreeMap::new());

thread_local! {
    static RAILS_SIGNAL: std::cell::RefCell<Option<Signal<BTreeMap<u32, rail_view::RailData>>>> =
        const { std::cell::RefCell::new(None) };
}

thread_local! {
    /// 各窗口底部的现代输入框占了多高（含离底边的空隙）：终端区按它在底部留白，不被卡片盖住。
    static COMPOSER_SIGNAL: std::cell::RefCell<Option<Signal<BTreeMap<u32, f32>>>> =
        const { std::cell::RefCell::new(None) };
}

/// 窗口 `handle` 底部输入框占的高度（读了就跟着变）。
fn composer_inset(handle: u32) -> f32 {
    COMPOSER_SIGNAL.with(|s| {
        s.borrow()
            .as_ref()
            .and_then(|c| c.get().get(&handle).copied())
            .unwrap_or(0.0)
    })
}

/// 排着要写进 `COMPOSER_SIGNAL` 的高度：画的时候（effect、排版回调里）不写信号，留给 engine 下一轮写。
static COMPOSER_PENDING: Mutex<BTreeMap<u32, f32>> = Mutex::new(BTreeMap::new());

/// 输入框最高占多少（8 行字 + 小标签 + 工具栏 + 空隙，再宽裕些）。
const COMPOSER_MAX: f32 = 280.0;

/// 记下窗口 `handle` 底部输入框占的高度（下一轮生效）。量出来不像样的（比如排版回调报了整个窗口高）
/// 封顶，免得终端区被挤成 0 高。
fn set_composer_inset(handle: u32, h: f32) {
    if !h.is_finite() || h > COMPOSER_MAX {
        log::warn!("composer inset {h} out of range; capped");
    }
    let h = if h.is_finite() {
        h.clamp(0.0, COMPOSER_MAX)
    } else {
        0.0
    };
    let differs = COMPOSER_SIGNAL.with(|s| {
        s.borrow().as_ref().is_some_and(|c| {
            (c.get_untracked().get(&handle).copied().unwrap_or(0.0) - h).abs() >= 1.0
        })
    });
    let mut pending = COMPOSER_PENDING.lock().expect("composer lock");
    if differs || pending.contains_key(&handle) {
        pending.insert(handle, h);
        drop(pending);
        wake_engine();
    }
}

/// 任意线程：终端区不再给输入框留底（进了全屏程序、关了现代输入框时）。平时输入框临时收起（命令在跑、
/// 翻上去）不收回留白：留白一变终端就要改尺寸、重排，每条命令都会抖一下。
pub fn clear_composer_inset(w: WindowHandle) {
    // 已经是 0、也没排着别的：不再唤醒（每次刷新都会调到这里）。
    let now = COMPOSER_APPLIED
        .lock()
        .expect("composer lock")
        .get(&w.0)
        .copied();
    let mut pending = COMPOSER_PENDING.lock().expect("composer lock");
    if now.unwrap_or(0.0) == 0.0 && !pending.contains_key(&w.0) {
        return;
    }
    pending.insert(w.0, 0.0);
    drop(pending);
    wake_engine();
}

/// 各窗口现在用着的留底高度（任意线程能读的一份，`apply_composer_insets` 写）。
static COMPOSER_APPLIED: Mutex<BTreeMap<u32, f32>> = Mutex::new(BTreeMap::new());

/// engine 线程、每一轮开头：把排着的高度写进信号（差不到 1 点不动，免得来回重排）。
fn apply_composer_insets() {
    let pending: Vec<_> = std::mem::take(&mut *COMPOSER_PENDING.lock().expect("composer lock"))
        .into_iter()
        .collect();
    COMPOSER_SIGNAL.with(|s| {
        if let Some(c) = s.borrow().as_ref() {
            for (handle, h) in pending {
                let old = c.get_untracked().get(&handle).copied().unwrap_or(0.0);
                if (old - h).abs() >= 1.0 {
                    c.update(|m| {
                        m.insert(handle, h);
                    });
                    COMPOSER_APPLIED
                        .lock()
                        .expect("composer lock")
                        .insert(handle, h);
                }
            }
        }
    });
}

/// 这个窗口开着的右栏（engine 线程上、根视图建好之后）。
fn rail_of(handle: u32) -> Option<rail_view::RailData> {
    RAILS_SIGNAL.with(|s| {
        s.borrow()
            .as_ref()
            .and_then(|r| r.get().get(&handle).cloned())
    })
}

/// 右栏宽度（拖过的；0 = 用风格的 `rail.width`）。
static RAIL_WIDTH: Mutex<f32> = Mutex::new(0.0);

/// 拖过的右栏宽度（app 启动时把上次存的给进来；拖的时候这里也记下）。
pub fn set_rail_width(w: f32) {
    *RAIL_WIDTH.lock().expect("rail width lock") = w.clamp(220.0, 720.0);
}

fn rail_width() -> f32 {
    match *RAIL_WIDTH.lock().expect("rail width lock") {
        w if w > 0.0 => w,
        _ => appearance::look().form.rail_width,
    }
}

/// 任意线程调用：这个窗口的右栏（None = 收起）。
pub fn set_rail(w: WindowHandle, data: Option<rail_view::RailData>) {
    let mut cur = RAILS.lock().expect("rail lock");
    if cur.get(&w.0) == data.as_ref() {
        return;
    }
    match data {
        Some(d) => cur.insert(w.0, d),
        None => cur.remove(&w.0),
    };
    drop(cur);
    wake_engine();
}

pub use landing::{Landing, LandingState};
pub use palette::{PaletteData, PaletteGroup, PaletteItem};

static PALETTES: Mutex<BTreeMap<u32, PaletteData>> = Mutex::new(BTreeMap::new());

/// 任意线程调用：开、换、收起某个窗口的命令面板（None = 收起）。
pub fn set_palette(w: WindowHandle, d: Option<PaletteData>) {
    let mut cur = PALETTES.lock().expect("palette lock");
    if cur.get(&w.0) == d.as_ref() {
        return;
    }
    match d {
        Some(d) => cur.insert(w.0, d),
        None => cur.remove(&w.0),
    };
    drop(cur);
    wake_engine();
}

fn current_palettes() -> BTreeMap<u32, PaletteData> {
    PALETTES.lock().expect("palette lock").clone()
}

static LANDINGS: Mutex<BTreeMap<u32, Landing>> = Mutex::new(BTreeMap::new());

/// 任意线程调用：换某个窗口的落地页（None = 有 pane，不显示）。
pub fn set_landing(w: WindowHandle, l: Option<Landing>) {
    let mut cur = LANDINGS.lock().expect("landing lock");
    if cur.get(&w.0) == l.as_ref() {
        return;
    }
    match l {
        Some(l) => cur.insert(w.0, l),
        None => cur.remove(&w.0),
    };
    drop(cur);
    wake_engine();
}

/// 任意线程调用：换某个窗口的顶栏（None = 没有 pane）。
pub fn set_header(w: WindowHandle, h: Option<PaneHeader>) {
    let mut cur = HEADERS.lock().expect("header lock");
    if cur.get(&w.0) == h.as_ref() {
        return;
    }
    match h {
        Some(h) => cur.insert(w.0, h),
        None => cur.remove(&w.0),
    };
    drop(cur);
    wake_engine();
}

/// 侧栏自上而下的条目（S3c：仓库 → worktree → pane）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidebarEntry {
    Repo {
        root: String,
        name: String,
        warnings: Vec<String>,
    },
    Worktree(WorktreeLine),
    /// pane 行；`indent`：在某个 worktree 或「其他」下面。
    Pane {
        row: SidebarRow,
        indent: bool,
    },
    /// 目录工作区的标题（下面是它的 pane）。
    Folder {
        id: String,
        path: String,
        name: String,
    },
    /// 「其他」组的标题。
    Others,
    /// 「其他机器」组的标题。
    HostsTitle,
    /// 有别的机器时，本机那一组的标题。
    LocalTitle,
    /// 别的机器（ADE F5）：名字、一行说明、有没有在等你的。点它打开那台机器的窗口。
    Host {
        name: String,
        line: String,
        waiting: bool,
        /// 它的 pane（按工作区排好），点一个在本机的分屏里打开。
        rows: Vec<HostRow>,
        /// 在等回答的请求。
        requests: Vec<HostRequest>,
    },
}

/// 别的机器上的一个 pane（侧栏里列在那台机器下面）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostRow {
    pub id: String,
    pub label: String,
    /// 工作区（目录名）；换了才画一行小标题。
    pub group: String,
    pub look: HostLook,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostLook {
    Idle,
    Working,
    Waiting,
}

/// 别的机器上一个在等回答的请求。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostRequest {
    pub id: u64,
    /// 哪个 pane 在问：id 与标题。
    pub pane: String,
    pub pane_label: String,
    pub summary: String,
    /// 完整的一句话：答之前核对请求没换。
    pub full: String,
    /// 要填的表单：侧栏里答不了。
    pub form: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Sidebar {
    entries: Vec<SidebarEntry>,
    /// worktree 操作的失败提示（红色，在底部）。
    notices: Vec<String>,
    /// 收件箱入口的文字（「收件箱 (3)」）、未读数与打开时的条目。
    inbox_title: String,
    inbox_unread: usize,
    inbox: Option<Vec<InboxRow>>,
    /// 选中 pane 的 agent 状态与来源。
    status_line: Option<String>,
    footer: String,
}

/// 侧栏上的点击与新建弹层的结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidebarAction {
    /// 标题栏的侧栏开关：这个窗口的侧栏收起 / 放出来。
    ToggleSidebar,
    /// 右栏：点了一个面板的图标（开着的再点一次收起）。
    RailToggle(berth_theme::form::RailPanel),
    RailRefresh,
    /// 拖了右栏的分隔线：新的宽度（点，取整；app 记下来，下次打开照旧）。
    RailResize(u32),
    /// 文件面板：列不列 .gitignore 忽略的。
    RailToggleIgnored,
    /// 文件面板点了一项：目录就列它，文件就开文件标签。
    RailOpenFile(String),
    /// 改动面板点了一个文件：打开审查窗口定位到它。
    RailOpenReview(String),
    /// 侧栏任务行换颜色（0–5）。
    SetRowColor {
        id: String,
        color: u8,
    },
    /// 点了侧栏底部的「⚠ 配置 N」。
    ShowConfigWarnings,
    Select(String),
    Close(String),
    /// 点了 pane 行的「并」：放到当前栏的右边（分屏）。
    Beside(String),
    /// 点了 pane 行的「休」：让它休眠。
    Rest(String),
    /// 快捷键页的录制框拿到 / 失去焦点：录的时候菜单先不占快捷键。
    Recording(bool),
    /// 系统确认框的回答；`token` 是问的时候给的。
    Confirmed {
        token: u64,
        yes: bool,
    },
    /// 开一个文件标签（选文件框选的）。
    OpenFile(String),
    /// 标签的右键菜单。
    TabMenu {
        tab: String,
        what: TabWhat,
    },
    /// 标签栏：切到、关掉一个标签，新开一个终端标签。
    TabSelect(String),
    TabClose(String),
    TabNew,
    /// 点了 pane 行的「审」：打开（或提到前面）这个 pane 的审查窗口（S3b）。
    Review(String),
    /// pane 行「⋯」菜单：把这个 pane 所在分支最近一次失败的 CI 日志交给它的 agent。
    CiFix(String),
    /// 选文件夹框（`pick_folder`）选好了。
    FolderPicked(String),
    /// 顶栏「看改动」的文件菜单：打开这个 pane 的审查，基准切到没提交的改动，选中这个文件。
    ReviewFile {
        pane: String,
        path: String,
    },
    /// Design Mode：在这个 pane 的浏览器标签页里拾取一个元素，交给它的 agent。
    PickElement(String),
    /// 点了 pane 下面的端口（S6d）：用浏览器打开 `http://localhost:<端口>/`。
    OpenPort(u16),
    /// 点了 worktree 的 PR（S6d）：打开这个地址（按链接的规矩）。
    OpenPr(String),
    /// PR 的「交给 agent」（S6d）：把失败的 check 交给这个 worktree 里的 agent。
    FixChecks(String),
    /// 「+ 新建」：用默认 shell 开一个新的（照 Mac 的终端，不问）。
    New,
    /// 「用命令新建…」：调用方打开新建弹层（`open_new_pane_popover`）。
    NewWithCommand,
    /// 终端画布的右键菜单里选了第几项（`popup_canvas_menu` 给的编号）。
    CanvasMenu(u32),
    /// 把标签 `tab` 拖到标签 `onto` 上松手：`after` = 落在右半边（放到它后面）。
    TabDrop {
        tab: String,
        onto: String,
        after: bool,
    },
    /// 新建弹层里确定的命令（原样，调用方自己切分）。
    NewCommand(String),
    /// 新建弹层被取消（Escape、「取消」）：调用方把键盘焦点还给终端画布。
    PopupClosed,
    /// 命令面板里执行了一条（条目 id）。
    PaletteRun(String),
    /// 命令面板关了（Esc）：调用方收起它、把焦点还给终端。
    PaletteClose,
    /// 现代输入框工具栏的「/ 命令」：打开命令面板。
    OpenPalette,
    /// 顶栏批准条的按钮：往这个 pane 写一个按键（"up" / "down" / "enter"）。
    SendKeys(String, String),
    /// 点了「收件箱」入口：打开 / 收起面板。
    ToggleInbox,
    /// 打开设置（侧栏底部的齿轮）。
    Settings,
    /// 外观页选好了一个主题文件：文件名与内容。
    ImportTheme {
        name: String,
        bytes: Vec<u8>,
    },
    /// 顶栏的按钮：向右分、向下分、写长消息（给当前 pane）。
    SplitRight,
    SplitDown,
    Compose(String),
    /// 给这个 pane 改名（行上的「更多」菜单）。
    Rename(String),
    /// 点了收件箱里的一条。
    OpenItem(u64),
    /// 点了 Feed 卡片上的按钮。
    AnswerFeed(u64, FeedChoice),
    /// Chat 卡片视图的输入框回车了：发给这个 Chat 的 agent。
    ChatSend {
        pane: String,
        text: String,
    },
    /// Chat 卡片视图的「停下」。
    ChatCancel(String),
    /// Chat 卡片视图的「在终端里继续」。
    ChatContinue(String),
    /// 仓库「更多」菜单的「从 issue 开工…」（主 checkout 根）。
    IssueStart(String),
    /// 仓库「更多」菜单的「一题多做…」「比较一题多做…」（主 checkout 根）。
    TryStart(String),
    TryCompare(String),
    /// 侧栏里点了一台别的机器：打开它的窗口。
    OpenHost(String),
    /// 别的机器的「更多」菜单里选了一个 pane：(机器, pane id)，在本机当前的分屏里打开（F5）。
    OpenHostPane(String, String),
    /// 别的机器的「更多」菜单里的「重新连」。
    ReconnectHosts,
    /// 侧栏里答别的机器上的请求：机器、请求 id、核对用的 pane 与完整说明、允许这一次还是拒绝。
    AnswerHostFeed {
        host: String,
        id: u64,
        pane: String,
        full: String,
        allow: bool,
    },
    /// worktree「更多」菜单里选的放手程度：(工作区, 档位)。
    SetLevel(String, u32),
    /// 「添加仓库…」
    AddRepo,
    /// 仓库标题上的「移除」（主 checkout 根）。
    ForgetRepo(String),
    /// 仓库标题上的「+ worktree」。
    NewWorktree(String),
    /// worktree 行上的「+ pane」「状态」「删除」「重试」。
    WorktreePane(String),
    WorktreeStatus(String),
    WorktreeRemove(String),
    WorktreeRetry(String),
    /// 审批卡片上的「批准并运行」（worktree id 与卡片上那几条命令的哈希）、「不运行」。
    Approve {
        id: String,
        hashes: Vec<String>,
    },
    Skip(String),
    /// 表单弹层的按钮（或回车、Esc）。
    Form(Submit),
    /// 图片贴进、拖进了多行输入框：(已经插在光标处的占位, 图片)。`refused`：有不收的，为什么。
    Attach {
        files: Vec<(String, Dropped)>,
        refused: Option<String>,
    },
}

/// 打开着的新建弹层：窗口 → 输入框当前的文字。
static POPUPS: Mutex<BTreeMap<u32, String>> = Mutex::new(BTreeMap::new());
/// 弹层打开时的默认命令（只在打开时设一次，之后由用户编辑）。
static POPUP_DEFAULTS: Mutex<BTreeMap<u32, String>> = Mutex::new(BTreeMap::new());

/// 在窗口 `w` 里打开新建 pane 的弹层（S1b 计划 4）：输入框预填 `default_command`。
/// 弹层画在 nsh 的 overlay 里，盖住终端画布的一部分（同时验证 nsh 内容能盖在原生画布上方）。
pub fn open_new_pane_popover(w: WindowHandle, default_command: String) {
    let mut open = POPUPS.lock().expect("popup lock");
    // 已经开着：不动它（否则会把用户正在编辑的文字换回默认值）。
    if open.contains_key(&w.0) {
        return;
    }
    open.insert(w.0, default_command.clone());
    drop(open);
    POPUP_DEFAULTS
        .lock()
        .expect("popup lock")
        .insert(w.0, default_command);
    wake_engine();
}

fn close_popup(handle: u32) {
    let was_open = POPUPS.lock().expect("popup lock").remove(&handle).is_some();
    POPUP_DEFAULTS.lock().expect("popup lock").remove(&handle);
    wake_engine();
    if was_open {
        sidebar_action(handle, SidebarAction::PopupClosed);
    }
}

/// 用输入框里实际的文字确定（`on_submit` 给的，或「新建」按钮时最近一次 `on_change` 的）。
fn submit_popup(handle: u32, text: String) {
    // 全是空白的命令不关弹层，让用户改（调用方也会拒绝它）。
    if text.trim().is_empty() {
        return;
    }
    POPUPS.lock().expect("popup lock").remove(&handle);
    POPUP_DEFAULTS.lock().expect("popup lock").remove(&handle);
    wake_engine();
    sidebar_action(handle, SidebarAction::NewCommand(text));
}

fn submit_current(handle: u32) {
    let text = POPUPS.lock().expect("popup lock").get(&handle).cloned();
    if let Some(text) = text {
        submit_popup(handle, text);
    }
}

/// 打开着的表单弹层（S3c）：窗口 → 表单。
static FORMS: Mutex<BTreeMap<u32, Form>> = Mutex::new(BTreeMap::new());
/// 表单里输入框的文字：窗口 → (key → 文字)。不进信号：打字不重建表单。
static FORM_TEXTS: Mutex<BTreeMap<u32, BTreeMap<String, String>>> = Mutex::new(BTreeMap::new());
/// 已经给过输入焦点的表单：窗口 → 表单 id。同一个表单重画（状态文字变了、点了开关）时不再抢焦点。
static FORM_FOCUSED: Mutex<BTreeMap<u32, String>> = Mutex::new(BTreeMap::new());
/// 表单里开关与选项的值：窗口 → (key → 值)。进信号：点了要重画高亮。
static FORM_PICKS: Mutex<BTreeMap<u32, BTreeMap<String, String>>> = Mutex::new(BTreeMap::new());

/// `Form::keys` 里的写法对不对（写错了 nsh 会 panic）。
pub fn valid_keystroke(stroke: &str) -> bool {
    [true, false]
        .iter()
        .all(|apple| nsh_core::keymap::Keystroke::parse_with(stroke, *apple).is_ok())
}

/// 任意线程：在窗口 `w` 里显示（或换掉、关掉）表单弹层。换了一个表单（`id` 不同）时清掉上一个里输入的东西。
pub fn set_form(w: WindowHandle, form: Option<Form>) {
    // 三张表各有一把锁，engine 线程与 UI 线程都会用：任何时候只拿一把，用完就放（不嵌套，
    // 所以没有加锁顺序的问题）。
    let same_id = {
        let mut forms = FORMS.lock().expect("form lock");
        if forms.get(&w.0) == form.as_ref() {
            return;
        }
        let same_id = match (&form, forms.get(&w.0)) {
            (Some(a), Some(b)) => a.id == b.id,
            _ => false,
        };
        match form {
            Some(f) => {
                forms.insert(w.0, f);
            }
            None => {
                forms.remove(&w.0);
            }
        }
        same_id
    };
    if !same_id {
        // 设置窗口的搜索框不属于哪一页：换页时留着它的字。
        let mut texts = FORM_TEXTS.lock().expect("form lock");
        let search = texts.get(&w.0).and_then(|t| t.get("__search").cloned());
        texts.remove(&w.0);
        if let Some(s) = search {
            texts.entry(w.0).or_default().insert("__search".into(), s);
        }
        drop(texts);
        FORM_PICKS.lock().expect("form lock").remove(&w.0);
        FORM_FOCUSED.lock().expect("form lock").remove(&w.0);
    }
    wake_engine();
}

/// 任意线程：忘掉表单里打过的字（存好之后让输入框显示刚读到的配置，不把旧的字再写回去）。搜索框的字留着。
pub fn clear_form_texts(w: WindowHandle) {
    let mut texts = FORM_TEXTS.lock().expect("form lock");
    if let Some(t) = texts.get_mut(&w.0) {
        t.retain(|k, _| k == "__search");
    }
}

fn forget_form(handle: u32) {
    FORMS.lock().expect("form lock").remove(&handle);
    FORM_TEXTS.lock().expect("form lock").remove(&handle);
    FORM_PICKS.lock().expect("form lock").remove(&handle);
    FORM_FOCUSED.lock().expect("form lock").remove(&handle);
}

/// 表单的按钮被按下：把各项的当前值随动作交出去。
fn form_submit(handle: u32, action: &str) {
    let Some(form) = FORMS.lock().expect("form lock").get(&handle).cloned() else {
        return;
    };
    let mut edited = FORM_TEXTS
        .lock()
        .expect("form lock")
        .get(&handle)
        .cloned()
        .unwrap_or_default();
    if let Some(picks) = FORM_PICKS.lock().expect("form lock").get(&handle) {
        edited.extend(picks.clone());
    }
    sidebar_action(
        handle,
        SidebarAction::Form(Submit {
            action: action.to_string(),
            values: form.values(&edited),
        }),
    );
}

/// 正在用输入法拼字的窗口，与这期间贴进来、等拼完再插的字。
static COMPOSING: Mutex<BTreeMap<u32, String>> = Mutex::new(BTreeMap::new());

/// 在光标处插入。拼字时平台不让插（而且不说）：先记着，拼完再插。
fn insert(handle: u32, field: nsh_core::element::ElementRef, text: String) {
    if let Some(held) = COMPOSING.lock().expect("composing lock").get_mut(&handle) {
        return held.push_str(&text);
    }
    field.insert_text(text);
}

/// 贴进、拖进多行框 `field`（`key`）的文件：图片当场在光标处放一个占位，内容交给应用层去存，发送时再换成路径——
/// 之后不用再动输入框，不打断输入法，也不抢焦点。别的文件直接写路径。
fn attach(
    handle: u32,
    field: nsh_core::element::ElementRef,
    key: &str,
    paths: bool,
    uris: &[String],
    images: Vec<(String, Vec<u8>)>,
) -> bool {
    /// 占位的编号：整个程序里不重复。
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    /// 一次最多几个。
    const MAX_FILES: usize = 20;
    let path = |u: &String| nsh_core::access::file_url_path(u).map(Dropped::Path);
    let mut all: Vec<Dropped> = uris.iter().filter_map(path).collect();
    // 有的平台两样都给：是同一批文件。
    if all.is_empty() {
        let data = |(name, data)| Dropped::Data(name, data);
        all = images.into_iter().map(data).collect();
    }
    if all.is_empty() {
        return false;
    }
    let mut refused =
        (all.len() > MAX_FILES).then(|| tr!("一次最多附 {MAX_FILES} 个", MAX_FILES = MAX_FILES));
    let (mut words, mut files) = (Vec::new(), Vec::new());
    for f in all.into_iter().take(MAX_FILES) {
        let word = match &f {
            f if f.looks_like_image() => {
                let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Ok(tr!("[图片 {n}]", n = n))
            }
            Dropped::Path(p) if paths => {
                crate::form::path_text(p).ok_or(tr!("文件名里有特殊字符，没法写进提示里"))
            }
            _ => Err(tr!(
                "远端读不到本机的文件（图片除外）：先用 berth cp 拷过去"
            )),
        };
        match word {
            Ok(word) => {
                if f.looks_like_image() {
                    files.push((word.clone(), f));
                }
                words.push(word);
            }
            Err(why) => refused = refused.or(Some(why.into())),
        }
    }
    // 先登记，占位随后作为打字报上去。
    sidebar_action(handle, SidebarAction::Attach { files, refused });
    if !words.is_empty() {
        let glued = {
            let texts = FORM_TEXTS.lock().expect("form lock");
            let now = texts.get(&handle);
            let text = now.and_then(|m| m.get(key)).map_or("", |t| t);
            let caret = now.and_then(|m| m.get(CARET)?.parse().ok()).unwrap_or(0);
            let before = text.encode_utf16().take(caret).last();
            before.is_some_and(|c| !char::from_u32(c.into()).is_some_and(char::is_whitespace))
        };
        let space = if glued { " " } else { "" };
        insert(handle, field, format!("{space}{} ", words.join(" ")));
    }
    true
}

/// `FORM_PICKS` 里的保留名：现在哪个多行框有焦点（空 = 没有）。
const FOCUS: &str = "\0focus";

fn form_pick(handle: u32, key: &str, value: String) {
    FORM_PICKS
        .lock()
        .expect("form lock")
        .entry(handle)
        .or_default()
        .insert(key.to_string(), value);
    wake_engine();
    // 选了、切了也算「改了」：外观页靠它实时套用。
    let change = FORMS
        .lock()
        .expect("form lock")
        .get(&handle)
        .map(|f| f.change.clone());
    if let Some(change) = change.filter(|c| !c.is_empty()) {
        form_submit(handle, &change);
    }
}

/// 任意线程：系统的选文件框（从 `dir` 开始），选了就交给 app 开成文件标签。
pub fn pick_file(w: WindowHandle, dir: Option<std::path::PathBuf>) {
    // 这个窗口已经弹着一个（或排着）：不再排一个（连按 Cmd+O 不会一个接一个地弹）。
    if !PICKING.lock().expect("pick lock").insert(w.0) {
        return;
    }
    PICKS.lock().expect("pick lock").push((w.0, dir, false));
    wake_engine();
}

/// 任意线程：系统的选文件夹框（从 `dir` 开始），选了交回 `SidebarAction::FolderPicked`。
pub fn pick_folder(w: WindowHandle, dir: Option<std::path::PathBuf>) {
    if !PICKING.lock().expect("pick lock").insert(w.0) {
        return;
    }
    PICKS.lock().expect("pick lock").push((w.0, dir, true));
    wake_engine();
}

/// 弹着（或排着）选文件框的窗口。
static PICKING: Mutex<std::collections::BTreeSet<u32>> =
    Mutex::new(std::collections::BTreeSet::new());

/// 任意线程：系统的确认框（macOS 是窗口的 sheet）。选了交回 `SidebarAction::Confirmed`。
/// `token`：交回时带着，app 拿它认是哪一次问的（过期的答复不算数）。
pub fn confirm(
    w: WindowHandle,
    token: u64,
    title: String,
    message: String,
    yes: String,
    no: String,
) {
    CONFIRMS
        .lock()
        .expect("confirm lock")
        .push((w.0, token, title, message, yes, no));
    wake_engine();
}

type ConfirmRequest = (u32, u64, String, String, String, String);
static CONFIRMS: Mutex<Vec<ConfirmRequest>> = Mutex::new(Vec::new());

/// engine 线程：弹出排着的确认框。
/// 任意线程：退出应用（换版本时：换的事交给了等它退出的脚本）。daemon 与 pane 照常运行。
pub fn quit_app() {
    QUIT.store(true, std::sync::atomic::Ordering::Relaxed);
    wake_engine();
}

static QUIT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn start_confirms() {
    let asks: Vec<_> = CONFIRMS.lock().expect("confirm lock").drain(..).collect();
    let mut all = CONFIRMING.lock().expect("confirm lock");
    for (handle, token, title, message, yes, no) in asks {
        all.entry(handle)
            .or_default()
            .push_back((token, title, message, yes, no));
    }
}

/// 等着在 engine 线程上弹出的选文件框。
/// 排着的选择框：窗口、从哪个目录开始、选文件夹（不是文件）。
static PICKS: Mutex<Vec<(u32, Option<std::path::PathBuf>, bool)>> = Mutex::new(Vec::new());

/// 排着要弹的右键菜单：(窗口, [(字, 编号)])。
type CanvasMenu = (u32, Vec<(String, u32)>);
static CANVAS_MENUS: Mutex<Vec<CanvasMenu>> = Mutex::new(Vec::new());

/// 任意线程：在窗口 `w` 鼠标那里弹出右键菜单；选了就交回 `SidebarAction::CanvasMenu(编号)`。编号 0 = 分隔线。
pub fn popup_canvas_menu(w: WindowHandle, items: Vec<(String, u32)>) {
    CANVAS_MENUS.lock().expect("menu lock").push((w.0, items));
    wake_engine();
}

/// engine 线程：弹出排着的右键菜单。
fn start_canvas_menus() {
    let menus: Vec<_> = CANVAS_MENUS.lock().expect("menu lock").drain(..).collect();
    for (handle, items) in menus {
        let items = items
            .into_iter()
            .map(|(label, id)| match id {
                0 => nsh_core::element::desktop::MenuItem::separator(),
                _ => nsh_core::element::desktop::MenuItem::new(label)
                    .on_select(move || sidebar_action(handle, SidebarAction::CanvasMenu(id))),
            })
            .collect();
        sidebar_view::popup(items);
    }
}

/// 排着要把焦点还给现代输入框的窗口，和要先打进去的字。
static COMPOSER_FOCUS: Mutex<Vec<(u32, String)>> = Mutex::new(Vec::new());

thread_local! {
    /// 各窗口现代输入框的多行框（engine 线程；画输入框时记下）。
    static COMPOSER_AREAS: RefCell<BTreeMap<u32, nsh_core::element::ElementRef>> =
        const { RefCell::new(BTreeMap::new()) };
}

/// 任意线程：把焦点还给窗口 `w` 的现代输入框（点了终端区、在终端区打了字时）；`text` 先插进去。
pub fn focus_composer(w: WindowHandle, text: String) {
    COMPOSER_FOCUS
        .lock()
        .expect("composer lock")
        .push((w.0, text));
    wake_engine();
}

/// engine 线程：把排着的焦点还给输入框。
fn start_composer_focus() {
    let asks: Vec<_> = COMPOSER_FOCUS
        .lock()
        .expect("composer lock")
        .drain(..)
        .collect();
    for (handle, text) in asks {
        if let Some(area) = COMPOSER_AREAS.with(|a| a.borrow().get(&handle).copied()) {
            area.focus();
            if !text.is_empty() {
                area.insert_text(text);
            }
        }
    }
}

/// engine 线程：弹出排着的选文件框。
fn start_picks() {
    let picks: Vec<_> = PICKS.lock().expect("pick lock").drain(..).collect();
    for (handle, dir, folder) in picks {
        sidebar_view::run_rooted(move || {
            spawn(async move {
                let mut dialog = nsh_core::file_dialog::FileDialog::new();
                if let Some(d) = dir {
                    dialog = dialog.directory(d);
                }
                let picked = match folder {
                    true => dialog.open_folder().await,
                    false => dialog.open_file().await,
                };
                PICKING.lock().expect("pick lock").remove(&handle);
                // 选的时候窗口关掉了：不再交给 app（handle 已经没了）。
                let alive = handle == 0
                    || EXTRA_WINDOWS
                        .lock()
                        .expect("windows lock")
                        .contains_key(&handle);
                if let Ok(Some(p)) = picked
                    && alive
                {
                    let path = p.display().to_string();
                    let action = match folder {
                        true => SidebarAction::FolderPicked(path),
                        false => SidebarAction::OpenFile(path),
                    };
                    sidebar_action(handle, action);
                }
            })
        });
    }
}

/// 存一个文本文件：系统的存文件框（建议的名字），选了就写进去。
pub fn save_text_file(name: String, text: String) {
    sidebar_view::run_rooted(move || {
        spawn(async move {
            let picked = nsh_core::element::file_dialog()
                .file_name(name)
                .save_file()
                .await;
            if let Ok(Some(path)) = picked
                && let Err(e) = std::fs::write(&path, text)
            {
                log::warn!("save {}: {e}", path.display());
            }
        })
    });
}

/// 外观页的「导入…」：系统的选文件框，选了就把文件交给 app（不超过 1 MiB）。
fn pick_theme_file(handle: u32) {
    // 挂在根视图下：选文件时表单会重建，挂在表单下面这件事就没了。
    sidebar_view::run_rooted(move || {
        spawn(async move {
            let request = nsh_core::picker::FilePickRequest::new(false, 1).max_size(1024 * 1024);
            let files = nsh_core::element::pick_files(request).await;
            if let Some(f) = files.into_iter().next() {
                sidebar_action(
                    handle,
                    SidebarAction::ImportTheme {
                        name: f.name.clone(),
                        bytes: f.data.bytes().to_vec(),
                    },
                );
            }
        })
    });
}

type Forms = BTreeMap<u32, (Form, BTreeMap<String, String>)>;

fn current_forms() -> Forms {
    // 一次只拿一把锁（见 `set_form`）。
    let forms = FORMS.lock().expect("form lock").clone();
    let picks = FORM_PICKS.lock().expect("form lock").clone();
    forms
        .into_iter()
        .map(|(h, f)| {
            let p = picks.get(&h).cloned().unwrap_or_default();
            (h, (f, p))
        })
        .collect()
}

/// 在 engine 线程上调用：实现方自己 `post_ui` 回 UI 线程。
pub type SidebarHandler = std::sync::Arc<dyn Fn(WindowHandle, SidebarAction) + Send + Sync>;

/// 任意线程调用：替换侧栏内容并重画。
pub fn set_sidebar(
    w: WindowHandle,
    entries: Vec<SidebarEntry>,
    inbox: (String, usize, Option<Vec<InboxRow>>),
    status_line: Option<String>,
    footer: String,
    notices: Vec<String>,
) {
    let next = Sidebar {
        entries,
        notices,
        inbox_title: inbox.0,
        inbox_unread: inbox.1,
        inbox: inbox.2,
        status_line,
        footer,
    };
    let mut cur = SIDEBAR.lock().expect("sidebar lock");
    if cur.get(&w.0) == Some(&next) {
        return;
    }
    cur.insert(w.0, next);
    drop(cur);
    wake_engine();
}

pub fn set_sidebar_handler(h: Box<dyn Fn(WindowHandle, SidebarAction) + Send + Sync>) {
    *SIDEBAR_HANDLER.lock().expect("sidebar handler lock") = Some(std::sync::Arc::from(h));
}

thread_local! {
    /// 各窗口的悬停（engine 线程）：侧栏里点了行、点了开关时告诉它，浮出的侧栏收回去。
    static HOVERS: RefCell<BTreeMap<u32, lights::HoverCtl>> = const { RefCell::new(BTreeMap::new()) };
}

fn sidebar_action(w: u32, a: SidebarAction) {
    let ev = match a {
        SidebarAction::Select(_) => Some(hover::HoverIn::Select),
        SidebarAction::ToggleSidebar => Some(hover::HoverIn::Toggle),
        _ => None,
    };
    if let Some(ev) = ev {
        // 只在 engine 线程上登记过；别的线程拿到的是空表。
        let ctl = HOVERS.with(|m| m.borrow().get(&w).cloned());
        if let Some(ctl) = ctl {
            ctl.feed(ev);
        }
    }
    let h = SIDEBAR_HANDLER
        .lock()
        .expect("sidebar handler lock")
        .clone();
    if let Some(h) = h {
        h(WindowHandle(w), a);
    }
}

thread_local! {
    static SHELL: KeepAtExit<ShellState> = const { KeepAtExit(RefCell::new(None)) };
}

/// 线程局部里放着的界面状态（画布、GPU 资源）：进程退出、线程局部被逐个销毁时不去拆它——拆的时候
/// wgpu 自己的线程局部值可能已经先没了，会 panic，接着清理中再 panic 就整个 abort（弹「意外退出」）。
/// 进程都要退了，内存由系统收回。
pub struct KeepAtExit<T>(pub RefCell<Option<Rc<T>>>);

impl<T> Drop for KeepAtExit<T> {
    fn drop(&mut self) {
        if let Some(v) = self.0.get_mut().take() {
            std::mem::forget(v);
        }
    }
}

struct ShellState {
    registry: RefCell<SlotRegistry<platform::Container>>,
    table: RefCell<ShortcutTable>,
    handler: RefCell<Option<ShortcutHandler>>,
    next_container: Cell<u64>,
}

impl ShellState {
    fn dispatch(&self, id: ShortcutId, slot: SlotId) {
        let handler = self.handler.borrow_mut().take();
        if let Some(mut handler) = handler {
            handler(id, slot);
            self.handler.borrow_mut().get_or_insert(handler);
        }
    }
}

/// UI 线程上的外壳；`Clone` 只是多一个引用。
#[derive(Clone)]
pub struct NshShellHost {
    state: Rc<ShellState>,
}

/// 启动 nsh：主窗口按 `spec`；`setup` 在 UI 线程、应用加载之前执行一次（创建画布、挂载、布局）。
pub fn run(spec: WindowSpec, setup: impl FnOnce(&NshShellHost) + Send + 'static) -> ExitCode {
    *SETUP.lock().expect("setup lock") = Some(Box::new(setup));
    *TITLE.lock().expect("title lock") = spec.title.clone();
    *TITLE_BAR.lock().expect("title bar lock") = spec.form.title_bar;
    *OPEN_FORM.lock().expect("form lock") = Some(spec.form.clone());
    platform::run(&spec)
}

/// 任意线程调用：在 UI 线程上执行 `f`。总是推迟到事件循环的下一轮，即使在 UI 线程上调用
/// 也不当场执行（调用方可能正持有借用）。
pub fn post_ui(f: Box<dyn FnOnce() + Send>) {
    platform::post_ui(f);
}

/// 任意线程调用：侧栏 `Berth` 下方显示这行文字。
pub fn set_status(text: &str) {
    *STATUS.lock().expect("status lock") = text.to_owned();
    wake_engine();
}

fn wake_engine() {
    if let Some(tx) = WAKE.lock().expect("wake lock").as_ref() {
        let _ = tx.unbounded_send(());
    }
}

/// 平台的组件注册钩子调用：注册完 `term.surface` 之后，第一次时建立外壳状态并执行 `setup`。
fn components_ready() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let state = Rc::new(ShellState {
            registry: RefCell::new(SlotRegistry::new()),
            table: RefCell::new(ShortcutTable::new(ShortcutStyle::current())),
            handler: RefCell::new(None),
            next_container: Cell::new(0),
        });
        SHELL.with(|s| *s.0.borrow_mut() = Some(state.clone()));
        let setup = SETUP.lock().expect("setup lock").take();
        if let Some(setup) = setup {
            setup(&NshShellHost { state });
        }
    });
}

fn with_state<R>(f: impl FnOnce(&ShellState) -> R) -> Option<R> {
    let state = SHELL.with(|s| s.0.borrow().clone());
    match state {
        Some(state) => Some(f(&state)),
        None => {
            log::error!("berth shell state missing on this thread");
            None
        }
    }
}

fn next_container_id() -> ContainerId {
    with_state(|s| {
        let id = s.next_container.get() + 1;
        s.next_container.set(id);
        ContainerId(id)
    })
    .unwrap_or(ContainerId(0))
}

fn container_created(id: ContainerId, container: platform::Container) {
    with_state(|s| s.registry.borrow_mut().container_created(id, container));
}

fn container_slot(id: ContainerId, value: Option<&serde_json::Value>) {
    let slot = value
        .and_then(serde_json::Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .map(SlotId);
    with_state(|s| s.registry.borrow_mut().container_slot(id, slot));
}

fn container_dropped(id: ContainerId) {
    with_state(|s| s.registry.borrow_mut().container_dropped(id));
}

impl NshShellHost {
    pub fn main_window(&self) -> WindowHandle {
        WindowHandle(0)
    }

    pub fn set_shortcut_handler(&self, h: ShortcutHandler) {
        *self.state.handler.borrow_mut() = Some(h);
    }

    /// 对挂在 `slot` 上的画布调用 `f`（没有时什么也不做）。`f` 里不能再调用本宿主的方法。
    pub fn with_canvas(&self, slot: SlotId, f: impl FnOnce(&mut dyn CanvasHost)) {
        if let Some(canvas) = self.state.registry.borrow_mut().canvas_mut(slot) {
            f(canvas);
        }
    }

    /// 把键盘焦点给 `slot` 的画布；刚分出来、还没挂上的，挂上时给。
    pub fn focus(&self, slot: SlotId) {
        self.state.registry.borrow_mut().focus(slot);
    }

    /// 让 `slot` 的画布画一帧。
    pub fn redraw(&self, slot: SlotId) {
        self.with_canvas(slot, |c| c.frame_sink().request_redraw());
    }
}

impl ShellHost for NshShellHost {
    fn open_window(&self, spec: WindowSpec) -> WindowHandle {
        let n = NEXT_WINDOW.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        EXTRA_WINDOWS
            .lock()
            .expect("windows lock")
            .insert(n, spec.title);
        wake_engine();
        WindowHandle(n)
    }

    fn close_window(&self, w: WindowHandle) {
        forget_window(w.0);
        wake_engine();
    }

    fn apply_layout(&self, w: WindowHandle, layout: &Layout) {
        if let Err(e) = layout.tree.validate() {
            log::error!("layout rejected: {e}");
            return;
        }
        LAYOUTS
            .lock()
            .expect("layout lock")
            .insert(w.0, layout.clone());
        wake_engine();
    }

    fn focus_pane(&self, _w: WindowHandle, pane: PaneId) {
        let Ok(n) = u32::try_from(pane.0) else {
            return;
        };
        if let Some(canvas) = self.state.registry.borrow_mut().canvas_mut(SlotId(n)) {
            canvas.request_focus();
        }
    }

    fn mount_canvas(&self, _w: WindowHandle, slot: SlotId, mut canvas: Box<dyn CanvasHost>) {
        let weak = Rc::downgrade(&self.state);
        canvas.raw_shortcut_fallback(Box::new(move |key| {
            let Some(state) = weak.upgrade() else {
                return false;
            };
            let route = route_key(&state.table.borrow(), key, false);
            match route {
                KeyRoute::Shell(id) => {
                    if !state.table.borrow().ignores(key, id) {
                        state.dispatch(id, slot);
                    }
                    true
                }
                KeyRoute::Ime | KeyRoute::Terminal => false,
            }
        }));
        self.state.registry.borrow_mut().mount(slot, canvas);
    }

    fn unmount_canvas(&self, _w: WindowHandle, slot: SlotId) {
        let canvas = self.state.registry.borrow_mut().unmount(slot);
        drop(canvas);
    }

    fn show_panel(&self, _w: WindowHandle, _panel: PanelSpec) {
        log::warn!("show_panel not implemented in P0a");
    }

    fn show_popup(&self, _w: WindowHandle, _popup: PopupSpec) -> PopupHandle {
        log::warn!("show_popup not implemented in P0a");
        PopupHandle(0)
    }

    fn notify(&self, _n: Notification) {
        log::warn!("notify not implemented in P0a");
    }

    fn register_shortcuts(&self, table: &ShortcutTable) {
        *self.state.table.borrow_mut() = table.clone();
    }

    fn set_menu(&self, _menu: &MenuSpec) {
        log::warn!("set_menu not implemented in P0a");
    }

    fn post_ui(&self, f: Box<dyn FnOnce() + Send>) {
        post_ui(f);
    }
}

// --- engine 线程：根组件 -------------------------------------------------------

/// 外壳的全部可见状态（engine 线程上的快照）。
#[derive(Clone, PartialEq)]
struct View {
    extra: BTreeMap<u32, String>,
    status: String,
    sidebars: BTreeMap<u32, Sidebar>,
    headers: BTreeMap<u32, PaneHeader>,
    landings: BTreeMap<u32, Landing>,
}

/// 审查窗口的三部分各自一个信号：输入框所在的正文只在正文变化时重建。
type Headers = BTreeMap<u32, ReviewHeader>;
type FileLists = BTreeMap<u32, Vec<FileRow>>;
type Bodies = BTreeMap<u32, Vec<BodyRow>>;

fn review_parts() -> (Headers, FileLists, Bodies) {
    let pages = REVIEW_PAGES.lock().expect("review lock");
    let mut h = BTreeMap::new();
    let mut f = BTreeMap::new();
    let mut b = BTreeMap::new();
    for (k, p) in pages.iter() {
        h.insert(*k, p.header.clone());
        f.insert(*k, p.files.clone());
        b.insert(*k, p.body.clone());
    }
    (h, f, b)
}

fn review_list() -> Vec<(u32, String)> {
    REVIEW_WINDOWS
        .lock()
        .expect("review lock")
        .iter()
        .map(|(h, t)| (*h, t.clone()))
        .collect()
}

fn review_raises() -> BTreeMap<u32, u64> {
    REVIEW_RAISE.lock().expect("review lock").clone()
}

/// 打开着新建弹层的窗口 → 打开时的默认命令。单独一个信号：只在弹层开关时重建弹层，
/// 侧栏或状态变化不会把用户正在编辑的输入框重建回默认值。
fn current_popups() -> BTreeMap<u32, String> {
    POPUP_DEFAULTS.lock().expect("popup lock").clone()
}

fn current_view() -> View {
    View {
        extra: EXTRA_WINDOWS.lock().expect("windows lock").clone(),
        status: STATUS.lock().expect("status lock").clone(),
        sidebars: SIDEBAR.lock().expect("sidebar lock").clone(),
        headers: HEADERS.lock().expect("header lock").clone(),
        landings: LANDINGS.lock().expect("landing lock").clone(),
    }
}

/// 各窗口的布局。单独一个信号：侧栏刷新（agent 一有输出就会）不重建画布的容器，
/// 也不打断正在拖的分隔条。
type Layouts = BTreeMap<u32, Layout>;

fn current_layouts() -> Layouts {
    LAYOUTS.lock().expect("layout lock").clone()
}

/// 根组件：声明主窗口（nsh 的宿主窗口不会自己显示）与其他打开着的窗口（S1b 多窗口），
/// 内容按各自的布局与侧栏渲染。
#[component]
pub fn BerthRoot() -> impl IntoElement {
    let (tx, mut rx) = unbounded::<()>();
    // 先登记唤醒端，再读全局状态：之后的任何修改都会唤醒下面的任务。
    *WAKE.lock().expect("wake lock") = Some(tx);
    let state = signal(current_view());
    let layouts = signal(current_layouts());
    // 右栏单独一个信号：侧栏刷新（agent 一有输出就会）不重建右栏的几百行（界面重做审查 I3）。
    let rails = signal(RAILS.lock().expect("rail lock").clone());
    RAILS_SIGNAL.with(|s| *s.borrow_mut() = Some(rails));
    COMPOSER_SIGNAL.with(|s| *s.borrow_mut() = Some(signal(BTreeMap::new())));
    // 窗口集合与弹层各自一个信号：只在开关时重建对应的元素。
    let windows = signal(window_list(&state.get()));
    let popups = signal(current_popups());
    let confirms = signal(current_confirms());
    let palettes = signal(current_palettes());
    let forms = signal(current_forms());
    let reviews = signal(review_list());
    let prefs = signal(PREFS_WINDOW.lock().expect("prefs lock").clone());
    let prefs_raise = signal(PREFS_RAISE.load(std::sync::atomic::Ordering::Relaxed));
    let (h0, f0, b0) = review_parts();
    let headers = signal(h0);
    let file_lists = signal(f0);
    let bodies = signal(b0);
    let raises = signal(review_raises());
    let files = signal(FILES_GEN.lock().expect("files lock").clone());
    let chats = signal(*chat_view::CHATS_GEN.lock().expect("chats lock"));
    let rs = ReviewSignals {
        headers,
        file_lists,
        bodies,
        raises,
        files,
        chats,
    };
    let look = signal(appearance::current());
    appearance::install(look);
    // 系统菜单栏：app 给的菜单变了就重新交给系统。
    let menus_now = signal(menus::current());
    nsh_core::element::effect(move || {
        if let Some(m) = menus_now.get() {
            menus::install(&m);
        }
    });
    sidebar_view::install_menu_owner();
    // 打包的个性标题字体（「圆润」风格；SIL OFL，crates/berth-shell/fonts）。
    // 注册在调用时就做了；回来的结果（字族名或错误）不等。
    drop(nsh_core::element::register_font(
        include_bytes!("../../fonts/Caprasimo-Regular.ttf").to_vec(),
    ));
    // 系统的强调色、深浅、「减少动态效果」：读的是响应式的值，系统改了这里重跑。
    nsh_core::element::effect(move || {
        let dark = nsh_core::element::dark();
        let accent = nsh_core::element::accent_color().map(|c| {
            let rgba: nsh_core::color::Rgba = (if dark { c.dark } else { c.light }).into();
            u32::from(rgba) >> 8
        });
        let reduce = nsh_core::element::reduce_motion();
        // 换了：给一份新的外观，用到动效的视图重建。
        if REDUCE_MOTION.swap(reduce, std::sync::atomic::Ordering::Relaxed) != reduce {
            look.set(std::sync::Arc::new((*appearance::current()).clone()));
        }
        let handler = SYSTEM_LOOK_HANDLER
            .lock()
            .expect("system look lock")
            .clone();
        if let Some(h) = handler {
            h(accent, dark);
        }
    });
    // 点了系统通知（S2b）：交给外壳的回调。
    if cfg!(target_os = "macos") {
        let _presses = spawn(async move {
            loop {
                let id = next_notification_press().await;
                let handler = NOTICE_HANDLER.lock().expect("notice handler lock").clone();
                if let Some(h) = handler {
                    h(id);
                }
            }
        });
    }
    // 系统通知：自己的任务，第一次显示前等权限的回答（之前排队的先处理掉）。
    let (ntx, mut nrx) = unbounded::<()>();
    let _ = ntx.unbounded_send(());
    *NOTICE_WAKE.lock().expect("notice wake lock") = Some(ntx);
    let _notices = spawn(async move {
        let mut asked = false;
        while std::future::poll_fn(|cx| Pin::new(&mut nrx).poll_next(cx))
            .await
            .is_some()
        {
            let ops = std::mem::take(&mut *NOTICES.lock().expect("notice lock"));
            for op in ops {
                match op {
                    NoticeOp::Show { id, title, body } => {
                        if !asked {
                            asked = true;
                            request_notification_permission().await;
                        }
                        show_notification(nsh_core::notifications::Notification::new(
                            id, title, body,
                        ))
                        .await;
                    }
                    NoticeOp::Close(id) => close_notification(id),
                }
            }
        }
    });
    let _task = spawn(async move {
        while std::future::poll_fn(|cx| Pin::new(&mut rx).poll_next(cx))
            .await
            .is_some()
        {
            let next = current_view();
            let l = current_layouts();
            if layouts.get() != l {
                layouts.set(l);
            }
            let r = RAILS.lock().expect("rail lock").clone();
            if rails.get() != r {
                rails.set(r);
            }
            let list = window_list(&next);
            if windows.get() != list {
                windows.set(list);
            }
            let p = current_popups();
            if popups.get() != p {
                popups.set(p);
            }
            let fm = current_forms();
            if forms.get() != fm {
                forms.set(fm);
            }
            let r = review_list();
            if reviews.get() != r {
                reviews.set(r);
            }
            let p = PREFS_WINDOW.lock().expect("prefs lock").clone();
            if prefs.get() != p {
                prefs.set(p);
            }
            let r = PREFS_RAISE.load(std::sync::atomic::Ordering::Relaxed);
            if prefs_raise.get() != r {
                prefs_raise.set(r);
            }
            let (h, f, b) = review_parts();
            if headers.get() != h {
                headers.set(h);
            }
            if file_lists.get() != f {
                file_lists.set(f);
            }
            if bodies.get() != b {
                bodies.set(b);
            }
            let rs = review_raises();
            if raises.get() != rs {
                raises.set(rs);
            }
            start_picks();
            apply_composer_insets();
            start_composer_focus();
            start_canvas_menus();
            start_confirms();
            let c = current_confirms();
            if confirms.get() != c {
                confirms.set(c);
            }
            let pl = current_palettes();
            if palettes.get() != pl {
                palettes.set(pl);
            }
            if QUIT.swap(false, std::sync::atomic::Ordering::Relaxed) {
                nsh_core::element::desktop::quit();
            }
            let fg = FILES_GEN.lock().expect("files lock").clone();
            if files.get() != fg {
                files.set(fg);
            }
            let cg = *chat_view::CHATS_GEN.lock().expect("chats lock");
            if chats.get() != cg {
                chats.set(cg);
            }
            if state.get() != next {
                state.set(next);
            }
            let a = appearance::current();
            if look.get() != a {
                look.set(a);
            }
            let m = menus::current();
            if menus_now.get() != m {
                menus_now.set(m);
            }
        }
    });
    let title = TITLE.lock().expect("title lock").clone();
    let title_bar = *TITLE_BAR.lock().expect("title bar lock");
    window()
        .id("main")
        .attributes(chrome::window_attributes(title_bar))
        .title(title)
        // 关掉主窗口就退出应用（其他窗口在 nsh 的树里挂在主窗口下面，没有主窗口就都没了）；
        // daemon 与 pane 继续运行。
        .on_open_change(|e| {
            if !e.open {
                nsh_core::element::desktop::quit();
            }
        })
        .content(move || {
            track_focus(0);
            vec![
                window_body(state, layouts, rs, 0),
                {
                    let tick = signal(0_u32);
                    dynamic(move || {
                        tick.get();
                        popup_for(&popups.get(), 0, tick)
                    })
                },
                {
                    let tick = signal(0_u32);
                    dynamic(move || {
                        tick.get();
                        confirm_for(&confirms.get(), 0, tick)
                    })
                },
                {
                    let tick = signal(0_u32);
                    let now = computed(move || palettes.get().get(&0).cloned());
                    let session = computed(move || now.get().map(|d| d.session));
                    dynamic(move || {
                        tick.get();
                        palette_for(session.get(), now, 0, tick)
                    })
                },
                {
                    let tick = signal(0_u32);
                    dynamic(move || {
                        tick.get();
                        form_for(&forms.get(), 0, tick)
                    })
                },
                dynamic(move || match prefs.get() {
                    Some((h, title)) => prefs_window(h, title, forms, prefs_raise),
                    None => view().into_element(),
                }),
                each(
                    windows,
                    |(handle, _): &(u32, String)| *handle,
                    move |w, _| {
                        let (handle, title) = w.get();
                        extra_window(
                            handle,
                            title,
                            (state, layouts, rs),
                            popups,
                            forms,
                            confirms,
                            palettes,
                        )
                    },
                ),
                each(
                    reviews,
                    |(handle, _): &(u32, String)| *handle,
                    move |w, _| {
                        let (handle, title) = w.get();
                        review_window(handle, title, rs)
                    },
                ),
            ]
        })
}

fn window_list(v: &View) -> Vec<(u32, String)> {
    v.extra.iter().map(|(h, t)| (*h, t.clone())).collect()
}

fn popup_for(popups: &BTreeMap<u32, String>, handle: u32, tick: Signal<u32>) -> AnyElement {
    let now = popups
        .get(&handle)
        .map(|d| ("popup".to_string(), d.clone()));
    match dialog::staged(&LAST_POPUP, handle, now, tick) {
        Some((default, stage)) => new_pane_popup(handle, default, stage),
        None => view().into_element(),
    }
}

/// 命令面板：只在换了一次打开（session 变了）或者开 / 关时重建；同一次里数据变了由面板自己跟着 `now` 更新。
fn palette_for(
    session: Option<u64>,
    now: Memo<Option<PaletteData>>,
    handle: u32,
    tick: Signal<u32>,
) -> AnyElement {
    let snap = session.and_then(|_| now.get_untracked());
    let id = snap
        .as_ref()
        .map(|d| (format!("palette-{}", d.session), d.clone()));
    match dialog::staged(&LAST_PALETTE, handle, id, tick) {
        Some((d, stage)) => palette::panel(handle, d, now, stage),
        None => view().into_element(),
    }
}

/// 确认框：(编号, 标题, 说明, 确定的字, 取消的字)。
type ConfirmAsk = (u64, String, String, String, String);

/// 每个窗口排着的确认框（一次弹一个，照到达的顺序）。
static CONFIRMING: Mutex<BTreeMap<u32, std::collections::VecDeque<ConfirmAsk>>> =
    Mutex::new(BTreeMap::new());

fn current_confirms() -> BTreeMap<u32, ConfirmAsk> {
    CONFIRMING
        .lock()
        .expect("confirm lock")
        .iter()
        .filter_map(|(h, q)| Some((*h, q.front()?.clone())))
        .collect()
}

/// 答了最前面那个（`token` 对得上才算：同一下回车被全局键和按钮各报一次时不顺手答掉下一个）：
/// 拿掉它，告诉调用方，下一个接着弹。
fn answer_confirm(handle: u32, token: u64, yes: bool) {
    let ask = {
        let mut all = CONFIRMING.lock().expect("confirm lock");
        let front = all.get(&handle).and_then(|q| q.front()).map(|a| a.0);
        if front != Some(token) {
            return;
        }
        let ask = all.get_mut(&handle).and_then(|q| q.pop_front());
        if all.get(&handle).is_some_and(|q| q.is_empty()) {
            all.remove(&handle);
        }
        ask
    };
    if let Some((token, ..)) = ask {
        sidebar_action(handle, SidebarAction::Confirmed { token, yes });
    }
    wake_engine();
}

fn confirm_for(confirms: &BTreeMap<u32, ConfirmAsk>, handle: u32, tick: Signal<u32>) -> AnyElement {
    let now = confirms
        .get(&handle)
        .map(|a| (format!("confirm-{}", a.0), a.clone()));
    let Some(((token, title, message, yes, no), stage)) =
        dialog::staged(&LAST_CONFIRM, handle, now, tick)
    else {
        return view().into_element();
    };
    if stage != dialog::Stage::Leave {
        let options = nsh_core::element::KeyOptions {
            when: nsh_core::keymap::When::Always,
            over_focused: nsh_core::keymap::OverFocused::Always,
            ..Default::default()
        };
        for stroke in ["enter", "escape"] {
            nsh_core::element::on_key_with(stroke, options, move |k| {
                if let Some(yes) = dialog::confirm_answer(k).or(dialog::confirm_answer(stroke)) {
                    answer_confirm(handle, token, yes);
                }
            });
        }
    }
    // 焦点进确认框（落在「确定」上）：打的字不再落进后面的终端（原来的系统确认框也挡键盘）。
    let yes_ref = nsh_core::element::element_ref();
    if stage == dialog::Stage::Enter {
        set_timeout(std::time::Duration::ZERO, move || yes_ref.focus());
    }
    use crate::form::ButtonKind;
    let card = dialog::card()
        .child(text(title).font_weight(FontWeight::SEMIBOLD))
        .child(
            text(message)
                .text_size(px(appearance::fs_small()))
                .text_color(tok("fg.secondary")),
        )
        .child(
            view()
                .flex_row()
                .justify_end()
                .gap(px(8.0))
                .pt(px(4.0))
                .child(dialog::button(
                    &no,
                    ButtonKind::Secondary,
                    true,
                    None,
                    move || answer_confirm(handle, token, false),
                ))
                .child(dialog::button(
                    &yes,
                    ButtonKind::Primary,
                    true,
                    Some(yes_ref),
                    move || answer_confirm(handle, token, true),
                )),
        );
    dialog::frame(card, stage)
}

/// 上一次画的居中弹窗的内容：(表单, 选择)。
type FormShown = (Form, BTreeMap<String, String>);

thread_local! {
    static LAST_FORM: std::cell::RefCell<BTreeMap<u32, (String, FormShown, dialog::Stage)>> =
        const { std::cell::RefCell::new(BTreeMap::new()) };
    static LAST_POPUP: std::cell::RefCell<BTreeMap<u32, (String, String, dialog::Stage)>> =
        const { std::cell::RefCell::new(BTreeMap::new()) };
    static LAST_PALETTE: std::cell::RefCell<BTreeMap<u32, (String, PaletteData, dialog::Stage)>> =
        const { std::cell::RefCell::new(BTreeMap::new()) };
    static LAST_CONFIRM: std::cell::RefCell<BTreeMap<u32, (String, ConfirmAsk, dialog::Stage)>> =
        const { std::cell::RefCell::new(BTreeMap::new()) };
}

/// 居中弹窗：同一个表单更新时不重放进场；关掉时放完退场再拿掉。
fn form_for(forms: &Forms, handle: u32, tick: Signal<u32>) -> AnyElement {
    let now = forms
        .get(&handle)
        .map(|(f, p)| (f.id.clone(), (f.clone(), p.clone())));
    match dialog::staged(&LAST_FORM, handle, now, tick) {
        Some(((form, picks), stage)) => form_popup(handle, form, picks, false, stage),
        None => view().into_element(),
    }
}

/// 设置窗口里的表单：偏好设置的样子（原生风格 spec §3）。
fn prefs_form_for(forms: &Forms, handle: u32) -> AnyElement {
    match forms.get(&handle) {
        Some((form, picks)) => form_popup(
            handle,
            form.clone(),
            picks.clone(),
            true,
            dialog::Stage::Shown,
        ),
        None => view().into_element(),
    }
}

/// 设置的分页（`page:<id>`）的图标。
fn page_icon(action: &str) -> icons::Icon {
    match action.trim_start_matches("page:") {
        "appearance" => icons::Icon::Palette,
        "terminal" => icons::Icon::Terminal,
        "agents" => icons::Icon::Compose,
        "notify" => icons::Icon::Inbox,
        "keys" => icons::Icon::Keyboard,
        "remotes" => icons::Icon::Server,
        "remote" => icons::Icon::Open,
        "privacy" => icons::Icon::Eye,
        "advanced" => icons::Icon::More,
        _ => icons::Icon::Settings,
    }
}

/// Windows / GNOME 设置窗口左边的页面列表：图标加字，选中的有底色（Windows 另有左边一道强调色）。
fn prefs_nav(handle: u32, pages: Vec<(String, String, bool)>) -> AnyElement {
    let m = metrics();
    // 最上面的搜索框：所有页里的设置都搜得到（打的字记着，重画时照旧）。
    let typed = FORM_TEXTS
        .lock()
        .expect("form lock")
        .get(&handle)
        .and_then(|t| t.get("__search").cloned())
        .unwrap_or_default();
    let search = field_look(nsh_core::element::input().h(px(m.input_height)))
        .default_value(typed)
        .placeholder(tr!("搜索设置").to_string())
        .auto_correct(false)
        .on_change(move |t: &str| {
            FORM_TEXTS
                .lock()
                .expect("form lock")
                .entry(handle)
                .or_default()
                .insert("__search".into(), t.to_owned());
            form_submit(handle, &format!("search:{t}"));
        });
    let mut col = view()
        .flex_col()
        .gap(px(2.0))
        .w(px(230.0))
        .flex_none()
        .px(px(8.0))
        .pt(px(12.0))
        .child(view().pb(px(6.0)).child(search));
    for (label, action, current) in pages {
        let icon = page_icon(&action);
        // 当前页是一颗淡强调色胶囊（照 AgentTerm）；行高 28、字 13 半粗。
        let mut b = view()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .h(px(28.0))
            .px(px(12.0))
            .rounded(px(m.sidebar_radius.max(14.0)))
            .hover(|s| s.bg(tok("hover")))
            .label(label.clone())
            .child(icons::icon(
                icon,
                14.0,
                if current { "accent" } else { "fg.secondary" },
            ))
            .child(
                text(label)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tok(if current {
                        "fg.primary"
                    } else {
                        "fg.secondary"
                    })),
            );
        if current {
            b = b.bg(tok("accent.soft"));
        }
        col = col.child(b.on_press(move |_: &()| form_submit(handle, &action)));
    }
    col.into_element()
}

/// 偏好设置顶上那一排页签：图标在上、字在下，选中的有底色（macOS 偏好设置的工具栏）。
fn prefs_toolbar(handle: u32, pages: Vec<(String, String, bool)>) -> AnyElement {
    let m = metrics();
    let mut row = view().flex_row().justify_center().gap(px(4.0)).pb(px(8.0));
    for (label, action, current) in pages {
        let icon = page_icon(&action);
        let mut b = view()
            .flex_col()
            .items_center()
            .gap(px(2.0))
            .px(px(10.0))
            .py(px(4.0))
            .min_w(px(64.0))
            .rounded(px(m.button_radius))
            .hover(|s| s.bg(tok("hover")))
            .label(label.clone())
            .child(icons::icon(
                icon,
                20.0,
                if current { "accent" } else { "fg.secondary" },
            ))
            .child(text(label).text_size(px(fs_small())));
        if current {
            b = b.bg(tok("selected"));
        }
        row = row.child(b.on_press(move |_: &()| form_submit(handle, &action)));
    }
    row.into_element()
}

/// Shift 是不是按着。macOS 上正在编辑的框不报按键，直接问系统；别处用按键事件里记下的。
fn shift_held(tracked: bool) -> bool {
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::{NSEvent, NSEventModifierFlags};
        tracked || NSEvent::modifierFlags_class().contains(NSEventModifierFlags::Shift)
    }
    #[cfg(not(target_os = "macos"))]
    tracked
}

/// 表单弹层：和新建 pane 的弹层同一个位置。输入框的文字存在 `FORM_TEXTS` 里，表单重画时找回。
fn form_popup(
    handle: u32,
    form: Form,
    picks: BTreeMap<String, String>,
    prefs: bool,
    stage: dialog::Stage,
) -> AnyElement {
    let page = !prefs && form.id.starts_with("page-");
    // 现代输入框（照 Warp / AgentTerm）：贴底的卡片、小标签、自动变高的输入区、底部工具栏。
    let shell = !prefs && form.id.starts_with("shell-");
    // 现代输入框离底边多远：贴边 0，浮起的 10。
    let composer_lift = match appearance::look().form.composer_style {
        berth_theme::form::ComposerStyle::Warp => 0.0,
        _ => 10.0,
    };
    // 现代输入框的模式：工具栏里画「终端 / Agent」切换，这一项本身不当一行画。
    // 没有这一项（远程窗口）：不给切。
    let mode = shell
        .then(|| {
            form.items.iter().find_map(|i| match i {
                FormItem::Choice { key, selected, .. } if key == crate::form::MODE_KEY => {
                    Some(selected == "agent")
                }
                _ => None,
            })
        })
        .flatten();
    let side_w = crate::nsh_view::sidebar_width(LAYOUTS.lock().expect("layout lock").get(&handle))
        .unwrap_or(0.0);
    // 设置页的分组跳转：组名、项数，和每组标题的 ref（点了滚过去）。
    let anchor_list = match prefs {
        true => controls::anchors(&form.items),
        false => Vec::new(),
    };
    let mut section_refs: Vec<nsh_core::element::ElementRef> = Vec::new();
    // 整页（欢迎页）：Esc 也算答过（焦点在分段、方块上时画布收不到 Esc）。
    if page {
        let options = nsh_core::element::KeyOptions {
            when: nsh_core::keymap::When::Always,
            over_focused: nsh_core::keymap::OverFocused::Always,
            ..Default::default()
        };
        nsh_core::element::on_key_with("escape", options, move |_| {
            form_submit(handle, crate::form::CANCEL)
        });
    }
    let left = crate::nsh_view::DEFAULT_SIDEBAR_PT - 12.0;
    let submit = form.submit.clone();
    let (submit_shift, change) = (form.submit_shift.clone(), form.change.clone());
    let look = appearance::look();
    let m = metrics();
    let kinds: Vec<crate::form::ButtonKind> =
        form.buttons.iter().map(|b| form.kind_of(b)).collect();
    // 对话框：圆角、阴影、内边距；Compose 框贴着底边、宽一些，其余在窗口上方居中。
    let panel = view()
        .flex_col()
        .gap(px(10.0))
        .px(px(16.0))
        .py(px(14.0))
        .rounded(px(m.card_radius))
        .shadow_lg()
        .border(px(1.0))
        .border_color(tok("stroke.subtle"))
        .bg(tok("bg.overlay"))
        .text_color(tok("fg.primary"))
        .text_size(px(look.form.ui_font_size));
    let panel = match (prefs, form.bottom) {
        // 设置窗口：铺满窗口，不是浮着的卡片。
        (true, _) => view()
            .flex_col()
            .gap(px(10.0))
            .px(px(0.0))
            .pt(px(0.0))
            .pb(px(0.0))
            .w_full()
            .h_full()
            .text_color(tok("fg.primary"))
            .text_size(px(look.form.ui_font_size)),
        // 现代输入框：照风格——贴边一条线（默认）、浮起卡片、描边、投影、无框。
        (false, true) if shell => {
            use berth_theme::form::ComposerStyle;
            // 贴边：整条贴着底边，和终端区连成一片、顶上一条分割线；别的离边 12 点浮着。
            let gap = match look.form.composer_style {
                ComposerStyle::Warp => 0.0,
                _ => 12.0,
            };
            let (l, r) = match look.form.sidebar_side {
                berth_theme::form::SidebarSide::Right => (gap, side_w + gap),
                berth_theme::form::SidebarSide::Left => (side_w + gap, gap),
            };
            let lift = composer_lift;
            let card = panel
                .absolute()
                .left(px(l))
                .right(px(r))
                .bottom(px(lift))
                .gap(px(0.0))
                .px(px(0.0))
                .py(px(0.0))
                // 和终端同底色（bg.overlay 在浅色配色里偏灰）。
                .bg(|| AdaptiveColor::from(appearance::term_bg()));
            match look.form.composer_style {
                // 只留顶上一条分割线：底板默认的圆角、四边的边、阴影都去掉。
                ComposerStyle::Warp => card
                    .rounded(px(0.0))
                    .border(px(0.0))
                    .border_t(px(0.5))
                    .border_color(tok("stroke.subtle"))
                    .shadow_none(),
                ComposerStyle::Card => card
                    .rounded(px(look.form.radii().2.max(12.0)))
                    .border(px(0.5))
                    .border_color(tok("stroke.strong"))
                    .shadow_sm(),
                ComposerStyle::Outline => card
                    .rounded(px(look.form.radii().2.max(12.0)))
                    .border(px(0.5))
                    .border_color(tok("stroke.strong")),
                ComposerStyle::Shadow => {
                    card.rounded(px(look.form.radii().2.max(12.0))).shadow_md()
                }
                ComposerStyle::Bare => card.rounded(px(look.form.radii().2.max(12.0))),
            }
        }
        (false, true) => panel
            .absolute()
            .left(px(left))
            .right(px(12.0))
            .bottom(px(12.0)),
        (false, false) => dialog::card().w(px(dialog::width_for(&form.items))),
    };
    // 有多行输入框的才收文件；拖到弹层的哪里都行。
    let area_ref = nsh_core::element::element_ref();
    if shell {
        COMPOSER_AREAS.with(|a| a.borrow_mut().insert(handle, area_ref));
    }
    let area = form.items.iter().find_map(|i| match i {
        FormItem::Area { key, paths, .. } => Some((key.clone(), *paths)),
        _ => None,
    });
    let panel = match area {
        Some((key, paths)) => panel.on_file_drop(move |e: &nsh_core::element::FileDropEvent| {
            let data = |f: &nsh_core::picker::PickedFile| (f.name.clone(), f.data.to_vec());
            let images = e.files.iter().map(data).collect();
            attach(handle, area_ref, &key, paths, &e.uris, images);
        }),
        None => panel,
    };
    // 项目多的（外观页）：中间那段能滚，对话框占窗口高度的 82%。
    let tall = prefs || form.items.len() > 12;
    let panel = if tall && !prefs {
        panel.h(relative(0.82))
    } else {
        panel
    };
    // 设置窗口：分页成了顶上的页签，标题在窗口的标题栏里。
    let pages: Vec<(String, String, bool)> = form
        .items
        .iter()
        .filter_map(|i| match i {
            FormItem::Pick {
                label,
                action,
                current,
            } if prefs && action.starts_with("page:") => {
                Some((label.clone(), action.clone(), *current))
            }
            _ => None,
        })
        .collect();
    // 设置窗口：三个平台都是左边一列页面、最上面搜索（设置重做 spec：照 Rex、Warp、Orca、cmux）。
    let side_nav = prefs;
    let nav = side_nav.then(|| prefs_nav(handle, pages.clone()));
    let head = match (prefs, side_nav) {
        (true, false) => panel.child(prefs_toolbar(handle, pages)),
        (true, true) => panel,
        (false, _) => panel.child({
            let t = text(form.title.clone())
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(15.0));
            // 弹层标题用风格的标题字体。
            match berth_theme::form::heading_family(&look.form, berth_theme::Os::current()) {
                f if f.is_empty() => t,
                f => t.font_family(f),
            }
        }),
    };
    // 设置窗口：每一节（灰字的小标题开头）是一个圆角的分组框。
    // 一组一张卡片（照 AgentTerm）：很淡的底、0.5pt 细线；装的是设置行时不留内边距（行自己有）。
    let group_box = |c: nsh_core::element::View, rows: bool| -> AnyElement {
        let c = match rows {
            true => c.gap(px(0.0)),
            false => c.px(px(12.0)).py(px(10.0)),
        };
        c.rounded(px(m.card_radius.max(14.0)))
            .bg(appearance::tok_alpha("fg.primary", 0.016))
            .border(px(0.5))
            .border_color(tok("stroke.subtle"))
            .into_element()
    };
    // 设置行：标签在左、控件在右、说明在下；第二行起上面一条左缩进的细线。
    let row_view =
        |label: String, help: String, tag: String, ctl: AnyElement, first: bool| -> AnyElement {
            let mut head = view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(text(label).font_weight(FontWeight::SEMIBOLD));
            if !tag.is_empty() {
                head = head.child(
                    view()
                        .px(px(6.0))
                        .rounded(px(99.0))
                        .border(px(0.5))
                        .border_color(tok("stroke.strong"))
                        .child(
                            text(tag)
                                .text_size(px(10.0))
                                .text_color(tok("fg.secondary")),
                        ),
                );
            }
            let head = head.child(view().flex_1().min_w(px(12.0))).child(ctl);
            let mut row = view()
                .flex_col()
                .gap(px(3.0))
                .ml(px(18.0))
                .pr(px(18.0))
                .py(px(11.0))
                .child(head);
            if !help.is_empty() {
                row = row.child(
                    view().max_w(px(430.0)).child(
                        text(help)
                            .text_size(px(11.5))
                            .text_color(tok("fg.secondary")),
                    ),
                );
            }
            if !first {
                row = row.border_t(px(0.5)).border_color(tok("stroke.subtle"));
            }
            row.into_element()
        };
    let mut card_rows = 0usize;
    let mut heading: Option<(String, String)> = None;
    let mut fail_row: Option<nsh_core::element::View> = None;
    // 现代输入框多高：按画了什么加起来（不靠排版回调：Linux 上它报的是整个窗口高）。
    let mut shell_h = 0.0f32;
    let mut outer = view().flex_col().gap(px(6.0));
    let mut in_col = 0usize;
    let native = cfg!(target_os = "macos");
    let mut last_text = String::new();
    // 现代输入框里各行紧挨着（行内自己有内边距；高度估算 `shell_h` 也不算间距）。
    let mut col = view().flex_col().gap(px(if shell { 0.0 } else { 10.0 }));
    // 键只在多行框有焦点时归弹层：点回终端之后，Esc、上下键、回车都是终端的。
    let typing = picks.get(FOCUS).is_some_and(|k| !k.is_empty());
    for (stroke, action) in form.keys.clone().into_iter().filter(|_| typing) {
        // 在输入框里也归弹层：比如候选开着时的上下键。输入法拼字时平台不把键交过来。
        let options = nsh_core::element::KeyOptions {
            when: nsh_core::keymap::When::Always,
            over_focused: nsh_core::keymap::OverFocused::Always,
            repeat: true,
            ..Default::default()
        };
        nsh_core::element::on_key_with(&stroke, options, move |_| form_submit(handle, &action));
    }
    // 只在这个表单第一次画出来时把焦点给第一个输入框。
    // 设置窗口里正在搜：焦点留在搜索框，别跳进结果里的输入框（先读完放开这把锁，不和下面的嵌套）。
    let searching = FORM_TEXTS
        .lock()
        .expect("form lock")
        .get(&handle)
        .is_some_and(|t| t.get("__search").is_some_and(|s| !s.is_empty()));
    let mut first_input = {
        let mut focused = FORM_FOCUSED.lock().expect("form lock");
        // 多行输入框自己记焦点（见 `FormItem::Area`）。
        let area = |i: &FormItem| matches!(i, FormItem::Area { .. });
        let first = focused.get(&handle) != Some(&form.id) && !searching;
        if !form.items.iter().any(area) {
            focused.insert(handle, form.id.clone());
        }
        first
    };
    // 设置行、节、页头：先摊成原来的几种条目（Task 2 再按卡片和行画）。
    let items: Vec<FormItem> = form
        .items
        .into_iter()
        .flat_map(|i| match i {
            // 设置窗口按卡片和行画（下面），不摊开。
            i @ (FormItem::Row { .. } | FormItem::Section(_) | FormItem::Heading { .. })
                if prefs || page =>
            {
                vec![i]
            }
            FormItem::Row {
                label,
                help,
                control,
                ..
            } => {
                let mut v = Vec::new();
                if !matches!(*control, FormItem::Toggle { .. } | FormItem::Input { .. }) {
                    v.push(FormItem::Text(label));
                }
                v.push(*control);
                if !help.is_empty() {
                    v.push(FormItem::Text(help));
                }
                v
            }
            FormItem::Section(t) => vec![FormItem::Muted(t)],
            FormItem::Heading { .. } => Vec::new(),
            other => vec![other],
        })
        .collect();
    // 设置行里的输入框、长下拉照原来的画法画进一个临时的行里，画完（RowEnd）再拼成一行。
    enum Work {
        Item(FormItem),
        RowEnd {
            label: String,
            help: String,
            tag: String,
        },
    }
    let mut queue: std::collections::VecDeque<Work> = items.into_iter().map(Work::Item).collect();
    let mut row_saved: Vec<nsh_core::element::View> = Vec::new();
    while let Some(work) = queue.pop_front() {
        let item = match work {
            Work::Item(i) => i,
            Work::RowEnd { label, help, tag } => {
                let ctl = std::mem::replace(&mut col, row_saved.pop().expect("row saved"));
                col = col.child(row_view(
                    label,
                    help,
                    tag,
                    ctl.into_element(),
                    card_rows == 0,
                ));
                card_rows += 1;
                in_col += 1;
                continue;
            }
        };
        let item = if prefs || page {
            match item {
                FormItem::Heading { title, summary } => {
                    heading = Some((title, summary));
                    continue;
                }
                FormItem::Section(t) => {
                    if in_col > 0 {
                        outer = outer.child(group_box(
                            std::mem::replace(&mut col, view().flex_col().gap(px(10.0))),
                            card_rows > 0,
                        ));
                        in_col = 0;
                        card_rows = 0;
                    }
                    let mut title = text(t)
                        .text_size(px(15.0))
                        .font_weight(FontWeight::SEMIBOLD);
                    let family =
                        berth_theme::form::heading_family(&look.form, berth_theme::Os::current());
                    if !family.is_empty() {
                        title = title.font_family(family);
                    }
                    let r = nsh_core::element::element_ref();
                    section_refs.push(r);
                    outer =
                        outer.child(view().pt(px(14.0)).pb(px(2.0)).element_ref(&r).child(title));
                    continue;
                }
                FormItem::Row {
                    label,
                    help,
                    tag,
                    control,
                } => {
                    let pick_to = |key: String| move |v: String| form_pick(handle, &key, v);
                    let ctl: Option<AnyElement> = match control.as_ref() {
                        FormItem::Toggle { key, on, .. } => {
                            let on = picks.get(key).map_or(*on, |v| v == "1");
                            let key = key.clone();
                            Some(controls::switch(on, &label, move |on| {
                                form_pick(handle, &key, if on { "1" } else { "0" }.to_string())
                            }))
                        }
                        FormItem::Choice {
                            key,
                            options,
                            selected,
                        } => {
                            let cur = picks.get(key).cloned().unwrap_or_else(|| selected.clone());
                            Some(match controls::use_segmented(options) {
                                true => controls::segmented(options, &cur, pick_to(key.clone())),
                                false => controls::tiles(options, &cur, pick_to(key.clone())),
                            })
                        }
                        FormItem::Select {
                            key,
                            options,
                            selected,
                        } if controls::use_tiles(options) => {
                            let cur = picks.get(key).cloned().unwrap_or_else(|| selected.clone());
                            Some(controls::tiles(options, &cur, pick_to(key.clone())))
                        }
                        _ => None,
                    };
                    match ctl {
                        Some(ctl) => {
                            col = col.child(row_view(label, help, tag, ctl, card_rows == 0));
                            card_rows += 1;
                            in_col += 1;
                        }
                        None => {
                            last_text = label.clone();
                            row_saved.push(std::mem::replace(
                                &mut col,
                                view()
                                    .flex_row()
                                    .items_center()
                                    .justify_end()
                                    .max_w(px(260.0)),
                            ));
                            queue.push_front(Work::RowEnd { label, help, tag });
                            queue.push_front(Work::Item(*control));
                        }
                    }
                    continue;
                }
                other => other,
            }
        } else {
            item
        };
        if prefs {
            match &item {
                FormItem::Pick { action, .. } if action.starts_with("page:") => continue,
                FormItem::Muted(s) => {
                    if in_col > 0 {
                        outer = outer.child(group_box(
                            std::mem::replace(&mut col, view().flex_col().gap(px(10.0))),
                            card_rows > 0,
                        ));
                        in_col = 0;
                        card_rows = 0;
                    }
                    // 一节的小标题：用风格的标题字体（圆润 Caprasimo、水墨宋体）。
                    let mut title = text(s.clone())
                        .text_size(px(fs_small()))
                        .text_color(tok("fg.secondary"));
                    let family =
                        berth_theme::form::heading_family(&look.form, berth_theme::Os::current());
                    if !family.is_empty() {
                        title = title.font_family(family);
                    }
                    outer = outer.child(view().pt(px(8.0)).px(px(4.0)).child(title));
                    continue;
                }
                _ => {}
            }
        }
        in_col += 1;
        // 分段控件、下拉自己没有说明：读屏用它前面那一行字。
        if let FormItem::Text(s) = &item {
            last_text = s.clone();
        }
        if shell && matches!(&item, FormItem::Choice { key, .. } if key == crate::form::MODE_KEY) {
            continue;
        }
        // 现代输入框：上一条失败的提示和它的操作排成一行（照 AgentTerm 的失败提示条）。
        if shell {
            match &item {
                FormItem::Danger(t) => {
                    shell_h += 32.0;
                    fail_row = Some(
                        view()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap(px(10.0))
                            .mx(px(10.0))
                            .mt(px(8.0))
                            .px(px(10.0))
                            .py(px(4.0))
                            .rounded(px(8.0))
                            .bg(appearance::tok_alpha("status.error", 0.07))
                            .child(icons::icon(icons::Icon::Warning, 12.0, "status.error"))
                            .child(
                                text(t.clone())
                                    .text_size(px(fs_small()))
                                    .text_color(tok("fg.secondary")),
                            ),
                    );
                    continue;
                }
                FormItem::Pick { label, action, .. }
                    if fail_row.is_some() && crate::form::in_fail_strip(action) =>
                {
                    let action = action.clone();
                    let link = text(label.clone())
                        .text_size(px(fs_small()))
                        .text_color(tok("accent"));
                    fail_row = fail_row.map(|r| {
                        r.child(
                            view()
                                .focusable(true)
                                .label(label.clone())
                                .child(link)
                                .on_press(move |_: &()| form_submit(handle, &action)),
                        )
                    });
                    continue;
                }
                _ => {
                    if let Some(r) = fail_row.take() {
                        col = col.child(r);
                    }
                }
            }
        }
        col = match item {
            // 上面已经摊开了。
            FormItem::Section(_) | FormItem::Row { .. } | FormItem::Heading { .. } => col,
            FormItem::Text(s) => col.child(text(s)),
            FormItem::Muted(s) => col.child(text(s).text_color(tok("fg.secondary"))),
            FormItem::Danger(s) => col.child(text(s).text_color(tok("status.error"))),
            // 设置行里的等宽字是快捷键：画成键帽（欢迎页的常用快捷键）。
            FormItem::Mono(s) if !row_saved.is_empty() => col.child(landing::keycap(&s)),
            FormItem::Mono(s) => col.child(
                text(s)
                    .font_family("monospace")
                    .text_size(px(10.0))
                    .line_height(px(10.0)),
            ),
            FormItem::Chips(chips) => {
                let mut row = view().flex_row().flex_wrap().gap(px(4.0));
                for (kind, label) in chips {
                    let glyph = match kind.as_str() {
                        "dir" => icons::Icon::Folder,
                        "branch" => icons::Icon::Branch,
                        _ => icons::Icon::Diff,
                    };
                    // 现代输入框的小标签能点：目录、分支弹菜单换一个，改动数打开审查（照 Warp）。
                    let action = format!("shell.chip:{kind}");
                    let tip = match kind.as_str() {
                        "dir" => tr!("换个目录"),
                        "branch" => tr!("换个分支"),
                        _ => tr!("看改动"),
                    };
                    let mut chip = view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .px(px(7.0))
                        .py(px(1.0))
                        .rounded(px(999.0))
                        .bg(tok("hover"))
                        .child(icons::icon(glyph, 11.0, "fg.secondary"))
                        .child(
                            text(label)
                                .text_size(px(fs_small()))
                                .text_color(tok("fg.secondary")),
                        );
                    if shell {
                        chip = chip
                            .hover(|s| s.bg(tok("selected")))
                            .transition_all()
                            .duration(lights::fade_ms())
                            .focusable(true)
                            .label(tip.to_string())
                            .tooltip(icons::tip(tip.to_string()))
                            .on_press(move |_: &()| form_submit(handle, &action));
                    }
                    row = row.child(chip);
                }
                col.child(match shell {
                    true => {
                        let cm = composer_metrics();
                        shell_h += cm.chips_pt + 22.0;
                        row.px(px(12.0)).pt(px(cm.chips_pt))
                    }
                    false => row,
                })
            }
            FormItem::Input {
                key,
                label,
                initial,
            } => {
                let stored = FORM_TEXTS
                    .lock()
                    .expect("form lock")
                    .get(&handle)
                    .and_then(|m| m.get(&key).cloned());
                let (k1, submit) = (key.clone(), submit.clone());
                let (submit_shift, change) = (submit_shift.clone(), change.clone());
                // 提交的事件不带修饰键：记着 Shift 是不是按着。
                let shift = std::rc::Rc::new(std::cell::Cell::new(false));
                let (down, up) = (shift.clone(), shift.clone());
                let keep = !change.is_empty();
                // Esc：macOS 上正在编辑的框只报 `key_press`，别处两种都可能报。只算一次。
                let gone = std::rc::Rc::new(std::cell::Cell::new(false));
                let cancel = move || {
                    if !gone.replace(true) {
                        form_submit(handle, CANCEL);
                    }
                };
                let pressed = cancel.clone();
                let blur_save = (prefs && !submit.is_empty()).then(|| submit.clone());
                // `secret-` 开头的（AI 页的 key）：打出来的字不显示。
                let field = field_look(
                    nsh_core::element::input()
                        .h(px(m.input_height))
                        .masked(key.starts_with(crate::form::SECRET_PREFIX)),
                )
                .on_blur(move |_: &()| {
                    // 设置窗口：离开输入框就存（不用回车）。
                    if let Some(a) = &blur_save {
                        form_submit(handle, a);
                    }
                })
                .default_value(stored.unwrap_or(initial))
                // 分支名、要找的文字：别把引号、连字符换成花样的。
                .auto_correct(false)
                .auto_focus(std::mem::take(&mut first_input))
                .on_change(move |t: &str| {
                    FORM_TEXTS
                        .lock()
                        .expect("form lock")
                        .entry(handle)
                        .or_default()
                        .insert(k1.clone(), t.to_owned());
                    if !change.is_empty() {
                        form_submit(handle, &change);
                    }
                })
                // 回车之后焦点留在框里：查找要一直按下去。
                .submit_behavior(match keep {
                    true => nsh_core::element::SubmitBehavior::Submit,
                    false => nsh_core::element::SubmitBehavior::BlurAndSubmit,
                })
                .on_submit(move |_: &str| {
                    let action = match shift_held(shift.get()) && !submit_shift.is_empty() {
                        true => &submit_shift,
                        false => &submit,
                    };
                    if !action.is_empty() {
                        form_submit(handle, action);
                    }
                })
                .on_key_press(move |key: &str| {
                    if key == "Escape" {
                        pressed();
                    }
                })
                .on_key_up(move |e: &nsh_core::keyboard::KeyEvent| {
                    up.set(e.modifiers.shift);
                })
                .on_key_down(move |e: &nsh_core::keyboard::KeyEvent| {
                    down.set(e.modifiers.shift);
                    if e.key.as_ref() == "Escape" {
                        cancel();
                    }
                });
                // 画在设置行里：行的左边已经有标签，框上方不再写一遍（读屏照样念到）。
                if !row_saved.is_empty() {
                    col.child(field.w(px(220.0)).label(label))
                } else {
                    // 字段的标签在框上方：10.5、灰色、离框 3pt（照 AgentTerm）。
                    col.child(
                        view()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                text(label)
                                    .text_size(px(10.5))
                                    .text_color(tok("fg.secondary")),
                            )
                            .child(field),
                    )
                }
            }
            FormItem::Area {
                key,
                initial,
                caret,
                paths,
            } => {
                // 每换一个新框都要焦点（翻了历史、插了路径、切了 pane）。
                let seen = format!("{}/{key}", form.id);
                let first = {
                    let mut focused = FORM_FOCUSED.lock().expect("form lock");
                    focused.insert(handle, seen.clone()) != Some(seen)
                };
                let note = move |key: String, value: String| {
                    let mut texts = FORM_TEXTS.lock().expect("form lock");
                    texts.entry(handle).or_default().insert(key, value);
                };
                let (on_text, on_caret) = (change.clone(), change.clone());
                let at = u32::try_from(caret).unwrap_or(u32::MAX);
                if first {
                    note(CARET.into(), caret.to_string());
                    note(key.clone(), initial.clone());
                    COMPOSING.lock().expect("composing lock").remove(&handle);
                }
                let stored = FORM_TEXTS
                    .lock()
                    .expect("form lock")
                    .get(&handle)
                    .and_then(|m| m.get(&key).cloned());
                let k = key.clone();
                let (gained, lost, pasted) = (key.clone(), key.clone(), key.clone());
                // 现代输入框：不要框，等宽字，按行数长高（1–8 行）。
                let lines = stored
                    .as_deref()
                    .unwrap_or(&initial)
                    .split('\n')
                    .count()
                    .clamp(1, 8) as f32;
                let cm = composer_metrics();
                if shell {
                    shell_h += lines * cm.line + 2.0 * cm.area_py;
                }
                let base = match shell {
                    true => nsh_core::element::input()
                        .px(px(14.0))
                        .py(px(cm.area_py))
                        .font_family("monospace")
                        .text_size(px(cm.font))
                        .text_color(tok("fg.primary")),
                    false => field_look(nsh_core::element::input().py(px(6.0))),
                };
                let field = base
                    .on_focus(move |_: &()| form_pick(handle, FOCUS, gained.clone()))
                    // 换框时新的可能先得到焦点：只收回自己的。
                    .on_blur(move |_: &()| {
                        let now = FORM_PICKS.lock().expect("form lock").get(&handle).cloned();
                        if now.is_some_and(|p| p.get(FOCUS) == Some(&lost)) {
                            form_pick(handle, FOCUS, String::new());
                        }
                    })
                    .key(key)
                    .multiline(true)
                    .submit_behavior(nsh_core::element::SubmitBehavior::Newline)
                    .auto_correct(false)
                    .default_value(stored.unwrap_or(initial))
                    .selected_range((at, at))
                    .auto_focus(first)
                    .h(px(if shell {
                        lines * cm.line + 2.0 * cm.area_py
                    } else {
                        140.0
                    }))
                    .element_ref(&area_ref)
                    .on_composition_change(move |c: &nsh_core::element::Composition| {
                        let mut all = COMPOSING.lock().expect("composing lock");
                        if c.composing {
                            all.entry(handle).or_default();
                        } else if let Some(held) = all.remove(&handle).filter(|h| !h.is_empty()) {
                            area_ref.insert_text(held);
                        }
                    })
                    // 由我们插：平台自己插什么因剪贴板而异（只有文件时会插整个路径）。
                    .paste_behavior(nsh_core::PasteBehavior::Report)
                    .on_paste(move |e: &nsh_core::PasteEvent| {
                        // 带着文字的（从表格、文档里复制的）只是贴文字，附带的图不要；
                        // 网页里复制的图带的是它的地址，要图。
                        let words = e.text.trim();
                        let address = words.contains("://") && !words.contains(char::is_whitespace);
                        let images = match words.is_empty() || address {
                            true => e.files.iter(),
                            false => [].iter(),
                        };
                        let images = images.map(|f| (f.name.clone(), f.data.clone())).collect();
                        if !attach(handle, area_ref, &pasted, paths, &e.uris, images) {
                            insert(handle, area_ref, e.text.clone());
                        }
                    })
                    .on_change(move |t: &str| {
                        note(k.clone(), t.to_owned());
                        form_submit(handle, &on_text);
                    })
                    .on_selection_change(move |s: &nsh_core::element::Selection| {
                        note(CARET.into(), s.end.to_string());
                        form_submit(handle, &on_caret);
                    });
                col.child(field)
            }
            FormItem::Pick {
                label,
                action,
                current,
            } => {
                if shell {
                    shell_h += m.sidebar_row.max(26.0);
                }
                // 选项行照侧栏的行样子（水滴：高 26 的胶囊，当前项是白胶囊）。
                let style = look.form.row_style;
                let (fill, radius) = sidebar_view::row_fill(style, current, m.sidebar_row);
                let mut row = view()
                    .min_h(px(m.sidebar_row))
                    .flex_row()
                    .items_center()
                    .px(px(10.0))
                    .rounded(px(radius))
                    .hover(|s| s.bg(tok("hover")))
                    .child(text(label));
                match (fill, current) {
                    (Some(bg), true) if style == berth_theme::form::RowStyle::Pill => {
                        row = row.bg(tok(bg)).shadow_xs();
                    }
                    (_, true) => row = row.bg(tok("selected")),
                    _ => {}
                }
                col.child(row.on_press(move |_: &()| form_submit(handle, &action)))
            }
            // macOS：开关、分段控件、下拉、滑块用 AppKit 自己的（原生风格 spec §3）。
            FormItem::Toggle { key, label, on } if native => {
                let on = picks.get(&key).map_or(on, |v| v == "1");
                let sw = nsh_core::element::native(NATIVE_SWITCH)
                    .focusable(true)
                    .prop("on", serde_json::json!(on))
                    .prop("label", serde_json::json!(label.clone()))
                    .prop("dark", serde_json::json!(look.dark))
                    .prop(
                        "accent",
                        serde_json::json!(look.ui.get("accent").map(|c| c >> 8)),
                    )
                    .on_native_event(move |e: &nsh_core::element::NativeEvent| {
                        if &*e.name == "change" {
                            let on = e.data["on"].as_bool().unwrap_or(false);
                            form_pick(handle, &key, if on { "1" } else { "0" }.to_string());
                        }
                    });
                col.child(labeled_row(label, sw.flex_none().into_element()))
            }
            FormItem::Choice {
                key,
                options,
                selected,
                // 选项少、字短的才用系统的分段控件（它不换行）；多了、长了还是自己画（会换行）。
            } if native
                && options.len() <= 6
                && options
                    .iter()
                    .map(|(_, t)| t.chars().count())
                    .sum::<usize>()
                    <= 36 =>
            {
                let current = picks.get(&key).cloned().unwrap_or(selected);
                let at = options.iter().position(|(v, _)| *v == current);
                let labels: Vec<String> = options.iter().map(|(_, t)| t.clone()).collect();
                let values: Vec<String> = options.into_iter().map(|(v, _)| v).collect();
                let seg = nsh_core::element::native(NATIVE_SEGMENTED)
                    .focusable(true)
                    .prop("label", serde_json::json!(last_text.clone()))
                    .prop("labels", serde_json::json!(labels))
                    .prop("selected", serde_json::json!(at.map_or(-1, |i| i as i64)))
                    .prop("dark", serde_json::json!(look.dark))
                    .prop(
                        "accent",
                        serde_json::json!(look.ui.get("accent").map(|c| c >> 8)),
                    )
                    .on_native_event(move |e: &nsh_core::element::NativeEvent| {
                        let i = e.data["index"].as_i64().unwrap_or(-1);
                        if let Some(v) = usize::try_from(i).ok().and_then(|i| values.get(i)) {
                            form_pick(handle, &key, v.clone());
                        }
                    });
                col.child(view().flex_row().child(seg.flex_none()))
            }
            FormItem::Select {
                key,
                options,
                selected,
            } if native => {
                let current = picks.get(&key).cloned().unwrap_or(selected);
                let mut at = options.iter().position(|(v, _)| *v == current);
                let mut titles: Vec<String> = options.iter().map(|(_, t)| t.clone()).collect();
                let mut values: Vec<String> = options.into_iter().map(|(v, _)| v).collect();
                // 配置里写的值不在选项里：照样列出来、选着它（不显示空白）。
                if at.is_none() && !current.is_empty() {
                    titles.insert(0, current.clone());
                    values.insert(0, current.clone());
                    at = Some(0);
                }
                let pop = nsh_core::element::native(NATIVE_POPUP)
                    .focusable(true)
                    .prop("label", serde_json::json!(last_text.clone()))
                    .prop("items", serde_json::json!(titles))
                    .prop("selected", serde_json::json!(at.map_or(-1, |i| i as i64)))
                    .prop("dark", serde_json::json!(look.dark))
                    .prop(
                        "accent",
                        serde_json::json!(look.ui.get("accent").map(|c| c >> 8)),
                    )
                    .on_native_event(move |e: &nsh_core::element::NativeEvent| {
                        let i = e.data["index"].as_i64().unwrap_or(-1);
                        if let Some(v) = usize::try_from(i).ok().and_then(|i| values.get(i)) {
                            form_pick(handle, &key, v.clone());
                        }
                    });
                col.child(view().flex_row().child(pop.flex_none()))
            }
            FormItem::Slider {
                key,
                label,
                min,
                max,
                step,
                value,
            } if native => {
                let v = picks
                    .get(&key)
                    .and_then(|s| s.parse::<f64>().ok())
                    .unwrap_or(value)
                    .clamp(min, max);
                let slider = nsh_core::element::native(NATIVE_SLIDER)
                    .focusable(true)
                    .prop("label", serde_json::json!(label.clone()))
                    .prop("min", serde_json::json!(min))
                    .prop("max", serde_json::json!(max))
                    .prop("step", serde_json::json!(step))
                    .prop("value", serde_json::json!(v))
                    .prop("dark", serde_json::json!(look.dark))
                    .prop(
                        "accent",
                        serde_json::json!(look.ui.get("accent").map(|c| c >> 8)),
                    )
                    .on_native_event(move |e: &nsh_core::element::NativeEvent| {
                        let x = e.data["value"].as_f64().unwrap_or(min);
                        // 控件已经照步长取过整。
                        form_pick(handle, &key, crate::form::number(x.clamp(min, max)));
                    });
                col.child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(view().flex_1().child(text(label)))
                        .child(slider.flex_none())
                        .child(
                            view().w(px(40.0)).child(
                                text(crate::form::number(v)).text_color(tok("fg.secondary")),
                            ),
                        ),
                )
            }
            FormItem::Toggle { key, label, on } => {
                let on = picks.get(&key).map_or(on, |v| v == "1");
                // 系统风格的开关：胶囊轨道、圆点滑块，开着是强调色（spec §5.9）。
                // 行为（键盘的空格 / 回车、读屏的开关角色）交给 nsh-base 的 Switch，样子自己画。
                // 尺寸照平台（macOS 小号 NSSwitch、Windows 11、libadwaita 的比例）。
                let knob = m.switch_h - 4.0;
                let thumb = view()
                    .w(px(knob))
                    .h(px(knob))
                    .rounded(px(knob / 2.0))
                    .bg(tok("fg.on_accent"))
                    .shadow_sm();
                let track = view()
                    .w(px(m.switch_w))
                    .h(px(m.switch_h))
                    .flex_none()
                    .flex_row()
                    .items_center()
                    .px(px(2.0))
                    .rounded(px(m.switch_h / 2.0))
                    .bg(tok(if on { "accent" } else { "stroke.strong" }));
                let track = match on {
                    true => track.justify_end(),
                    false => track.justify_start(),
                }
                .child(thumb);
                col.child(
                    nsh_base::switch()
                        .checked(on)
                        .accessibility_label(label.clone())
                        .on_change(move |next: &bool| {
                            form_pick(handle, &key, if *next { "1" } else { "0" }.to_string());
                        })
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(track)
                                .child(view().flex_1().child(text(label))),
                        ),
                )
            }
            FormItem::Slider {
                key,
                label,
                min,
                max,
                step,
                value,
            } => {
                let v = picks
                    .get(&key)
                    .and_then(|s| s.parse::<f64>().ok())
                    .unwrap_or(value)
                    .clamp(min, max);
                let k = key.clone();
                // 系统风格的滑块：细轨道、强调色的已选段、白色圆点；行为（拖动、方向键、读屏）交给 nsh-base。
                let slider = nsh_base::slider()
                    .min(min)
                    .max(max)
                    .step(step)
                    .value(Some(nsh_base::SliderValue::Single(v)))
                    .accessibility_label(label.clone())
                    .track_style(|s| s.w(px(180.0)).h(px(16.0)).justify_center())
                    .indicator_style(|s| s.h(px(4.0)).rounded(px(2.0)).bg(tok("stroke.strong")))
                    .range_style(|s| s.h(px(4.0)).rounded(px(2.0)).bg(tok("accent")))
                    .thumb_style(|s| {
                        s.size(px(14.0))
                            .rounded(px(7.0))
                            .bg(tok("fg.on_accent"))
                            .border(px(0.5))
                            .border_color(tok("stroke.strong"))
                    })
                    .on_change_end(move |sv: &nsh_base::SliderValue| {
                        if let nsh_base::SliderValue::Single(x) = sv {
                            form_pick(handle, &k, crate::form::number(*x));
                        }
                    });
                col.child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(view().flex_1().child(text(label)))
                        .child(slider)
                        .child(
                            view().w(px(40.0)).child(
                                text(crate::form::number(v)).text_color(tok("fg.secondary")),
                            ),
                        ),
                )
            }
            FormItem::Select {
                key,
                options,
                selected,
            } => {
                let current = picks.get(&key).cloned().unwrap_or(selected);
                let shown = options
                    .iter()
                    .find(|(v, _)| *v == current)
                    .map_or(current.clone(), |(_, t)| t.clone());
                // 下拉：一个带 ⌃⌄ 的按钮，点了弹出选项菜单（系统风格的弹出按钮）。
                col.child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .h(px(m.button_height))
                        .px(px(m.button_pad_x - 2.0))
                        .rounded(px(m.button_radius))
                        .bg(tok("bg.raised"))
                        .border(px(0.5))
                        .border_color(tok("stroke.strong"))
                        .shadow_sm()
                        .label(shown.clone())
                        .child(view().flex_1().child(text(shown)))
                        .child(text("⌃⌄").text_color(tok("fg.tertiary")))
                        .on_press(move |_: &()| {
                            let items = options
                                .iter()
                                .map(|(v, t)| {
                                    let (key, v) = (key.clone(), v.clone());
                                    nsh_core::element::desktop::MenuItem::new(t.clone())
                                        .checked(v == current)
                                        .on_select(move || form_pick(handle, &key, v.clone()))
                                })
                                .collect();
                            sidebar_view::popup(items);
                        }),
                )
            }
            FormItem::KeyRecorder {
                key,
                label,
                current,
            } => {
                let value = picks.get(&key).cloned().unwrap_or(current);
                let shown = match value.is_empty() {
                    true => tr!("默认").to_string(),
                    false => value,
                };
                let k = key.clone();
                // 点一下（拿到焦点）再按组合键。录的时候菜单先不占快捷键，按下的键才到得了这里。
                let field = view()
                    .w(px(180.0))
                    .h(px(m.input_height))
                    .justify_center()
                    .px(px(8.0))
                    .rounded(px(m.input_radius))
                    .bg(tok("bg.panel"))
                    .border(px(1.0))
                    .border_color(tok("stroke.strong"))
                    .focus(|s| s.border_color(tok("accent")))
                    .focusable(true)
                    .label(label.clone())
                    .on_focus(move |_: &()| sidebar_action(handle, SidebarAction::Recording(true)))
                    .on_blur(move |_: &()| sidebar_action(handle, SidebarAction::Recording(false)))
                    .on_key_down(move |e: &nsh_core::keyboard::KeyEvent| {
                        match key_record::record(&e.key, &e.modifiers) {
                            key_record::Recorded::Chord(c) => form_pick(handle, &k, c),
                            key_record::Recorded::Clear => form_pick(handle, &k, String::new()),
                            key_record::Recorded::Ignore => {}
                        }
                    })
                    .child(text(shown).font_family("monospace"));
                col.child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(view().flex_1().child(text(label)))
                        .child(field),
                )
            }
            FormItem::Choice {
                key,
                options,
                selected,
            } => {
                let current = picks.get(&key).cloned().unwrap_or(selected);
                // 分段按钮（系统风格）：一条凹槽，选中的那段浮起来。
                // 选中的样子照平台：macOS 浮起的一块、Windows 下面一道强调色、GNOME 高亮底。
                use berth_theme::metrics::SelectLook;
                let mut row = view()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(2.0))
                    .p(px(2.0))
                    .rounded(px(m.segmented_radius + 1.0))
                    .bg(tok("hover"));
                for (value, label) in options {
                    let key = key.clone();
                    let mut b = view()
                        .h(px(m.segmented_height - 4.0))
                        .justify_center()
                        .px(px(m.button_pad_x))
                        .rounded(px(m.segmented_radius))
                        .hover(|s| s.bg(tok("hover")))
                        .child(text(label));
                    if value == current {
                        b = match m.segmented_select {
                            SelectLook::Bar => b
                                .bg(tok("bg.raised"))
                                .border_b(px(2.0))
                                .border_color(tok("accent")),
                            SelectLook::Tint => b.bg(tok("selected")),
                            SelectLook::Raised | SelectLook::Accent => {
                                b.bg(tok("bg.raised")).shadow_sm()
                            }
                        }
                        .text_color(tok("fg.primary"));
                    }
                    row = row.child(b.on_press(move |_: &()| {
                        form_pick(handle, &key, value.clone());
                    }));
                }
                col.child(row)
            }
            FormItem::Swatches {
                key,
                options,
                selected,
                import,
            } => {
                let current = picks.get(&key).cloned().unwrap_or(selected);
                let mut grid = view().flex_row().flex_wrap().gap(px(8.0));
                for sw in options {
                    let key = key.clone();
                    let on = sw.value == current;
                    if let Some(l) = sw.layout {
                        let value = sw.value.clone();
                        grid = grid.child(
                            mini_window(&sw, l, on)
                                .on_press(move |_: &()| form_pick(handle, &key, value.clone())),
                        );
                        continue;
                    }
                    let tile = view()
                        .w(px(78.0))
                        .h(px(52.0))
                        .flex_col()
                        .justify_between()
                        .p(px(6.0))
                        .rounded(px(8.0))
                        .bg(rgb(sw.bg))
                        .border(px(2.0))
                        .border_color(if on {
                            tok("accent")
                        } else {
                            tok("stroke.subtle")
                        })
                        .child(
                            view().flex_row().justify_end().child(
                                view()
                                    .w(px(10.0))
                                    .h(px(10.0))
                                    .rounded(px(5.0))
                                    .bg(rgb(sw.accent)),
                            ),
                        )
                        .child(
                            text(sidebar_view::truncate_for_width(&sw.label, 11))
                                .text_size(px(fs_small()))
                                .text_color(rgb(sw.fg)),
                        )
                        .tooltip(icons::tip(sw.label.clone()));
                    let value = sw.value.clone();
                    grid = grid
                        .child(tile.on_press(move |_: &()| form_pick(handle, &key, value.clone())));
                }
                if !import.is_empty() {
                    grid = grid.child(
                        view()
                            .w(px(78.0))
                            .h(px(52.0))
                            .items_center()
                            .justify_center()
                            .rounded(px(8.0))
                            .border(px(1.0))
                            .border_color(tok("stroke.strong"))
                            .hover(|s| s.bg(tok("hover")))
                            .child(
                                text(import)
                                    .text_size(px(fs_small()))
                                    .text_color(tok("fg.secondary")),
                            )
                            .on_press(move |_: &()| pick_theme_file(handle)),
                    );
                }
                col.child(grid)
            }
            FormItem::ProviderRow {
                id,
                name,
                note,
                state,
                open,
                action,
            } => {
                // 一行：标记、名字、说明、状态点、展开箭头（展开时转 90°）。
                let dot = match state {
                    0 => "status.done",
                    1 => "status.waiting",
                    _ => "stroke.strong",
                };
                let chevron = view()
                    .flex_none()
                    .child(icons::icon(icons::Icon::ChevronRight, 12.0, "fg.tertiary"))
                    .rotate(deg(if open { 90.0 } else { 0.0 }))
                    .transition_all()
                    .duration(if appearance::motion_on() { 160.0 } else { 0.0 });
                let row = view()
                    .min_h(px(34.0))
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(8.0))
                    .rounded(px(8.0))
                    .hover(|s| s.bg(tok("hover")))
                    .when(open, |v| v.bg(tok("selected")))
                    .transition_all()
                    .duration(if appearance::motion_on() { 140.0 } else { 0.0 })
                    .label(name.clone())
                    .child(brand::mark(&id, 20.0))
                    .child(view().flex_1().child(text(name)))
                    .child(
                        text(note)
                            .text_size(px(fs_small()))
                            .text_color(tok("fg.secondary")),
                    )
                    .child(
                        view()
                            .w(px(7.0))
                            .h(px(7.0))
                            .rounded(px(4.0))
                            .bg(tok(dot))
                            .flex_none(),
                    )
                    .child(chevron)
                    .on_press(move |_: &()| form_submit(handle, &action));
                col.child(row)
            }
            FormItem::IconSelect {
                key,
                options,
                selected,
            } => {
                let current = picks.get(&key).cloned().unwrap_or(selected);
                let shown = options.iter().find(|o| o.value == current);
                let label = shown.map_or(current.clone(), |o| o.label.clone());
                let brand_id = shown.map(|o| o.brand.clone()).unwrap_or_default();
                let mut button = view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .h(px(m.button_height))
                    .px(px(m.button_pad_x - 2.0))
                    .rounded(px(m.button_radius))
                    .bg(tok("bg.raised"))
                    .border(px(0.5))
                    .border_color(tok("stroke.strong"))
                    .shadow_sm()
                    .label(label.clone());
                if !brand_id.is_empty() {
                    button = button.child(brand::mark(&brand_id, 16.0));
                }
                col.child(
                    button
                        .child(view().flex_1().child(text(label)))
                        .child(text("⌃⌄").text_color(tok("fg.tertiary")))
                        .on_press(move |_: &()| {
                            let items = options
                                .iter()
                                .map(|o| {
                                    let (key, v) = (key.clone(), o.value.clone());
                                    let mut item =
                                        nsh_core::element::desktop::MenuItem::new(o.label.clone())
                                            .checked(o.value == current)
                                            .disabled(!o.enabled);
                                    if !o.note.is_empty() {
                                        item = item.subtitle(o.note.clone());
                                    }
                                    item.on_select(move || form_pick(handle, &key, v.clone()))
                                })
                                .collect();
                            sidebar_view::popup(items);
                        }),
                )
            }
            FormItem::IconChips {
                key,
                options,
                selected,
            } => {
                let current: Vec<String> = picks
                    .get(&key)
                    .map(|v| {
                        v.split('|')
                            .filter(|s| !s.is_empty())
                            .map(String::from)
                            .collect()
                    })
                    .unwrap_or(selected);
                let mut wrap = view().flex_row().flex_wrap().gap(px(6.0));
                for o in options {
                    let on = current.contains(&o.value);
                    let mut next = current.clone();
                    match on {
                        true => next.retain(|v| v != &o.value),
                        false => next.push(o.value.clone()),
                    }
                    let key = key.clone();
                    let mut chip = view()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .h(px(26.0))
                        .px(px(8.0))
                        .rounded(px(13.0))
                        .border(px(0.5))
                        .border_color(tok(if on { "accent" } else { "stroke.strong" }))
                        .when(on, |v| v.bg(tok("selected")))
                        .transition_all()
                        .duration(if appearance::motion_on() { 140.0 } else { 0.0 })
                        .label(o.label.clone())
                        .child(brand::mark(&o.brand, 14.0))
                        .child(text(o.label.clone()).text_size(px(fs_small())));
                    if o.enabled {
                        chip = chip
                            .hover(|s| s.bg(tok("hover")))
                            .on_press(move |_: &()| form_pick(handle, &key, next.join("|")));
                    } else {
                        chip = chip.opacity(0.45).tooltip(icons::tip(o.note.clone()));
                    }
                    wrap = wrap.child(chip);
                }
                col.child(wrap)
            }
            FormItem::Buttons(list) => {
                let mut row = view().flex_row().flex_wrap().gap(px(8.0)).pl(px(38.0));
                for b in list {
                    let kind = match b.danger {
                        true => crate::form::ButtonKind::Danger,
                        false => crate::form::ButtonKind::Secondary,
                    };
                    let action = b.action.clone();
                    row = row.child(dialog::button(&b.label, kind, b.enabled, None, move || {
                        form_submit(handle, &action)
                    }));
                }
                col.child(row)
            }
        };
    }
    if prefs || page {
        if in_col > 0 {
            outer = outer.child(group_box(col, card_rows > 0));
        }
        col = outer;
    }
    if let Some(r) = fail_row.take() {
        col = col.child(r);
    }
    if shell {
        // 工具栏（按钮高 + 上下内边距），加上离底边的距离、再空 6 点。
        let cm = composer_metrics();
        set_composer_inset(
            handle,
            shell_h
                + cm.tool_h.max(cm.send)
                + 2.0 * cm.bar_py
                + 1.0
                + if composer_lift > 0.0 {
                    composer_lift + 6.0
                } else {
                    0.0
                },
        );
        col = col.child(composer_bar(
            handle,
            area_ref,
            form.status.clone(),
            mode,
            typing,
        ));
    } else if let Some((status, is_error)) = form.status {
        col = col.child(text(status).text_color(if is_error {
            tok("status.error")
        } else {
            tok("fg.secondary")
        }));
    }
    let mut buttons = view()
        .flex_row()
        .flex_wrap()
        .justify_end()
        .gap(px(8.0))
        .pt(px(4.0));
    let mut all_buttons: Vec<_> = form.buttons.into_iter().zip(kinds).collect();
    // 整页：除了最后两个，前面的按钮画成常用操作块。
    let page_tiles: Vec<_> = match page {
        true => {
            let n = all_buttons.len().saturating_sub(2);
            all_buttons.drain(..n).collect()
        }
        false => Vec::new(),
    };
    for (b, kind) in all_buttons {
        use crate::form::ButtonKind;
        // 设置窗口改了就存：没有「取消 / 保存」（Esc、关窗口照旧）。
        if prefs && (b.action == CANCEL || b.action == form.submit) {
            continue;
        }
        // 设置窗口在 macOS 上仍用 AppKit 的按钮；弹窗自己画（设计基础 spec §4）。
        if native && prefs {
            let action = b.action.clone();
            let kind = match kind {
                ButtonKind::Primary => "primary",
                ButtonKind::Danger => "danger",
                ButtonKind::Secondary => "secondary",
            };
            buttons = buttons.child(
                nsh_core::element::native(NATIVE_BUTTON)
                    .focusable(true)
                    .prop("title", serde_json::json!(b.label.clone()))
                    .prop("kind", serde_json::json!(kind))
                    .prop("enabled", serde_json::json!(b.enabled))
                    .prop("dark", serde_json::json!(look.dark))
                    .prop(
                        "accent",
                        serde_json::json!(look.ui.get("accent").map(|c| c >> 8)),
                    )
                    .label(b.label.clone())
                    .on_native_event(move |_: &nsh_core::element::NativeEvent| {
                        form_submit(handle, &action)
                    })
                    .flex_none(),
            );
            continue;
        }
        let action = b.action.clone();
        buttons = buttons.child(dialog::button(&b.label, kind, b.enabled, None, move || {
            form_submit(handle, &action)
        }));
    }
    // 欢迎页这样的整页（表单 id 以 `page-` 开头）：铺在内容区（左边让开侧栏），不进弹窗框。
    if page {
        let side =
            crate::nsh_view::sidebar_width(LAYOUTS.lock().expect("layout lock").get(&handle))
                .unwrap_or(0.0);
        // 侧栏在右边：让开右边。
        let (pl, pr) = match look.form.sidebar_side {
            berth_theme::form::SidebarSide::Right => (0.0, side),
            berth_theme::form::SidebarSide::Left => (side, 0.0),
        };
        let (title, summary) = heading.clone().unwrap_or_default();
        let mark = view()
            .w(px(64.0))
            .h(px(64.0))
            .rounded(px(18.0))
            .bg_linear_to_b()
            .gradient_from(tok("accent"))
            .gradient_to(tok("accent2"))
            .shadow_md()
            .flex_row()
            .items_center()
            .justify_center()
            .child(icons::icon(icons::Icon::Berth, 38.0, "fg.on_accent"));
        let mut quick = view()
            .flex_row()
            .flex_wrap()
            .justify_center()
            .gap(px(10.0))
            .mt(px(26.0));
        for (i, (b, _)) in page_tiles.into_iter().enumerate() {
            let action = b.action.clone();
            let first = i == 0;
            let tile = view()
                .w(px(200.0))
                .min_h(px(48.0))
                .px(px(14.0))
                .flex_row()
                .items_center()
                .rounded(px(m.card_radius.max(14.0)))
                .bg(if first {
                    tok("accent")
                } else {
                    appearance::tok_alpha("fg.primary", 0.016)
                })
                .border(px(0.5))
                .border_color(tok("stroke.subtle"))
                .focusable(true)
                .label(b.label.clone())
                .hover(|s| s.opacity(0.9))
                .child(
                    text(b.label.clone())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tok(if first { "fg.on_accent" } else { "fg.primary" })),
                );
            quick = quick.child(tile.on_press(move |_: &()| form_submit(handle, &action)));
        }
        let body = view()
            .w(px(640.0))
            .max_w(relative(0.92))
            .flex_col()
            .items_center()
            .child(mark)
            .child(
                view().mt(px(16.0)).child(
                    text(title)
                        .text_size(px(24.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .letter_spacing(px(-0.3)),
                ),
            )
            .child(
                view()
                    .mt(px(2.0))
                    .child(text(summary).text_color(tok("fg.secondary"))),
            )
            .child(quick)
            .child(view().w_full().mt(px(16.0)).child(col))
            .child(view().w_full().mt(px(12.0)).child(buttons));
        return overlay()
            .left(px(pl))
            .right(px(pr))
            .top_0()
            .bottom_0()
            .bg(|| AdaptiveColor::from(appearance::term_bg()))
            .text_color(tok("fg.primary"))
            .text_size(px(look.form.ui_font_size))
            .child(
                scroll().w_full().h_full().child(
                    view()
                        .w_full()
                        .flex_col()
                        .items_center()
                        .pt(px(64.0))
                        .pb(px(40.0))
                        .child(body),
                ),
            )
            // 盖住了标题栏那一条：顶上留一条能拖动窗口的（侧栏收起时没别处可拖）。
            .child(
                view()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(36.0))
                    .window_drag(true),
            )
            .into_element();
    }
    let dialog = match (nav, tall) {
        // 设置窗口（照 AgentTerm）：导航 | 1pt 细线 | 页面（页头：页名、概要，原来底部的按钮挪到右上）。
        (Some(nav), _) => {
            let page = match heading {
                Some((title, summary)) => view()
                    .flex_1()
                    .flex_col()
                    .min_w(px(0.0))
                    .child(
                        view()
                            .flex_col()
                            .gap(px(2.0))
                            .px(px(35.0))
                            .pt(px(18.0))
                            .pb(px(10.0))
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(12.0))
                                    .child(
                                        text(title)
                                            .text_size(px(24.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .letter_spacing(px(-0.3)),
                                    )
                                    .child(view().flex_1())
                                    .child(buttons),
                            )
                            .child(
                                text(summary)
                                    .text_size(px(11.0))
                                    .text_color(tok("fg.secondary")),
                            )
                            .child(anchor_row(&anchor_list, &section_refs)),
                    )
                    .child(
                        scroll()
                            .flex_1()
                            .child(view().px(px(35.0)).pb(px(30.0)).max_w(px(830.0)).child(col)),
                    ),
                // 没有页头的页（外观页）：照原来的边距。
                None => view()
                    .flex_1()
                    .flex_col()
                    .gap(px(10.0))
                    .px(px(20.0))
                    .pt(px(10.0))
                    .pb(px(14.0))
                    .child(scroll().flex_1().child(col))
                    .child(buttons),
            };
            head.flex_row()
                .gap(px(0.0))
                .child(nav)
                .child(view().w(px(1.0)).h_full().bg(tok("stroke.subtle")))
                .child(page)
        }
        (None, true) => head.child(scroll().flex_1().child(col)).child(buttons),
        (None, false) => head.child(col).child(buttons),
    };
    // 设置窗口：铺满整个窗口（不是浮层里的小卡片，不然中间能滚的那段没有高度）。
    if prefs {
        return overlay()
            .left_0()
            .right_0()
            .top(px(metrics().title_area))
            .bottom_0()
            .flex_col()
            .child(dialog.flex_1())
            .into_element();
    }
    match form.bottom {
        // 覆盖层自己没有大小：不铺满的话，贴底的输入框会贴到窗口顶上、画面外面。铺满但不挡点击。
        true => overlay()
            .left_0()
            .right_0()
            .top_0()
            .bottom_0()
            .pointer_events(nsh_core::PointerEvents::BoxNone)
            .child(dialog)
            .into_element(),
        // 覆盖层本身横着铺满窗口（它是固定定位的盒子，自己没有宽度：里面再套一层 left/right 0 是零宽，
        // 对话框会以窗口左边为中心、一半在窗口外面）。
        // macOS：像 sheet 一样贴着标题栏下面出来；别处离顶上留一点（dialog::frame 管位置和动画）。
        false => dialog::frame(dialog, stage),
    }
}

/// 侧栏一整列（窗口布局改版 spec §4）：标题行、侧栏里的标签、分组列表，底栏（搜索与图标）。
/// 标题行平时收在顶上：标题行、标签、列表一起往上移；鼠标到顶上一起滑下来（只动 transform）。
fn sidebar_column(
    handle: u32,
    width: f32,
    state: Signal<View>,
    hover: lights::HoverCtl,
    query: Signal<String>,
    _hidden_title: bool,
    lights_on: bool,
) -> AnyElement {
    use hover::HoverIn;
    let shift = sidebar_view::title_shift(sidebar_view::title_row_height());
    let h = hover.state;
    let corner = move || h.get().corner;
    let slide = if appearance::motion_on() { 180.0 } else { 0.0 };
    // 往下多长出 shift：收上去时底下不空一截；滑下来时多出的那截被裁掉。
    let content = view()
        .absolute()
        .left(px(0.0))
        .right(px(0.0))
        .top(px(0.0))
        .bottom(px(-shift))
        .flex_col()
        .translate_y(move || px(if corner() { 0.0 } else { -shift }))
        .transition_transform()
        .duration(slide)
        .ease_out()
        // 系统标题栏时也画这一行（收起、新建的按钮只在这里；系统的窗口按钮不在这一行上，没有红绿灯）。
        .child(sidebar_view::sidebar_title(
            handle,
            hover.clone(),
            lights_on,
        ))
        .child(dynamic(move || {
            // 标签放在侧栏里：竖排在侧栏顶部（界面重做 spec §5.2 tabs.place = sidebar）。
            let v = state.get();
            let Some(h) = v.headers.get(&handle) else {
                return view().into_element();
            };
            let form = appearance::look().form.clone();
            if !sidebar_view::tab_placement(&form, h.tabs.len()).2 {
                return view().into_element();
            }
            view()
                .flex_none()
                .pb(px(6.0))
                .child(sidebar_view::tab_strip(
                    handle,
                    &h.tabs,
                    &h.active_tab,
                    sidebar_view::TabsLayout::Column,
                ))
                .into_element()
        }))
        .child(view().flex_1().min_h(px(0.0)).child(dynamic(move || {
            let v = state.get();
            // 主窗口才写状态文字。
            let status = match handle {
                0 => v.status.clone(),
                _ => String::new(),
            };
            let q = query.get();
            let sb = v.sidebars.get(&handle).cloned().map(|mut sb| {
                sb.entries = sidebar_view::filter_rows(&sb.entries, &q);
                sb
            });
            sidebar_view::sidebar_view(handle, width, status, sb)
        })));
    // 收着时顶上那一条：能拖窗口，鼠标进来就让标题行滑下来；滑下来后让给标题行自己。
    let (enter, leave) = (hover.clone(), hover.clone());
    let strip = view()
        .absolute()
        .left(px(0.0))
        .right(px(0.0))
        .top(px(0.0))
        .h(px(sidebar_view::REST_TOP))
        .window_drag(true)
        .pointer_events(move || {
            if corner() {
                nsh_core::PointerEvents::None
            } else {
                nsh_core::PointerEvents::Auto
            }
        })
        .on_mouse_enter(move |_: &MouseEvent| enter.feed(HoverIn::EnterCorner))
        .on_mouse_leave(move |_: &MouseEvent| leave.feed(HoverIn::LeaveCorner));
    let inbox = computed(move || {
        state
            .get()
            .sidebars
            .get(&handle)
            .map(|s| (s.inbox_title.clone(), s.inbox_unread))
            .unwrap_or_default()
    });
    view()
        .w(px(width))
        .h_full()
        .flex_col()
        .bg(|| AdaptiveColor::from(sidebar_view::sidebar_bg()))
        .child(
            view()
                .relative()
                .flex_1()
                .min_h(px(0.0))
                .overflow_hidden()
                .child(content)
                .child(strip),
        )
        .child(sidebar_view::sidebar_footer(
            handle,
            move || inbox.get(),
            query,
            Some(hover),
        ))
        .into_element()
}

fn window_body(
    state: Signal<View>,
    layouts: Signal<Layouts>,
    review: ReviewSignals,
    handle: u32,
) -> AnyElement {
    // 结构（铺满还是浮起、侧栏在哪边）在开窗口时定；颜色、圆角、间距跟着外观实时变。
    let form = OPEN_FORM
        .lock()
        .expect("form lock")
        .clone()
        .unwrap_or_else(|| appearance::look().form.clone());
    let floating = form.panels == berth_theme::form::Panels::Floating;
    // 顶栏多宽：窄了把右边的按钮收进「…」。
    let header_width = signal(1200.0_f32);
    let hidden_title =
        *TITLE_BAR.lock().expect("title bar lock") != berth_theme::form::TitleBar::System;
    let hover = lights::HoverCtl::new(handle);
    let query = signal(String::new());
    let sidebar_left = form.sidebar_side == berth_theme::form::SidebarSide::Left;
    let lights_on = lights::app_lights(hidden_title, sidebar_left);
    let sidebar_w = computed(move || crate::nsh_view::sidebar_width(layouts.get().get(&handle)));
    HOVERS.with(|m| m.borrow_mut().insert(handle, hover.clone()));
    let sidebar = {
        let hover = hover.clone();
        dynamic(move || match sidebar_w.get() {
            Some(w) => {
                // 侧栏固定展开了（⌘B 也算）：浮出、角上的状态清掉，下次收起从头来。不在画的时候改信号。
                let reset = hover.clone();
                set_timeout(std::time::Duration::ZERO, move || {
                    reset.feed(hover::HoverIn::Toggle)
                });
                sidebar_column(
                    handle,
                    w,
                    state,
                    hover.clone(),
                    query,
                    hidden_title,
                    lights_on,
                )
            }
            None => view().into_element(),
        })
    };
    // 只看这个窗口的：别的窗口换文件不重建这里（滚动位置不丢）。
    let file_gen = computed(move || review.files.get().get(&handle).copied().unwrap_or(0));
    let content = view()
        .flex_1()
        .flex_col()
        .relative()
        .min_w(px(0.0))
        // 窗口里画的菜单栏：Linux 上系统不显示应用菜单，总是画；Windows 隐藏了标题栏时画（spec §5.9）。
        .child(dynamic(menu_bar_row))
        .child(dynamic(move || {
            let v = state.get();
            let open = rail_of(handle).map(|r| r.panel);
            sidebar_view::pane_header(
                handle,
                v.headers.get(&handle).cloned(),
                header_width,
                rail_view::rail_icons(handle, open),
                sidebar_w.get().is_some(),
            )
        }))
        .child({
            // 分屏区：分屏、盖在上面的文件标签与审查。右栏开关时要重建（放进能拖的两栏里）。
            let area = move || {
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .relative()
                    .child(dynamic(move || match layouts.get().get(&handle) {
                        Some(l) => tree(handle, &l.tree, Vec::new(), review.chats, true),
                        None => text("starting…").into_element(),
                    }))
                    // 当前标签是文件：同样盖在上面。
                    .child(dynamic(move || {
                        file_gen.get();
                        match file_of(handle) {
                            Some(f) => view()
                                .absolute()
                                .top(px(0.0))
                                .left(px(0.0))
                                .right(px(0.0))
                                .bottom(px(0.0))
                                .flex_col()
                                .bg(tok("bg.panel"))
                                .child(file_view(handle, f))
                                .into_element(),
                            None => view().into_element(),
                        }
                    }))
                    // 当前标签是改动：盖在分屏上面（画布留着，切回来不用重建）。
                    .child(dynamic(move || {
                        if !review.file_lists.get().contains_key(&handle) {
                            return view().into_element();
                        }
                        view()
                            .absolute()
                            .top(px(0.0))
                            .left(px(0.0))
                            .right(px(0.0))
                            .bottom(px(0.0))
                            .flex_col()
                            .child(review_view(handle, review))
                            .into_element()
                    }))
                    .into_element()
            };
            // 只在右栏开 / 关时重建（右栏里的内容刷新不动分屏）。
            let rail_open =
                computed(move || rail_of(handle).is_some() && appearance::look().form.rail_enabled);
            view()
                .flex_1()
                .flex_row()
                .min_h(px(0.0))
                .child(dynamic(move || {
                    if !rail_open.get() {
                        return area();
                    }
                    // 右栏开着：和分屏放进能拖的两栏里，拖分隔线改宽度（记住）。
                    let width = rail_width();
                    h_resizable()
                        .handle_class(format!("w-px bg-[{}]", hex("stroke.subtle")))
                        .on_resize(move |sizes: &Vec<Points>| {
                            if let Some(w) = sizes.get(1) {
                                set_rail_width(w.0);
                                sidebar_action(
                                    handle,
                                    SidebarAction::RailResize(w.0.round() as u32),
                                );
                            }
                        })
                        .flex_1()
                        .child(resizable_panel().child(area()))
                        .child(resizable_panel().size(px(width)).child(dynamic(
                            move || match rail_of(handle) {
                                Some(d) => rail_view::rail_panel(handle, &d),
                                None => view().into_element(),
                            },
                        )))
                        .into_element()
                }))
        });
    let (sidebar, content) = if floating {
        // 浮起：两张卡片，圆角、阴影，卡片之间、卡片与窗口边缘之间留缝。
        let card = |v: nsh_core::element::View, bg: &'static str| {
            v.rounded(|| px(appearance::look().form.radii().1))
                .overflow_hidden()
                .bg(move || AdaptiveColor::from(tok(bg)))
                .border(px(1.0))
                .border_color(|| AdaptiveColor::from(tok("stroke.subtle")))
                .shadow_md()
        };
        (
            card(view().flex_none().child(sidebar), "bg.sidebar").into_element(),
            card(content.p(|| px(appearance::look().form.border)), "bg.panel").into_element(),
        )
    } else {
        (
            view()
                .flex_none()
                .border_r(px(match form.separators {
                    berth_theme::form::Separators::Hairline => 1.0,
                    berth_theme::form::Separators::Rule => 2.0,
                    berth_theme::form::Separators::None => 0.0,
                }))
                .border_color(|| match appearance::look().form.separators {
                    berth_theme::form::Separators::Rule => AdaptiveColor::from(tok("fg.primary")),
                    _ => AdaptiveColor::from(tok("stroke.subtle")),
                })
                // 有系统材质时这一列不垫底色（侧栏自己半透明地画，透出毛玻璃）；内容区照旧不透明。
                .bg(|| match appearance::material() {
                    true => AdaptiveColor::from(appearance::tok_alpha("bg.sidebar", 0.0)),
                    false => AdaptiveColor::from(tok("bg.panel")),
                })
                .child(sidebar)
                .into_element(),
            content
                .bg(|| AdaptiveColor::from(tok("bg.panel")))
                .into_element(),
        )
    };
    // 鼠标直接从标题行、浮出的侧栏移出窗口时，它们不一定收到离开：窗口这一层也收一次。
    let (gone_a, gone_b) = (hover.clone(), hover.clone());
    let mut root = view()
        .flex_1()
        .relative()
        .on_mouse_leave(move |_: &MouseEvent| {
            gone_a.feed(hover::HoverIn::LeaveCorner);
            gone_b.feed(hover::HoverIn::LeaveSide);
        })
        // 闭包：换主题时跟着变（根视图本身不重建）。
        .text_color(|| AdaptiveColor::from(tok("fg.primary")));
    // 浮起、或风格要透明面（水墨）：窗口底下垫背景层（渐变、晕染、图片）。
    let layered = floating || form.surface_opacity < 1.0;
    root = if layered {
        root.bg(|| AdaptiveColor::from(tok("bg.window")))
            .child(dynamic(|| {
                view()
                    .absolute()
                    .top(px(0.0))
                    .left(px(0.0))
                    .right(px(0.0))
                    .bottom(px(0.0))
                    .children(chrome::backdrop_layers())
                    .into_element()
            }))
    } else {
        // 侧栏、内容区各自上色（侧栏可能半透明，根视图不能垫一层不透明的）。
        root
    };
    let mut row = view().flex_1().flex_row();
    if floating {
        row = row
            .p(|| px(appearance::look().form.gap))
            .gap(|| px(appearance::look().form.gap));
    }
    row = match form.sidebar_side {
        berth_theme::form::SidebarSide::Left => row.child(sidebar).child(content),
        berth_theme::form::SidebarSide::Right => row.child(content).child(sidebar),
    };
    // 落地页：只在它自己变了时重建（侧栏刷新不重放进场动画）。
    let landing = computed(move || state.get().landings.get(&handle).cloned());
    let side_right = form.sidebar_side == berth_theme::form::SidebarSide::Right;
    root.child(row)
        .child(dynamic(move || match landing.get() {
            Some(l) => {
                let w = sidebar_w.get().unwrap_or(0.0);
                let (left, right) = if side_right { (0.0, w) } else { (w, 0.0) };
                landing::layer(handle, l, left, right)
            }
            None => view().into_element(),
        }))
        .child(dynamic(move || match sidebar_w.get() {
            Some(_) => view().into_element(),
            None => collapsed_layers(handle, state, hover.clone(), query, hidden_title, lights_on),
        }))
        .into_element()
}

/// 侧栏收起时盖在窗口上的几层（窗口布局改版 spec §3）：左上角的胶囊、左边缘的竖条、浮出的侧栏。
fn collapsed_layers(
    handle: u32,
    state: Signal<View>,
    hover: lights::HoverCtl,
    query: Signal<String>,
    hidden_title: bool,
    lights_on: bool,
) -> AnyElement {
    use hover::HoverIn;
    let h = hover.state;
    // 系统的窗口按钮占着左上角时（GNOME 放左边、侧栏在右时 macOS 的红绿灯）让开。
    let gap_l = nsh_core::element::desktop::title_bar().left.0;
    // 侧栏在右：竖条与浮出的侧栏在右边。
    let right = appearance::look().form.sidebar_side == berth_theme::form::SidebarSide::Right;
    let fade = lights::fade_ms();
    let shown = move |on: bool| if on { 1.0_f32 } else { 0.0 };
    let events = move |on: bool| match on {
        true => nsh_core::PointerEvents::Auto,
        false => nsh_core::PointerEvents::None,
    };
    let pill_on = move || hover::pill_visible(false, h.get());
    // 左上角的热区（120×40）：鼠标进来出胶囊。热区本身能拖动窗口。
    let (e1, l1) = (hover.clone(), hover.clone());
    let corner = view()
        .absolute()
        .left(px(gap_l))
        .top(px(0.0))
        .w(px(120.0))
        .h(px(40.0))
        .window_drag(hidden_title)
        .on_mouse_enter(move |_: &MouseEvent| e1.feed(HoverIn::EnterCorner))
        .on_mouse_leave(move |_: &MouseEvent| l1.feed(HoverIn::LeaveCorner));
    let (e2, l2) = (hover.clone(), hover.clone());
    let mut pill = view()
        .absolute()
        .left(px(10.0 + gap_l))
        .top(px(7.0))
        .h(px(30.0))
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .pl(px(11.0))
        .pr(px(6.0))
        .rounded(px(15.0))
        .bg(|| AdaptiveColor::from(appearance::tok_alpha("bg.overlay", 0.92)))
        .border(px(1.0))
        .border_color(tok("stroke.subtle"))
        .shadow_md()
        .opacity(move || shown(pill_on()))
        .pointer_events(move || events(pill_on()))
        .translate_y(move || px(if pill_on() { 0.0 } else { -4.0 }))
        .transition_all()
        .duration(fade)
        .on_mouse_enter(move |_: &MouseEvent| e2.feed(HoverIn::EnterCorner))
        .on_mouse_leave(move |_: &MouseEvent| l2.feed(HoverIn::LeaveCorner));
    if lights_on {
        pill = pill.child(view().mr(px(6.0)).child(lights::lights(pill_on)));
    }
    let pill = pill
        .child(icons::icon_button(
            icons::Icon::PanelLeft,
            tr!("显示侧栏"),
            move || sidebar_action(handle, SidebarAction::ToggleSidebar),
        ))
        .child(icons::icon_button(
            icons::Icon::Plus,
            tr!("新建"),
            move || sidebar_view::show_new_menu(handle),
        ));
    // 左边缘 8pt 的竖条（避开左上角）：停一会儿浮出侧栏。
    let (e3, l3) = (hover.clone(), hover.clone());
    let edge = view().absolute();
    let edge = match right {
        true => edge.right(px(0.0)),
        false => edge.left(px(0.0)),
    };
    let edge = edge
        .top(px(48.0))
        .bottom(px(0.0))
        .w(px(8.0))
        .on_mouse_enter(move |_: &MouseEvent| e3.feed(HoverIn::EnterEdge))
        .on_mouse_leave(move |_: &MouseEvent| l3.feed(HoverIn::LeaveSide));
    // 浮出的侧栏：盖在终端上，不挤开它；四周内缩 8pt、圆角、阴影。
    let peek = move || h.get().peek;
    let width = appearance::look()
        .form
        .sidebar_width
        .max(crate::nsh_view::DEFAULT_SIDEBAR_PT);
    let (e4, l4, esc) = (hover.clone(), hover.clone(), hover.clone());
    let side = view().absolute();
    let side = match right {
        true => side.right(px(8.0)),
        false => side.left(px(8.0)),
    };
    let away = if right { width + 16.0 } else { -(width + 16.0) };
    let side = side
        .top(px(8.0))
        .bottom(px(8.0))
        .w(px(width))
        .rounded(px(12.0))
        .overflow_hidden()
        // 盖在终端上：底色不透明（侧栏自己的底色有材质时是半透明的）。
        .bg(tok("bg.sidebar"))
        .border(px(1.0))
        .border_color(tok("stroke.subtle"))
        .shadow_lg()
        .opacity(move || shown(peek()))
        .pointer_events(move || events(peek()))
        .translate_x(move || px(if peek() { 0.0 } else { away }))
        .transition_all()
        .duration(if appearance::motion_on() { 180.0 } else { 0.0 })
        .ease_out()
        .on_mouse_enter(move |_: &MouseEvent| e4.feed(HoverIn::EnterSide))
        .on_mouse_leave(move |_: &MouseEvent| l4.feed(HoverIn::LeaveSide))
        .on_key_down(move |k: &KeyEvent| {
            if k.key == "Escape" {
                esc.feed(HoverIn::Escape);
            }
        })
        .child(sidebar_column(
            handle,
            width,
            state,
            hover,
            query,
            hidden_title,
            lights_on,
        ));
    // 放进 overlay：盖在原生的终端画布上面（普通视图在画布下面）。各层自己按窗口定位。
    overlay()
        .child(corner)
        .child(edge)
        .child(side)
        .child(pill)
        .into_element()
}

/// 新建 pane 的弹层：一个固定在窗口左上、跨过侧栏右缘盖住画布的面板。
fn new_pane_popup(handle: u32, default: String, stage: dialog::Stage) -> AnyElement {
    let m = metrics();
    let field = nsh_core::element::input()
        .h(px(m.input_height))
        .px(px(10.0))
        .rounded(px(m.input_radius))
        .bg(tok("bg.panel"))
        .border(px(1.0))
        .border_color(tok("stroke.strong"))
        .text_color(tok("fg.primary"))
        .font_family("monospace")
        .default_value(default)
        .auto_focus(true)
        .on_change(move |text: &str| {
            POPUPS
                .lock()
                .expect("popup lock")
                .insert(handle, text.to_owned());
        })
        .on_submit(move |text: &str| submit_popup(handle, text.to_owned()))
        // macOS 上正在编辑的框只报 `key_press`。
        .on_key_press(move |key: &str| {
            if key == "Escape" {
                close_popup(handle);
            }
        })
        .on_key_down(move |e: &nsh_core::keyboard::KeyEvent| {
            if e.key.as_ref() == "Escape" {
                close_popup(handle);
            }
        });
    use crate::form::ButtonKind;
    let buttons = view()
        .flex_row()
        .justify_end()
        .gap(px(8.0))
        .pt(px(4.0))
        .child(dialog::button(
            tr!("取消"),
            ButtonKind::Secondary,
            true,
            None,
            move || close_popup(handle),
        ))
        .child(dialog::button(
            tr!("新建"),
            ButtonKind::Primary,
            true,
            None,
            move || submit_current(handle),
        ));
    let card = dialog::card()
        .child(text(tr!("新建 pane：命令")).font_weight(FontWeight::SEMIBOLD))
        .child(field)
        .child(buttons);
    dialog::frame(card, stage)
}

/// 主窗口之外的一个窗口（nsh `window()`：在元素树里即打开，离开树即关闭）。
/// nsh 只在窗口打开时构造一次内容，所以内容是随 `state` / `popups` 变化的 `dynamic`；
/// 窗口由 `each` 按 handle 保持，开关别的窗口不会重建它。
fn extra_window(
    handle: u32,
    title: String,
    (state, layouts, rs): (Signal<View>, Signal<Layouts>, ReviewSignals),
    popups: Signal<BTreeMap<u32, String>>,
    forms: Signal<Forms>,
    confirms: Signal<BTreeMap<u32, ConfirmAsk>>,
    palettes: Signal<BTreeMap<u32, PaletteData>>,
) -> AnyElement {
    window()
        .id(format!("w{handle}"))
        .attributes(chrome::window_attributes(
            *TITLE_BAR.lock().expect("title bar lock"),
        ))
        .title(title)
        .on_open_change(move |e| {
            if !e.open {
                window_closed(handle);
            }
        })
        .content(move || {
            // 新窗口放到最前面并取得焦点（否则可能开在当前窗口后面，被整个盖住）。
            nsh_core::element::desktop::current_window().focus();
            track_focus(handle);
            vec![
                window_body(state, layouts, rs, handle),
                {
                    let tick = signal(0_u32);
                    dynamic(move || {
                        tick.get();
                        popup_for(&popups.get(), handle, tick)
                    })
                },
                {
                    let tick = signal(0_u32);
                    dynamic(move || {
                        tick.get();
                        confirm_for(&confirms.get(), handle, tick)
                    })
                },
                {
                    let tick = signal(0_u32);
                    let now = computed(move || palettes.get().get(&handle).cloned());
                    let session = computed(move || now.get().map(|d| d.session));
                    dynamic(move || {
                        tick.get();
                        palette_for(session.get(), now, handle, tick)
                    })
                },
                {
                    let tick = signal(0_u32);
                    dynamic(move || {
                        tick.get();
                        form_for(&forms.get(), handle, tick)
                    })
                },
            ]
        })
        .into_element()
}

#[derive(Clone, Copy)]
struct ReviewSignals {
    headers: Signal<Headers>,
    file_lists: Signal<FileLists>,
    bodies: Signal<Bodies>,
    raises: Signal<BTreeMap<u32, u64>>,
    /// 每个窗口的文件标签换过几次（内容在 `FILES`）。
    files: Signal<BTreeMap<u32, u64>>,
    /// Chat 卡片视图换过几次（内容在 `chat_view`）。
    chats: Signal<u64>,
}

/// 审查窗口里的一个文字按钮。
fn review_button(handle: u32, label: &str, action: ReviewAction) -> AnyElement {
    view()
        .px(px(10.0))
        .py(px(3.0))
        .rounded(px(6.0))
        .bg(tok("hover"))
        .hover(|s| s.bg(tok("pressed")))
        .child(text(label.to_string()))
        .on_press(move |_: &()| review_action(handle, action.clone()))
        .into_element()
}

/// 审查窗口（S3b）：头部、左栏文件列表、右栏 diff。
fn review_window(handle: u32, title: String, s: ReviewSignals) -> AnyElement {
    window()
        .id(format!("r{handle}"))
        .title(title)
        .on_open_change(move |e| {
            if !e.open {
                window_closed(handle);
            }
        })
        .content(move || {
            nsh_core::element::desktop::current_window().focus();
            // 「提到前面」：计数变了才聚焦（别的窗口的计数变化不影响这个窗口）。
            let seen = Rc::new(Cell::new(s.raises.get().get(&handle).copied().unwrap_or(0)));
            vec![
                dynamic(move || {
                    let n = s.raises.get().get(&handle).copied().unwrap_or(0);
                    if n != seen.get() {
                        seen.set(n);
                        nsh_core::element::desktop::current_window().focus();
                    }
                    view().into_element()
                }),
                review_view(handle, s),
            ]
        })
        .into_element()
}

/// 窗口里画的菜单栏（nsh-base 的 MenuBar，读 `set_application_menu` 设的那份）。macOS 上它自己什么也不画。
fn menu_bar_row() -> AnyElement {
    let hidden_title =
        *TITLE_BAR.lock().expect("title bar lock") != berth_theme::form::TitleBar::System;
    // GNOME 的菜单在标题区右边的「☰」里（不画菜单栏）；Windows 隐藏了标题栏时画在窗口里。
    let draw = cfg!(windows) && hidden_title;
    if !draw {
        return view().into_element();
    }
    let (fg, hover, popup, stroke, muted) = (
        appearance::hex("fg.primary"),
        appearance::hex("hover"),
        appearance::hex("bg.overlay"),
        appearance::hex("stroke.subtle"),
        appearance::hex("fg.tertiary"),
    );
    view()
        .flex_none()
        .px(px(4.0))
        .border_b(px(1.0))
        .border_color(tok("stroke.subtle"))
        .child(
            nsh_base::menu_bar()
                .title_class(format!(
                    "px-2 py-1 rounded text-[{fg}] hover:bg-[{hover}] aria-expanded:bg-[{hover}]"
                ))
                .popup_class(format!(
                    "py-1 rounded-md bg-[{popup}] border border-[{stroke}] shadow-lg min-w-[180px]"
                ))
                .item_class(format!(
                    "flex flex-row justify-between gap-6 px-3 py-1 text-[{fg}] hover:bg-[{hover}] focus:bg-[{hover}] disabled:opacity-40"
                ))
                .shortcut_class(format!("text-[{muted}]"))
                .separator_class(format!("my-1 h-px bg-[{stroke}]")),
        )
        .into_element()
}

/// 文件标签：路径与说明，下面是带行号的只读内容（只建看得见的行）。
fn file_view(handle: u32, f: std::sync::Arc<FileView>) -> AnyElement {
    let jumped = FILE_JUMP.lock().expect("files lock").get(&handle).cloned();
    let mut head = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(12.0))
        .py(px(6.0))
        .border_b(px(1.0))
        .border_color(tok("stroke.subtle"))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .child(sidebar_view::small(f.path.clone(), "fg.secondary")),
        );
    if let Some(note) = &f.note {
        head = head.child(sidebar_view::small(note.clone(), "status.working"));
    }
    if let Some((_, note, _)) = jumped.as_ref().filter(|j| !j.1.is_empty()) {
        head = head.child(sidebar_view::small(note.clone(), "fg.tertiary"));
    }
    // 查找：回车找下一处；`:行号` 跳过去。
    let field = nsh_core::element::input()
        .w(px(200.0))
        .px(px(8.0))
        .py(px(3.0))
        .rounded(px(6.0))
        .bg(tok("bg.raised"))
        .border(px(1.0))
        .border_color(tok("stroke.subtle"))
        .text_color(tok("fg.primary"))
        .placeholder(tr!("查找，或 :行号").to_string())
        .default_value(jumped.as_ref().map_or(String::new(), |j| j.2.clone()))
        .on_submit(move |t: &str| file_find(handle, t));
    head = head.child(field);
    let width = f.lines.len().to_string().len().max(3) as f32 * 8.0 + 16.0;
    let target = jumped.as_ref().map(|j| j.0);
    let rows = f.clone();
    let mut list = nsh_core::element::list(f.lines.len(), move |at| {
        let i = at.index();
        let mut row = view().flex_row().px(px(4.0)).child(
            view().w(px(width)).flex_none().child(
                text((i + 1).to_string())
                    .font_family("monospace")
                    .text_color(tok("fg.tertiary")),
            ),
        );
        if target == Some(i) {
            row = row.bg(tok("bg.raised"));
        }
        if let Some((line, spans)) = rows.lines.get(i) {
            for &(a, b, color) in spans {
                let piece = line.get(a as usize..b as usize).unwrap_or_default();
                row = row.child(
                    text(piece.to_string())
                        .font_family("monospace")
                        .text_color(rgb(color)),
                );
            }
        }
        row
    });
    let start = target.or_else(|| f.scroll_to.filter(|n| *n > 0).map(|n| n as usize - 1));
    if let Some(i) = start {
        list = list.initial_scroll_index(i);
    }
    view()
        .flex_1()
        .flex_col()
        .child(head)
        .child(view().flex_1().child(list))
        .into_element()
}

/// 审查的内容：头部、左栏文件列表、右栏 diff（单独的窗口与改动标签共用）。
fn review_view(handle: u32, s: ReviewSignals) -> AnyElement {
    view()
        .flex_1()
        .flex_col()
        .bg(|| AdaptiveColor::from(tok("bg.panel")))
        .text_color(|| AdaptiveColor::from(tok("fg.primary")))
        .child(dynamic(move || {
            review_header(handle, s.headers.get().get(&handle).cloned())
        }))
        .child(
            view()
                .flex_1()
                .flex_row()
                .child(
                    scroll()
                        .w(px(280.0))
                        .bg(tok("bg.sidebar"))
                        .child(dynamic(move || {
                            review_files(
                                handle,
                                s.file_lists.get().get(&handle).cloned().unwrap_or_default(),
                            )
                        })),
                )
                .child(scroll().flex_1().child(dynamic(move || {
                    review_body(
                        handle,
                        s.bodies.get().get(&handle).cloned().unwrap_or_default(),
                    )
                }))),
        )
        .into_element()
}

fn review_header(handle: u32, header: Option<ReviewHeader>) -> AnyElement {
    let Some(h) = header else {
        return text(tr!("加载中…")).into_element();
    };
    let mut row = view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .px(px(12.0))
        .py(px(8.0))
        .child(text(tr!("基准：{base}  ", base = h.base)));
    if h.can_prev {
        row = row.child(review_button(
            handle,
            tr!("‹ 上一轮"),
            ReviewAction::PrevTurn,
        ));
    }
    if h.can_next {
        row = row.child(review_button(
            handle,
            tr!("下一轮 ›"),
            ReviewAction::NextTurn,
        ));
    }
    row = row
        .child(review_button(
            handle,
            tr!("本轮"),
            ReviewAction::SetBase(ReviewBase::Latest),
        ))
        .child(review_button(
            handle,
            tr!("未提交"),
            ReviewAction::SetBase(ReviewBase::Uncommitted),
        ))
        .child(review_button(
            handle,
            &tr!("相对 {branch}", branch = h.branch),
            ReviewAction::SetBase(ReviewBase::Branch),
        ))
        .child(review_button(handle, tr!("刷新"), ReviewAction::Refresh));
    row = match h.send {
        SendButton::Send(k) => row.child(review_button(
            handle,
            &tr!("发送给 agent ({k})", k = k),
            ReviewAction::Send,
        )),
        SendButton::Pending => row
            .child(text(tr!(" 等 agent 空闲后发送… ")))
            .child(review_button(handle, tr!("取消"), ReviewAction::CancelSend)),
        SendButton::Nothing => row,
    };
    if h.can_undo {
        row = row.child(review_button(handle, tr!("撤销回滚"), ReviewAction::Undo));
    }
    let mut col = view().flex_col().bg(tok("bg.sidebar")).child(row);
    for n in h.notes {
        col = col.child(text(n).text_color(tok("fg.secondary")));
    }
    col.into_element()
}

fn review_files(handle: u32, files: Vec<FileRow>) -> AnyElement {
    let mut col = view().flex_col().gap(px(1.0)).py(px(6.0));
    if files.is_empty() {
        col = col.child(text(tr!("（没有改动）")).text_color(tok("fg.secondary")));
    }
    for f in files {
        if f.uncaptured {
            col = col.child(text(f.label).text_color(tok("fg.tertiary")));
            continue;
        }
        let (path, open) = (f.path.clone(), f.path.clone());
        let mut line = view()
            .mx(px(6.0))
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(6.0))
            .flex_row()
            .items_center()
            .hover(|s| s.bg(tok("hover")))
            .child(view().flex_1().min_w(px(0.0)).child(text(f.label)))
            // 开成文件标签看整个文件。
            .child(icons::icon_button(
                icons::Icon::Open,
                tr!("打开文件"),
                move || review_action(handle, ReviewAction::OpenFile(open.clone())),
            ))
            .on_press(move |_: &()| review_action(handle, ReviewAction::SelectFile(path.clone())));
        if f.selected {
            line = line.bg(tok("selected"));
        }
        col = col.child(line);
    }
    col.into_element()
}

/// 展开的批注输入框：文字存在 `REVIEW_INPUTS` 里，页面重建时找回。
fn review_input(handle: u32, key: String, seed: String) -> AnyElement {
    let initial = input_text(handle, &key).unwrap_or(seed);
    let k6 = key.clone();
    let (k1, k2, k3, k4, k5) = (key.clone(), key.clone(), key.clone(), key.clone(), key);
    let field = nsh_core::element::input()
        .default_value(initial.clone())
        .auto_focus(true)
        .on_change(move |t: &str| set_input_text(handle, &k1, Some(t.to_owned())))
        .on_submit(move |t: &str| {
            set_input_text(handle, &k2, None);
            review_action(handle, ReviewAction::Save(t.to_owned()));
        })
        .on_key_press(move |key: &str| {
            if key == "Escape" {
                set_input_text(handle, &k6, None);
                review_action(handle, ReviewAction::Cancel);
            }
        })
        .on_key_down(move |e: &nsh_core::keyboard::KeyEvent| {
            if e.key.as_ref() == "Escape" {
                set_input_text(handle, &k3, None);
                review_action(handle, ReviewAction::Cancel);
            }
        });
    let save = view().child(text(tr!(" [保存] "))).on_press(move |_: &()| {
        let t = input_text(handle, &k4).unwrap_or_else(|| initial.clone());
        set_input_text(handle, &k4, None);
        review_action(handle, ReviewAction::Save(t));
    });
    view()
        .flex_row()
        .bg(tok("accent.soft"))
        .child(view().flex_1().child(field))
        .child(save)
        .child(view().child(text(tr!(" [取消] "))).on_press(move |_: &()| {
            set_input_text(handle, &k5, None);
            review_action(handle, ReviewAction::Cancel);
        }))
        .into_element()
}

fn review_body(handle: u32, rows: Vec<BodyRow>) -> AnyElement {
    let mut col = view().flex_col();
    // 正文都是同一个文件的：从文件标题取路径。
    let mut path = String::new();
    for row in rows {
        let el: AnyElement = match row {
            BodyRow::FileTitle { path: p } => {
                path = p.clone();
                view()
                    .flex_row()
                    .bg(tok("bg.raised"))
                    .child(view().flex_1().child(text(p.clone())))
                    .child(review_button(
                        handle,
                        tr!("批注整个文件"),
                        ReviewAction::AnnotateFile(p),
                    ))
                    .into_element()
            }
            BodyRow::HunkTitle {
                index,
                header,
                reverted,
            } => {
                let mut r = view()
                    .flex_row()
                    .bg(tok("accent2.soft"))
                    .child(view().flex_1().child(text(header).font_family("monospace")));
                r = if reverted {
                    r.child(text(tr!(" 已回滚 ")).text_color(tok("fg.secondary")))
                } else {
                    r.child(review_button(
                        handle,
                        tr!("回滚"),
                        ReviewAction::Revert {
                            path: path.clone(),
                            hunk: index,
                        },
                    ))
                };
                r.into_element()
            }
            BodyRow::Line {
                old,
                new,
                sign,
                text: t,
                tone,
                new_line,
                turn,
                ..
            } => {
                let line = line_text(&turn, &old, &new, sign, &t);
                let mut r = view().child(text(line).font_family("monospace"));
                r = match tone {
                    Tone::Add => r.bg(tok("diff.added")),
                    Tone::Del => r.bg(tok("diff.removed")),
                    Tone::Ctx | Tone::Meta => r,
                };
                if let Some(n) = new_line {
                    let p = path.clone();
                    r = r.on_press(move |_: &()| {
                        review_action(
                            handle,
                            ReviewAction::ClickLine {
                                path: p.clone(),
                                new_line: n,
                            },
                        )
                    });
                }
                r.into_element()
            }
            BodyRow::Input { key, seed } => review_input(handle, key, seed),
            BodyRow::Card {
                id,
                place,
                text: t,
                state,
                resolved,
            } => {
                let toggle = if resolved {
                    review_button(handle, tr!("重新打开"), ReviewAction::Resolve(id, false))
                } else {
                    review_button(handle, tr!("已解决"), ReviewAction::Resolve(id, true))
                };
                view()
                    .flex_col()
                    .bg(tok("accent.soft"))
                    .child(text(format!("💬 {place} · {state}")).text_color(tok("fg.secondary")))
                    .child(text(t))
                    .child(
                        view()
                            .flex_row()
                            .child(review_button(
                                handle,
                                tr!("编辑"),
                                ReviewAction::EditAnnotation(id),
                            ))
                            .child(review_button(handle, tr!("删除"), ReviewAction::Remove(id)))
                            .child(toggle),
                    )
                    .into_element()
            }
            BodyRow::Others => text(tr!("其他批注（行已不在当前 diff 里）")).into_element(),
            BodyRow::Snippet(s) => text(s)
                .font_family("monospace")
                .text_color(tok("fg.secondary"))
                .into_element(),
            BodyRow::Note(s) => text(s).text_color(tok("fg.secondary")).into_element(),
        };
        col = col.child(el);
    }
    col.into_element()
}

/// 侧栏：标题、可滚动的 pane 列表（点行选中，点「×」关闭）、「+ 新建」、底部连接状态。
type List = nsh_core::element::Scroll;

/// `path`：从根往下第几个孩子，拖完分隔条时说明是哪一层。
/// `bottom`：这一块贴着窗口底边（只有它给底部的输入框留白）。
fn tree(
    handle: u32,
    node: &LayoutTree,
    path: Vec<usize>,
    chats: Signal<u64>,
    bottom: bool,
) -> AnyElement {
    match node {
        // 画布四周留白（外观的 terminal_padding），颜色同终端背景；浮起时它让画布离卡片的圆角足够远。
        // 显示 Chat 的槽位：卡片视图盖在画布上面（画布留着，换回终端不用重建）。
        LayoutTree::Leaf(slot) => {
            let id = slot.0;
            view()
                .flex_1()
                .flex_col()
                .relative()
                .p(|| px(appearance::look().form.terminal_padding))
                // 底部给现代输入框让出高度（照 Warp：输出不钻到输入框下面）。
                .pb(move || {
                    let inset = if bottom { composer_inset(handle) } else { 0.0 };
                    px(appearance::look().form.terminal_padding + inset)
                })
                .bg(|| AdaptiveColor::from(appearance::term_bg()))
                .child(
                    native(SURFACE_COMPONENT)
                        .prop("slot", serde_json::json!(id))
                        .flex_1(),
                )
                .child(dynamic(move || {
                    chats.get();
                    match chat_view::chat_of(id) {
                        Some(c) => view()
                            .absolute()
                            .top(px(0.0))
                            .left(px(0.0))
                            .right(px(0.0))
                            .bottom(px(0.0))
                            .flex_col()
                            .child(chat_view::chat_view(handle, c))
                            .into_element(),
                        None => view().into_element(),
                    }
                }))
                .into_element()
        }
        LayoutTree::Split {
            axis,
            children,
            sizes_pt,
        } => {
            // 分隔条要看得见：两栏背景同色时，否则拖动了也看不出来。
            let (group, line) = match axis {
                Axis::Horizontal => (h_resizable(), format!("w-px bg-[{}]", hex("stroke.strong"))),
                Axis::Vertical => (v_resizable(), format!("h-px bg-[{}]", hex("stroke.strong"))),
            };
            let at = path.clone();
            let mut group = group
                .handle_class(line)
                .on_resize(move |sizes: &Vec<Points>| {
                    let mut sizes: Vec<f32> = sizes.iter().map(|p| p.0).collect();
                    // 松手时差不多一样宽：吸到正好平分，触控板轻震一下（macOS；别处没有）。
                    if let Some(even) = snap_even(&sizes) {
                        sizes = even;
                        nsh_core::element::haptic(nsh_core::Haptic::Selection);
                    }
                    resized(handle, at.clone(), sizes);
                })
                .flex_1();
            let last = children.len().saturating_sub(1);
            for (i, (child, size)) in children.iter().zip(sizes_pt).enumerate() {
                // 上下分：只有最下面那块贴底；左右分：都贴底。
                let bottom = bottom && (*axis == Axis::Horizontal || i == last);
                let mut path = path.clone();
                path.push(i);
                let panel = match size {
                    Some(s) => resizable_panel().size(px(*s)),
                    None => resizable_panel(),
                };
                group = group.child(panel.child(tree(handle, child, path, chats, bottom)));
            }
            group.into_element()
        }
    }
}

/// 风格卡片：一个缩小的窗口——侧栏（任务行、彩条）、标题栏里的标签（胶囊 / 平贴加强调条）、两块命令块，
/// 圆角、粗线、晕染照风格；下面写名字。
fn mini_window(
    sw: &crate::form::Swatch,
    l: crate::form::MiniLayout,
    on: bool,
) -> nsh_core::element::View {
    let (bg, accent, fg) = (sw.bg, sw.accent, sw.fg);
    let tint = |c: u32, a: u32| nsh_core::color::rgba((c << 8) | a);
    let r = f32::from(l.radius) * 0.5;
    let line = |w: f32| {
        view()
            .h(px(2.0))
            .w(px(w))
            .rounded(px(1.0))
            .bg(tint(fg, 0x55))
    };
    let rule = if l.rules { 2.0 } else { 0.5 };
    // 侧栏：两行任务，有彩条时左边一道强调色。
    let row = |first: bool| {
        let mut v = view()
            .flex_row()
            .items_center()
            .gap(px(3.0))
            .h(px(9.0))
            .px(px(3.0));
        if l.stripes {
            v = v.child(
                view()
                    .w(px(2.0))
                    .h(px(7.0))
                    .rounded(px(1.0))
                    .bg(tint(accent, if first { 0xff } else { 0x60 })),
            );
        }
        if first {
            v = v.rounded(px(r.min(3.0))).bg(tint(fg, 0x14));
        }
        v.child(line(18.0))
    };
    let sidebar = view()
        .w(px(34.0))
        .h_full()
        .flex_col()
        .gap(px(2.0))
        .pt(px(12.0))
        .px(px(2.0))
        .border_r(px(rule))
        .border_color(tint(fg, 0x40))
        .bg(tint(fg, 0x0a))
        .child(row(true))
        .child(row(false));
    // 标题栏里的标签。
    let tab = match l.pill_tabs {
        true => view()
            .w(px(26.0))
            .h(px(7.0))
            .rounded(px(4.0))
            .bg(tint(accent, 0xff)),
        false => view()
            .w(px(26.0))
            .h(px(7.0))
            .rounded(px(r.min(2.0)))
            .bg(tint(fg, 0x18))
            .border_t(px(1.5))
            .border_color(tint(accent, 0xff)),
    };
    let block = |w: f32| {
        let v = view().px(px(3.0)).py(px(3.0)).child(line(w));
        match l.card_blocks {
            true => v.rounded(px(r.min(4.0))).bg(tint(fg, 0x12)),
            false => v.border_l(px(1.5)).border_color(tint(fg, 0x50)),
        }
    };
    let main = view()
        .flex_1()
        .flex_col()
        .gap(px(3.0))
        .child(
            view()
                .h(px(11.0))
                .flex_row()
                .items_center()
                .px(px(3.0))
                .border_b(px(rule))
                .border_color(tint(fg, 0x40))
                .child(tab),
        )
        .child(
            view()
                .px(px(3.0))
                .flex_col()
                .gap(px(3.0))
                .child(block(30.0))
                .child(block(22.0)),
        );
    let mut window = view()
        .w(px(112.0))
        .h(px(64.0))
        .flex_row()
        .relative()
        .overflow_hidden()
        .rounded(px(r.max(2.0)))
        .bg(rgb(bg))
        .border(px(2.0))
        .border_color(if on {
            tok("accent")
        } else {
            tok("stroke.subtle")
        });
    if l.wash {
        // 晕染：右上、左下两团淡淡的强调色。
        for (x, y) in [(70.0, -20.0), (-20.0, 30.0)] {
            window = window.child(
                view()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(60.0))
                    .h(px(60.0))
                    .bg_radial()
                    .gradient_from(tint(accent, 0x50))
                    .gradient_to(tint(accent, 0x00)),
            );
        }
    }
    let window = window.child(sidebar).child(main);
    view()
        .flex_col()
        .gap(px(4.0))
        .items_center()
        .child(window)
        .child(
            text(sidebar_view::truncate_for_width(&sw.label, 14))
                .text_size(px(fs_small()))
                .text_color(tok(if on { "fg.primary" } else { "fg.secondary" })),
        )
        .tooltip(icons::tip(sw.label.clone()))
}

/// 输入框的样子（平台的圆角、聚焦样式：macOS / GNOME 外圈变强调色，Windows 底边一道强调色）。
fn field_look(f: nsh_core::element::Input) -> nsh_core::element::Input {
    let m = metrics();
    let f = f
        .px(px(8.0))
        .rounded(px(m.input_radius))
        .bg(tok("bg.panel"))
        .border(px(1.0))
        .border_color(tok("stroke.strong"))
        .text_color(tok("fg.primary"));
    match m.focus {
        berth_theme::metrics::FocusLook::Ring => f.focus(|s| s.border_color(tok("accent"))),
        berth_theme::metrics::FocusLook::Underline => f
            .border_b(px(m.focus_width))
            .focus(|s| s.border_color(tok("accent"))),
    }
}

/// 几栏差不多一样大（各自离平分不到总长的 4%）：平分后的大小；已经平分或差得多就是 None。
fn snap_even(sizes: &[f32]) -> Option<Vec<f32>> {
    let total: f32 = sizes.iter().sum();
    if sizes.len() < 2 || total <= 0.0 {
        return None;
    }
    let even = total / sizes.len() as f32;
    let off = sizes.iter().map(|s| (s - even).abs()).fold(0.0, f32::max);
    (off > 0.5 && off < total * 0.04).then(|| vec![even; sizes.len()])
}

/// 窗口关了：忘掉它的额外窗口记录、布局、侧栏、顶栏，排着的确认框和落地页（不再弹，也没人答）。
fn forget_window(h: u32) {
    EXTRA_WINDOWS.lock().expect("windows lock").remove(&h);
    LAYOUTS.lock().expect("layout lock").remove(&h);
    SIDEBAR.lock().expect("sidebar lock").remove(&h);
    HEADERS.lock().expect("header lock").remove(&h);
    CONFIRMING.lock().expect("confirm lock").remove(&h);
    LANDINGS.lock().expect("landing lock").remove(&h);
}

#[cfg(test)]
mod confirm_tests {
    use super::*;

    /// 关窗口时排在它上面的确认框、落地页一起清掉。
    #[test]
    fn closing_a_window_forgets_its_asks() {
        let w = 9_002;
        CONFIRMING.lock().unwrap().insert(
            w,
            [(1, "a".into(), String::new(), "y".into(), "n".into())]
                .into_iter()
                .collect(),
        );
        LANDINGS.lock().unwrap().insert(
            w,
            landing::Landing {
                state: landing::LandingState::Ready,
                new_key: String::new(),
                palette_key: String::new(),
                settings_key: String::new(),
                notes: Vec::new(),
            },
        );
        forget_window(w);
        assert!(!current_confirms().contains_key(&w));
        assert!(!LANDINGS.lock().unwrap().contains_key(&w));
    }

    /// 回车按得快（全局键和按钮都答了一次）：只答这一个，排在后面的不被顺手答掉。
    #[test]
    fn a_confirm_is_answered_once() {
        let w = 9_001;
        CONFIRMING.lock().unwrap().insert(
            w,
            [
                (1, "a".into(), String::new(), "y".into(), "n".into()),
                (2, "b".into(), String::new(), "y".into(), "n".into()),
            ]
            .into_iter()
            .collect(),
        );
        answer_confirm(w, 1, true);
        answer_confirm(w, 1, true);
        assert_eq!(current_confirms().get(&w).map(|a| a.0), Some(2));
        CONFIRMING.lock().unwrap().remove(&w);
    }
}

#[cfg(test)]
mod snap_tests {
    use super::snap_even;

    /// 松手时差不多平分就吸过去；已经平分、差得多、一栏的都不动。
    #[test]
    fn nearly_even_splits_snap() {
        assert_eq!(snap_even(&[490.0, 510.0]), Some(vec![500.0, 500.0]));
        assert_eq!(snap_even(&[500.0, 500.0]), None);
        assert_eq!(snap_even(&[300.0, 700.0]), None);
        assert_eq!(snap_even(&[1000.0]), None);
        assert_eq!(
            snap_even(&[330.0, 340.0, 330.0]),
            Some(vec![1000.0 / 3.0; 3])
        );
    }
}
