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
mod icon_paths;
pub mod icons;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
mod uiqueue;
pub use appearance::{Appearance, set_appearance};
use appearance::{hex, tok};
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
static TITLE: Mutex<String> = Mutex::new(String::new());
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
    let removed = EXTRA_WINDOWS
        .lock()
        .expect("windows lock")
        .remove(&handle)
        .is_some()
        | forget_review(handle);
    LAYOUTS.lock().expect("layout lock").remove(&handle);
    SIDEBAR.lock().expect("sidebar lock").remove(&handle);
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
// --- 审查窗口（S3b）：没有画布、没有布局；内容由它自己的信号驱动 -------------------------

/// 打开着的审查窗口：handle → 标题。
static REVIEW_WINDOWS: Mutex<BTreeMap<u32, String>> = Mutex::new(BTreeMap::new());
static REVIEW_PAGES: Mutex<BTreeMap<u32, ReviewPage>> = Mutex::new(BTreeMap::new());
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

/// 任意线程：开一个审查窗口（与普通窗口共用编号）。
pub fn open_review_window(title: String) -> WindowHandle {
    let n = NEXT_WINDOW.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    REVIEW_WINDOWS.lock().expect("review lock").insert(n, title);
    wake_engine();
    WindowHandle(n)
}

/// 任意线程：关掉一个审查窗口（不调用关闭回调）。
pub fn close_review_window(w: WindowHandle) {
    forget_review(w.0);
    wake_engine();
}

/// 任意线程：把审查窗口提到前面。
pub fn raise_review_window(w: WindowHandle) {
    *REVIEW_RAISE
        .lock()
        .expect("review lock")
        .entry(w.0)
        .or_insert(0) += 1;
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

impl Ring {
    /// 空闲 / 在跑不提醒（灰）；等人醒目色；完成色；出错色（S2a 计划 3 Global Constraints）。
    fn token(self) -> Option<&'static str> {
        match self {
            Ring::Plain => None,
            Ring::Idle => Some("status.idle"),
            Ring::Working => Some("status.working"),
            Ring::Attention => Some("status.waiting"),
            Ring::Done => Some("status.done"),
            Ring::Error => Some("status.error"),
        }
    }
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
}

/// Feed 卡片上的一个按钮（S2b）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeedChoice {
    Allow,
    AllowAlways,
    Deny,
    /// 单选提问的一个选项（label）。
    Answer(String),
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
    /// 「其他」组的标题。
    Others,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Sidebar {
    entries: Vec<SidebarEntry>,
    /// worktree 操作的失败提示（红色，在底部）。
    notices: Vec<String>,
    /// 收件箱入口的文字（「收件箱 (3)」）与打开时的条目。
    inbox_title: String,
    inbox: Option<Vec<InboxRow>>,
    /// 选中 pane 的 agent 状态与来源。
    status_line: Option<String>,
    footer: String,
}

