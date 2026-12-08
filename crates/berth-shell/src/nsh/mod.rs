//! 基于 nsh 的 `ShellHost`（`NshShellHost`）。
//!
//! 线程：`NshShellHost`、槽位注册表、所有画布都在 UI 线程（macOS / Linux 是主线程，Windows 是 nsh 的
//! `nsh-ui` 线程）。根组件 `BerthRoot` 跑在 nsh 的 engine 线程。UI 线程改布局时写全局状态并经
//! `futures_channel` 唤醒 engine 上的任务（nsh 的任务可以被任意线程唤醒）。
//!
//! 每个 `term.surface` 原生组件只是一个容器；画布归注册表所有，按 `slot` 属性挂进容器，所以布局重建时
//! 画布不随 nsh 元素销毁。

use std::cell::{Cell, RefCell};
use std::pin::Pin;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::{Mutex, Once};

use futures_channel::mpsc::{UnboundedSender, unbounded};
use futures_core::Stream;
use nsh_base::{h_resizable, resizable_panel, v_resizable};
use nsh_core::element::desktop::window;
use nsh_core::prelude::*;

use crate::host::{CanvasHost, ShellHost};
use crate::keys::{KeyRoute, ShortcutId, ShortcutStyle, ShortcutTable, route_key};
use crate::layout::{Axis, Layout, LayoutTree};
use crate::registry::{ContainerId, SlotRegistry};
use crate::types::{
    MenuSpec, Notification, PaneId, PanelSpec, PopupHandle, PopupSpec, SlotId, WindowHandle,
    WindowSpec,
};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
mod uiqueue;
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
pub type ShortcutHandler = Box<dyn FnMut(ShortcutId)>;

static SETUP: Mutex<Option<Setup>> = Mutex::new(None);
static TITLE: Mutex<String> = Mutex::new(String::new());
static CURRENT_LAYOUT: Mutex<Option<Layout>> = Mutex::new(None);
static STATUS: Mutex<String> = Mutex::new(String::new());
static WAKE: Mutex<Option<UnboundedSender<()>>> = Mutex::new(None);
static SIDEBAR: Mutex<Option<Sidebar>> = Mutex::new(None);
static SIDEBAR_HANDLER: Mutex<Option<SidebarHandler>> = Mutex::new(None);

/// 侧栏的一行（S1b 计划 3）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SidebarRow {
    pub id: String,
    pub label: String,
    /// 「●」或「✕ 3」。
    pub status: String,
    pub unread: bool,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Sidebar {
    rows: Vec<SidebarRow>,
    footer: String,
}

/// 侧栏上的点击。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidebarAction {
    Select(String),
    Close(String),
    New,
}

/// 在 engine 线程上调用：实现方自己 `post_ui` 回 UI 线程。
pub type SidebarHandler = std::sync::Arc<dyn Fn(SidebarAction) + Send + Sync>;

/// 任意线程调用：替换侧栏内容并重画。
pub fn set_sidebar(rows: Vec<SidebarRow>, footer: String) {
    let next = Some(Sidebar { rows, footer });
    let mut cur = SIDEBAR.lock().expect("sidebar lock");
    if *cur == next {
        return;
    }
    *cur = next;
    drop(cur);
    wake_engine();
}

pub fn set_sidebar_handler(h: Box<dyn Fn(SidebarAction) + Send + Sync>) {
    *SIDEBAR_HANDLER.lock().expect("sidebar handler lock") = Some(std::sync::Arc::from(h));
}