/// 侧栏上的点击与新建弹层的结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidebarAction {
    Select(String),
    Close(String),
    /// 点了 pane 行的「并」：放到当前栏的右边（分屏）。
    Beside(String),
    /// 点了 pane 行的「休」：让它休眠。
    Rest(String),
    /// 点了 pane 行的「审」：打开（或提到前面）这个 pane 的审查窗口（S3b）。
    Review(String),
    /// Design Mode：在这个 pane 的浏览器标签页里拾取一个元素，交给它的 agent。
    PickElement(String),
    /// 点了 pane 下面的端口（S6d）：用浏览器打开 `http://localhost:<端口>/`。
    OpenPort(u16),
    /// 点了 worktree 的 PR（S6d）：打开这个地址（按链接的规矩）。
    OpenPr(String),
    /// PR 的「交给 agent」（S6d）：把失败的 check 交给这个 worktree 里的 agent。
    FixChecks(String),
    /// 「+ 新建」：调用方打开新建弹层（`open_new_pane_popover`）。
    New,
    /// 新建弹层里确定的命令（原样，调用方自己切分）。
    NewCommand(String),
    /// 新建弹层被取消（Escape、「取消」）：调用方把键盘焦点还给终端画布。
    PopupClosed,
    /// 点了「收件箱」入口：打开 / 收起面板。
    ToggleInbox,
    /// 点了收件箱里的一条。
    OpenItem(u64),
    /// 点了 Feed 卡片上的按钮。
    AnswerFeed(u64, FeedChoice),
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
        FORM_TEXTS.lock().expect("form lock").remove(&w.0);
        FORM_PICKS.lock().expect("form lock").remove(&w.0);
        FORM_FOCUSED.lock().expect("form lock").remove(&w.0);
    }
    wake_engine();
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
    inbox: (String, Option<Vec<InboxRow>>),
    status_line: Option<String>,
    footer: String,
    notices: Vec<String>,
) {
    let next = Sidebar {
        entries,
        notices,
        inbox_title: inbox.0,
        inbox: inbox.1,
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

fn sidebar_action(w: u32, a: SidebarAction) {
    let h = SIDEBAR_HANDLER
        .lock()
        .expect("sidebar handler lock")
        .clone();
    if let Some(h) = h {
        h(WindowHandle(w), a);
    }
}

thread_local! {
    static SHELL: RefCell<Option<Rc<ShellState>>> = const { RefCell::new(None) };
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
        SHELL.with(|s| *s.borrow_mut() = Some(state.clone()));
        let setup = SETUP.lock().expect("setup lock").take();
        if let Some(setup) = setup {
            setup(&NshShellHost { state });
        }
    });
}

fn with_state<R>(f: impl FnOnce(&ShellState) -> R) -> Option<R> {
    let state = SHELL.with(|s| s.borrow().clone());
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
        EXTRA_WINDOWS.lock().expect("windows lock").remove(&w.0);
        LAYOUTS.lock().expect("layout lock").remove(&w.0);
        SIDEBAR.lock().expect("sidebar lock").remove(&w.0);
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
    // 窗口集合与弹层各自一个信号：只在开关时重建对应的元素。
    let windows = signal(window_list(&state.get()));
    let popups = signal(current_popups());
    let forms = signal(current_forms());
    let reviews = signal(review_list());
    let (h0, f0, b0) = review_parts();
    let headers = signal(h0);
    let file_lists = signal(f0);
    let bodies = signal(b0);
    let raises = signal(review_raises());
    let look = signal(appearance::current());
    appearance::install(look);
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
            if state.get() != next {
                state.set(next);
            }
            let a = appearance::current();
            if look.get() != a {
                look.set(a);
            }
        }
    });
    let title = TITLE.lock().expect("title lock").clone();
    window()
        .id("main")
        .title(title)
        // 关掉主窗口就退出应用（其他窗口在 nsh 的树里挂在主窗口下面，没有主窗口就都没了）；
        // daemon 与 pane 继续运行。
        .on_open_change(|e| {
            if !e.open {
                nsh_core::element::desktop::quit();
            }
        })
        .content(move || {
            vec![
                window_body(state, layouts, 0),
                dynamic(move || popup_for(&popups.get(), 0)),
                dynamic(move || form_for(&forms.get(), 0)),
                each(
                    windows,
                    |(handle, _): &(u32, String)| *handle,
                    move |w, _| {
                        let (handle, title) = w.get();
                        extra_window(handle, title, (state, layouts), popups, forms)
                    },
                ),
                each(
                    reviews,
                    |(handle, _): &(u32, String)| *handle,
                    move |w, _| {
                        let (handle, title) = w.get();
                        review_window(
                            handle,
                            title,
                            ReviewSignals {
                                headers,
                                file_lists,
                                bodies,
                                raises,
                            },
                        )
                    },
                ),
            ]
        })
}

fn window_list(v: &View) -> Vec<(u32, String)> {
    v.extra.iter().map(|(h, t)| (*h, t.clone())).collect()
}

fn popup_for(popups: &BTreeMap<u32, String>, handle: u32) -> AnyElement {
    match popups.get(&handle) {
        Some(default) => new_pane_popup(handle, default.clone()),
        None => view().into_element(),
    }
}

fn form_for(forms: &Forms, handle: u32) -> AnyElement {
    match forms.get(&handle) {
        Some((form, picks)) => form_popup(handle, form.clone(), picks.clone()),
        None => view().into_element(),
    }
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
fn form_popup(handle: u32, form: Form, picks: BTreeMap<String, String>) -> AnyElement {
    let left = crate::nsh_view::DEFAULT_SIDEBAR_PT - 12.0;
    let submit = form.submit.clone();
    let (submit_shift, change) = (form.submit_shift.clone(), form.change.clone());
    let panel = view()
        .absolute()
        .left(px(left))
        .flex_col()
        .bg(tok("bg.overlay"))
        .text_color(tok("fg.primary"));
    let panel = match form.bottom {
        true => panel.right(px(12.0)).bottom(px(12.0)),
        false => panel.top(px(40.0)).w(px(460.0)),
    };
    // 有多行输入框的才收文件；拖到弹层的哪里都行。
    let area_ref = nsh_core::element::element_ref();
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
    let mut col = panel.child(text(form.title.clone()));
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
    let mut first_input = {
        let mut focused = FORM_FOCUSED.lock().expect("form lock");
        // 多行输入框自己记焦点（见 `FormItem::Area`）。
        let area = |i: &FormItem| matches!(i, FormItem::Area { .. });
        let first = focused.get(&handle) != Some(&form.id);
        if !form.items.iter().any(area) {
            focused.insert(handle, form.id.clone());
        }
        first
    };
    for item in form.items {
        col = match item {
            FormItem::Text(s) => col.child(text(s)),
            FormItem::Muted(s) => col.child(text(s).text_color(tok("fg.secondary"))),
            FormItem::Danger(s) => col.child(text(s).text_color(tok("status.error"))),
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
                let field = nsh_core::element::input()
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
                col.child(text(label).text_color(tok("fg.secondary")))
                    .child(field)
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
                let field = nsh_core::element::input()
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
                    .h(px(140.0))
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
                let mut row = view().child(text(format!(" {label} ")));
                if current {
                    row = row.bg(tok("selected"));
                }
                col.child(row.on_press(move |_: &()| form_submit(handle, &action)))
            }
            FormItem::Toggle { key, label, on } => {
                let on = picks.get(&key).map_or(on, |v| v == "1");
                let mark = if on { "[x]" } else { "[ ]" };
                col.child(
                    view()
                        .child(text(format!("{mark} {label}")))
                        .on_press(move |_: &()| {
                            form_pick(handle, &key, if on { "0" } else { "1" }.to_string());
                        }),
                )
            }
            FormItem::Choice {
                key,
                options,
                selected,
            } => {
                let current = picks.get(&key).cloned().unwrap_or(selected);
                let mut row = view().flex_row();
                for (value, label) in options {
                    let key = key.clone();
                    let mut b = view().child(text(format!(" {label} ")));
                    if value == current {
                        b = b.bg(tok("selected"));
                    }
                    row = row.child(b.on_press(move |_: &()| {
                        form_pick(handle, &key, value.clone());
                    }));
                }
                col.child(row)
            }
        };
    }
    if let Some((status, is_error)) = form.status {
        col = col.child(text(status).text_color(if is_error {
            tok("status.error")
        } else {
            tok("fg.secondary")
        }));
    }
    let mut buttons = view().flex_row();
    for b in form.buttons {
        let mut label = text(format!(" [{}] ", b.label));
        if !b.enabled {
            label = label.text_color(tok("fg.tertiary"));
        } else if b.danger {
            label = label.text_color(tok("status.error"));
        }
        let mut el = view().child(label);
        if b.enabled {
            let action = b.action.clone();
            el = el.on_press(move |_: &()| form_submit(handle, &action));
        }
        buttons = buttons.child(el);
    }
    overlay().child(col.child(buttons)).into_element()
}