fn sidebar_action(a: SidebarAction) {
    let h = SIDEBAR_HANDLER
        .lock()
        .expect("sidebar handler lock")
        .clone();
    if let Some(h) = h {
        h(a);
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
    fn dispatch(&self, id: ShortcutId) {
        let handler = self.handler.borrow_mut().take();
        if let Some(mut handler) = handler {
            handler(id);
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

    /// 让 `slot` 的画布画一帧。
    pub fn redraw(&self, slot: SlotId) {
        self.with_canvas(slot, |c| c.frame_sink().request_redraw());
    }
}

impl ShellHost for NshShellHost {
    fn open_window(&self, spec: WindowSpec) -> WindowHandle {
        log::warn!(
            "open_window({:?}): P0a has only the main window",
            spec.title
        );
        self.main_window()
    }

    fn close_window(&self, w: WindowHandle) {
        log::warn!("close_window({w:?}) not implemented in P0a");
    }

    fn apply_layout(&self, _w: WindowHandle, layout: &Layout) {
        if let Err(e) = layout.tree.validate() {
            log::error!("layout rejected: {e}");
            return;
        }
        *CURRENT_LAYOUT.lock().expect("layout lock") = Some(layout.clone());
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
                    state.dispatch(id);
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

/// 根组件：声明主窗口（nsh 的宿主窗口不会自己显示），内容按当前布局渲染。
#[component]
pub fn BerthRoot() -> impl IntoElement {
    let (tx, mut rx) = unbounded::<()>();
    // 先登记唤醒端，再读全局状态：之后的任何修改都会唤醒下面的任务。
    *WAKE.lock().expect("wake lock") = Some(tx);
    let layout = signal(CURRENT_LAYOUT.lock().expect("layout lock").clone());
    let status = signal(STATUS.lock().expect("status lock").clone());
    let sidebar = signal(SIDEBAR.lock().expect("sidebar lock").clone());
    let _task = spawn(async move {
        while std::future::poll_fn(|cx| Pin::new(&mut rx).poll_next(cx))
            .await
            .is_some()
        {
            layout.set(CURRENT_LAYOUT.lock().expect("layout lock").clone());
            status.set(STATUS.lock().expect("status lock").clone());
            sidebar.set(SIDEBAR.lock().expect("sidebar lock").clone());
        }
    });
    let title = TITLE.lock().expect("title lock").clone();
    window()
        .id("main")
        .title(title)
        .content(move || dynamic(move || render(layout.get(), status.get(), sidebar.get())))
}

/// 侧栏：标题、可滚动的 pane 列表（点行选中，点「×」关闭）、「+ 新建」、底部连接状态。
fn sidebar_view(width: f32, status: String, sidebar: Option<Sidebar>) -> AnyElement {
    let mut col = view()
        .w(px(width))
        .flex_col()
        .bg(rgb(0xeeeeee))
        .child(text("Berth"));
    if let Some(sb) = sidebar {
        let mut list = scroll().flex_1();
        for row in sb.rows {
            let (select_id, close_id) = (row.id.clone(), row.id.clone());
            let unread = if row.unread { " •" } else { "" };
            let main = view()
                .flex_1()
                .flex_row()
                .child(text(format!("{} {}{unread}", row.status, row.label)))
                .on_press(move |_: &()| sidebar_action(SidebarAction::Select(select_id.clone())));
            let close = view()
                .child(text(" × "))
                .on_press(move |_: &()| sidebar_action(SidebarAction::Close(close_id.clone())));
            let mut line = view().flex_row().child(main).child(close);
            if row.selected {
                line = line.bg(rgb(0xcfd8e6));
            }
            list = list.child(line);
        }
        list = list.child(
            view()
                .child(text("+ 新建"))
                .on_press(|_: &()| sidebar_action(SidebarAction::New)),
        );
        col = col.child(list).child(text(sb.footer));
    }
    if !status.is_empty() {
        col = col.child(text(status));
    }
    col.into_element()
}

fn render(layout: Option<Layout>, status: String, sidebar: Option<Sidebar>) -> AnyElement {
    let sidebar_pt = crate::nsh_view::sidebar_width(layout.as_ref());
    let body = match layout {
        Some(l) => tree(&l.tree),
        None => text("starting…").into_element(),
    };
    let mut row = view().flex_1().flex_row();
    if let Some(w) = sidebar_pt {
        row = row.child(sidebar_view(w, status, sidebar));
    }
    row.child(view().flex_1().child(body)).into_element()
}

fn tree(node: &LayoutTree) -> AnyElement {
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
                Axis::Horizontal => (h_resizable(), "w-px bg-neutral-500"),
                Axis::Vertical => (v_resizable(), "h-px bg-neutral-500"),
            };
            let mut group = group.handle_class(line).flex_1();
            for (child, size) in children.iter().zip(sizes_pt) {
                let panel = match size {
                    Some(s) => resizable_panel().size(px(*s)),
                    None => resizable_panel(),
                };
                group = group.child(panel.child(tree(child)));
            }
            group.into_element()
        }
    }
}