fn window_body(state: Signal<View>, layouts: Signal<Layouts>, handle: u32) -> AnyElement {
    let sidebar = dynamic(move || {
        let v = state.get();
        // 主窗口才写状态文字。
        let status = match handle {
            0 => v.status.clone(),
            _ => String::new(),
        };
        match crate::nsh_view::sidebar_width(layouts.get().get(&handle)) {
            Some(w) => sidebar_view(handle, w, status, v.sidebars.get(&handle).cloned()),
            None => view().into_element(),
        }
    });
    let body = dynamic(move || match layouts.get().get(&handle) {
        Some(l) => tree(handle, &l.tree, Vec::new()),
        None => text("starting…").into_element(),
    });
    view()
        .flex_1()
        .flex_row()
        // 闭包：换主题时跟着变（根视图本身不重建）。
        .bg(|| AdaptiveColor::from(tok("bg.panel")))
        .text_color(|| AdaptiveColor::from(tok("fg.primary")))
        .child(sidebar)
        .child(view().flex_1().child(body))
        .into_element()
}

/// 新建 pane 的弹层：一个固定在窗口左上、跨过侧栏右缘盖住画布的面板。
fn new_pane_popup(handle: u32, default: String) -> AnyElement {
    let left = crate::nsh_view::DEFAULT_SIDEBAR_PT - 12.0;
    let field = nsh_core::element::input()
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
    let buttons = view()
        .flex_row()
        .child(
            view()
                .child(text(tr!(" 新建 ")))
                .on_press(move |_: &()| submit_current(handle)),
        )
        .child(
            view()
                .child(text(tr!(" 取消 ")))
                .on_press(move |_: &()| close_popup(handle)),
        );
    overlay()
        .child(
            view()
                .absolute()
                .top(px(40.0))
                .left(px(left))
                .w(px(380.0))
                .flex_col()
                .bg(tok("bg.overlay"))
                .text_color(tok("fg.primary"))
                .child(text(tr!("新建 pane：命令")))
                .child(field)
                .child(buttons),
        )
        .into_element()
}

/// 主窗口之外的一个窗口（nsh `window()`：在元素树里即打开，离开树即关闭）。
/// nsh 只在窗口打开时构造一次内容，所以内容是随 `state` / `popups` 变化的 `dynamic`；
/// 窗口由 `each` 按 handle 保持，开关别的窗口不会重建它。
fn extra_window(
    handle: u32,
    title: String,
    (state, layouts): (Signal<View>, Signal<Layouts>),
    popups: Signal<BTreeMap<u32, String>>,
    forms: Signal<Forms>,
) -> AnyElement {
    window()
        .id(format!("w{handle}"))
        .title(title)
        .on_open_change(move |e| {
            if !e.open {
                window_closed(handle);
            }
        })
        .content(move || {
            // 新窗口放到最前面并取得焦点（否则可能开在当前窗口后面，被整个盖住）。
            nsh_core::element::desktop::current_window().focus();
            vec![
                window_body(state, layouts, handle),
                dynamic(move || popup_for(&popups.get(), handle)),
                dynamic(move || form_for(&forms.get(), handle)),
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
}

/// 审查窗口里的一个文字按钮。
fn review_button(handle: u32, label: &str, action: ReviewAction) -> AnyElement {
    view()
        .child(text(format!(" [{label}] ")))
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
                            .child(scroll().w(px(280.0)).bg(tok("bg.sidebar")).child(dynamic(
                                move || {
                                    review_files(
                                        handle,
                                        s.file_lists
                                            .get()
                                            .get(&handle)
                                            .cloned()
                                            .unwrap_or_default(),
                                    )
                                },
                            )))
                            .child(scroll().flex_1().child(dynamic(move || {
                                review_body(
                                    handle,
                                    s.bodies.get().get(&handle).cloned().unwrap_or_default(),
                                )
                            }))),
                    )
                    .into_element(),
            ]
        })
        .into_element()
}

fn review_header(handle: u32, header: Option<ReviewHeader>) -> AnyElement {
    let Some(h) = header else {
        return text(tr!("加载中…")).into_element();
    };
    let mut row = view()
        .flex_row()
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
    let mut col = view().flex_col();
    if files.is_empty() {
        col = col.child(text(tr!("（没有改动）")).text_color(tok("fg.secondary")));
    }
    for f in files {
        if f.uncaptured {
            col = col.child(text(f.label).text_color(tok("fg.tertiary")));
            continue;
        }
        let path = f.path.clone();
        let mut line = view()
            .child(text(f.label))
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
fn sidebar_view(handle: u32, width: f32, status: String, sidebar: Option<Sidebar>) -> AnyElement {
    let mut col = view()
        .w(px(width))
        .flex_col()
        .bg(tok("bg.sidebar"))
        .text_color(tok("fg.primary"))
        .child(text("Berth"));
    if let Some(sb) = sidebar {
        col = col.child(
            view()
                .child(text(sb.inbox_title))
                .on_press(move |_: &()| sidebar_action(handle, SidebarAction::ToggleInbox)),
        );
        let mut list = scroll().flex_1();
        if let Some(items) = sb.inbox {
            if items.is_empty() {
                list = list.child(text(tr!("  （空）")).text_color(tok("fg.secondary")));
            }
            for item in items {
                let id = item.id;
                let mark = if item.unread { "• " } else { "  " };
                let mut line = view()
                    .flex_col()
                    .child(text(format!("{mark}{}", item.title)));
                if !item.body.is_empty() {
                    line = line
                        .child(text(format!("  {}", item.body)).text_color(tok("fg.secondary")));
                }
                list =
                    list.child(line.on_press(move |_: &()| {
                        sidebar_action(handle, SidebarAction::OpenItem(id))
                    }));
            }
            list = list.child(text("──────").text_color(tok("stroke.strong")));
        }
        for entry in sb.entries {
            list = match entry {
                SidebarEntry::Repo {
                    root,
                    name,
                    warnings,
                } => {
                    let (new_root, forget_root) = (root.clone(), root);
                    let mut head = view()
                        .flex_row()
                        .bg(tok("bg.raised"))
                        .child(view().flex_1().child(text(format!("▾ {name}"))))
                        .child(view().child(text(" + worktree ")).on_press(move |_: &()| {
                            sidebar_action(handle, SidebarAction::NewWorktree(new_root.clone()))
                        }))
                        .child(view().child(text(tr!(" 移除 "))).on_press(move |_: &()| {
                            sidebar_action(handle, SidebarAction::ForgetRepo(forget_root.clone()))
                        }));
                    if !warnings.is_empty() {
                        head = head.child(text(" !").text_color(tok("status.working")));
                    }
                    let mut l = list.child(head);
                    for w in warnings {
                        l = l.child(text(format!("  ! {w}")).text_color(tok("status.working")));
                    }
                    l
                }
                SidebarEntry::Worktree(w) => worktree_lines(handle, list, w),
                SidebarEntry::Pane { row, indent } => pane_lines(handle, list, row, indent),
                SidebarEntry::Others => {
                    list.child(view().bg(tok("bg.raised")).child(text(tr!("▾ 其他"))))
                }
            };
        }
        list = list.child(
            view()
                .child(text(tr!("+ 新建")))
                .on_press(move |_: &()| sidebar_action(handle, SidebarAction::New)),
        );
        list = list.child(
            view()
                .child(text(tr!("添加仓库…")))
                .on_press(move |_: &()| sidebar_action(handle, SidebarAction::AddRepo)),
        );
        col = col.child(list);
        for n in sb.notices {
            col = col.child(text(n).text_color(tok("status.error")));
        }
        if let Some(line) = sb.status_line {
            col = col.child(text(line));
        }
        col = col.child(text(sb.footer));
    }
    if !status.is_empty() {
        col = col.child(text(status));
    }
    col.into_element()
}

/// 侧栏里的小按钮。
fn side_button(handle: u32, label: &str, action: SidebarAction) -> AnyElement {
    view()
        .child(text(format!(" {label} ")))
        .on_press(move |_: &()| sidebar_action(handle, action.clone()))
        .into_element()
}

type List = nsh_core::element::Scroll;

/// worktree 行：标题与操作、进度 / 错误、提示、审批卡片（S3c）。
fn worktree_lines(handle: u32, mut list: List, w: WorktreeLine) -> List {
    let mut head = view()
        .flex_row()
        .bg(tok("bg.raised"))
        .child(view().flex_1().child(text(format!(" {}", w.title))))
        .child(side_button(
            handle,
            "+ pane",
            SidebarAction::WorktreePane(w.id.clone()),
        ))
        .child(side_button(
            handle,
            tr!("状态"),
            SidebarAction::WorktreeStatus(w.id.clone()),
        ));
    if !w.main {
        head = head.child(side_button(
            handle,
            tr!("删除"),
            SidebarAction::WorktreeRemove(w.id.clone()),
        ));
    }
    list = list.child(head);
    if let Some((label, url, failed)) = w.pr {
        let mut row = view().flex_row().child(
            view()
                .flex_1()
                .child(text(format!("   {label}")).text_color(if failed {
                    tok("status.error")
                } else {
                    tok("accent")
                }))
                .on_press(move |_: &()| sidebar_action(handle, SidebarAction::OpenPr(url.clone()))),
        );
        if failed {
            row = row.child(side_button(
                handle,
                tr!("交给 agent"),
                SidebarAction::FixChecks(w.id.clone()),
            ));
        }
        list = list.child(row);
    }
    if let Some((line, is_error)) = w.progress {
        let mut row =
            view()
                .flex_row()
                .child(
                    view()
                        .flex_1()
                        .child(text(format!("   {line}")).text_color(if is_error {
                            tok("status.error")
                        } else {
                            tok("fg.secondary")
                        })),
                );
        if w.can_retry {
            row = row.child(side_button(
                handle,
                tr!("重试"),
                SidebarAction::WorktreeRetry(w.id.clone()),
            ));
        }
        list = list.child(row);
    }
    for n in w.notes {
        list = list.child(text(format!("   ! {n}")).text_color(tok("fg.secondary")));
    }
    if !w.pending.is_empty() {
        let mut card = view()
            .flex_col()
            .bg(tok("accent.soft"))
            .child(text(tr!("仓库要运行这些命令")).text_color(tok("status.working")));
        let hashes: Vec<String> = w.pending.iter().map(|(_, h)| h.clone()).collect();
        for (c, _) in w.pending {
            card = card.child(text(c).font_family("monospace"));
        }
        card = card.child(
            view()
                .flex_row()
                .child(side_button(
                    handle,
                    tr!("[批准并运行]"),
                    SidebarAction::Approve {
                        id: w.id.clone(),
                        hashes,
                    },
                ))
                .child(side_button(
                    handle,
                    tr!("[不运行]"),
                    SidebarAction::Skip(w.id.clone()),
                )),
        );
        list = list.child(card);
    }
    list
}

/// pane 行与它的 Feed 卡片。
fn pane_lines(handle: u32, mut list: List, row: SidebarRow, indent: bool) -> List {
    let pad = if indent { "  " } else { "" };
    let (select_id, close_id, review_id) = (row.id.clone(), row.id.clone(), row.id.clone());
    let unread = if row.unread { " •" } else { "" };
    let mut glyph = text(format!("{pad}{}", row.status));
    if let Some(t) = row.ring.token() {
        glyph = glyph.text_color(tok(t));
    }
    let mut main = view()
        .flex_1()
        .flex_row()
        .child(glyph)
        .child(text(format!(" {}{unread}", row.label)));
    if !row.msg.is_empty() {
        main = main.child(text(format!("  {}", row.msg)).text_color(tok("fg.secondary")));
    }
    if !row.hint.is_empty() {
        main = main.tooltip(text(row.hint.clone()));
    }
    let main = main
        .on_press(move |_: &()| sidebar_action(handle, SidebarAction::Select(select_id.clone())));
    let review = view()
        .child(text(tr!(" 审 ")))
        .on_press(move |_: &()| sidebar_action(handle, SidebarAction::Review(review_id.clone())));
    let close = view()
        .child(text(" × "))
        .on_press(move |_: &()| sidebar_action(handle, SidebarAction::Close(close_id.clone())));
    let mut line = view().flex_row().child(main);
    // 已经在这个窗口里显示着的不用再「并」。
    if !row.selected && !row.beside {
        let id = row.id.clone();
        line = line.child(
            view()
                .child(text(tr!(" 并 ")))
                .tooltip(text(tr!("放到当前栏的右边")))
                .on_press(move |_: &()| sidebar_action(handle, SidebarAction::Beside(id.clone()))),
        );
    }
    if row.can_rest {
        let id = row.id.clone();
        line = line.child(
            view()
                .child(text(tr!(" 休 ")))
                .tooltip(text(tr!("休眠：停掉进程省内存，点它时接回会话")))
                .on_press(move |_: &()| sidebar_action(handle, SidebarAction::Rest(id.clone()))),
        );
    }
    line = line.child(review).child(close);
    if row.selected {
        line = line.bg(tok("selected"));
    } else if row.beside {
        line = line.bg(tok("hover"));
    }
    list = list.child(line);
    if !row.tasks.is_empty() {
        list = list.child(text(format!("{pad}   {}", row.tasks)).text_color(tok("accent2")));
    }
    if !row.browser.is_empty() {
        let id = row.id.clone();
        let shown: String = row.browser.chars().take(40).collect();
        list = list.child(
            view()
                .flex_row()
                .child(
                    text(tr!("{pad}   网页 {shown} ", pad = pad, shown = shown))
                        .text_color(tok("fg.secondary")),
                )
                .child(
                    view()
                        .child(text(tr!(" 拾取 ")).text_color(tok("accent")))
                        .tooltip(text(tr!(
                            "在浏览器里点一个元素，把它的 HTML、样式与截图交给这个 agent"
                        )))
                        .on_press(move |_: &()| {
                            sidebar_action(handle, SidebarAction::PickElement(id.clone()))
                        }),
                )
                .tooltip(text(row.browser.clone())),
        );
    }
    if !row.ports.is_empty() {
        let mut ports = view().flex_row().child(text(format!("{pad}   ")));
        for (port, hint) in row.ports {
            ports = ports.child(
                view()
                    .child(text(format!(":{port} ")).text_color(tok("accent")))
                    .tooltip(text(hint))
                    .on_press(move |_: &()| sidebar_action(handle, SidebarAction::OpenPort(port))),
            );
        }
        list = list.child(ports);
    }
    for card in row.cards {
        let id = card.id;
        let c = view()
            .flex_col()
            .bg(tok("accent.soft"))
            .child(text(card.title).text_color(tok("status.working")))
            .child(text(card.summary));
        let mut buttons = view().flex_row();
        for (label, choice) in card.buttons {
            buttons = buttons.child(view().child(text(format!(" [{label}] "))).on_press(
                move |_: &()| sidebar_action(handle, SidebarAction::AnswerFeed(id, choice.clone())),
            ));
        }
        list = list.child(c.child(buttons));
    }
    list
}

/// `path`：从根往下第几个孩子，拖完分隔条时说明是哪一层。
fn tree(handle: u32, node: &LayoutTree, path: Vec<usize>) -> AnyElement {
    match node {
        LayoutTree::Leaf(slot) => native(SURFACE_COMPONENT)
            .prop("slot", serde_json::json!(slot.0))
            .flex_1()
            .into_element(),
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
                    resized(handle, at.clone(), sizes.iter().map(|p| p.0).collect());
                })
                .flex_1();
            for (i, (child, size)) in children.iter().zip(sizes_pt).enumerate() {
                let mut path = path.clone();
                path.push(i);
                let panel = match size {
                    Some(s) => resizable_panel().size(px(*s)),
                    None => resizable_panel(),
                };
                group = group.child(panel.child(tree(handle, child, path)));
            }
            group.into_element()
        }
    }
}
