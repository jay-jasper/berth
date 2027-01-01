//! Berth 窗口（S1b 计划 3）：连 daemon，侧栏列出 pane，画布画选中 pane 的镜像。
//!
//! 线程：`AppModel`、画布、外壳都在 UI 线程。连接线程（`conn::spawn_connect`）把消息经
//! `post_ui` 送回来，按连接代次过滤后交给模型；模型吐出的效果在这里落地。

use berth_i18n::tr;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use crate::palette::{Next, Palette, Step};
use berth_client::client::apply_patch;
use berth_client::paths::Paths;
use berth_render::batch::{Decor, PreeditOverlay};
use berth_render::gpu::{GpuContext, GpuError, GpuOptions};
use berth_render::images::{ImageTextures, Prepared};
use berth_render::renderer::{Renderer, RendererConfig};
use berth_render::sink::{FrameError, FrameSink, SkipReason};
use berth_session::latency::{ECHO_WINDOW, KeyToPresent, LatencyStats};
use berth_session::locate::default_shell;
use berth_shell::host::{CanvasHost, InputHandler, Preedit, ShellHost};
use berth_shell::keys::{
    Chord, KeyCode, KeyInput, Mods, MouseButton, MouseInput, MouseKind, ShortcutId, ShortcutStyle,
    ShortcutTable,
};
use berth_shell::layout::{Axis, Layout};
use berth_shell::nsh::{
    NshShellHost, SidebarAction, close_review_window, open_new_pane_popover, post_ui, set_review,
    set_review_handler, set_sidebar, set_sidebar_handler, set_status, set_window_closed_handler,
};
use berth_shell::types::{AccessibleSnapshot, RectPx, SlotId, WindowHandle, WindowSpec};
use berth_ui_model::images::{Got, ImageLoader};
use berth_ui_model::model::{
    AppModel, CommandKey, ConnState, Effect, Event, Pointer, ScreenFrameIn, ScrollBy, WindowId,
};
use berth_ui_model::review::{Input as ReviewInput, Output as ReviewOutput, ReviewModel};
use berth_ui_model::wtui::Input as WtInput;

use crate::splits::{Side, Splits};
use term_core::graphics::ImagePlacement;
use term_core::{Color, RenderCell, RenderGrid};
use term_proto::frame_msg::Frame;
use term_proto::msg::{
    ClosePane, CommandEnvelope, ImageData, ImageFetch, RunCommand, Snapshot, StopDaemon,
    WindowLayout, command_envelope,
};

use crate::ask::Ask;
use crate::conn::DaemonAt;
use crate::conn::{ConnMsg, Link, spawn_connect};
use crate::fonts::platform_fonts;
use crate::input::{
    Clicks, mouse_is_local, pointer_at, scroll_key, to_proto_key, to_proto_mouse, wheel_step,
};
use crate::message::{message_grid, with_notice};
use crate::settings::Settings;
use crate::sidebar;
use crate::smoke;

/// 主窗口的 id。窗口 id = 外壳的 `WindowHandle` + 1，画布 slot 号 = 窗口 id。
const MAIN: WindowId = 1;
const NEW_PANE: ShortcutId = ShortcutId(1);
const CLOSE_PANE: ShortcutId = ShortcutId(2);
const NEW_WINDOW: ShortcutId = ShortcutId(3);
const PASTE: ShortcutId = ShortcutId(4);
const COPY: ShortcutId = ShortcutId(5);
/// 字号：(键, 快捷键, 增量；None = 复位)。宿主报的是不带 Shift 的键；`+` 是小键盘的。
const ZOOMS: [(char, ShortcutId, Option<f32>); 4] = [
    ('=', ShortcutId(20), Some(1.0)),
    ('+', ShortcutId(21), Some(1.0)),
    ('-', ShortcutId(22), Some(-1.0)),
    ('0', ShortcutId(24), None),
];
/// macOS 上翻看历史的快捷键（别的平台是 Shift 加翻页键，见 `input::scroll_key`）。
const SCROLLS: [(KeyCode, ShortcutId, ScrollBy); 4] = [
    (KeyCode::Up, ShortcutId(10), ScrollBy::HalfPageUp),
    (KeyCode::Down, ShortcutId(11), ScrollBy::HalfPageDown),
    (KeyCode::Home, ShortcutId(12), ScrollBy::Top),
    (KeyCode::End, ShortcutId(13), ScrollBy::Bottom),
];
/// 跳到上一条、下一条命令（Cmd+Shift / Ctrl+Shift 加上下键），复制输出。
const JUMPS: [(KeyCode, ShortcutId, CommandKey); 2] = [
    (KeyCode::Up, ShortcutId(30), CommandKey::Previous),
    (KeyCode::Down, ShortcutId(31), CommandKey::Next),
];
const COPY_OUTPUT: ShortcutId = ShortcutId(32);
/// 分屏（分屏规格 3.2）：向右、向下、收起这一栏。
const SPLIT_RIGHT: ShortcutId = ShortcutId(46);
const SPLIT_DOWN: ShortcutId = ShortcutId(47);
const COLLAPSE: ShortcutId = ShortcutId(48);
/// 给一行打上、去掉书签。
const BOOKMARK: ShortcutId = ShortcutId(49);
/// 看改动（⇧⌘G / Ctrl+Shift+G）：打开当前 pane 的审查。
const REVIEW_CHANGES: ShortcutId = ShortcutId(76);
/// 焦点移到旁边的栏：Cmd+Option / Ctrl+Shift+Alt 加方向键。
const SIDES: [(KeyCode, ShortcutId, Side); 4] = [
    (KeyCode::Left, ShortcutId(50), Side::Left),
    (KeyCode::Right, ShortcutId(51), Side::Right),
    (KeyCode::Up, ShortcutId(52), Side::Up),
    (KeyCode::Down, ShortcutId(53), Side::Down),
];
/// 当前栏临时占满窗口：Cmd+Shift / Ctrl+Shift 加回车。
const MAXIMIZE: ShortcutId = ShortcutId(54);
/// 和旁边的栏换位置：Cmd+Option+Shift 加方向键（别的平台没有合适的键）。
const SWAPS: [(KeyCode, ShortcutId, Side); 4] = [
    (KeyCode::Left, ShortcutId(55), Side::Left),
    (KeyCode::Right, ShortcutId(56), Side::Right),
    (KeyCode::Up, ShortcutId(57), Side::Up),
    (KeyCode::Down, ShortcutId(58), Side::Down),
];
/// 快捷命令：Cmd+Shift+P / Ctrl+Shift+P。
const COMMANDS: ShortcutId = ShortcutId(59);
/// 沿分的方向不到这么长（点）的一栏不再分：每栏至少 100 点（nsh 的下限），加上分隔条。
const MIN_SPLIT_PT: f64 = 202.0;
/// 键盘鼠标这么久没动就当人走开了。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const AWAY_AFTER: std::time::Duration = std::time::Duration::from_secs(120);
/// 布局停下来多久没变才存。
/// 窗口显示着的文件：(标签, 路径, 行, 读的时候的修改时间, 第几次读)。
type FileShown = (String, String, u32, Option<std::time::SystemTime>, u64);

/// 是 / 否的确认用系统的确认框（只在 macOS：别的平台的系统框在 nsh 里还没接好窗口）。
const SHEETS: bool = cfg!(target_os = "macos");

const LAYOUT_SETTLE: std::time::Duration = std::time::Duration::from_secs(1);
const FIND: ShortcutId = ShortcutId(40);
const UNDO_CLOSE: ShortcutId = ShortcutId(41);
const COMPOSE: ShortcutId = ShortcutId(42);
const HAND_OFF: ShortcutId = ShortcutId(43);
/// 连接远端…（S6e）。
const REMOTE: ShortcutId = ShortcutId(44);
/// 给当前 pane 起名字（pane 命名规格 3.3）。
const RENAME: ShortcutId = ShortcutId(45);
/// 设置窗口（Cmd+, / Ctrl+Shift+,）。
const SETTINGS: ShortcutId = ShortcutId(60);
/// 标签（工作区与标签页规格 5.5）：关掉当前标签、下一个、上一个、第 1…9 个。新建标签用 `NEW_PANE`。
const CLOSE_TAB: ShortcutId = ShortcutId(61);
/// 开文件标签：选文件框。
const OPEN_FILE: ShortcutId = ShortcutId(73);
const NEXT_TAB: ShortcutId = ShortcutId(62);
const PREV_TAB: ShortcutId = ShortcutId(63);
/// 菜单「检查更新…」（C1）。
const CHECK_UPDATE: ShortcutId = ShortcutId(74);
/// 菜单「配对新设备…」（ADE F6）。
const PAIR_DEVICE: ShortcutId = ShortcutId(75);
const TAB_N: [ShortcutId; 9] = [
    ShortcutId(64),
    ShortcutId(65),
    ShortcutId(66),
    ShortcutId(67),
    ShortcutId(68),
    ShortcutId(69),
    ShortcutId(70),
    ShortcutId(71),
    ShortcutId(72),
];

/// 在新的 Berth 进程里连 `name` 这台远端（一个进程只连一个 daemon，S6e 计划 2）。
fn open_remote(name: &str) {
    let spawned = std::env::current_exe().and_then(|exe| {
        std::process::Command::new(exe)
            .args(["--remote", name])
            .stdin(std::process::Stdio::null())
            .spawn()
    });
    match spawned {
        // 它退出时收掉，不留僵尸进程。
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(e) => set_status(&tr!("开不了远端窗口：{e}", e = e)),
    }
}

/// 表单上点了一台远端，或者取消：收起表单。
fn picked_or_cancel(s: &berth_shell::form::Submit) -> bool {
    s.action.starts_with("remote:") || s.action == berth_shell::form::CANCEL
}
/// 查找框里停了这么久没打字才找。
const FIND_SETTLE: std::time::Duration = std::time::Duration::from_millis(150);
/// 链接的地址至少在画面上显示了这么久，点了才打开。
const LINK_SETTLE: std::time::Duration = std::time::Duration::from_millis(300);
/// 一次最多粘贴多少字节。
const MAX_PASTE: usize = 8 * 1024 * 1024;

/// 每一栏一个画布槽位（分屏规格 3.1）。
pub(crate) fn slot(w: WindowId) -> SlotId {
    SlotId(u32::try_from(w).unwrap_or(u32::MAX))
}

/// 系统窗口的外壳句柄。`w` 是系统窗口的编号，不是分出来的栏（见 `App::window`）。
fn handle(w: WindowId) -> WindowHandle {
    WindowHandle(u32::try_from(w.saturating_sub(1)).unwrap_or(u32::MAX))
}

fn window_of(h: WindowHandle) -> WindowId {
    u64::from(h.0) + 1
}
/// 图片纹理总共多少字节（各窗口合计）。
const IMAGE_TEXTURES: u64 = 256 << 20;
/// 每攒这么多个按键到上屏的样本打印一行。
const LATENCY_EVERY: usize = 50;
/// 过期画面（断线中）的前景色：暗灰。
const STALE_FG: Color = Color::Indexed(8);

thread_local! {
    // 退出时不拆（见 `KeepAtExit`）：App 拿着渲染器的回调。
    static APP: berth_shell::nsh::KeepAtExit<App> =
        const { berth_shell::nsh::KeepAtExit(RefCell::new(None)) };
}

/// 画布这一侧的状态（焦点、预编辑、延迟计时）。
struct CanvasState {
    focused: bool,
    preedit: Option<Preedit>,
    last_skip: Option<SkipReason>,
    grid_size: Option<(u16, u16)>,
    /// 单元格的像素大小（画过一帧才知道）。
    cell: (u32, u32),
    /// 画布有多大（点）。
    size_pt: Option<(f64, f64)>,
    /// 上一次发出去的鼠标移动：(列, 行, 按着的键)。没换格子的移动不重发。
    last_move: Option<(u32, u32, u32)>,
    /// 现在按着的那次鼠标按下归窗口自己（按下时按着 Shift）：它的拖动与松开也不发给程序。
    mouse_local: Vec<MouseButton>,
    clicks: Clicks,
    /// 正在拖选区时最后的位置：(行, 格, 缝)。拖出画面停着不动时按它继续滚。
    drag: Option<(i32, u16, u16)>,
    /// 自动滚动的下一次已经排好了：同时只有一条。
    drag_timer: bool,
    /// 按着 Cmd / Ctrl 的鼠标在哪一格。
    hover: Option<(u16, u16)>,
    /// 这一次左键按下点的是链接：它的拖动与松开都不算。
    link_press: bool,
    /// 这一次左键按下被块头的「↻ ⋯」、「回到底部」吞掉了：它的拖动与松开也不交给选字
    ///（不然「选中即复制」会把旧选区再复制一次）。
    button_press: bool,
    /// 画面上现在显示着的链接地址，从什么时候起。
    link_shown: Option<(String, Instant)>,
    /// 这个窗口的字号比设置里的大多少（快捷键调的，不落盘）。
    zoom: f32,
    latency: KeyToPresent,
    stats: LatencyStats,
    since_report: usize,
    /// 分段计时：按键时刻与 UI 线程收到屏幕帧的时刻。
    stage: Option<(Instant, Option<Instant>)>,
    /// 按键 → 收到屏幕帧、收到 → 取到画布、取到 → 提交完成。
    stages: [LatencyStats; 3],
    ime_sent: Option<(RectPx, String)>,
    /// 无障碍：上一帧的画面、上次交给画布的快照（不含播报）、待播报的新输出。
    a11y_seen: Option<crate::a11y::Seen>,
    a11y_sent: AccessibleSnapshot,
    announcer: crate::a11y::Announcer,
    /// 补播报已经排好了：同时只有一条。
    a11y_timer: bool,
}

impl CanvasState {
    fn new() -> CanvasState {
        CanvasState {
            focused: false,
            preedit: None,
            last_skip: None,
            grid_size: None,
            cell: (0, 0),
            size_pt: None,
            last_move: None,
            mouse_local: Vec::new(),
            clicks: Clicks::default(),
            drag: None,
            drag_timer: false,
            hover: None,
            link_press: false,
            button_press: false,
            link_shown: None,
            zoom: 0.0,
            latency: KeyToPresent::new(),
            stats: LatencyStats::new(1000),
            since_report: 0,
            stage: None,
            stages: std::array::from_fn(|_| LatencyStats::new(1000)),
            ime_sent: None,
            a11y_seen: None,
            a11y_sent: AccessibleSnapshot::default(),
            announcer: crate::a11y::Announcer::default(),
            a11y_timer: false,
        }
    }
}

pub struct App {
    shell: NshShellHost,
    paths: Paths,
    settings: RefCell<Settings>,
    model: RefCell<AppModel>,
    link: RefCell<Option<Link>>,
    /// 当前连接的代次：其他代次的消息丢弃。
    generation: Cell<u64>,
    /// daemon 状态的完整镜像（重连时作为 resume 的基础）。
    snapshot: RefCell<Option<Snapshot>>,
    /// 哪几栏在哪个系统窗口里（分屏规格 3.1）。
    splits: RefCell<Splits>,
    /// 存着的布局用过了（只在第一次连上时用）。
    restored: Cell<bool>,
    /// 每个窗口看哪个工作区的哪个标签（工作区与标签页规格）。
    tabs: RefCell<crate::tabs::WindowTabs>,
    /// 每个窗口：最后一次与 daemon 对上的标签分屏、自己改了正要交（或刚交）的。
    tab_kept: RefCell<HashMap<WindowId, crate::tabs::Kept>>,
    /// 等着改动标签出现的窗口与 pane（出现后切过去）。
    pending_review: RefCell<HashMap<WindowId, (String, Instant)>>,
    /// 审查页开好后要选中的文件（右栏的改动面板点的）：按窗口 handle。
    review_select: RefCell<HashMap<u32, String>>,
    /// 等着文件标签出现的窗口与路径（出现后切过去）。
    pending_file: RefCell<HashMap<WindowId, (String, Instant)>>,
    /// 窗口显示着的文件：标签、路径、行、读的时候的修改时间（得到焦点时变了就重读）。
    file_shown: RefCell<HashMap<WindowId, FileShown>>,
    /// 要新开标签的窗口：它新建的 pane 出现后切到那个 pane 的标签（分了屏也是）。
    new_tab: RefCell<std::collections::HashSet<WindowId>>,
    /// 等着按 daemon 的分屏重摆的窗口（`show_tab` 排在下一轮）。
    relayout: RefCell<std::collections::HashSet<WindowId>>,
    /// 上次交给 daemon 的窗口列表。
    windows_kept: RefCell<Vec<term_proto::msg::WindowView>>,
    /// 系统菜单：平时的（带快捷键）、录快捷键时的（不带）。
    menus: RefCell<(
        Vec<berth_shell::nsh::menus::MenuSpec>,
        Vec<berth_shell::nsh::menus::MenuSpec>,
    )>,
    /// 开着的设置窗口（窗口 id）。
    prefs: Cell<Option<WindowId>>,
    /// 系统确认框：每一栏在等的那一次的编号，与下一个编号。
    sheets: RefCell<HashMap<WindowId, u64>>,
    next_sheet: Cell<u64>,
    /// 正在后台模糊的背景图（同一张不重复做）。
    blurring: RefCell<Option<(std::path::PathBuf, f32)>>,
    /// 正在后台做的水墨晕染。
    washing: RefCell<Option<std::path::PathBuf>>,
    /// 光标闪烁：现在是暗的那半拍；定时器在跑。
    blink_off: Cell<bool>,
    blink_running: Cell<bool>,
    /// 最近一次按键：之后一个闪烁周期里光标一直亮着（闪烁从按键时重新开始数）。
    last_key: Cell<Option<Instant>>,
    /// 每个标签的分屏交过几次（只改了大小的停下来才交，晚到的旧的作废）。
    layout_moves: RefCell<HashMap<String, u64>>,
    /// 每一栏的画布状态。
    canvases: RefCell<HashMap<WindowId, CanvasState>>,
    /// 收件箱面板打开着的窗口（S2b）。
    inbox_open: RefCell<std::collections::HashSet<WindowId>>,
    /// 每个系统窗口的 worktree 弹层与请求（S3c）。
    wtui: RefCell<HashMap<WindowId, berth_ui_model::wtui::WtUi>>,
    /// 冒烟：仓库出现在侧栏的树里了。
    smoke_tree_seen: Cell<bool>,
    /// 打开着的审查窗口（S3b）：外壳的 handle → 模型。
    reviews: RefCell<HashMap<u32, ReviewModel>>,
    /// 冒烟：审查窗口收到过回复。
    smoke_review_seen: Cell<bool>,
    /// 最近获得焦点的窗口：快捷键作用在它上面。
    current: Cell<WindowId>,
    /// 人走开了（`check_presence`）。
    away: Cell<bool>,
    /// 开过几次快捷命令的弹层。
    palettes: Cell<u64>,
    /// 比现在新的版本（`[update] check` 打开时才会有）。
    update: RefCell<Option<String>>,
    /// 别的机器（ADE F5）：名字 → 现在怎样（只在本机窗口里看）。
    hosts: RefCell<std::collections::BTreeMap<String, HostState>>,
    /// 正在后台连着的远端（名字与传输命令）：配置改了才重来。
    watched: RefCell<Vec<(String, Vec<String>)>>,
    /// 设置窗口里外观页的改动：停下 0.6 秒才写（拖滑块不连着写文件）。变了就是又改了。
    appearance_gen: Cell<u64>,
    /// 右键菜单是在哪一栏弹的（选了的项对那一栏做，不是对有焦点的那栏）。
    menu_target: Cell<Option<WindowId>>,
    /// 自动更新走到哪一步了（C1）。
    auto_update: RefCell<AutoUpdate>,
    gpu: Rc<GpuContext>,
    /// 等用户确认的事（粘贴、剪贴板、链接），每一栏一件。
    asks: RefCell<HashMap<WindowId, Ask>>,
    /// 各系统窗口的 Compose 框（S5d）：跟着当前栏的 pane 走。
    composes: RefCell<HashMap<WindowId, berth_ui_model::compose::Compose>>,
    /// 现代输入框：每个 pane 一个（草稿、历史、候选）。
    shells: RefCell<HashMap<String, berth_ui_model::shell_input::ShellInput>>,
    /// 侧栏收起来的窗口（标题栏的侧栏开关）。
    sidebar_hidden: RefCell<HashSet<WindowId>>,
    /// 每个 pane 从输入框执行过几次、最后一条是什么（失败条写命令用）。
    runs: RefCell<HashMap<String, (u64, String)>>,
    /// 失败条点了「×」：那一次（`runs` 的序号）不再出。
    shelf_dismissed: RefCell<HashMap<String, u64>>,
    /// 各 pane 没提交的改动文件数：(问的时间, 数)。输入框的「± N」胶囊用。
    change_counts: RefCell<HashMap<String, ChangeCache>>,
    /// 从「看改动」的文件菜单打开的审查：窗口 → 要选中的文件（审查打开后切到没提交的改动、选中它）。
    review_focus: RefCell<HashMap<u32, String>>,
    /// 命令面板用的风格（名字、英文名）、主题名单：列的时间（5 秒内不再读目录）。
    look_list: RefCell<Option<LookList>>,
    /// 输入框小标签弹的菜单：哪一栏、哪个 pane、每一项选了执行什么（`None` = 弹选文件夹框）。
    chip_choices: RefCell<Option<ChipChoices>>,
    /// 各窗口开着的右栏：哪个面板、文件面板在看哪个目录（None = pane 的当前目录）。
    rail_open: RefCell<HashMap<WindowId, (berth_theme::form::RailPanel, Option<String>)>>,
    /// 文件面板要列 .gitignore 忽略的窗口。
    rail_show_ignored: RefCell<HashSet<WindowId>>,
    /// 拖过的右栏宽度（存进 ui-state.toml）。
    rail_width: Cell<Option<u32>>,
    /// 命令面板最近执行过的条目 id（存进 ui-state）。
    palette_recent: RefCell<Vec<String>>,
    /// 各窗口上一次看到的「shell 在等输入」：变了才重画表单。
    shell_ready: RefCell<HashMap<WindowId, bool>>,
    /// 各系统窗口现在的弹层：(哪一栏的, id（空 = 没有）)。
    form_shown: RefCell<HashMap<WindowId, (WindowId, String)>>,
    /// 问过要不要恢复的 pane（S6c）：这次运行不再问。
    restore_asked: RefCell<std::collections::HashSet<String>>,
    /// 查找框里动过多少次（打字停下来才找）。
    find_typed: Cell<u64>,
    /// 终端图片：正在取的，与取好的纹理（S4c 计划 3）。换连接时都作废。
    images: RefCell<ImageLoader>,
    textures: RefCell<ImageTextures>,
    smoke: bool,
    smoke_created: Cell<bool>,
    /// 这个进程里问过欢迎了（没答就退出的，下次启动再问）。
    welcome_asked: Cell<bool>,
    /// 冒烟：已经开始往 pane 里打印图片。
    smoke_image_started: Cell<bool>,
    /// 冒烟分屏走到哪一步、那一步之前第一栏有多少列；是不是排了一次重画。
    smoke_step: Cell<(u8, u16)>,
    smoke_tick: Cell<bool>,
    /// 冒烟收尾中：daemon 是我们自己停的，不再重连（否则会把它重新拉起来，留下一个 daemon）。
    shutting_down: Cell<bool>,
    /// 窗口里显示着的 Chat pane 的卡片（C4）。
    chats: RefCell<crate::chat_panes::Caches>,
    /// 远端窗口里刚查过 DNS 的地址（再进 `open_link` 时不再查）与其中解析到本机的。
    resolved: RefCell<HashSet<String>>,
    local_names: RefCell<HashSet<String>>,
    /// 上次显示的连接错误（同样的错误不重复刷新状态行）。
    last_error: RefCell<String>,
    /// 这个进程连的远端（S6e：`--remote NAME`）；None = 本机。一个进程只连一个 daemon。
    remote: Option<RemoteTarget>,
    /// 点远端端口时建的转发（远端复制与转发规格 3.4）。
    forwards: RefCell<crate::forward::Forwards>,
}

/// 远端：配置里的名字（连它的命令每次连的时候从配置里找，改了配置就用新的）。
struct RemoteTarget {
    name: String,
}

/// 外来的文字放进状态行：去掉控制字符，最多 300 个字。
fn short(text: &str) -> String {
    sidebar::clean(text).chars().take(300).collect()
}

/// 窗口标题：远端进程写上机器名（名字来自命令行：去掉控制字符与改变书写方向的字符，最多 40 个字）。
pub fn window_title() -> String {
    match remote_arg() {
        Some(name) => format!(
            "Berth — {}",
            sidebar::clean(&name).chars().take(40).collect::<String>()
        ),
        None => "Berth".into(),
    }
}

/// `--remote NAME`（S6e）。
pub fn remote_arg() -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    let i = args.iter().position(|a| a == "--remote")?;
    args.get(i + 1).cloned()
}

/// 地址里要查 DNS 的名字（不是字面的 IP、不是已经认得的本机名字）；小写、去掉末尾的点。
fn dns_name(uri: &str) -> Option<String> {
    let (scheme, rest) = uri.split_once("://")?;
    if scheme.eq_ignore_ascii_case("file") || local_address(uri) {
        return None;
    }
    let authority = rest.split(['/', '?', '#', '\\']).next().unwrap_or("");
    let host = authority.rsplit('@').next().unwrap_or("");
    if host.starts_with('[') {
        return None;
    }
    let host = host
        .split(':')
        .next()
        .unwrap_or("")
        .trim_end_matches('.')
        .to_ascii_lowercase();
    let literal = host.parse::<std::net::Ipv4Addr>().is_ok();
    (!host.is_empty() && !literal).then_some(host)
}

/// 这个名字解析出来是本机（环回、未指定的地址）：`localtest.me`、`127.0.0.1.nip.io` 一类。解析不了算不是。
fn resolves_here(host: &str) -> bool {
    use std::net::ToSocketAddrs;
    (host, 80).to_socket_addrs().is_ok_and(|mut addrs| {
        addrs.any(|a| {
            // `::ffff:127.0.0.1` 这样的映射地址也算。
            let ip = match a.ip() {
                std::net::IpAddr::V6(v6) => v6
                    .to_ipv4_mapped()
                    .map_or(std::net::IpAddr::V6(v6), std::net::IpAddr::V4),
                v4 => v4,
            };
            ip.is_loopback() || ip.is_unspecified()
        })
    })
}

/// 地址指向「这台机器自己」：远端窗口里这样的地址在本机打开是错的（S6e）。
/// 名字解析到本机的另外查（[`resolves_here`]，要查 DNS，不在界面线程上做）。
fn local_address(uri: &str) -> bool {
    let Some((scheme, rest)) = uri.split_once("://") else {
        return false;
    };
    // 远端的文件路径在本机没有意义（终审 I3）。
    if scheme.eq_ignore_ascii_case("file") {
        return true;
    }
    let authority = rest.split(['/', '?', '#', '\\']).next().unwrap_or("");
    let host = authority.rsplit('@').next().unwrap_or("");
    let host = match host.strip_prefix('[') {
        Some(v6) => {
            let v6 = v6.split(']').next().unwrap_or("");
            return v6.parse::<std::net::Ipv6Addr>().is_ok_and(|a| {
                a.is_loopback()
                    || a.is_unspecified()
                    || a.to_ipv4_mapped()
                        .is_some_and(|v4| v4.is_loopback() || v4.is_unspecified())
            });
        }
        None => host.split(':').next().unwrap_or(""),
    }
    .trim_end_matches('.')
    .to_ascii_lowercase();
    // 全是数字（十进制、十六进制、八进制、点分不全）的：浏览器当成 IPv4 地址，可能就是本机。一律不开。
    let numeric = !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_hexdigit() || c == '.' || c == 'x');
    let dotted_digits = host
        .split('.')
        .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
    host == "localhost"
        || host.ends_with(".localhost")
        || host.is_empty()
        || (numeric && (dotted_digits || host.starts_with("0x") || !host.contains('.')))
}

fn with_app(f: impl FnOnce(&Rc<App>)) {
    let app = APP.with(|a| a.0.borrow().clone());
    if let Some(app) = app {
        f(&app);
    }
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

impl App {
    /// 限流时攒下的新输出，到时候了补播。
    fn flush_announcements(&self, w: WindowId) {
        let snap = {
            let mut canvases = self.canvases.borrow_mut();
            let Some(c) = canvases.get_mut(&w) else {
                return;
            };
            c.a11y_timer = false;
            let now = Instant::now();
            let Some(lines) = c.announcer.take(now) else {
                // 中间有一帧先播过了、又攒了新的：接着排。
                schedule_flush(w, c, now);
                return;
            };
            AccessibleSnapshot {
                new_output: lines,
                ..c.a11y_sent.clone()
            }
        };
        self.shell
            .with_canvas(slot(w), |cv| cv.set_accessible_text(snap));
    }

    fn connect(self: &Rc<App>) {
        if self.shutting_down.get() {
            return;
        }
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        let base = self.snapshot.borrow().clone();
        let deliver = |g, msg| post_ui(Box::new(move || with_app(|a| a.on_conn(g, msg))));
        match self.daemon_at() {
            DaemonAt::Local(paths) => spawn_connect(generation, paths, base, true, deliver),
            DaemonAt::Remote(argv) if !argv.is_empty() => {
                crate::conn::spawn_connect_command(generation, argv, base, deliver)
            }
            DaemonAt::Remote(_) => {
                let name = self
                    .remote
                    .as_ref()
                    .map(|r| sidebar::clean(&r.name))
                    .unwrap_or_default();
                set_status(&tr!(
                    "配置文件里没有叫 {name} 的远端（改了配置会再试）",
                    name = name
                ));
                self.apply(Event::ConnectStopped);
            }
        }
    }

    /// 连的是 `ssh` 配的远端时它的名字。
    fn ssh_remote(&self) -> Option<String> {
        self.ssh_target().map(|(name, _)| name)
    }

    /// 连的是 `ssh` 配的远端时它的名字与 ssh 目标。
    fn ssh_target(&self) -> Option<(String, String)> {
        let name = &self.remote.as_ref()?.name;
        self.settings
            .borrow()
            .remotes()
            .into_iter()
            .find(|x| &x.name == name)
            .and_then(|x| match x.via {
                berth_client::config::RemoteVia::Ssh(target) => Some((x.name, target)),
                berth_client::config::RemoteVia::Command(_) => None,
            })
    }

    /// 点了远端 pane 的端口：转到本机（已转发的直接用），再在本机打开。
    fn open_remote_port(&self, w: WindowId, port: u16) {
        let Some((name, target)) = self.ssh_target() else {
            set_status(&tr!(
                "端口 {port} 在远端上；用 command 配的远端不能转发到本机",
                port = port
            ));
            return;
        };
        let name = sidebar::clean(&name);
        let started = self.forwards.borrow_mut().ensure(&target, port);
        match started {
            Ok((local, None)) => open_port(w, FORWARDED, local),
            Ok((local, Some(ssh))) => {
                set_status(&tr!(
                    "正在把 {name} 的端口 {port} 转到本机 :{local}…",
                    name = name,
                    port = port,
                    local = local
                ));
                std::thread::spawn(move || {
                    let ready =
                        crate::forward::wait_ready(local, &ssh, std::time::Duration::from_secs(10));
                    post_ui(Box::new(move || {
                        with_app(|a| a.forward_ready(w, port, local, &ssh, ready));
                    }));
                });
            }
            Err(e) => set_status(&tr!(
                "转发 {name} 的端口 {port}：{e}",
                name = name,
                port = port,
                e = e
            )),
        }
    }

    fn forward_ready(
        &self,
        w: WindowId,
        port: u16,
        local: u16,
        ssh: &crate::forward::Ssh,
        ready: Result<(), String>,
    ) {
        match ready {
            Ok(()) => {
                set_status(&tr!(
                    "远端端口 {port} 已转到本机 :{local}",
                    port = port,
                    local = local
                ));
                open_port(w, FORWARDED, local);
            }
            Err(e) => {
                self.forwards.borrow_mut().drop_port(port, ssh);
                set_status(&tr!(
                    "转发端口 {port} 没建成：{v}",
                    port = port,
                    v = short(&e)
                ));
            }
        }
        self.update_sidebar();
    }

    /// 这个进程连的 daemon：本机，或配置里的那台远端（没有这个名字时是空的命令）。
    fn daemon_at(&self) -> DaemonAt {
        match &self.remote {
            None => DaemonAt::Local(self.paths.clone()),
            Some(r) => DaemonAt::Remote(
                self.settings
                    .borrow()
                    .remotes()
                    .into_iter()
                    .find(|x| x.name == r.name)
                    .map(|x| x.argv())
                    .unwrap_or_default(),
            ),
        }
    }

    fn on_conn(self: &Rc<App>, generation: u64, msg: ConnMsg) {
        if generation != self.generation.get() {
            return; // 旧连接的消息（`Connected` 带的写端随之丢弃，daemon 收到 Bye）
        }
        match msg {
            ConnMsg::Connected {
                snapshot,
                writer,
                warnings,
            } => {
                if !self.last_error.borrow().is_empty() {
                    self.last_error.borrow_mut().clear();
                    set_status("");
                }
                // 远端的提示（没开 linger）：本机的 daemon 也会说，但那是给远端机器准备的话。
                if self.remote.is_some() && !warnings.is_empty() {
                    let text: Vec<String> = warnings.iter().map(|w| short(w)).collect();
                    let all: Vec<String> = text.into_iter().collect();
                    set_status(&all.join(tr!("；")));
                }
                *self.link.borrow_mut() = Some(Link::new(writer));
                *self.images.borrow_mut() = ImageLoader::default();
                self.textures.borrow_mut().clear();
                *self.snapshot.borrow_mut() = Some(snapshot.clone());
                let empty = snapshot.panes.is_empty();
                self.restore_layouts(&snapshot);
                // 断线期间的改动没交上：连上后按 daemon 的重新对一遍。
                self.tab_kept.borrow_mut().clear();
                self.windows_kept.borrow_mut().clear();
                self.apply(Event::Connected(snapshot));
                // 断线期间的 ReviewChanged 收不到：重连后每个审查窗口重新拉取。
                self.review_all(|| ReviewInput::Reconnected);
                // worktree 弹层里在途的请求不会有回复了。
                let windows: Vec<WindowId> = self.wtui.borrow().keys().copied().collect();
                for w in windows {
                    self.wt_input(w, berth_ui_model::wtui::Input::Reconnected);
                }
                if self.smoke && !self.smoke_created.replace(true) {
                    if empty {
                        self.new_pane(MAIN);
                    }
                    // 冒烟也开第二个窗口：两个窗口都画出 pane 才算通过（多窗口在三平台 CI 上验证）。
                    self.new_window();
                    // 再为第一个 pane 开一个审查窗口（没有画布的窗口在三平台上能开、能拿到数据）。
                    self.smoke_review(Instant::now() + std::time::Duration::from_secs(5));
                    // 加一个仓库：侧栏的树与 worktree 的请求通道（S3c）。
                    self.smoke_repo();
                }
            }
            ConnMsg::Event(ev) => {
                if let Event::Patch(p) = &ev
                    && let Some(s) = self.snapshot.borrow_mut().as_mut()
                {
                    apply_patch(s, p.clone());
                }
                if let Event::Screen(frame) = &ev {
                    self.screen_arrived(frame);
                }
                if let Event::Patch(p) = &ev {
                    for op in &p.ops {
                        if let Some(term_proto::msg::state_op::Op::ReviewChanged(c)) = &op.op {
                            let root = c.root.clone();
                            self.review_all(move || ReviewInput::Changed { root: root.clone() });
                        }
                    }
                }
                self.apply(ev);
            }
            ConnMsg::Image(d) => self.image_arrived(d),
            ConnMsg::Lost => self.lost(),
            ConnMsg::Failed { text: e, retry } => {
                log::warn!("connect: {e}");
                if self.smoke {
                    eprintln!("berth: connect failed: {e}");
                }
                // 侧栏状态行写明原因（例如找不到 berthd），同样的错误不重复刷新（审查 I3）。
                if *self.last_error.borrow() != e {
                    set_status(&tr!("连不上 daemon：{v}", v = short(&e)));
                    *self.last_error.borrow_mut() = e.clone();
                }
                if !retry {
                    // 再试也一样（认证失败、远端没装 Berth、版本不对）：说清楚，停下；改了配置会再试。
                    let to = self.remote.as_ref().map_or(String::new(), |r| {
                        tr!("连不上 {v}：", v = sidebar::clean(&r.name))
                    });
                    set_status(&format!(
                        "{to}{}{}",
                        short(&e),
                        install_hint(self.ssh_remote().as_deref(), &e)
                    ));
                    self.apply(Event::ConnectStopped);
                    return;
                }
                let first = self.model.borrow().conn() == ConnState::Connecting;
                self.apply(if first {
                    Event::Disconnected
                } else {
                    Event::ReconnectFailed
                });
            }
        }
    }

    /// 各窗口现在看得见的图片。
    fn visible_images(&self) -> HashSet<u64> {
        let model = self.model.borrow();
        let canvases = self.canvases.borrow();
        canvases
            .keys()
            .flat_map(|w| model.screen_images(*w))
            .map(|p| p.handle)
            .collect()
    }

    /// 窗口 `w` 画面上的图片里还没有的：向 daemon 要。画帧时调，所以看不见的窗口不取。
    fn fetch_images(self: &Rc<App>, w: WindowId) {
        let fetches = {
            let model = self.model.borrow();
            // 快照还没来：手上的放置是旧的，句柄可能已经不是那张图。
            if model.conn() != ConnState::Connected || model.is_stale(w) {
                return;
            }
            let Some(pane) = model.selected(w) else {
                return;
            };
            let images = model.screen_images(w);
            if images.is_empty() {
                return;
            }
            let mut textures = self.textures.borrow_mut();
            textures.forget_full(&self.visible_images());
            let handles = images.iter().map(|p| p.handle);
            self.images
                .borrow_mut()
                .want(pane, handles, |h| textures.contains(h))
        };
        for f in fetches {
            self.send_fetch(f);
        }
    }

    fn send_fetch(self: &Rc<App>, f: ImageFetch) {
        let sent = self
            .link
            .borrow_mut()
            .as_mut()
            .is_none_or(|l| l.send(&Frame::ImageFetch(f)));
        if !sent {
            self.lost();
        }
    }

    fn image_arrived(self: &Rc<App>, d: ImageData) {
        let got = self.images.borrow_mut().data(d);
        match got {
            Got::Ignored => {}
            Got::More(f) => self.send_fetch(f),
            // 腾出了位置：画一帧，接着取别的。
            Got::Gone => self.redraw_all(),
            Got::Done(raw) => {
                let generation = self.generation.get();
                let max = self.gpu.device.limits().max_texture_dimension_2d;
                // 解码、生成 mipmap、上传都在这个线程上：大图不卡界面。
                let (device, queue) = (self.gpu.device.clone(), self.gpu.queue.clone());
                let handle = raw.handle;
                // 不管成不成都要有结果：否则它一直占着一个名额，两次之后再也不取图了。
                let done = move |image| {
                    post_ui(Box::new(move || {
                        with_app(|a| a.image_decoded(generation, handle, image))
                    }));
                };
                let spawned = std::thread::Builder::new()
                    .name("berth-image".into())
                    .spawn(move || {
                        let decoded = std::panic::catch_unwind(|| crate::images::decode(raw, max))
                            .unwrap_or_else(|_| Err("decoder panicked".into()));
                        let decoded = decoded
                            .inspect_err(|e| log::warn!("image {handle}: {e}"))
                            .ok();
                        done(
                            decoded
                                .and_then(|d| berth_render::images::prepare(&device, &queue, &d)),
                        );
                    });
                if let Err(e) = spawned {
                    log::warn!("image {handle}: {e}");
                    done(None);
                }
            }
        }
    }

    fn image_decoded(&self, generation: u64, handle: u64, image: Option<Prepared>) {
        if generation != self.generation.get() {
            return; // 上一条连接的图
        }
        self.images.borrow_mut().decoded(handle);
        let visible = self.visible_images();
        self.textures
            .borrow_mut()
            .insert_prepared(handle, image, &visible);
        self.redraw_all();
    }

    fn redraw_all(&self) {
        let windows: Vec<WindowId> = self.canvases.borrow().keys().copied().collect();
        for w in windows {
            post_ui(Box::new(move || with_app(|a| a.shell.redraw(slot(w)))));
        }
    }

    /// 冒烟：在第一个窗口的 shell 里打印一张 2×2 的图，直到它画出来（shell 可能还没准备好，隔一会儿再试）。
    fn smoke_image(self: &Rc<App>) {
        if smoke::seen(smoke::IMAGE) || self.shutting_down.get() {
            return;
        }
        self.apply(Event::Text {
            window: MAIN,
            text: "printf '\\033_Ga=T,q=2,f=24,s=2,v=2,c=4,r=2;////////////////\\033\\\\'\r".into(),
        });
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(2));
            post_ui(Box::new(|| with_app(|a| a.smoke_image())));
        });
    }

    /// 连接断了（读到结尾或写失败）：作废这一代，交给模型排重连。
    fn lost(self: &Rc<App>) {
        // 断开时转发一起结束（规格 3.4）；重连后再点端口会重建。
        self.forwards.borrow_mut().stop_all();
        *self.link.borrow_mut() = None;
        self.generation.set(self.generation.get() + 1);
        self.apply(Event::Disconnected);
    }

    fn screen_arrived(&self, frame: &ScreenFrameIn) {
        let pane = match frame {
            ScreenFrameIn::Snapshot(s) => &s.pane,
            ScreenFrameIn::Delta(d) => &d.pane,
        };
        // Chat pane 来了新的屏幕：卡片变了，再问一次。
        if self.chats.borrow().contains_key(pane.as_str()) {
            let pane = pane.clone();
            post_ui(Box::new(move || with_app(|a| a.ask_chat(pane))));
        }
        let model = self.model.borrow();
        let mut canvases = self.canvases.borrow_mut();
        for (w, c) in canvases.iter_mut() {
            if model.selected(*w) != Some(pane.as_str()) {
                continue;
            }
            c.latency.output_arrived();
            if let Some((_, got @ None)) = c.stage.as_mut() {
                *got = Some(Instant::now());
            }
        }
    }

    /// 把一个事件交给模型，落地它的效果。
    fn apply(self: &Rc<App>, ev: Event) {
        let effects = self.model.borrow_mut().handle(ev);
        let (mut lost, mut uncovered) = (false, false);
        for fx in effects {
            match fx {
                Effect::Send(f) => {
                    let sent = self.link.borrow_mut().as_mut().is_some_and(|l| l.send(&f));
                    lost |= !sent && self.link.borrow().is_some();
                }
                // 画布可能正被借用（输入回调、画帧回调里调到这里）：下一轮再要一帧。
                Effect::RedrawCanvas(w) => {
                    post_ui(Box::new(move || with_app(|a| a.shell.redraw(slot(w)))));
                }
                Effect::RedrawSidebar => {
                    self.follow_compose();
                    self.update_sidebar();
                }
                Effect::Reconnect { .. } if self.shutting_down.get() => {}
                Effect::Reconnect { after } => {
                    std::thread::spawn(move || {
                        std::thread::sleep(after);
                        post_ui(Box::new(|| with_app(|a| a.connect())));
                    });
                }
                Effect::Notice {
                    id,
                    title,
                    body,
                    unix_ms,
                } => {
                    if crate::notice::fresh(unix_ms, crate::notice::now_ms()) {
                        berth_shell::nsh::show_notice(id, title, body);
                    }
                }
                Effect::HandOff {
                    window,
                    target,
                    text,
                    note,
                } => {
                    // 先切到那个 agent：发之前人总得看它一眼；Compose 框跟着选中的 pane 走。
                    let pane = target.clone();
                    self.apply(Event::Select { window, pane });
                    // 那个 pane 刚好没了：选不过去，就别在别的 pane 上打开框。
                    let shown = self.model.borrow().view_showing(window, &target);
                    if shown.is_none() {
                        continue;
                    }
                    let fill = berth_ui_model::compose::Input::Prefill {
                        pane: target,
                        text,
                        note,
                    };
                    self.compose(window, fill);
                }
                Effect::OpenLink { window, url } => self.open_link(window, url, false, false),
                Effect::ComposeContext {
                    window,
                    token,
                    result,
                } => {
                    let label = |text: &str, what: &str| {
                        tr!("{what}（{n} 行）", what = what, n = text.lines().count()).to_string()
                    };
                    // 占位里放的是给 agent 看的一段，太长的截断并说明。
                    let what = tr!("终端里的一段字");
                    let result = result.map(|t| (context_block(&t, "text"), label(&t, what)));
                    self.compose(
                        window,
                        berth_ui_model::compose::Input::Attached { token, result },
                    );
                }
                Effect::SetClipboard {
                    window,
                    text,
                    primary,
                    truncated,
                } => {
                    if truncated {
                        set_status(tr!("选区太大，只复制了开头 8 MiB"));
                    }
                    post_ui(Box::new(move || {
                        with_app(|a| {
                            a.shell.with_canvas(slot(window), |c| {
                                match primary && cfg!(target_os = "linux") {
                                    true => c.write_primary(&text),
                                    false => c.write_clipboard(&text),
                                }
                            })
                        });
                    }));
                }
                // 程序引起的：有别的在等确认时不换掉它（免得用户要点的按钮突然变成别的意思）。
                Effect::ConfirmClipboard {
                    window,
                    text,
                    primary,
                } => {
                    // worktree 的表单开着也一样。
                    let busy = self.asks.borrow().contains_key(&window)
                        || self
                            .wtui
                            .borrow()
                            .get(&self.window(window))
                            .is_some_and(|u| u.popup().is_some());
                    if !busy {
                        self.ask(window, Ask::Clipboard { text, primary });
                    }
                }
                Effect::Toast { window, id } => {
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_secs(2));
                        post_ui(Box::new(move || {
                            with_app(|a| a.apply(Event::ToastExpired { window, id }));
                        }));
                    });
                }
                Effect::LinkPointer { window, on } => {
                    post_ui(Box::new(move || {
                        with_app(|a| {
                            a.shell
                                .with_canvas(slot(window), |c| c.set_link_pointer(on))
                        });
                    }));
                }
                Effect::ConfirmPaste { window, pane, text } => {
                    self.ask(window, Ask::Paste { pane, text });
                }
                Effect::Unnotice(id) => berth_shell::nsh::close_notice(id),
                // 可能正在这一栏的画布的回调里：下一轮再拆它。
                Effect::ViewGone(v) => {
                    post_ui(Box::new(move || with_app(|a| a.close_view(v))));
                }
                Effect::FocusView(v) => {
                    uncovered |= self.splits.borrow().covered(self.window(v)) > 0;
                    self.focus_view(v);
                }
                // 刚从放大还原：那一栏还没挂回窗口里，等一下再抬。
                Effect::RaiseWindow(w) if uncovered => {
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_millis(300));
                        post_ui(Box::new(move || {
                            with_app(|a| a.shell.with_canvas(slot(w), |c| c.raise()))
                        }));
                    });
                }
                Effect::OpenWindow(layout) => {
                    // 可能正在模型的回调里：下一轮再开。
                    post_ui(Box::new(move || {
                        with_app(|a| {
                            let ids: Vec<String> = a
                                .model
                                .borrow()
                                .panes()
                                .iter()
                                .map(|p| p.id.clone())
                                .collect();
                            a.open_laid_out(&layout, &|id| ids.iter().any(|p| p == id));
                        })
                    }));
                }
                Effect::RaiseWindow(w) => {
                    post_ui(Box::new(move || {
                        with_app(|a| a.shell.with_canvas(slot(w), |c| c.raise()))
                    }));
                }
            }
        }
        if lost {
            self.lost();
        }
        // shell 进 / 出提示符：现代输入框出来、收起。
        let changed = {
            let splits = self.splits.borrow();
            let model = self.model.borrow();
            let mut seen = self.shell_ready.borrow_mut();
            splits.windows().into_iter().fold(false, |acc, win| {
                let active = splits.active(win).unwrap_or(win);
                let ready = model.prompt_ready(active);
                acc | (seen.insert(win, ready) != Some(ready))
            })
        };
        if changed {
            self.update_sidebar();
        }
    }

    /// 各画布显示的是 Chat pane 的：盖上卡片视图（第一次先问卡片）；不是的：拿掉。不再显示的 Chat 忘掉。
    fn sync_chats(self: &Rc<App>) {
        let shown: Vec<(WindowId, Option<String>)> = {
            let model = self.model.borrow();
            self.canvases
                .borrow()
                .keys()
                .map(|w| {
                    let chat = model
                        .selected(*w)
                        .filter(|p| model.panes().iter().any(|v| v.id == *p && v.chat))
                        .map(str::to_string);
                    (*w, chat)
                })
                .collect()
        };
        let mut ask = Vec::new();
        {
            let mut chats = self.chats.borrow_mut();
            chats.retain(|p, _| shown.iter().any(|(_, c)| c.as_deref() == Some(p.as_str())));
            for (w, chat) in &shown {
                let view = chat.as_ref().map(|p| {
                    let cache = chats.entry(p.clone()).or_insert_with(|| {
                        ask.push(p.clone());
                        Default::default()
                    });
                    cache.view(p)
                });
                berth_shell::nsh::chat_view::set_chat(slot(*w).0, view);
            }
        }
        for p in ask {
            self.ask_chat(p);
        }
    }

    /// 问 daemon 这个 Chat 上次之后变了的卡片（同一时间只问一个；问的时候又变了，回来再问）。
    fn ask_chat(self: &Rc<App>, pane: String) {
        use term_proto::msg::{ChatRead, ChatRequest, chat_request::Op, request, response};
        let after = {
            let mut chats = self.chats.borrow_mut();
            let Some(c) = chats.get_mut(&pane) else {
                return;
            };
            if c.asking {
                c.again = true;
                return;
            }
            c.asking = true;
            c.after()
        };
        let at = self.daemon_at();
        std::thread::spawn(move || {
            let req = request::Req::Chat(ChatRequest {
                op: Some(Op::Read(ChatRead {
                    pane: pane.clone(),
                    after,
                })),
            });
            let got = at
                .client(term_proto::msg::ClientKind::Cli)
                .ok()
                .and_then(|mut c| c.request(req, std::time::Duration::from_secs(10)).ok());
            post_ui(Box::new(move || {
                with_app(|a| {
                    let again = {
                        let mut chats = a.chats.borrow_mut();
                        let Some(c) = chats.get_mut(&pane) else {
                            return;
                        };
                        c.asking = false;
                        if let Some(response::Resp::Chat(r)) = got {
                            c.merge(r);
                        }
                        std::mem::take(&mut c.again)
                    };
                    a.sync_chats();
                    if again {
                        a.ask_chat(pane);
                    }
                })
            }));
        });
    }

    /// 「从 issue 开工…」：取开着的 issue，弹出来选。
    fn issue_list(self: &Rc<App>, w: WindowId, repo: String) {
        set_status(tr!("正在取 issue…"));
        let at = self.daemon_at();
        std::thread::spawn(move || {
            let got = at
                .client(term_proto::msg::ClientKind::Cli)
                .map_err(|e| e.to_string())
                .and_then(|mut c| berth_client::issue::list(&mut c, &repo));
            post_ui(Box::new(move || {
                with_app(|a| match got {
                    Ok(list) => {
                        set_status("");
                        let issues = list
                            .into_iter()
                            .map(|i| (i.number, i.title, i.labels.join(", ")))
                            .collect();
                        a.ask(w, Ask::Issues { repo, issues });
                    }
                    Err(e) => set_status(&tr!("取不到 issue：{e}", e = e)),
                })
            }));
        });
    }

    /// 选好了 issue：建 worktree、起 agent、交给它（后台做，状态行说进展）。
    fn issue_start(&self, repo: String, number: u64) {
        set_status(&tr!("正在为 #{n} 建 worktree、起 agent…", n = number));
        let argv = self.settings.borrow().config().issue_agent.clone();
        let at = self.daemon_at();
        std::thread::spawn(move || {
            let got = at
                .client(term_proto::msg::ClientKind::Cli)
                .map_err(|e| e.to_string())
                .and_then(|mut c| berth_client::issue::start(&mut c, &repo, number, argv, ""));
            post_ui(Box::new(move || match got {
                Ok((path, _)) => {
                    set_status(&tr!("#{n} 交给 agent 了：{path}", n = number, path = path))
                }
                Err(e) => set_status(&tr!("从 #{n} 开工失败：{e}", n = number, e = e)),
            }));
        });
    }

    /// 一题多做：后台开始，状态行说进展。
    fn try_start(&self, repo: String, name: String, text: String, agents: Vec<Vec<String>>) {
        set_status(&tr!(
            "正在为「{name}」起 {n} 个 agent…",
            name = name,
            n = agents.len()
        ));
        let at = self.daemon_at();
        std::thread::spawn(move || {
            let got = at
                .client(term_proto::msg::ClientKind::Cli)
                .map_err(|e| e.to_string())
                .and_then(|mut c| {
                    berth_client::tries::start(&mut c, &repo, &name, &text, agents, "")
                });
            post_ui(Box::new(move || match got {
                Ok(made) => set_status(&tr!(
                    "「{name}」交给了 {n} 个 agent；做完用仓库菜单的「比较一题多做…」",
                    name = name,
                    n = made.len()
                )),
                Err(e) => set_status(&tr!("一题多做没开起来：{e}", e = e)),
            }));
        });
    }

    /// 比较一组（`name` 没给：先看有几组，不止一组就让人选）。
    fn try_compare(self: &Rc<App>, w: WindowId, repo: String, name: Option<String>) {
        let at = self.daemon_at();
        std::thread::spawn(move || {
            let got = at
                .client(term_proto::msg::ClientKind::Cli)
                .map_err(|e| e.to_string())
                .and_then(|mut c| {
                    let name = match name {
                        Some(n) => n,
                        None => {
                            let groups = berth_client::tries::groups(&mut c, &repo, "")?;
                            match groups.len() {
                                0 => return Err(tr!("这个仓库里还没有一题多做").into()),
                                1 => groups[0].clone(),
                                _ => return Ok((String::new(), Vec::new(), groups)),
                            }
                        }
                    };
                    let rows = berth_client::tries::status(&mut c, &repo, &name, "")?
                        .into_iter()
                        .map(|s| {
                            let line = match s.diff {
                                Some((files, ins, del)) => tr!(
                                    "{files} 个文件  +{ins} -{del}  {branch}",
                                    files = files,
                                    ins = ins,
                                    del = del,
                                    branch = s.branch
                                )
                                .to_string(),
                                None => format!("?  {}", s.branch),
                            };
                            (s.agent, line)
                        })
                        .collect();
                    Ok((name, rows, Vec::new()))
                });
            post_ui(Box::new(move || {
                with_app(|a| match got {
                    Ok((name, rows, groups)) => a.ask(
                        w,
                        Ask::TryCompare {
                            repo,
                            name,
                            rows,
                            groups,
                        },
                    ),
                    Err(e) => set_status(&tr!("比较不了：{e}", e = e)),
                })
            }));
        });
    }

    /// 打开第 `i` 份的审查窗口（它的 worktree 里的 pane）。
    fn try_review(self: &Rc<App>, w: WindowId, repo: &str, name: &str, i: usize) {
        let Some(Ask::TryCompare { rows, .. }) = self.asks.borrow().get(&w).cloned() else {
            return;
        };
        let Some(agent) = rows.get(i).map(|r| r.0.clone()) else {
            return;
        };
        let branch = format!("try-{}-{agent}", berth_client::tries::slug(name));
        let _ = repo;
        let pane = {
            let model = self.model.borrow();
            let wt = model
                .worktrees()
                .iter()
                .find(|x| x.branch == branch)
                .map(|x| x.id.clone());
            wt.and_then(|id| {
                model
                    .panes()
                    .iter()
                    .find(|p| p.worktree == id)
                    .map(|p| p.id.clone())
            })
        };
        match pane {
            Some(p) => self.open_review(self.window(w), p),
            None => set_status(&tr!("{agent} 的 pane 已经不在了", agent = agent)),
        }
    }

    /// 采用第 `i` 份：别的删掉（有没提交的改动就停下说）。
    fn try_adopt(self: &Rc<App>, repo: String, name: String, agent: String) {
        let at = self.daemon_at();
        std::thread::spawn(move || {
            let got = at
                .client(term_proto::msg::ClientKind::Cli)
                .map_err(|e| e.to_string())
                .and_then(|mut c| {
                    berth_client::tries::adopt(&mut c, &repo, &name, &agent, false, "")
                });
            post_ui(Box::new(move || match got {
                Ok(branch) => set_status(&tr!(
                    "留下了 {branch}，别的删掉了；合并到你的分支：git merge {branch}",
                    branch = branch
                )),
                Err(e) => set_status(&tr!(
                    "没采用：{e}（要连没提交的改动一起删，用 berth try adopt --force）",
                    e = e
                )),
            }));
        });
    }

    /// Chat 卡片视图的「发送」「停下」：一次请求，失败了在状态行说。
    fn chat_op(self: &Rc<App>, op: term_proto::msg::chat_request::Op) {
        use term_proto::msg::{ChatRequest, request};
        let at = self.daemon_at();
        std::thread::spawn(move || {
            let req = request::Req::Chat(ChatRequest { op: Some(op) });
            let result = at
                .client(term_proto::msg::ClientKind::Cli)
                .map_err(|e| e.to_string())
                .and_then(|mut c| {
                    c.request(req, std::time::Duration::from_secs(10))
                        .map_err(|e| match e {
                            berth_client::client::ClientError::Rejected { message, .. } => message,
                            other => other.to_string(),
                        })
                });
            if let Err(e) = result {
                post_ui(Box::new(move || set_status(&e)));
            }
        });
    }

    /// 命令面板的全部条目（命令面板 spec）。
    fn palette_items(
        &self,
        model: &AppModel,
        commands: Option<&[(String, String)]>,
    ) -> Vec<berth_shell::nsh::PaletteItem> {
        let (table, _) = shortcuts(&self.settings.borrow().config().keys);
        let mac = cfg!(target_os = "macos");
        let actions: Vec<(&str, String)> = NAMED
            .iter()
            .map(|(n, id)| (*n, crate::landing::key_label(table.chord_of(*id), mac)))
            .collect();
        let home = std::env::var("HOME").unwrap_or_default();
        let panes: Vec<(String, String, String)> = model
            .panes()
            .iter()
            .map(|p| {
                // 和标题一样用当前目录（没有时才用创建时的）。
                let dir = if p.dir.is_empty() { &p.cwd } else { &p.dir };
                (
                    p.id.clone(),
                    sidebar::label(p),
                    sidebar::short_dir(dir, &home),
                )
            })
            .collect();
        let workspaces: Vec<(String, String)> = model
            .workspaces()
            .iter()
            .map(|w| (w.id.clone(), sidebar::short_dir(&w.path, &home)))
            .collect();
        // 风格、主题要读目录：5 秒内用上次列的（面板开着时每次刷新都会走到这里）。
        let fresh = self
            .look_list
            .borrow()
            .as_ref()
            .is_some_and(|(at, ..)| at.elapsed() < std::time::Duration::from_secs(5));
        if !fresh {
            let dir = self.settings.borrow().themes_dir();
            let styles = berth_theme::style::list_styles(dir.as_deref())
                .into_iter()
                .map(|s| (s.0, s.1))
                .collect();
            let themes = berth_theme::list_themes(dir.as_deref())
                .into_iter()
                .map(|t| t.0)
                .collect();
            *self.look_list.borrow_mut() = Some((Instant::now(), styles, themes));
        }
        let list = self.look_list.borrow();
        let (_, styles, themes) = list.as_ref().expect("filled above");
        crate::palette_items::items(&actions, &panes, &workspaces, styles, themes, commands)
    }

    /// 这个窗口里开着命令面板的那一栏（点过别的分屏后，当前栏不一定是它）。
    fn palette_owner(&self, win: WindowId) -> Option<WindowId> {
        let asks = self.asks.borrow();
        self.splits
            .borrow()
            .shown(win)
            .into_iter()
            .find(|v| matches!(asks.get(v), Some(Ask::Commands(p)) if p.picking()))
    }

    /// 命令面板里执行了一条：按 id 分派，记进「最近用过」（快捷命令跑起来时再记）。
    fn palette_run(self: &Rc<App>, win: WindowId, w: WindowId, id: &str) {
        use crate::palette_items::{Target, parse, push_recent};
        let Some(target) = parse(id) else {
            return;
        };
        if let Target::Command(source, name) = &target {
            let step = match self.asks.borrow_mut().get_mut(&w) {
                Some(Ask::Commands(p)) => p.index_of(source, name).and_then(|n| p.pick(n)),
                _ => None,
            };
            if step.is_some() {
                push_recent(&mut self.palette_recent.borrow_mut(), id);
                self.save_ui_state();
            }
            match step {
                None => {}
                Some(Step::Redraw) => self.update_sidebar(),
                Some(Step::Close) => self.answer(w, false),
                Some(Step::Run(run)) => {
                    self.update_sidebar();
                    self.command_request(w, Some(run));
                }
            }
            return;
        }
        // 先关面板，再做事（做的事也许要开别的弹层）。
        self.answer(w, false);
        push_recent(&mut self.palette_recent.borrow_mut(), id);
        self.save_ui_state();
        match target {
            Target::Action(name) => {
                if let Some((_, sid)) = NAMED.iter().find(|(n, _)| *n == name) {
                    run_shortcut(self, *sid, w);
                }
            }
            Target::Pane(pane) => self.select_pane(win, pane),
            Target::Workspace(ws) => {
                let tab = self
                    .model
                    .borrow()
                    .workspace(&ws)
                    .map(|x| x.active.clone())
                    .filter(|t| !t.is_empty());
                if let Some(tab) = tab {
                    self.show_tab(win, &ws, &tab);
                }
            }
            Target::Style(name) | Target::Theme(name) => {
                let key = if matches!(parse(id), Some(Target::Style(_))) {
                    "style"
                } else {
                    "theme"
                };
                let path = self.settings.borrow().path();
                let written = match path {
                    Some(p) => berth_client::config::write_settings(
                        &p,
                        &[("appearance", key, berth_client::config::Setting::Str(name))],
                    ),
                    None => Err(tr!("找不到配置目录").to_string()),
                };
                match written {
                    Ok(()) => {
                        self.refresh_settings();
                        self.look_changed();
                    }
                    Err(e) => log::warn!("palette: {e}"),
                }
            }
            Target::Command(..) => {}
        }
    }

    /// 这个窗口的落地页：没有 pane 时显示（连接中、断开、停止重试也在这里说）。
    fn landing(&self, model: &AppModel, win: WindowId) -> Option<berth_shell::nsh::Landing> {
        use berth_shell::nsh::LandingState as S;
        if !model.panes().is_empty() {
            return None;
        }
        let state = match model.conn() {
            ConnState::Connected => S::Ready,
            ConnState::Connecting => S::Connecting,
            ConnState::Disconnected => S::Disconnected,
            ConnState::Stopped => {
                S::Stopped(tr!("原因写在侧栏的状态行；改了配置文件会再试").to_string())
            }
        };
        let (table, _) = shortcuts(&self.settings.borrow().config().keys);
        let (new_key, palette_key, settings_key) = landing_keys(&table, cfg!(target_os = "macos"));
        Some(berth_shell::nsh::Landing {
            state,
            new_key,
            palette_key,
            settings_key,
            notes: model
                .toast_text(win)
                .map(str::to_string)
                .into_iter()
                .collect(),
        })
    }

    fn update_sidebar(&self) {
        // 选中的 pane 可能换成了 / 换掉了 Chat（借着的东西放下之后再看）。
        post_ui(Box::new(|| with_app(|a| a.sync_chats())));
        let model = self.model.borrow();
        let splits = self.splits.borrow();
        for win in splits.windows() {
            let active = splits.active(win).unwrap_or(win);
            let wtui = self.wtui.borrow();
            let ui = wtui.get(&win);
            let mut entries = sidebar::entries(&model, active);
            // 本机窗口：配置里的远端各占一行，在最下面。
            if self.remote.is_none() && !self.hosts.borrow().is_empty() {
                entries.insert(0, berth_shell::nsh::SidebarEntry::LocalTitle);
                entries.push(berth_shell::nsh::SidebarEntry::HostsTitle);
                for (name, st) in self.hosts.borrow().iter() {
                    let (line, waiting) = match st {
                        HostState::Connecting => (tr!("正在连…").to_string(), false),
                        HostState::Down(e) => (tr!("连不上：{e}", e = e).to_string(), false),
                        HostState::Up(s) => (
                            tr!(
                                "{panes} 个 pane · {working} 个在做 · {waiting} 个在等你",
                                panes = s.panes,
                                working = s.working,
                                waiting = s.waiting
                            )
                            .to_string(),
                            s.waiting > 0,
                        ),
                    };
                    let (rows, requests) = match st {
                        HostState::Up(s) => host_lines(s),
                        _ => (Vec::new(), Vec::new()),
                    };
                    entries.push(berth_shell::nsh::SidebarEntry::Host {
                        name: name.clone(),
                        line,
                        waiting,
                        rows,
                        requests,
                    });
                }
            }
            let header = sidebar::header(&model, active).map(|mut h| {
                h.changes = self.changed_files(&h.pane).unwrap_or_default();
                if let Some((ws, tab)) = self.tabs.borrow().current(win) {
                    h.tabs = sidebar::tab_chips(&model, ws);
                    h.active_tab = tab.to_string();
                }
                h
            });
            berth_shell::nsh::set_header(handle(win), header);
            sidebar::mark_forwarded(&mut entries, &self.forwards.borrow_mut().current());
            sidebar::number_rows(&mut entries, self.one_tab(&model, win));
            berth_shell::nsh::set_landing(handle(win), self.landing(&model, win));
            set_sidebar(
                handle(win),
                entries,
                (
                    sidebar::inbox_title(&model),
                    model.inbox_unread(),
                    self.inbox_open
                        .borrow()
                        .contains(&win)
                        .then(|| sidebar::inbox_rows(&model)),
                ),
                sidebar::status_line(&model, active),
                sidebar::footer(
                    model.conn(),
                    splits.covered(win),
                    self.update.borrow().as_deref(),
                ),
                ui.map(|u| u.notices().to_vec()).unwrap_or_default(),
            );
            // 机器重启后能恢复的 pane：只问一次（S6c），问在第一个窗口里。
            self.ask_restore(&model, active);
            self.ask_welcome(active);
            // 弹层一个窗口只画一个：先看当前栏的，再看别的栏还开着的（被放大的那一栏盖住的不算）。
            let views = splits.shown(win);
            let asks = self.asks.borrow();
            // 快捷命令在挑命令那一页：显示命令面板（不发表单）。
            let palette = views.iter().find_map(|v| match asks.get(v) {
                Some(Ask::Commands(p)) if p.picking() => Some((*v, p.id, p.commands(), p.note())),
                _ => None,
            });
            let palette_owner = palette.as_ref().map(|p| p.0);
            let palette =
                palette.map(
                    |(_, session, commands, note)| berth_shell::nsh::PaletteData {
                        session,
                        items: self.palette_items(&model, commands.as_deref()),
                        recent: self.palette_recent.borrow().clone(),
                        loading: commands.is_none(),
                        note,
                    },
                );
            berth_shell::nsh::set_palette(handle(win), palette);
            // 面板开着：别的弹层（现代输入框、查找框）都不画，免得在面板底下抢焦点。
            let form = views
                .iter()
                .find_map(|v| {
                    let ask = asks
                        .get(v)
                        .filter(|a| !(SHEETS && crate::ask::uses_sheet(a)))
                        .filter(|a| !matches!(a, Ask::Commands(p) if p.picking()))?;
                    Some((*v, crate::ask::form(ask)))
                })
                // worktree 的弹层（S3c）。
                .or_else(|| {
                    let form = crate::worktree::form_of(ui?, model.worktrees())?;
                    Some((active, form))
                })
                .or_else(|| {
                    views.iter().find_map(|v| {
                        let mut form = crate::ask::find_form(model.find_view(*v)?);
                        // 几栏各开各的查找：换一栏就是换一个框。
                        form.id = format!("{}-{v}", form.id);
                        Some((*v, form))
                    })
                })
                .or_else(|| {
                    let mut all = self.composes.borrow_mut();
                    let c = all.get_mut(&win)?;
                    let pane = c.pane()?.to_string();
                    let id = format!("compose-{pane}");
                    // 别的弹层盖过它：输入框是新的，从草稿开始。
                    if self
                        .form_shown
                        .borrow()
                        .get(&win)
                        .is_some_and(|(_, old)| *old != id)
                    {
                        c.remount();
                    }
                    let name = model.panes().iter().find(|p| p.id == pane)?.name.clone();
                    Some((
                        active,
                        crate::ask::compose_form(&pane, &name, c.view()?, self.remote.is_none()),
                    ))
                })
                // 现代输入框：别的弹层都没有、shell 在等输入时（终端像 Mac 的 spec B4）。
                .or_else(|| {
                    let wanted = composer_wanted(
                        model.prompt_ready(active),
                        model.scrolled(active),
                        self.shell_shown(win).is_some(),
                    );
                    let editor = self.settings.borrow().input_editor();
                    // 全屏程序、关了现代输入框：终端区收回留底（只有这时才变尺寸，免得每条命令抖一下）。
                    if !editor || model.full_screen(active) {
                        berth_shell::nsh::clear_composer_inset(handle(win));
                    }
                    if !editor || !wanted {
                        return None;
                    }
                    let pane = model.selected(active)?.to_string();
                    let mut shells = self.shells.borrow_mut();
                    // 关掉的 pane 的不留着。
                    shells.retain(|id, _| model.panes().iter().any(|p| p.id == *id));
                    let fresh = !shells.contains_key(&pane);
                    let s = shells.entry(pane.clone()).or_default();
                    if fresh {
                        self.load_shell_history(pane.clone());
                    }
                    let view = s.view();
                    drop(shells);
                    let chips = self.composer_chips(&model, active, &pane);
                    let hints = self.settings.borrow().appearance.form.composer_hints;
                    let failure = self.last_failure(&model, active, &pane);
                    let form = crate::ask::shell_form(&pane, view, &chips, hints, failure);
                    Some((active, form))
                });
            let form = form.filter(|_| palette_owner.is_none());
            let (owner, form) = form.map_or((palette_owner.unwrap_or(active), None), |(v, f)| {
                (v, Some(f))
            });
            let id = match palette_owner {
                Some(_) => "palette".to_string(),
                None => form.as_ref().map_or(String::new(), |f| f.id.clone()),
            };
            self.form_shown.borrow_mut().insert(win, (owner, id));
            berth_shell::nsh::set_form(handle(win), form);
        }
        // 设置窗口：只有设置的表单。表单答完（关闭、取消）就把窗口也关了。
        if let Some(pw) = self.prefs.get() {
            match self.asks.borrow().get(&pw) {
                Some(ask) => berth_shell::nsh::set_form(handle(pw), Some(crate::ask::form(ask))),
                None => {
                    self.prefs.set(None);
                    berth_shell::nsh::close_prefs_window();
                    berth_shell::nsh::menus::set_menus(self.menus.borrow().0.clone());
                }
            }
        }
        self.sync_tabs(&model, &splits);
        if self.smoke && !model.repos().is_empty() && !self.smoke_tree_seen.replace(true) {
            println!("berth: smoke worktree tree");
        }
        // 右栏的端口、会话跟着侧栏的数据刷新（便宜：不问 daemon）。
        let light: Vec<WindowId> = self
            .rail_open
            .borrow()
            .iter()
            .filter(|(_, (p, _))| {
                matches!(
                    p,
                    berth_theme::form::RailPanel::Ports | berth_theme::form::RailPanel::Sessions
                )
            })
            .map(|(w, _)| *w)
            .collect();
        drop((model, splits));
        for w in light {
            self.load_rail(w);
        }
    }

    /// 把一个输入交给窗口 `w` 的 worktree 弹层模型，落地它的输出。
    fn wt_input(self: &Rc<App>, w: WindowId, input: berth_ui_model::wtui::Input) {
        use berth_ui_model::wtui::{Input, Output};
        let outputs = {
            let model = self.model.borrow();
            let mut wtui = self.wtui.borrow_mut();
            let Some(ui) = wtui.get_mut(&w) else {
                return;
            };
            ui.handle(input, model.worktrees())
        };
        let mut render = false;
        for o in outputs {
            match o {
                Output::Request { req_id, req } => {
                    crate::worktree::spawn_request(self.daemon_at(), req, move |result| {
                        post_ui(Box::new(move || {
                            with_app(|a| a.wt_input(w, Input::Reply { req_id, result }));
                        }));
                    });
                }
                Output::Render => render = true,
            }
        }
        if render {
            self.update_sidebar();
        }
    }

    /// Design Mode（P4 L）：在 pane 的浏览器标签页里等用户点一个元素；拾到了放进这个 pane 的 Compose 框，
    /// 用户补一句要它做什么再发。
    fn pick_element(self: &Rc<App>, w: WindowId, pane: String) {
        use term_proto::msg::{BrowserRequest, browser_request::Op, request, response};
        set_status(tr!("到浏览器里点一个元素（5 分钟内）"));
        let at = self.daemon_at();
        std::thread::spawn(move || {
            let req = request::Req::Browser(BrowserRequest {
                pane: pane.clone(),
                snapshot_after: false,
                op: Some(Op::Pick(true)),
            });
            let result = at
                .client(term_proto::msg::ClientKind::Cli)
                .map_err(|e| e.to_string())
                .and_then(|mut c| {
                    c.request(req, std::time::Duration::from_secs(330))
                        .map_err(|e| match e {
                            berth_client::client::ClientError::Rejected { message, .. } => message,
                            other => other.to_string(),
                        })
                });
            post_ui(Box::new(move || {
                with_app(|a| match result {
                    Ok(response::Resp::Browser(r)) if !r.picked.is_empty() => {
                        let mut text = r.picked;
                        if !r.picked_image.is_empty() {
                            text.push_str(&tr!(
                                "截图：{picked_image}\n",
                                picked_image = r.picked_image
                            ));
                        }
                        set_status("");
                        let fill = berth_ui_model::compose::Input::Prefill {
                            pane,
                            text,
                            note: tr!("拾取到的网页元素：写一句要 agent 做什么再发").into(),
                        };
                        a.compose(w, fill);
                    }
                    Ok(response::Resp::Error(e)) => set_status(&e.message),
                    Ok(_) => set_status(tr!("意外的响应")),
                    Err(e) => set_status(&e),
                });
            }));
        });
    }

    /// 右键点在终端画面第 `y` 行：选中那里的命令块，弹出它的菜单。没有命令标记的画面：只给复制、粘贴。
    /// 画布第 (`y`, `x`) 格是不是某个命令块头上的「↻ ⋯」（和画的时候同一套判断：那几格空着才画）。
    fn block_action_at(&self, w: WindowId, grid: (u16, u16), y: u16, x: u16) -> Option<BlockClick> {
        if !self.settings.borrow().blocks() {
            return None;
        }
        let decor = block_decor(
            &self.model.borrow().blocks(w),
            &self.settings.borrow().appearance.form,
        );
        let shown = frame_grid(self, w, grid.0, grid.1).0;
        block_hit(&shown, &decor, y, x)
    }

    fn block_menu(self: &Rc<App>, w: WindowId, y: i32) {
        self.apply(Event::SelectBlock { window: w, y });
        // 右键那里有命令块才给块的操作（选中失败时之前选的已经清掉，不会对一个看不见的旧块做事）。
        let on_block = self.settings.borrow().blocks() && self.model.borrow().has_current(w);
        let mut items = Vec::new();
        if on_block {
            items.extend([
                (tr!("复制命令").to_string(), 1),
                (tr!("复制输出").to_string(), 2),
                (String::new(), 0),
                (tr!("重新执行").to_string(), 3),
                (tr!("把输出交给 agent").to_string(), 4),
                (tr!("加书签").to_string(), 5),
                (String::new(), 0),
            ]);
        }
        items.extend([(tr!("复制").to_string(), 6), (tr!("粘贴").to_string(), 7)]);
        self.menu_target.set(Some(w));
        berth_shell::nsh::popup_canvas_menu(handle(self.window(w)), items);
    }

    /// 右键菜单里选了一项。
    fn block_menu_chosen(self: &Rc<App>, w: WindowId, id: u32) {
        use berth_ui_model::model::CommandKey;
        let key = match id {
            1 => CommandKey::CopyCommand,
            2 => CommandKey::CopyOutput,
            3 => CommandKey::Rerun,
            4 => CommandKey::HandOff,
            5 => return run_shortcut(self, BOOKMARK, w),
            6 => return run_shortcut(self, COPY, w),
            7 => return run_shortcut(self, PASTE, w),
            _ => return,
        };
        self.apply(Event::Command { window: w, key });
    }

    /// 用默认 shell 新建。
    fn new_pane(self: &Rc<App>, w: WindowId) {
        let argv = default_shell()
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        self.new_pane_with(w, argv);
    }

    /// 打开新建弹层（侧栏「+ 新建」、Cmd+T），输入框预填用户的登录 shell。
    fn ask_new_pane(&self, w: WindowId) {
        let default = default_shell()
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" ");
        open_new_pane_popover(handle(self.window(w)), default);
    }

    fn new_pane_with(self: &Rc<App>, w: WindowId, argv: Vec<String>) {
        // 在窗口当前的工作区里开（工作区与标签页规格 5.2）；还没有就在家目录。
        let (cwd, worktree) = {
            let model = self.model.borrow();
            let tabs = self.tabs.borrow();
            tabs.current(self.window(w))
                .and_then(|(ws, _)| model.workspace(ws))
                .map(|ws| (ws.path.clone(), ws.worktree.clone()))
                .unwrap_or_else(|| (home().to_string_lossy().into_owned(), String::new()))
        };
        self.apply(Event::NewPane {
            worktree,
            window: w,
            argv,
            cwd,
        });
    }

    /// 这一栏的光标要不要闪：看外观里的「光标闪烁」。关了就不闪（程序要闪也不闪：用户说了算，也照顾不想要动效的人）；
    /// 被改动 / 文件标签盖住的不闪（看不见，白白重画）。
    fn wants_blink(&self, w: WindowId) -> bool {
        self.settings.borrow().appearance.form.cursor_blink && !self.covered(w)
    }

    /// 闪烁的定时器：530 ms 换一次明暗，只重画有焦点的那一栏；没有要闪的就停下（不常驻）。
    fn start_blink(&self) {
        if self.blink_running.replace(true) {
            return;
        }
        std::thread::spawn(|| {
            loop {
                std::thread::sleep(std::time::Duration::from_millis(530));
                let (tx, rx) = std::sync::mpsc::channel();
                post_ui(Box::new(move || {
                    with_app(|a| {
                        let focused: Vec<WindowId> = a
                            .canvases
                            .borrow()
                            .iter()
                            .filter(|(_, c)| c.focused)
                            .map(|(w, _)| *w)
                            .collect();
                        let blinking: Vec<WindowId> =
                            focused.into_iter().filter(|w| a.wants_blink(*w)).collect();
                        if blinking.is_empty() {
                            a.blink_running.set(false);
                            a.blink_off.set(false);
                        } else {
                            // 刚打过字：这一拍不灭（闪烁的节奏从按键时重新开始）。
                            let typing = a.last_key.get().is_some_and(|t| {
                                t.elapsed() < std::time::Duration::from_millis(530)
                            });
                            a.blink_off.set(!typing && !a.blink_off.get());
                            for w in blinking {
                                a.shell.redraw(slot(w));
                            }
                        }
                        let _ = tx.send(a.blink_running.get());
                    });
                }));
                // 界面线程说停了（或者应用没了）就退出。
                if !rx.recv().unwrap_or(false) {
                    return;
                }
            }
        });
    }

    /// 窗口当前的标签盖住了终端（改动 / 文件）。
    fn covered(&self, view: WindowId) -> bool {
        let win = self.window(view);
        self.file_shown.borrow().contains_key(&win)
            || self.reviews.borrow().contains_key(&handle(win).0)
    }

    /// 把系统剪贴板（`primary`：Linux 的主选区）里的文字粘给窗口 `w` 选中的 pane。
    fn paste(&self, w: WindowId, primary: bool) {
        if self.covered(w) {
            return;
        }
        let Some(pane) = self.model.borrow().selected(w).map(str::to_owned) else {
            return;
        };
        self.shell.with_canvas(slot(w), |c| {
            let done = Box::new(move |text: String| {
                // 外壳的画布表正借着：下一轮再交给模型。
                post_ui(Box::new(move || {
                    if text.is_empty() {
                        return;
                    }
                    if text.len() > MAX_PASTE {
                        return set_status(tr!("剪贴板里的内容超过 8 MiB，没有粘贴"));
                    }
                    with_app(|a| {
                        a.apply(Event::Paste {
                            window: w,
                            pane,
                            text,
                            confirmed: false,
                        })
                    });
                }));
            });
            if primary {
                c.read_primary(done);
            } else {
                c.read_clipboard(done);
            }
        });
    }

    /// 有进程已经不在、还没问过的 pane：在这个窗口问一次。别的弹层开着时先不问。
    fn ask_restore(&self, model: &AppModel, w: WindowId) {
        let fresh: Vec<&berth_ui_model::model::PaneView> = model
            .panes()
            .iter()
            .filter(|p| p.restorable && !self.restore_asked.borrow().contains(&p.id))
            .collect();
        let busy = self
            .asks
            .borrow()
            .values()
            .any(|a| matches!(a, Ask::Restore { .. }));
        if fresh.is_empty() || busy || self.asks.borrow().contains_key(&w) {
            return;
        }
        let mut agents: Vec<String> = Vec::new();
        let panes = fresh
            .iter()
            .map(|p| {
                self.restore_asked.borrow_mut().insert(p.id.clone());
                let dir = sidebar::clean(if p.dir.is_empty() { &p.cwd } else { &p.dir });
                let label = match p.resume.as_str() {
                    "" => tr!(
                        "{name} · {dir} · 在原来的目录打开",
                        name = p.name,
                        dir = dir
                    ),
                    agent => {
                        if !agents.iter().any(|a| a == agent) {
                            agents.push(agent.to_string());
                        }
                        tr!("{agent} · {dir} · 接着上次的会话", agent = agent, dir = dir)
                    }
                };
                (p.id.clone(), label)
            })
            .collect();
        self.asks
            .borrow_mut()
            .insert(w, Ask::Restore { panes, agents });
    }

    fn ask(&self, w: WindowId, ask: Ask) {
        // macOS：只问是 / 否的用系统的确认框（窗口的 sheet），不画表单。
        if SHEETS && crate::ask::uses_sheet(&ask) {
            let (title, message, yes) = crate::ask::sheet_text(&ask);
            let token = self.next_sheet.get() + 1;
            self.next_sheet.set(token);
            self.sheets.borrow_mut().insert(w, token);
            berth_shell::nsh::confirm(
                handle(self.window(w)),
                token,
                title,
                message,
                yes,
                tr!("取消").to_string(),
            );
        }
        self.asks.borrow_mut().insert(w, ask);
        self.update_sidebar();
    }

    /// 用户答了（或者按了 Esc、点了取消）。
    fn answer(self: &Rc<App>, w: WindowId, yes: bool) {
        let asked = self.asks.borrow_mut().remove(&w);
        // 系统确认框问的那一次答完了（或被别的方式答了）：它之后交回的不算数。
        self.sheets.borrow_mut().remove(&w);
        // 外观页怎么关掉的（取消、Esc）：没保存的预览撤回。保存的已经先写了配置。
        // 设置窗口里的外观页改了就存：关之前把还没写的写掉。
        if let Some(a @ Ask::Appearance(_)) = asked.clone()
            && berth_shell::nsh::is_prefs_window(handle(w))
        {
            self.asks.borrow_mut().insert(w, a);
            self.flush_appearance(w);
            self.asks.borrow_mut().remove(&w);
        }
        if matches!(asked, Some(Ask::Appearance(_))) {
            self.settings.borrow_mut().restore();
            self.look_changed();
        }
        // 欢迎弹层怎么关掉的都算答过（按钮、表单里的 Esc、画布上的 Esc）。
        if matches!(asked, Some(Ask::Welcome { .. })) {
            let marker = crate::welcome::marker(&self.paths.data_dir);
            if let Some(dir) = marker.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if let Err(e) = std::fs::write(&marker, "") {
                log::warn!("welcome marker {}: {e}", marker.display());
            }
        }
        self.update_sidebar();
        self.focus_canvas(w);
        match asked.filter(|_| yes) {
            None => {}
            Some(Ask::Paste { pane, text }) => self.apply(Event::Paste {
                window: w,
                pane,
                text,
                confirmed: true,
            }),
            Some(Ask::Clipboard { text, primary }) => {
                post_ui(Box::new(move || {
                    with_app(|a| {
                        a.shell.with_canvas(slot(w), |c| {
                            match primary && cfg!(target_os = "linux") {
                                true => c.write_primary(&text),
                                false => c.write_clipboard(&text),
                            }
                        });
                    });
                }));
            }
            // 恢复、远端、改名表单的选择在 `on_sidebar` 里就交出去了。
            Some(
                Ask::Restore { .. }
                | Ask::Remote { .. }
                | Ask::Rename { .. }
                | Ask::RenameTab { .. }
                | Ask::FeedForm { .. }
                | Ask::Commands(_)
                | Ask::Welcome { .. }
                | Ask::Issues { .. }
                | Ask::TryStart { .. }
                | Ask::TryCompare { .. }
                | Ask::Appearance(_)
                | Ask::Keys(..)
                | Ask::Remotes(..)
                | Ask::RemoteCtl(..)
                | Ask::Ai(..)
                | Ask::Settings(..)
                | Ask::History { .. },
            ) => {}
            // 设置窗口里配对完：回到远程控制页（不然窗口空了）。
            Some(Ask::Pairing { .. }) if berth_shell::nsh::is_prefs_window(handle(w)) => {
                self.open_remote_control(w, None);
            }
            Some(Ask::Pairing { .. }) => {}
            Some(Ask::Update { ready, .. }) => self.update_go(w, ready),
            Some(Ask::Link { uri, reveal, .. }) => {
                self.shell.with_canvas(slot(w), |c| match &reveal {
                    Some(path) => c.reveal(path),
                    None => c.open_url(&uri),
                });
            }
        }
    }

    /// 取快捷命令的单子，或者跑一条；应答交给 `w` 那一栏开着的弹层。
    fn command_request(&self, w: WindowId, run: Option<RunCommand>) {
        let (id, pane) = match self.asks.borrow().get(&w) {
            Some(Ask::Commands(p)) => (p.id, p.pane.clone()),
            _ => return,
        };
        let at = self.daemon_at();
        std::thread::spawn(move || {
            let reply = crate::worktree::commands(&at, pane, run);
            post_ui(Box::new(move || {
                with_app(|a| {
                    let next = match a.asks.borrow_mut().get_mut(&w) {
                        Some(Ask::Commands(p)) if p.id == id => p.reply(reply),
                        // 等的时候关掉了弹层（也许又开了一个）：跑起来的 pane 在侧栏里。
                        _ => return,
                    };
                    match next {
                        Next::Redraw => a.update_sidebar(),
                        Next::Started(pane) => {
                            a.answer(w, false);
                            a.apply(Event::PaneStarted { window: w, pane });
                        }
                    }
                });
            }));
        });
    }

    /// 按着 Cmd / Ctrl 的鼠标找链接、点链接。返回 true = 这个事件用掉了。
    fn link_mouse(self: &Rc<App>, w: WindowId, ev: &MouseInput) -> bool {
        let left = ev.button == Some(MouseButton::Left);
        let held = match ShortcutStyle::current() {
            ShortcutStyle::MacCmd => ev.mods.logo,
            ShortcutStyle::CtrlShift => ev.mods.ctrl,
        };
        let (at, moved) = {
            let mut canvases = self.canvases.borrow_mut();
            let Some(c) = canvases.get_mut(&w) else {
                return false;
            };
            // 又一次按下：上次的松开丢了（弹层开着时没收到），不算数。
            if c.link_press && left && ev.kind != MouseKind::Press {
                c.link_press = ev.kind != MouseKind::Release;
                return true;
            }
            let looking = ev.button.is_none() || (left && ev.kind == MouseKind::Press);
            if !looking {
                return false;
            }
            c.link_press = false;
            let at = c
                .grid_size
                .filter(|_| held)
                .and_then(|grid| Some((pointer_at(ev, c.cell, grid)?, grid.1)))
                .and_then(|((y, cell, _), rows)| {
                    Some((u16::try_from(y).ok().filter(|y| *y < rows)?, cell))
                });
            (at, std::mem::replace(&mut c.hover, at) != at)
        };
        if moved {
            self.apply(Event::Hover { window: w, at });
        }
        let uri = self.model.borrow().link(w).map(str::to_owned);
        let Some(uri) = uri.filter(|_| at.is_some()) else {
            return false;
        };
        if left {
            // 这个地址要已经在画面上摆了一会儿：没看到就点下去的（鼠标停着才按 Cmd）、
            // 程序在点击前一刻换掉的，这一下只显示地址。
            let seen = {
                let mut canvases = self.canvases.borrow_mut();
                let Some(c) = canvases.get_mut(&w) else {
                    return true;
                };
                c.link_press = true;
                c.link_shown
                    .as_ref()
                    .is_some_and(|(shown, since)| *shown == uri && since.elapsed() >= LINK_SETTLE)
            };
            if seen {
                // Alt 点本机文件：照旧在文件管理器里显示；不按 Alt 开成文件标签。
                self.open_link(w, uri, true, ev.mods.alt);
            }
        }
        true
    }

    /// 用户点了一个链接。
    /// `clicked`：用户在画面上点的（地址被窗口截断时先问）；false = 程序要开的（`berth open`）。
    fn open_link(&self, w: WindowId, uri: String, clicked: bool, alt: bool) {
        use berth_ui_model::links::{Verdict, judge};
        // 远端窗口里的本机文件：说的是远端的路径。
        if self.remote.is_some() && matches!(judge(&uri), Verdict::Reveal(_)) {
            set_status(tr!("这是远端机器上的文件，本机打不开"));
            return;
        }
        // 远端窗口里的名字：先在后台查 DNS，解析到本机的当成本机地址（不卡界面；查到最多 2 秒）。
        if self.remote.is_some()
            && let Some(host) = dns_name(&uri)
            && !self.resolved.borrow().contains(&uri)
        {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(resolves_here(&host));
            });
            std::thread::spawn(move || {
                let here = rx
                    .recv_timeout(std::time::Duration::from_secs(2))
                    .unwrap_or(false);
                post_ui(Box::new(move || {
                    with_app(|a| {
                        if here {
                            a.local_names.borrow_mut().insert(uri.clone());
                        }
                        a.resolved.borrow_mut().insert(uri.clone());
                        a.open_link(w, uri.clone(), clicked, alt);
                        a.resolved.borrow_mut().remove(&uri);
                    })
                }));
            });
            return;
        }
        if let Some(r) = &self.remote
            && (local_address(&uri) || self.local_names.borrow_mut().remove(&uri))
        {
            let name = sidebar::clean(&r.name);
            set_status(&tr!(
                "这是 {name} 上的地址，本机打不开：{v}",
                name = name,
                v = berth_ui_model::links::shown(&uri)
            ));
            return;
        }
        match judge(&uri) {
            Verdict::Open if clicked && !self.model.borrow().link_is_readable(w) => self.ask(
                w,
                Ask::Link {
                    uri,
                    why: tr!("窗口太窄，地址没有显示全。"),
                    reveal: None,
                },
            ),
            // 程序（不是用户点的）要开的：设置里开了「先问我」就问（C5；默认照旧直接开）。
            Verdict::Open if !clicked && self.settings.borrow().config().confirm_program_opens => {
                self.ask(
                    w,
                    Ask::Link {
                        uri,
                        why: tr!("这个 pane 里的程序要打开这个地址。"),
                        reveal: None,
                    },
                )
            }
            Verdict::Open => {
                // 鼠标事件正借着画布表：下一轮再打开。
                post_ui(Box::new(move || {
                    with_app(|a| a.shell.with_canvas(slot(w), |c| c.open_url(&uri)));
                }));
            }
            Verdict::Confirm(why) => self.ask(
                w,
                Ask::Link {
                    uri,
                    why,
                    reveal: None,
                },
            ),
            // 点了本机的一个文件：开成文件标签（目录照旧问要不要在文件管理器里显示）。
            // 点了本机的路径：是普通文件就开成文件标签，别的（目录、不在了）照旧问要不要在文件管理器里显示。
            // 看是不是文件放到后台：路径来自程序的输出，可能在卡住的网络盘上。
            Verdict::Reveal(path) if clicked && !alt => {
                std::thread::spawn(move || {
                    let file = std::path::Path::new(&path).is_file();
                    // 规范化也在这里做（一样可能卡在网络盘上）。
                    let path = match file {
                        true => std::fs::canonicalize(&path)
                            .map(|p| p.display().to_string())
                            .unwrap_or(path),
                        false => path,
                    };
                    post_ui(Box::new(move || {
                        with_app(|a| match file {
                            // 查的时候那一栏关了：什么也不做。
                            _ if !a.canvases.borrow().contains_key(&w) => {}
                            true => a.open_file(w, path, 0),
                            false => a.ask(
                                w,
                                Ask::Link {
                                    uri,
                                    why: tr!("这是本机上的一个文件。"),
                                    reveal: Some(path),
                                },
                            ),
                        })
                    }));
                });
            }
            Verdict::Reveal(path) => self.ask(
                w,
                Ask::Link {
                    uri,
                    why: tr!("这是本机上的一个文件。"),
                    reveal: Some(path),
                },
            ),
            Verdict::Refuse(why) => set_status(&tr!("没有打开链接：{why}", why = why)),
        }
    }

    /// 菜单「检查更新…」：按现在走到的那一步，查、问要不要下载、问要不要换上。
    fn update_step(self: &Rc<App>, w: WindowId) {
        let state = self.auto_update.borrow().clone();
        match state {
            AutoUpdate::Idle => {
                if berth_client::update_manifest::public_key().is_none() {
                    set_status(&tr!(
                        "这个版本没有配置自动更新：新版本在 {page}",
                        page = berth_client::update::PAGE
                    ));
                    return;
                }
                set_status(tr!("正在检查更新…"));
                let dir = self.paths.data_dir.clone();
                std::thread::spawn(move || {
                    let got = berth_client::update_manifest::fetch_signed();
                    post_ui(Box::new(move || {
                        with_app(|a| match got {
                            // 在这台机器上起不来、换回去过的版本：不再给。
                            Ok(Some(m))
                                if berth_client::update_install::skipped(&dir, &m.version) =>
                            {
                                set_status(&tr!(
                                    "{v} 在这台机器上起不来，已经换回现在的版本",
                                    v = m.version
                                ))
                            }
                            Ok(Some(m)) if m.asset_here().is_some() => {
                                *a.auto_update.borrow_mut() = AutoUpdate::Available(m);
                                a.update_step(w);
                            }
                            Ok(Some(m)) => set_status(&tr!(
                                "有新版本 {v}，但没有这个平台的自动更新包：{page}",
                                v = m.version,
                                page = berth_client::update::PAGE
                            )),
                            Ok(None) => set_status(tr!("已经是最新的了")),
                            Err(e) => set_status(&tr!("检查更新失败：{e}", e = e)),
                        })
                    }));
                });
            }
            AutoUpdate::Available(m) => self.ask(
                w,
                Ask::Update {
                    version: m.version.clone(),
                    notes: m.notes.clone(),
                    ready: false,
                },
            ),
            AutoUpdate::Downloading(v) => set_status(&tr!("正在下载 {v}…", v = v)),
            AutoUpdate::Ready(m, _) => self.ask(
                w,
                Ask::Update {
                    version: m.version.clone(),
                    notes: m.notes.clone(),
                    ready: true,
                },
            ),
        }
    }

    /// 用户同意了：下载（`ready` 为假），或者换上并退出。
    fn update_go(self: &Rc<App>, w: WindowId, ready: bool) {
        let state = self.auto_update.borrow().clone();
        let updates = self.paths.data_dir.join("updates");
        match (state, ready) {
            (AutoUpdate::Available(m), false) => {
                let Some(asset) = m.asset_here().cloned() else {
                    return;
                };
                *self.auto_update.borrow_mut() = AutoUpdate::Downloading(m.version.clone());
                set_status(&tr!("正在下载 {v}…", v = m.version));
                std::thread::spawn(move || {
                    let got = berth_client::update_manifest::download(&asset, &updates);
                    post_ui(Box::new(move || {
                        with_app(|a| match got {
                            Ok(path) => {
                                *a.auto_update.borrow_mut() = AutoUpdate::Ready(m, path);
                                a.update_step(w);
                            }
                            Err(e) => {
                                *a.auto_update.borrow_mut() = AutoUpdate::Available(m);
                                set_status(&tr!("下载更新失败：{e}", e = e));
                            }
                        })
                    }));
                });
            }
            (AutoUpdate::Ready(m, path), true) => {
                let Some(asset) = m.asset_here() else { return };
                use berth_client::update_install::{Installed, install};
                match install(&path, asset, &self.paths.data_dir, &m.version) {
                    Ok(Installed::QuitNow) => berth_shell::nsh::quit_app(),
                    Ok(Installed::Manual(cmd)) => {
                        set_status(&tr!("用包管理器装上：{cmd}", cmd = cmd))
                    }
                    Err(e) => set_status(&tr!("换不上新版本：{e}", e = e)),
                }
            }
            _ => {}
        }
    }

    /// 本机窗口：配置里的每台远端在后台连着，摘要变了就更新侧栏（ADE F5）。连不上的隔 30 秒再试。
    /// 配置里的远端改了（加、删、改写法）就重来：旧的线程看到代号变了自己停下。
    fn watch_hosts(&self) {
        static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        use std::sync::atomic::Ordering::SeqCst;
        let want: Vec<(String, Vec<String>)> = self
            .settings
            .borrow()
            .remotes()
            .into_iter()
            .map(|r| (r.name.clone(), r.watch_argv()))
            .collect();
        if *self.watched.borrow() == want {
            return;
        }
        *self.watched.borrow_mut() = want.clone();
        let gen_now = GENERATION.fetch_add(1, SeqCst) + 1;
        self.hosts.borrow_mut().clear();
        for (name, argv) in want {
            self.hosts
                .borrow_mut()
                .insert(name.clone(), HostState::Connecting);
            std::thread::spawn(move || {
                let current = || GENERATION.load(SeqCst) == gen_now;
                let post = |name: String, st: HostState| {
                    if !current() {
                        return;
                    }
                    post_ui(Box::new(move || {
                        if GENERATION.load(SeqCst) != gen_now {
                            return;
                        }
                        with_app(|a| {
                            let changed = a.hosts.borrow_mut().insert(name, st.clone()) != Some(st);
                            if changed {
                                a.update_sidebar();
                            }
                        })
                    }));
                };
                let mut wait = 30u64;
                while current() {
                    match DaemonAt::Remote(argv.clone()).client(term_proto::msg::ClientKind::Cli) {
                        Ok(mut c) => {
                            while current() {
                                let summary = berth_client::hosts::summarize(c.snapshot());
                                post(name.clone(), HostState::Up(summary));
                                let epoch = c.snapshot().epoch;
                                match c
                                    .wait(std::time::Duration::from_secs(30), |s| s.epoch != epoch)
                                {
                                    Ok(()) | Err(berth_client::client::ClientError::Timeout) => {}
                                    Err(e) => {
                                        post(name.clone(), HostState::Down(e.to_string()));
                                        break;
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            post(name.clone(), HostState::Down(e.to_string()));
                            // 登录不上、主机密钥不对：再试也没用，还可能被服务器当成攻击封掉。
                            if !crate::conn::worth_retrying(&e) {
                                return;
                            }
                            wait = (wait * 2).min(600);
                        }
                    }
                    // 一秒一秒地等：配置改了（代号变了）就早点停。
                    for _ in 0..wait {
                        if !current() {
                            return;
                        }
                        std::thread::sleep(std::time::Duration::from_secs(1));
                    }
                }
            });
        }
        self.update_sidebar();
    }

    /// 启动时：刚换上的新版本连着起不来就换回旧的；活过 30 秒报平安。
    fn update_on_start(&self) {
        use berth_client::update_install::{OnStart, healthy, on_start, roll_back};
        let now = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs());
        let dir = self.paths.data_dir.clone();
        match on_start(&dir, berth_client::update::CURRENT, now) {
            OnStart::Nothing => {}
            OnStart::Watching => {
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(30));
                    healthy(&dir);
                });
            }
            OnStart::RollBack(p) => match roll_back(&p, &dir) {
                Ok(()) => berth_shell::nsh::quit_app(),
                Err(e) => log::error!("update: rolling back to {}: {e}", p.from),
            },
            OnStart::NotInstalled(v) => {
                set_status(&tr!("更新到 {v} 没有装上，还是现在的版本", v = v));
            }
        }
    }

    /// 配置里打开了的话，每天查一次新版本。远端窗口不查：本机的那个会查。
    /// 「配对新设备…」：向本机 daemon 要一个配对码，弹出二维码（ADE F6）。远程控制没开就说怎么开。
    fn pair_device(&self, w: WindowId) {
        if self.remote.is_some() {
            return set_status(tr!("配对设备要在本机的窗口里做"));
        }
        let at = self.daemon_at();
        std::thread::spawn(move || {
            let got = crate::review::request_once(
                &at,
                term_proto::msg::request::Req::RemoteControl(
                    term_proto::msg::RemoteControlRequest {
                        pair: true,
                        ..Default::default()
                    },
                ),
            );
            post_ui(Box::new(move || {
                with_app(|a| match got {
                    Ok(term_proto::msg::response::Resp::RemoteControl(r))
                        if !r.listen.is_empty() =>
                    {
                        a.ask(
                            w,
                            Ask::Pairing {
                                listen: r.listen,
                                fingerprint: r.fingerprint,
                                code: r.code,
                                dark: a.settings.borrow().appearance.tokens.appearance
                                    == berth_theme::Appearance::Dark,
                            },
                        )
                    }
                    Ok(_) => set_status(tr!(
                        "远程控制没开：在配置里写 [remote_control] listen = \"地址:端口\"（只写你信得过的网卡的地址），再重启 daemon"
                    )),
                    Err(e) => set_status(&e),
                })
            }));
        });
    }

    fn check_update(&self) {
        if self.remote.is_some() {
            return;
        }
        if !self.settings.borrow().update_check() {
            if self.update.take().is_some() {
                self.update_sidebar();
            }
            return;
        }
        let dir = self.paths.data_dir.clone();
        std::thread::spawn(move || {
            let now = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs());
            let new = berth_client::update::daily(&dir, now);
            post_ui(Box::new(move || {
                with_app(|a| {
                    // 查的时候关掉了：不说。
                    let new = new.filter(|_| a.settings.borrow().update_check());
                    if a.update.replace(new.clone()) != new {
                        a.update_sidebar();
                    }
                })
            }));
        });
    }

    /// 外观变了（预览、撤回、保存后）：交给模型与外壳、重画。
    fn look_changed(self: &Rc<App>) {
        self.settings.borrow().apply(&mut self.model.borrow_mut());
        self.blur_backdrop();
        self.make_wash();
        self.apply(Event::ThemeChanged);
        // 侧栏宽度在布局里：每个窗口重新下发一次。
        let windows: Vec<WindowId> = self.splits.borrow().windows();
        for win in windows {
            self.apply_layout(win);
        }
        self.redraw_all();
    }

    /// 风格要水墨晕染、还没做好：后台做一张（缓存在数据目录的 cache/wash），好了再换上。同一张不重复做。
    fn make_wash(&self) {
        let Some(want) = self.settings.borrow().wash_want.clone() else {
            return;
        };
        if self.washing.borrow().as_ref() == Some(&want.path) {
            return;
        }
        *self.washing.borrow_mut() = Some(want.path.clone());
        std::thread::spawn(move || {
            let made = crate::backdrop_blur::make_wash(&want);
            post_ui(Box::new(move || {
                with_app(|a| {
                    a.washing.borrow_mut().take();
                    match made {
                        Ok(()) => {
                            a.settings.borrow_mut().relook();
                            a.look_changed();
                        }
                        Err(e) => log::warn!("wash backdrop: {e}"),
                    }
                });
            }));
        });
    }

    /// 主题的背景图要模糊、还没有模糊好的：后台做一张（缓存在数据目录的 cache/backdrop），好了再换上。
    fn blur_backdrop(&self) {
        let want = match &self.settings.borrow().appearance.theme.backdrop {
            // 背景图只在浮起的造型里画：平铺的不用做。
            berth_theme::Backdrop::Image { path, blur, .. }
                if *blur > 0.0 && {
                    let f = &self.settings.borrow().appearance.form;
                    f.panels == berth_theme::form::Panels::Floating || f.surface_opacity < 1.0
                } =>
            {
                Some((path.clone(), *blur))
            }
            _ => None,
        };
        let Some((src, blur)) = want else { return };
        let done = self
            .settings
            .borrow()
            .blurred
            .as_ref()
            .is_some_and(|(s, r, _)| *s == src && *r == blur);
        // 已经好了、或者同一张正在做：不再起一个（拖动半径预览时不堆一串）。
        let running = self.blurring.borrow().as_ref() == Some(&(src.clone(), blur));
        if done || running {
            return;
        }
        *self.blurring.borrow_mut() = Some((src.clone(), blur));
        let cache = self.paths.data_dir.join("cache");
        std::thread::spawn(move || {
            let made = crate::backdrop_blur::blurred(&src, blur, &cache);
            post_ui(Box::new(move || {
                with_app(|a| {
                    a.blurring.borrow_mut().take();
                    match made {
                        Ok(out) => {
                            a.settings.borrow_mut().blurred = Some((src, blur, out));
                            a.look_changed();
                        }
                        Err(e) => log::warn!("backdrop blur: {e}"),
                    }
                });
            }));
        });
    }

    /// 打开外观页。
    fn open_appearance(self: &Rc<App>, w: WindowId) {
        let (config, dir) = {
            let s = self.settings.borrow();
            (s.config().appearance, s.themes_dir())
        };
        let swatches =
            crate::appearance_page::swatches(dir.as_deref(), self.settings.borrow().system());
        let page = crate::appearance_page::Page::open(config, dir, swatches);
        self.ask(w, Ask::Appearance(Box::new(page)));
    }

    /// 外观页的改动、保存与取消。
    fn appearance_submit(self: &Rc<App>, w: WindowId, submit: berth_shell::form::Submit) {
        use crate::appearance_page::{CHANGE, SAVE};
        let Some(Ask::Appearance(mut page)) = self.asks.borrow().get(&w).cloned() else {
            return;
        };
        // 设置窗口里的外观页：改了就存（没有「保存」按钮）；别处打开的照旧先预览、点保存才写。
        let live = berth_shell::nsh::is_prefs_window(handle(w));
        match submit.action.as_str() {
            // 设置窗口：马上预览，停下来 0.6 秒再写配置；回车、离开输入框（SAVE）马上写。页面留着。
            CHANGE if live => {
                page.change(&submit.values, None);
                self.settings.borrow_mut().preview(&page.draft());
                self.look_changed();
                self.asks.borrow_mut().insert(w, Ask::Appearance(page));
                self.update_sidebar();
                let n = self.appearance_gen.get() + 1;
                self.appearance_gen.set(n);
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(600));
                    post_ui(Box::new(move || {
                        with_app(|a| {
                            if a.appearance_gen.get() == n {
                                a.flush_appearance(w);
                            }
                        })
                    }));
                });
            }
            SAVE if live => {
                page.change(&submit.values, None);
                self.asks.borrow_mut().insert(w, Ask::Appearance(page));
                self.flush_appearance(w);
            }
            CHANGE => {
                page.change(&submit.values, None);
                self.settings.borrow_mut().preview(&page.draft());
                self.look_changed();
                self.asks.borrow_mut().insert(w, Ask::Appearance(page));
                self.update_sidebar();
            }
            SAVE => {
                page.change(&submit.values, None);
                let edits = page
                    .edits(|name| berth_theme::find_builtin(name).and_then(|t| t.pairs_with_icon));
                let changes: Vec<(&str, &str, berth_client::config::Setting)> = edits
                    .iter()
                    .map(|(s, k, v)| (*s, k.as_str(), v.clone()))
                    .collect();
                let path = self.settings.borrow().path();
                let written = match (path, changes.is_empty()) {
                    (_, true) => Ok(()),
                    (Some(p), false) => berth_client::config::write_settings(&p, &changes),
                    (None, false) => Err(tr!("找不到配置目录").to_string()),
                };
                match written {
                    Ok(()) => {
                        // 先拿掉弹层（answer 里的撤回不用了），再照刚存的配置重读。
                        self.asks.borrow_mut().remove(&w);
                        self.refresh_settings();
                        self.look_changed();
                        #[cfg(target_os = "macos")]
                        dock_icon(&self.settings.borrow().app_icon());
                        self.update_sidebar();
                        self.focus_canvas(w);
                        set_status(tr!("外观已保存"));
                    }
                    Err(why) => {
                        page.status = Some(why);
                        self.asks.borrow_mut().insert(w, Ask::Appearance(page));
                        self.update_sidebar();
                    }
                }
            }
            berth_shell::form::CANCEL => self.answer(w, false),
            action => {
                use crate::appearance_page as ap;
                let name = submit.text(ap::STYLE_NAME).trim().to_string();
                let with_theme = submit.text(ap::WITH_THEME) == "1";
                match action {
                    ap::USE_PAIRED => page.use_paired(),
                    ap::UNDO => page.undo_style(),
                    "appearance.reset:*" => page.reset_all(),
                    a if a.starts_with(ap::RESET) => page.reset(&a[ap::RESET.len()..]),
                    ap::SAVE_STYLE => {
                        let name = match name.is_empty() {
                            true => tr!("我的风格").to_string(),
                            false => name,
                        };
                        page.status =
                            Some(match self.save_style(&page.style_file(&name, with_theme)) {
                                Ok((path, _)) => {
                                    tr!("存好了：{path}", path = path.display()).to_string()
                                }
                                Err(e) => e,
                            });
                    }
                    ap::EXPORT_STYLE => {
                        // 不写名字：照现在的风格起，和内置撞了加「（我的）」（导回来时才不被内置的盖住）。
                        let name = berth_theme::style::own_name(&match name.is_empty() {
                            true => page.values.get("style").cloned().unwrap_or_default(),
                            false => name,
                        });
                        let text = page.style_file(&name, with_theme);
                        berth_shell::nsh::save_text_file(format!("{name}.toml"), text);
                    }
                    _ => return,
                }
                self.settings.borrow_mut().preview(&page.draft());
                self.look_changed();
                self.asks.borrow_mut().insert(w, Ask::Appearance(page));
                self.update_sidebar();
                if live {
                    self.flush_appearance(w);
                }
            }
        }
    }

    /// 存一个风格文件到 styles/（名字取自文件里的 name，和内置撞名就加「（我的）」；文件重名加 -2）。
    /// 回来的是文件与最后用的名字。
    fn save_style(&self, text: &str) -> Result<(std::path::PathBuf, String), String> {
        let style = berth_theme::style::parse_style(text)?;
        let name = berth_theme::style::own_name(&style.name);
        let text = &berth_theme::style::with_name(text, &name);
        let dir =
            berth_client::config::styles_dir().ok_or_else(|| tr!("找不到配置目录").to_string())?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let stem: String = name
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { '-' })
            .collect();
        let stem = match stem.trim_matches('-') {
            "" => "style".to_string(),
            s => s.chars().take(60).collect(),
        };
        let mut path = dir.join(format!("{stem}.toml"));
        let mut n = 2;
        while path.exists() {
            path = dir.join(format!("{stem}-{n}.toml"));
            n += 1;
        }
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok((path, name))
    }

    /// 设置窗口里外观页还没写的改动：写进配置、重读（页面留着；写不进就写在页上）。
    fn flush_appearance(self: &Rc<App>, w: WindowId) {
        self.appearance_gen.set(self.appearance_gen.get() + 1);
        let Some(Ask::Appearance(mut page)) = self.asks.borrow().get(&w).cloned() else {
            return;
        };
        let edits =
            page.edits(|name| berth_theme::find_builtin(name).and_then(|t| t.pairs_with_icon));
        if edits.is_empty() {
            return;
        }
        let changes: Vec<(&str, &str, berth_client::config::Setting)> = edits
            .iter()
            .map(|(s, k, v)| (*s, k.as_str(), v.clone()))
            .collect();
        let path = self.settings.borrow().path();
        let written = match path {
            Some(p) => berth_client::config::write_settings(&p, &changes),
            None => Err(tr!("找不到配置目录").to_string()),
        };
        page.status = written.err();
        self.refresh_settings();
        self.settings.borrow_mut().preview(&page.draft());
        self.look_changed();
        #[cfg(target_os = "macos")]
        dock_icon(&self.settings.borrow().app_icon());
        self.asks.borrow_mut().insert(w, Ask::Appearance(page));
        self.update_sidebar();
    }

    /// 外观页选了一个主题文件：导入进 themes/，选中它；缺了什么写在页上。
    fn import_theme(self: &Rc<App>, w: WindowId, name: &str, bytes: &[u8]) {
        let Some(Ask::Appearance(mut page)) = self.asks.borrow().get(&w).cloned() else {
            return;
        };
        // 风格文件（有 name、没有 [seeds]）：放进 styles/，选中它。
        if let Ok(text) = std::str::from_utf8(bytes)
            && !text.contains("[seeds]")
            && berth_theme::style::parse_style(text).is_ok()
        {
            page.status = match self.save_style(text) {
                Ok((_, name)) => {
                    page.refresh_styles();
                    page.select_style(&name);
                    None
                }
                Err(e) => Some(tr!("导入失败：{e}", e = e).to_string()),
            };
            self.settings.borrow_mut().preview(&page.draft());
            self.look_changed();
            self.asks.borrow_mut().insert(w, Ask::Appearance(page));
            self.update_sidebar();
            return;
        }
        let dir = self.settings.borrow().themes_dir();
        let stem = std::path::Path::new(name)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let result = match &dir {
            Some(d) => berth_theme::import::install(bytes, &stem, d),
            None => Err(tr!("找不到配置目录").to_string()),
        };
        match result {
            Ok((theme, _, warnings)) => {
                page.swatches = crate::appearance_page::swatches(
                    dir.as_deref(),
                    self.settings.borrow().system(),
                );
                page.select_theme(&theme);
                page.status = (!warnings.is_empty()).then(|| {
                    tr!(
                        "导入了「{theme}」：{w}",
                        theme = theme,
                        w = warnings.join(tr!("；"))
                    )
                });
                self.settings.borrow_mut().preview(&page.draft());
                self.look_changed();
            }
            Err(e) => page.status = Some(tr!("导入失败：{e}", e = e)),
        }
        self.asks.borrow_mut().insert(w, Ask::Appearance(page));
        self.update_sidebar();
    }

    /// 第一次打开 Berth：在第一个窗口问一次（冒烟、连远端时不问；别的弹层开着时先不问）。
    fn ask_welcome(&self, w: WindowId) {
        if self.smoke
            || self.remote.is_some()
            || self.welcome_asked.get()
            || !self.asks.borrow().is_empty()
        {
            return;
        }
        self.welcome_asked.set(true);
        if crate::welcome::marker(&self.paths.data_dir).exists() {
            return;
        }
        let language = self.settings.borrow().config().language;
        self.asks.borrow_mut().insert(w, Ask::Welcome { language });
    }

    /// 欢迎弹层的按钮：哪个都算答过（留记号）；开始、打开设置时照选的改语言、装 skill。
    fn welcome_submit(self: &Rc<App>, w: WindowId, submit: &berth_shell::form::Submit) {
        use crate::welcome::{NEW, PALETTE, REPO, SETTINGS, START};
        if ![
            berth_shell::form::CANCEL,
            START,
            SETTINGS,
            NEW,
            REPO,
            PALETTE,
        ]
        .contains(&submit.action.as_str())
        {
            return;
        }
        let current = self.settings.borrow().config().language;
        let (language, skill) = crate::welcome::choice(&current, submit);
        self.answer(w, false);
        let mut said = Vec::new();
        if let Some(lang) = language
            && let Some(path) = self.settings.borrow().path()
        {
            let edit = [("app", "language", berth_client::config::Setting::Str(lang))];
            if let Err(why) = berth_client::config::write_settings(&path, &edit) {
                said.push(why);
            }
        }
        self.refresh_settings();
        if !said.is_empty() {
            set_status(&said.join(tr!("；")));
        }
        // 起一个进程装 skill：不在 UI 线程上等它。
        if skill {
            std::thread::spawn(|| {
                let said = crate::welcome::install_skill();
                post_ui(Box::new(move || set_status(&said)));
            });
        }
        let win = self.window(w);
        match submit.action.as_str() {
            SETTINGS => self.open_prefs(),
            NEW => self.on_sidebar(win, SidebarAction::New),
            REPO => self.on_sidebar(win, SidebarAction::AddRepo),
            PALETTE => run_shortcut(self, COMMANDS, w),
            _ => {}
        }
    }

    /// 打开设置窗口（单独的窗口，spec §5.9）；已经开着就留着它现在的那一页。
    fn open_prefs(&self) {
        self.open_prefs_with(None);
    }

    /// 打开设置（通用页）；`status` 写在页面顶上（比如配置警告的详情）。
    fn open_prefs_with(&self, status: Option<String>) {
        // 页面的说明带着「上次填的」：空的，各项照配置里的值。
        let status = status.map(|s| {
            (
                s,
                berth_shell::form::Submit {
                    action: String::new(),
                    values: Default::default(),
                },
            )
        });
        // 已经开着：提到前面（有要说的就换成带说明的通用页）。
        if let Some(pw) = self.prefs.get() {
            berth_shell::nsh::open_prefs_window(String::new());
            if status.is_some() {
                let config = self.settings.borrow().config();
                self.ask(
                    pw,
                    Ask::Settings(Box::new(config), status, "general".into(), String::new()),
                );
            }
            return;
        }
        let pw = window_of(berth_shell::nsh::open_prefs_window(tr!("设置").to_string()));
        self.prefs.set(Some(pw));
        let config = self.settings.borrow().config();
        self.ask(
            pw,
            Ask::Settings(Box::new(config), status, "general".into(), String::new()),
        );
    }

    /// 设置换到另一页（当前页没保存的改动不带过去）。
    fn open_pref_page(self: &Rc<App>, w: WindowId, page: &str) {
        // 离开快捷键页时录制框可能还拿着焦点：菜单的快捷键先换回来。
        berth_shell::nsh::menus::set_menus(self.menus.borrow().0.clone());
        // 直接换成新的一页（不先答掉：设置窗口没有表单时会关掉）。离开外观页时撤回没保存的预览。
        if matches!(self.asks.borrow().get(&w), Some(Ask::Appearance(_))) {
            // 设置窗口里改了就存：换页前把还没写的写掉。
            self.flush_appearance(w);
            self.settings.borrow_mut().restore();
            self.look_changed();
        }
        let config = self.settings.borrow().config();
        match page {
            "appearance" => self.open_appearance(w),
            "keys" => self.ask(w, Ask::Keys(config.keys, None)),
            "remotes" => {
                let remotes = self.settings.borrow().remotes();
                self.ask(w, Ask::Remotes(remotes, None));
            }
            "remote" => self.open_remote_control(w, None),
            "ai" => self.open_ai_page(w),
            _ => self.ask(
                w,
                Ask::Settings(Box::new(config), None, page.into(), String::new()),
            ),
        }
    }

    /// AI 页：先画出来（正在查），问到 daemon 那台机器的状态再画一次。
    fn open_ai_page(self: &Rc<App>, w: WindowId) {
        let host = match self.daemon_at() {
            crate::conn::DaemonAt::Remote(argv) => {
                argv.iter().skip(1).find(|a| !a.starts_with('-')).cloned()
            }
            crate::conn::DaemonAt::Local(_) => None,
        };
        let st = crate::ai_page::AiState {
            host,
            ..Default::default()
        };
        let config = self.settings.borrow().config();
        self.ask(w, Ask::Ai(Box::new(st), Box::new(config)));
        self.ai_request(w, "status", "", String::new(), String::new());
    }

    /// 问 daemon（`berth ai …`），答了更新 AI 页（还开着才更新）。
    fn ai_request(&self, w: WindowId, op: &str, provider: &str, secret: String, base_url: String) {
        let at = self.daemon_at();
        let req = term_proto::msg::AiRequest {
            op: op.into(),
            provider: provider.into(),
            secret,
            base_url,
        };
        let (op, provider) = (op.to_string(), provider.to_string());
        std::thread::spawn(move || {
            let got = match crate::review::request_once(&at, term_proto::msg::request::Req::Ai(req))
            {
                Ok(term_proto::msg::response::Resp::Ai(r)) if r.error.is_empty() => {
                    serde_json::from_str::<serde_json::Value>(&r.json).map_err(|e| e.to_string())
                }
                Ok(term_proto::msg::response::Resp::Ai(r)) => Err(r.error),
                Ok(_) => Err("unexpected response".into()),
                Err(e) => Err(e),
            };
            post_ui(Box::new(move || {
                with_app(|a| a.ai_answer(w, &op, &provider, got));
            }));
        });
    }

    fn ai_answer(
        self: &Rc<App>,
        w: WindowId,
        op: &str,
        provider: &str,
        got: Result<serde_json::Value, String>,
    ) {
        let Some(Ask::Ai(mut st, config)) = self.asks.borrow().get(&w).cloned() else {
            return;
        };
        let mut again = None;
        match (op, got) {
            ("status", Ok(v)) => {
                st.status = Some(v);
                st.note = None;
            }
            ("models", Ok(v)) => {
                let list = v["models"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|m| m.as_str().map(String::from))
                    .collect();
                st.models.insert(provider.into(), list);
            }
            ("test", Ok(v)) => {
                if v["ok"] == true {
                    again = Some("models");
                }
                st.test = Some((provider.into(), v));
            }
            ("key-set" | "key-rm", Ok(_)) => {
                st.note = Some((
                    match op {
                        "key-set" => tr!("key 已存进钥匙串"),
                        _ => tr!("key 已删除"),
                    }
                    .into(),
                    false,
                ));
                again = Some("status");
            }
            (_, Err(e)) => st.note = Some((e, true)),
            _ => {}
        }
        self.ask(w, Ask::Ai(st, config));
        match again {
            Some("models") => {
                self.ai_request(w, "models", provider, String::new(), self.ai_url(provider))
            }
            Some(op) => self.ai_request(w, op, "", String::new(), String::new()),
            None => {}
        }
    }

    /// 配置里给这家改过的接口地址（没有就空）。
    fn ai_url(&self, provider: &str) -> String {
        self.settings
            .borrow()
            .config()
            .ai
            .get(provider)
            .and_then(|c| c.base_url.clone())
            .unwrap_or_default()
    }

    /// AI 页的点按与改动。
    fn ai_submit(self: &Rc<App>, w: WindowId, submit: &berth_shell::form::Submit) {
        use crate::ai_page as ap;
        let Some(Ask::Ai(mut st, opened)) = self.asks.borrow().get(&w).cloned() else {
            return;
        };
        let action = submit.action.as_str();
        if action == berth_shell::form::CANCEL {
            return self.answer(w, false);
        }
        if let Some(id) = action.strip_prefix(ap::PICK) {
            st.selected = match st.selected == id {
                true => String::new(),
                false => id.to_string(),
            };
            let fetch = !st.selected.is_empty() && !st.models.contains_key(id);
            self.ask(w, Ask::Ai(st, opened));
            let api = berth_client::ai::find_with(id, &self.settings.borrow().config().ai_custom)
                .is_some_and(|p| p.class == berth_client::ai::Class::Api);
            if fetch && api {
                self.ai_request(w, "models", id, String::new(), self.ai_url(id));
            }
            return;
        }
        if let Some(id) = action.strip_prefix(ap::TEST) {
            st.test = None;
            self.ask(w, Ask::Ai(st, opened));
            return self.ai_request(w, "test", id, String::new(), self.ai_url(id));
        }
        if let Some(id) = action.strip_prefix(ap::KEY_RM) {
            berth_shell::nsh::clear_form_texts(handle(w));
            return self.ai_request(w, "key-rm", id, String::new(), String::new());
        }
        if action == ap::REFRESH {
            return self.ai_request(w, "status", "", String::new(), String::new());
        }
        // 改动：模型、effort、接口地址、用途、「高级」里的原始命令；粘贴的 key 交给 daemon 存钥匙串。
        // 输入框只在回车 / 离开时（SAVE）算：打字的每一下都会报 CHANGE。
        let inputs = action == crate::settings_pages::SAVE;
        let (mut edits, key) = ap::edits(&opened, submit, inputs);
        if let Ok(raw) = crate::settings_pages::edits("agents", &opened, submit, "", inputs) {
            edits.extend(
                raw.into_iter()
                    .map(|(t, k, v)| (t.to_string(), k.to_string(), v)),
            );
        }
        if let Some((id, k)) = key {
            self.ai_request(w, "key-set", &id, k, String::new());
        }
        if inputs {
            // 存过的字不留在框里（不然下一次改动又把它们写一遍）。
            berth_shell::nsh::clear_form_texts(handle(w));
        }
        if edits.is_empty() {
            return;
        }
        let Some(path) = self.settings.borrow().path() else {
            return;
        };
        let refs: Vec<(&str, &str, berth_client::config::Setting)> = edits
            .iter()
            .map(|(t, k, v)| (t.as_str(), k.as_str(), v.clone()))
            .collect();
        st.note = Some(match berth_client::config::write_settings(&path, &refs) {
            Ok(()) => (tr!("已保存").into(), false),
            Err(e) => (e, true),
        });
        self.refresh_settings();
        let config = self.settings.borrow().config();
        self.ask(w, Ask::Ai(st, Box::new(config)));
    }

    /// 远程控制页：先画出来（正在问），问到 daemon 的状态再画一次。
    fn open_remote_control(self: &Rc<App>, w: WindowId, status: Option<String>) {
        let configured = self.settings.borrow().config().remote_control_listen;
        self.ask(w, Ask::RemoteCtl(None, status.clone(), configured));
        self.remote_control_request(w, term_proto::msg::RemoteControlRequest::default(), status);
    }

    /// 问本机 daemon 远程控制的状态（或配对、吊销），答了把远程控制页换成新的。
    fn remote_control_request(
        &self,
        w: WindowId,
        req: term_proto::msg::RemoteControlRequest,
        status: Option<String>,
    ) {
        let at = self.daemon_at();
        std::thread::spawn(move || {
            let got =
                crate::review::request_once(&at, term_proto::msg::request::Req::RemoteControl(req));
            post_ui(Box::new(move || {
                with_app(|a| {
                    if !matches!(a.asks.borrow().get(&w), Some(Ask::RemoteCtl(..))) {
                        return;
                    }
                    match got {
                        Ok(term_proto::msg::response::Resp::RemoteControl(r)) => {
                            let configured = a.settings.borrow().config().remote_control_listen;
                            a.ask(w, Ask::RemoteCtl(Some(r), status, configured))
                        }
                        Ok(_) => {}
                        Err(e) => {
                            let configured = a.settings.borrow().config().remote_control_listen;
                            // 保存的那句话留着，daemon 连不上的原因接在后面。
                            let msg = match status {
                                Some(s) => format!("{s}；{e}"),
                                None => e,
                            };
                            a.ask(w, Ask::RemoteCtl(None, Some(msg), configured))
                        }
                    }
                })
            }));
        });
    }

    /// 搜索框里的字变了：显示所有页里匹配的项（空了回到原来那页）。
    fn prefs_search(self: &Rc<App>, w: WindowId, query: String) {
        let page = match self.asks.borrow().get(&w) {
            Some(Ask::Settings(_, _, page, _)) => page.clone(),
            _ => "general".into(),
        };
        let config = self.settings.borrow().config();
        self.ask(w, Ask::Settings(Box::new(config), None, page, query));
    }

    /// 快捷键页、远端机器页、远程控制页的按钮。
    fn prefs_submit(self: &Rc<App>, w: WindowId, submit: &berth_shell::form::Submit) {
        let path = self.settings.borrow().path();
        let keys = self.settings.borrow().config().keys;
        let action = submit.action.as_str();
        match action {
            berth_shell::form::CANCEL => return self.answer(w, false),
            crate::settings_pages::OPEN_FILE => {
                if let Some(path) = path {
                    open_in_editor(&path);
                }
                return;
            }
            crate::prefs::REMOTE_ADD => {
                let now = self.settings.borrow().remotes();
                let Some(path) = path else { return };
                let status = match crate::prefs::remote_added(&now, submit)
                    .and_then(|r| berth_client::config::add_remote(&path, &r))
                {
                    Ok(()) => {
                        self.refresh_settings();
                        tr!("已保存").to_string()
                    }
                    Err(why) => why,
                };
                let remotes = self.settings.borrow().remotes();
                return self.ask(w, Ask::Remotes(remotes, Some(status)));
            }
            a if a.starts_with(crate::prefs::REMOTE_DEL) => {
                let Some(path) = path else { return };
                let name = &a[crate::prefs::REMOTE_DEL.len()..];
                let status = match berth_client::config::remove_remote(&path, name) {
                    Ok(()) => {
                        self.refresh_settings();
                        tr!("已保存").to_string()
                    }
                    Err(why) => why,
                };
                let remotes = self.settings.borrow().remotes();
                return self.ask(w, Ask::Remotes(remotes, Some(status)));
            }
            crate::prefs::RC_PAIR => return self.pair_device(w),
            a if a.starts_with(crate::prefs::RC_REVOKE) => {
                let req = term_proto::msg::RemoteControlRequest {
                    revoke: a[crate::prefs::RC_REVOKE.len()..].to_string(),
                    ..Default::default()
                };
                return self.remote_control_request(w, req, Some(tr!("已吊销").into()));
            }
            crate::prefs::RC_SAVE => {
                let Some(path) = path else { return };
                let listen = submit.text("rc_listen").trim().to_string();
                let now = self.settings.borrow().config().remote_control_listen;
                if listen == now {
                    return;
                }
                let status = match berth_client::config::write_settings(
                    &path,
                    &[(
                        "remote_control",
                        "listen",
                        berth_client::config::Setting::Str(listen),
                    )],
                ) {
                    Ok(()) => {
                        self.refresh_settings();
                        tr!("已保存，重启 daemon 后生效（berth daemon restart）").to_string()
                    }
                    Err(why) => why,
                };
                return self.open_remote_control(w, Some(status));
            }
            _ => {}
        }
        let edits = match action {
            crate::prefs::SAVE_KEYS => crate::prefs::key_edits(&keys, submit, |k| shortcuts(k).1),
            crate::prefs::RESET_KEYS => Ok(crate::prefs::reset_edits(&keys)),
            _ => return,
        };
        let Some(path) = path else { return };
        let status = match edits.and_then(|e| match e.is_empty() {
            true => Ok(false),
            false => berth_client::config::write_settings(&path, &e).map(|()| true),
        }) {
            Ok(true) => {
                self.refresh_settings();
                tr!("已保存，重启 Berth 后生效").to_string()
            }
            Ok(false) => tr!("没有改动").to_string(),
            Err(why) => why,
        };
        let keys = self.settings.borrow().config().keys;
        self.ask(w, Ask::Keys(keys, Some(status)));
    }

    /// 设置窗口数据页的按钮与保存：改了就存（开关一改、输入框离开或回车），只写改动到的键。
    fn settings_submit(self: &Rc<App>, w: WindowId, submit: &berth_shell::form::Submit) {
        use crate::settings_pages as sp;
        let path = self.settings.borrow().path();
        let (opened, page, query) = match self.asks.borrow().get(&w) {
            Some(Ask::Settings(c, _, page, query)) => ((**c).clone(), page.clone(), query.clone()),
            _ => return,
        };
        match submit.action.as_str() {
            berth_shell::form::CANCEL => self.answer(w, false),
            sp::OPEN_FILE => {
                if let Some(path) = path {
                    open_in_editor(&path);
                }
            }
            sp::OPEN_LOGS => open_in_editor(&berth_client::crash::logs_dir(&self.paths.data_dir)),
            sp::OPEN_PROMPTS => {
                if let Some(d) = berth_client::prompts::global_dir() {
                    let _ = std::fs::create_dir_all(&d);
                    open_in_editor(&d);
                }
            }
            sp::INSTALL_SKILL => set_status(&crate::welcome::install_skill()),
            sp::CHECK_UPDATE => self.update_step(w),
            sp::CHANGE | sp::SAVE => {
                let Some(path) = path else { return };
                let inputs = submit.action == sp::SAVE;
                let written = sp::edits(&page, &opened, submit, &query, inputs).and_then(|e| {
                    match e.is_empty() {
                        // 没改什么（离开输入框时常见）：不写、不重画。
                        true => Err(String::new()),
                        false => berth_client::config::write_settings(&path, &e),
                    }
                });
                match written {
                    Err(why) if why.is_empty() => {}
                    Ok(()) => {
                        self.refresh_settings();
                        #[cfg(target_os = "macos")]
                        dock_icon(&self.settings.borrow().app_icon());
                        // 输入框显示刚读到的配置（不留着打过的字：别处改过的值不会被旧字写回去）。
                        berth_shell::nsh::clear_form_texts(handle(w));
                        let now = self.settings.borrow().config();
                        let fresh = berth_shell::form::Submit {
                            action: submit.action.clone(),
                            values: Default::default(),
                        };
                        let status = Some((tr!("已保存").to_string(), fresh));
                        self.ask(w, Ask::Settings(Box::new(now), status, page, query));
                    }
                    Err(why) => {
                        let status = Some((why, submit.clone()));
                        self.ask(w, Ask::Settings(Box::new(opened), status, page, query));
                    }
                }
            }
            _ => {}
        }
    }

    /// 配置文件变了就重读（窗口得到焦点时看一次，不常驻监听）。
    fn refresh_settings(self: &Rc<App>) {
        let problem = {
            let mut settings = self.settings.borrow_mut();
            if !settings.changed() {
                return;
            }
            settings.reload();
            settings.apply(&mut self.model.borrow_mut());
            settings.warnings.len()
        };
        // 配置警告是侧栏底部的小标（界面重做 spec §5.1）；上次的说明在这里清掉。连不上 daemon 的说明更要紧，不盖它。
        berth_shell::nsh::set_config_warnings(problem);
        if self.last_error.borrow().is_empty() {
            set_status("");
        }
        // 停下来不再重试的：配置改了（远端的写法可能修好了），再试一次。
        if self.model.borrow().conn() == ConnState::Stopped {
            self.connect();
        }
        self.apply(Event::ThemeChanged);
        self.redraw_all();
        self.check_update();
        // 设置窗口开着：配置在别处改了，表单换成新值（打过的字不留，免得把旧值写回去）。
        if let Some(pw) = self.prefs.get() {
            let open = self.asks.borrow().get(&pw).cloned();
            let config = self.settings.borrow().config();
            match open {
                Some(Ask::Settings(_, status, page, query)) => {
                    berth_shell::nsh::clear_form_texts(handle(pw));
                    let status = status.map(|(msg, s)| {
                        let fresh = berth_shell::form::Submit {
                            action: s.action,
                            values: Default::default(),
                        };
                        (msg, fresh)
                    });
                    self.ask(pw, Ask::Settings(Box::new(config), status, page, query));
                }
                Some(Ask::Remotes(_, status)) => {
                    let remotes = self.settings.borrow().remotes();
                    self.ask(pw, Ask::Remotes(remotes, status));
                }
                _ => {}
            }
        }
        if self.remote.is_none() {
            self.watch_hosts();
        }
    }

    fn zoom(&self, w: WindowId, by: Option<f32>) {
        let settings = self.settings.borrow();
        if let Some(c) = self.canvases.borrow_mut().get_mut(&w) {
            // 夹住之后的增量：到头了继续按，往回按时立刻有反应。
            c.zoom = by.map_or(0.0, |by| settings.size(c.zoom + by) - settings.size(0.0));
        }
        post_ui(Box::new(move || with_app(|a| a.shell.redraw(slot(w)))));
    }

    /// 拖选区拖到了画面外面：只要还按着、还在外面，就隔一会儿接着滚。
    fn keep_dragging(self: &Rc<App>, w: WindowId) {
        let at = self.canvases.borrow_mut().get_mut(&w).and_then(|c| {
            c.drag_timer = false;
            let rows = i32::from(c.grid_size?.1);
            c.drag.filter(|(y, ..)| *y < 0 || *y >= rows)
        });
        let Some((y, cell, edge)) = at else { return };
        self.apply(Event::Pointer {
            window: w,
            what: Pointer::Drag,
            y,
            cell,
            edge,
        });
        self.drag_later(w);
    }

    fn drag_later(&self, w: WindowId) {
        match self.canvases.borrow_mut().get_mut(&w) {
            Some(c) if !c.drag_timer => c.drag_timer = true,
            _ => return,
        }
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            post_ui(Box::new(move || with_app(|a| a.keep_dragging(w))));
        });
    }

    fn close_selected(self: &Rc<App>, w: WindowId) {
        let selected = self.model.borrow().selected(w).map(str::to_owned);
        if let Some(id) = selected {
            self.apply(Event::ClosePane(id));
        }
    }

    /// `win`：系统窗口。表单的动作归打开它的那一栏，其余的归当前栏。
    fn on_sidebar(self: &Rc<App>, win: WindowId, action: SidebarAction) {
        let w = match &action {
            SidebarAction::Form(_) => self.form_view(win),
            _ => self.active(win),
        };
        // 在这个窗口的侧栏、标签栏上点了东西：菜单的动作之后作用在它上面（设置窗口不算）。
        if self.prefs.get() != Some(win) && self.splits.borrow().windows().contains(&win) {
            self.current.set(self.active(win));
        }
        match action {
            SidebarAction::Select(pane) => self.select_pane(win, pane),
            SidebarAction::PaletteRun(id) => {
                let owner = self.palette_owner(win).unwrap_or(w);
                self.palette_run(win, owner, &id)
            }
            SidebarAction::OpenPalette => run_shortcut(self, COMMANDS, w),
            SidebarAction::SendKeys(pane, key) => {
                if let Some(k) = crate::approval::key_input(&key) {
                    let frame =
                        term_proto::frame_msg::Frame::PaneInput(term_proto::msg::PaneInput {
                            pane,
                            event: Some(term_proto::msg::pane_input::Event::Key(k)),
                        });
                    if let Some(l) = self.link.borrow_mut().as_mut() {
                        l.send(&frame);
                    }
                }
                self.focus_canvas(w);
            }
            SidebarAction::PaletteClose => {
                let owner = self.palette_owner(win).unwrap_or(w);
                self.answer(owner, false);
            }
            SidebarAction::TabSelect(tab) => {
                let ws = self.tabs.borrow().current(win).map(|(w, _)| w.to_string());
                if let Some(ws) = ws {
                    self.show_tab(win, &ws, &tab);
                    self.focus_canvas(self.active(win));
                }
            }
            SidebarAction::TabClose(tab) => self.close_tab(win, &tab),
            SidebarAction::TabMenu { tab, what } => self.tab_menu(win, w, &tab, what),
            SidebarAction::Form(submit)
                if matches!(self.asks.borrow().get(&w), Some(Ask::FeedForm { .. })) =>
            {
                let Some(Ask::FeedForm { id, questions }) = self.asks.borrow().get(&w).cloned()
                else {
                    return;
                };
                use term_proto::msg::FeedDecision;
                let reply = match submit.action.as_str() {
                    crate::ask::FEED_ANSWER => Some((
                        FeedDecision::Allow,
                        crate::ask::feed_answers(&questions, &submit),
                    )),
                    berth_shell::form::CANCEL => Some((FeedDecision::Deny, Vec::new())),
                    _ => None,
                };
                if let Some((decision, answers)) = reply {
                    self.answer(w, false);
                    self.apply(Event::AnswerFeed {
                        id,
                        decision,
                        answers,
                    });
                }
            }
            SidebarAction::Form(submit)
                if matches!(self.asks.borrow().get(&w), Some(Ask::RenameTab { .. })) =>
            {
                let tab = match self.asks.borrow().get(&w) {
                    Some(Ask::RenameTab { tab, .. }) => tab.clone(),
                    _ => String::new(),
                };
                if let Some(title) = crate::ask::rename_choice(&submit) {
                    use term_proto::msg::command_envelope::Command as C;
                    self.apply(Event::Daemon(C::TabRename(term_proto::msg::TabRename {
                        tab,
                        title,
                        from_pane: String::new(),
                    })));
                    self.answer(w, false);
                } else if submit.action == berth_shell::form::CANCEL {
                    self.answer(w, false);
                }
            }
            SidebarAction::TabNew => self.new_tab(w),
            SidebarAction::OpenFile(path) => self.open_file(win, path, 0),
            SidebarAction::Recording(on) => {
                let menus = self.menus.borrow();
                berth_shell::nsh::menus::set_menus(if on {
                    menus.1.clone()
                } else {
                    menus.0.clone()
                });
            }
            // 系统确认框答了：只交给问它的那一次（换过、答过的不算）。
            SidebarAction::Confirmed { token, yes } => {
                let asked = self
                    .sheets
                    .borrow()
                    .iter()
                    .find(|(_, t)| **t == token)
                    .map(|(v, _)| *v);
                if let Some(v) = asked {
                    self.answer(v, yes);
                }
            }
            SidebarAction::Close(pane) => self.apply(Event::ClosePane(pane)),
            SidebarAction::Beside(pane) => self.split(w, Axis::Horizontal, Some(pane)),
            SidebarAction::Rest(pane) => self.apply(Event::Sleep { window: w, pane }),
            SidebarAction::ChatSend { pane, text } => self.chat_op(
                term_proto::msg::chat_request::Op::Send(term_proto::msg::ChatSend { pane, text }),
            ),
            SidebarAction::ChatCancel(pane) => {
                self.chat_op(term_proto::msg::chat_request::Op::Cancel(pane))
            }
            SidebarAction::ChatContinue(pane) => {
                self.chat_op(term_proto::msg::chat_request::Op::Continue(pane))
            }
            SidebarAction::Review(pane) => self.open_review(win, pane),
            SidebarAction::ReviewFile { pane, path } => {
                self.review_focus
                    .borrow_mut()
                    .insert(handle(self.window(win)).0, path);
                // 审查已经开着、正是这个 pane：直接切过去（不会再走一遍打开）。
                let h = handle(self.window(win)).0;
                let open = self
                    .reviews
                    .borrow()
                    .get(&h)
                    .is_some_and(|m| m.pane() == pane);
                if open {
                    self.apply_review_focus(h);
                }
                self.open_review(win, pane);
            }
            SidebarAction::PickElement(pane) => self.pick_element(w, pane),
            // `gh` 给的地址：照样过链接判断（只有安全的 http(s) 直接开）。「窗口太窄」那一问说的是画布上的链接，这里不适用。
            SidebarAction::OpenPr(url) => self.open_link(w, url, false, false),
            SidebarAction::FixChecks(worktree) => self.apply(Event::FixChecks {
                window: w,
                worktree,
            }),
            // 地址是我们自己拼的（只有端口号来自外面）：不用过链接判断。
            SidebarAction::OpenPort(port) if self.remote.is_some() => {
                self.open_remote_port(w, port)
            }
            SidebarAction::OpenPort(port) => open_port(w, "localhost", port),
            SidebarAction::New => self.new_tab(w),
            SidebarAction::NewWithCommand => self.ask_new_pane(w),
            SidebarAction::TabDrop { tab, onto, after } => {
                let ws = self
                    .model
                    .borrow()
                    .workspaces()
                    .iter()
                    .find(|ws| {
                        ws.tabs.iter().any(|t| t.id == tab) && ws.tabs.iter().any(|t| t.id == onto)
                    })
                    .cloned();
                if let Some(index) = ws.and_then(|ws| crate::tabs::dropped(&ws, &tab, &onto, after))
                {
                    self.apply(Event::Daemon(
                        term_proto::msg::command_envelope::Command::TabMove(
                            term_proto::msg::TabMove {
                                tab,
                                index,
                                from_pane: String::new(),
                            },
                        ),
                    ));
                }
            }
            SidebarAction::CanvasMenu(id) if id >= CHIP_MENU => self.chip_chosen(id - CHIP_MENU),
            SidebarAction::CanvasMenu(id) => {
                let target = self.menu_target.take().unwrap_or_else(|| self.active(w));
                self.block_menu_chosen(target, id);
            }
            // 取日志要跑 gh（可能几秒）：放到后台；结果（交出去了、没有失败的、出错）记进收件箱。
            // daemon 在 pane 所在的机器上跑 gh、交给 agent（远程窗口也对）；结果记进收件箱。
            SidebarAction::CiFix(pane) => {
                let at = self.daemon_at();
                std::thread::spawn(move || {
                    let req = term_proto::msg::request::Req::CiFix(term_proto::msg::CiFixRequest {
                        pane: pane.clone(),
                    });
                    let wait = std::time::Duration::from_secs(70);
                    let body = match crate::review::request_within(&at, req, wait) {
                        Ok(term_proto::msg::response::Resp::CiFix(r)) => r.message,
                        Ok(term_proto::msg::response::Resp::Error(e)) => e.message,
                        Ok(_) => tr!("意外的响应").to_string(),
                        Err(e) => e,
                    };
                    post_ui(Box::new(move || {
                        with_app(|a| {
                            use term_proto::msg::command_envelope::Command as C;
                            a.apply(Event::Daemon(C::Notify(term_proto::msg::Notify {
                                pane,
                                title: tr!("CI").to_string(),
                                body,
                            })));
                        })
                    }));
                });
            }
            SidebarAction::FolderPicked(path) => {
                if let Some((view, pane, _)) = self.chip_choices.borrow_mut().take() {
                    self.run_in_composer(view, &pane, crate::chips::cd_command(&path));
                }
            }
            SidebarAction::NewCommand(text) => {
                if let Some(argv) = crate::command::parse_command(&text) {
                    // 新建弹层开的是新标签：pane 出现后窗口切过去（分了屏也是）。
                    self.new_tab.borrow_mut().insert(win);
                    self.new_pane_with(w, argv);
                }
                self.focus_canvas(w);
            }
            SidebarAction::PopupClosed => self.focus_canvas(w),
            SidebarAction::RailToggle(p) => {
                let close = self
                    .rail_open
                    .borrow()
                    .get(&win)
                    .is_some_and(|(o, _)| *o == p);
                if close {
                    self.rail_open.borrow_mut().remove(&win);
                    berth_shell::nsh::set_rail(handle(win), None);
                } else {
                    self.rail_open.borrow_mut().insert(win, (p, None));
                    self.load_rail(win);
                }
            }
            SidebarAction::RailRefresh => self.load_rail(win),
            SidebarAction::RailResize(w) => {
                self.rail_width.set(Some(w.clamp(220, 720)));
                self.save_ui_state();
            }
            SidebarAction::RailToggleIgnored => {
                {
                    let mut s = self.rail_show_ignored.borrow_mut();
                    if !s.remove(&win) {
                        s.insert(win);
                    }
                }
                self.load_rail(win);
            }
            SidebarAction::RailOpenFile(path) => {
                if std::path::Path::new(&path).is_dir() {
                    if let Some(open) = self.rail_open.borrow_mut().get_mut(&win) {
                        open.1 = Some(path);
                    }
                    self.load_rail(win);
                } else {
                    self.open_file(win, path, 0);
                }
            }
            SidebarAction::RailOpenReview(path) => {
                // 打开审查；第一份改动回来时选中这个文件（新开的标签要等 daemon 回来）。
                let pane = self.model.borrow().selected(w).map(str::to_string);
                if let Some(pane) = pane {
                    self.review_select.borrow_mut().insert(handle(win).0, path);
                    self.open_review(win, pane);
                }
            }
            SidebarAction::SetRowColor { id, color } => {
                sidebar::set_row_color(&id, color);
                self.save_ui_state();
                self.update_sidebar();
            }
            SidebarAction::ShowConfigWarnings => {
                let warnings = self.settings.borrow().warnings.join("\n");
                self.open_prefs_with(Some(warnings));
            }
            SidebarAction::ToggleSidebar => {
                {
                    let mut hidden = self.sidebar_hidden.borrow_mut();
                    if !hidden.remove(&win) {
                        hidden.insert(win);
                    }
                }
                self.save_ui_state();
                self.rearranged(win);
            }
            SidebarAction::SplitRight => self.split(w, Axis::Horizontal, None),
            SidebarAction::SplitDown => self.split(w, Axis::Vertical, None),
            SidebarAction::Compose(pane) => {
                self.compose(w, berth_ui_model::compose::Input::Open(pane));
            }
            SidebarAction::Settings => self.open_prefs(),
            SidebarAction::Rename(pane) => {
                let current = self
                    .model
                    .borrow()
                    .panes()
                    .iter()
                    .find(|p| p.id == pane)
                    .map(|p| p.given.clone());
                if let Some(current) = current {
                    self.ask(w, Ask::Rename { pane, current });
                }
            }
            SidebarAction::ToggleInbox => {
                {
                    let mut open = self.inbox_open.borrow_mut();
                    if !open.remove(&win) {
                        open.insert(win);
                    }
                }
                self.update_sidebar();
            }
            SidebarAction::AnswerFeed(id, choice) => {
                use berth_shell::nsh::FeedChoice;
                use term_proto::msg::FeedDecision;
                let (decision, answers) = match choice {
                    FeedChoice::Allow => (FeedDecision::Allow, Vec::new()),
                    FeedChoice::AllowAlways => (FeedDecision::AllowAlways, Vec::new()),
                    FeedChoice::Deny => (FeedDecision::Deny, Vec::new()),
                    // 多个问题、多选、要填字的：开表单在窗口里答。
                    FeedChoice::Form => {
                        let questions = self
                            .model
                            .borrow()
                            .feeds()
                            .iter()
                            .find(|f| f.id == id)
                            .map(|f| f.questions.clone())
                            .unwrap_or_default();
                        if !questions.is_empty() {
                            self.ask(w, Ask::FeedForm { id, questions });
                        }
                        return;
                    }
                    FeedChoice::Answer(label) => {
                        // 卡片只为单个单选问题画选项按钮。
                        let question = self
                            .model
                            .borrow()
                            .feeds()
                            .iter()
                            .find(|f| f.id == id)
                            .and_then(|f| f.questions.first())
                            .map(|q| q.question.clone())
                            .unwrap_or_default();
                        (FeedDecision::Allow, vec![(question, vec![label])])
                    }
                };
                self.apply(Event::AnswerFeed {
                    id,
                    decision,
                    answers,
                });
            }
            SidebarAction::AddRepo => self.wt_input(win, WtInput::OpenAddRepo),
            SidebarAction::ForgetRepo(root) => self.wt_input(win, WtInput::ForgetRepo { root }),
            SidebarAction::NewWorktree(repo) => self.wt_input(win, WtInput::OpenNew { repo }),
            SidebarAction::IssueStart(repo) => self.issue_list(w, repo),
            SidebarAction::TryStart(repo) => {
                let agents = self
                    .settings
                    .borrow()
                    .config()
                    .try_agents
                    .iter()
                    .map(|a| (berth_client::tries::agent_name(a), a.clone()))
                    .collect();
                self.ask(w, Ask::TryStart { repo, agents });
            }
            SidebarAction::TryCompare(repo) => self.try_compare(w, repo, None),
            SidebarAction::OpenHost(name) => open_remote(&name),
            // 「重新连」：比如修好了 ssh 密钥（连不上又不值得再试的，后台已经停了）。
            SidebarAction::ReconnectHosts => {
                self.watched.borrow_mut().clear();
                self.watch_hosts();
            }
            // 本机 pane 里跑 `berth attach --remote`：分屏、标签就能混放不同机器的 pane，进程仍在那台机器上。
            SidebarAction::OpenHostPane(host, pane) => {
                let berth = crate::welcome::berth_cli().to_string_lossy().into_owned();
                self.new_pane_with(w, berth_client::hosts::attach_argv(&berth, &host, &pane));
            }
            // 侧栏里答别的机器上的请求：连那台机器的 daemon，像在它的窗口里点一样（那边照样核对、记日志）。
            SidebarAction::AnswerHostFeed {
                host,
                id,
                pane,
                full,
                allow,
            } => {
                let Some(argv) = self
                    .watched
                    .borrow()
                    .iter()
                    .find(|(n, _)| *n == host)
                    .map(|(_, a)| a.clone())
                else {
                    return;
                };
                std::thread::spawn(move || {
                    use term_proto::msg::FeedDecision;
                    let cmd = term_proto::msg::command_envelope::Command::AnswerFeed(
                        term_proto::msg::AnswerFeed {
                            id,
                            decision: if allow {
                                FeedDecision::Allow
                            } else {
                                FeedDecision::Deny
                            } as i32,
                            ..Default::default()
                        },
                    );
                    // 编号在那边 daemon 重启后会从头来：先核对还是不是看到的那一个（同一个 pane、同一句话）。
                    let got = DaemonAt::Remote(argv)
                        .client(term_proto::msg::ClientKind::Approver)
                        .map_err(|e| e.to_string())
                        .and_then(|mut c| {
                            let same = c.snapshot().feed.iter().any(|f| {
                                let said = if f.summary.is_empty() {
                                    &f.tool
                                } else {
                                    &f.summary
                                };
                                f.id == id && f.pane == pane && *said == full
                            });
                            if !same {
                                return Err(tr!("那个请求已经答过、撤回或换了：看看侧栏里现在的")
                                    .to_string());
                            }
                            c.command(cmd).map_err(|e| e.to_string())
                        });
                    let refused = match got {
                        Ok(r) => match r.reply {
                            Some(term_proto::msg::command_reply::Reply::Rejected(x)) => {
                                Some(x.message)
                            }
                            _ => None,
                        },
                        Err(e) => Some(e),
                    };
                    if let Some(why) = refused {
                        post_ui(Box::new(move || set_status(&why)));
                    }
                });
            }
            SidebarAction::SetLevel(workspace, level) => {
                let at = self.daemon_at();
                std::thread::spawn(move || {
                    let cmd = term_proto::msg::command_envelope::Command::SetWorkspaceLevel(
                        term_proto::msg::SetWorkspaceLevel { workspace, level },
                    );
                    let got = at
                        .client(term_proto::msg::ClientKind::App)
                        .map_err(|e| e.to_string())
                        .and_then(|mut c| c.command(cmd).map_err(|e| e.to_string()));
                    let refused = match got {
                        Ok(r) => match r.reply {
                            Some(term_proto::msg::command_reply::Reply::Rejected(x)) => {
                                Some(x.message)
                            }
                            _ => None,
                        },
                        Err(e) => Some(e),
                    };
                    if let Some(why) = refused {
                        post_ui(Box::new(move || set_status(&why)));
                    }
                });
            }
            SidebarAction::WorktreeStatus(id) => self.wt_input(win, WtInput::OpenStatus { id }),
            SidebarAction::WorktreeRemove(id) => self.wt_input(win, WtInput::OpenRemove { id }),
            SidebarAction::WorktreeRetry(id) => self.wt_input(win, WtInput::Retry { id }),
            SidebarAction::Approve { id, hashes } => {
                self.wt_input(win, WtInput::Approve { id, hashes })
            }
            SidebarAction::Skip(id) => self.wt_input(win, WtInput::Skip { id }),
            SidebarAction::WorktreePane(id) => {
                // 在这个 worktree 里开一个默认 shell（cwd 由 daemon 按 worktree 定）。
                let argv = default_shell()
                    .into_iter()
                    .map(|a| a.to_string_lossy().into_owned())
                    .collect();
                self.apply(Event::NewPane {
                    window: w,
                    argv,
                    cwd: String::new(),
                    worktree: id,
                });
                self.focus_canvas(w);
            }
            // 设置的分页：切到那一页。
            SidebarAction::Form(submit)
                if submit.action.starts_with(crate::settings_pages::SEARCH) =>
            {
                let q = submit.action[crate::settings_pages::SEARCH.len()..].to_string();
                self.prefs_search(w, q);
            }
            SidebarAction::Form(submit) if submit.action.starts_with(crate::prefs::PAGE) => {
                let page = submit.action[crate::prefs::PAGE.len()..].to_string();
                self.open_pref_page(w, &page);
            }
            SidebarAction::Form(submit)
                if matches!(self.asks.borrow().get(&w), Some(Ask::TryStart { .. })) =>
            {
                if submit.action == crate::ask::YES {
                    let Some(Ask::TryStart { repo, agents }) = self.asks.borrow().get(&w).cloned()
                    else {
                        return;
                    };
                    let picked: Vec<Vec<String>> = agents
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| submit.on(&format!("agent{i}")))
                        .map(|(_, a)| a.1.clone())
                        .collect();
                    self.try_start(repo, submit.text("name"), submit.text("text"), picked);
                }
                if picked_or_cancel(&submit) || submit.action == crate::ask::YES {
                    self.answer(w, false);
                }
            }
            SidebarAction::Form(submit)
                if matches!(self.asks.borrow().get(&w), Some(Ask::TryCompare { .. })) =>
            {
                let Some(Ask::TryCompare {
                    repo, name, groups, ..
                }) = self.asks.borrow().get(&w).cloned()
                else {
                    return;
                };
                let index = |prefix: &str| {
                    submit
                        .action
                        .strip_prefix(prefix)
                        .and_then(|i| i.parse::<usize>().ok())
                };
                if let Some(g) = index("try-group:").and_then(|i| groups.get(i).cloned()) {
                    self.answer(w, false);
                    self.try_compare(w, repo, Some(g));
                } else if let Some(i) = index("try-review:") {
                    self.try_review(w, &repo, &name, i);
                } else if let Some(i) = index("try-adopt:") {
                    // 先从这个窗口的表单里拿到是哪个 agent，再关表单。
                    let agent = match self.asks.borrow().get(&w) {
                        Some(Ask::TryCompare { rows, .. }) => rows.get(i).map(|r| r.0.clone()),
                        _ => None,
                    };
                    self.answer(w, false);
                    if let Some(agent) = agent {
                        self.try_adopt(repo, name, agent);
                    }
                } else if picked_or_cancel(&submit) {
                    self.answer(w, false);
                }
            }
            SidebarAction::Form(submit)
                if matches!(self.asks.borrow().get(&w), Some(Ask::Issues { .. })) =>
            {
                let picked = self
                    .asks
                    .borrow()
                    .get(&w)
                    .and_then(|a| crate::ask::issue_choice(a, &submit));
                if let Some((repo, number)) = picked {
                    self.issue_start(repo, number);
                }
                if picked_or_cancel(&submit) || submit.action.starts_with("issue:") {
                    self.answer(w, false);
                }
            }
            SidebarAction::Form(submit)
                if matches!(self.asks.borrow().get(&w), Some(Ask::Remote { .. })) =>
            {
                let picked = self
                    .asks
                    .borrow()
                    .get(&w)
                    .and_then(|a| crate::ask::remote_choice(a, &submit));
                if let Some(name) = picked {
                    open_remote(&name);
                }
                if picked_or_cancel(&submit) {
                    self.answer(w, false);
                }
            }
            SidebarAction::Form(submit)
                if matches!(self.asks.borrow().get(&w), Some(Ask::Appearance(_))) =>
            {
                self.appearance_submit(w, submit);
            }
            SidebarAction::ImportTheme { name, bytes } => self.import_theme(w, &name, &bytes),
            SidebarAction::Form(submit)
                if matches!(self.asks.borrow().get(&w), Some(Ask::History { .. })) =>
            {
                self.history_submit(w, &submit);
            }
            SidebarAction::Form(submit)
                if matches!(self.asks.borrow().get(&w), Some(Ask::Welcome { .. })) =>
            {
                self.welcome_submit(w, &submit);
            }
            SidebarAction::Form(submit)
                if matches!(
                    self.asks.borrow().get(&w),
                    Some(Ask::Keys(..) | Ask::Remotes(..) | Ask::RemoteCtl(..))
                ) =>
            {
                self.prefs_submit(w, &submit);
            }
            SidebarAction::Form(submit)
                if matches!(self.asks.borrow().get(&w), Some(Ask::Ai(..))) =>
            {
                self.ai_submit(w, &submit);
            }
            SidebarAction::Form(submit)
                if matches!(self.asks.borrow().get(&w), Some(Ask::Settings(..))) =>
            {
                self.settings_submit(w, &submit);
            }
            SidebarAction::Form(submit)
                if matches!(self.asks.borrow().get(&w), Some(Ask::Rename { .. })) =>
            {
                let pane = match self.asks.borrow().get(&w) {
                    Some(Ask::Rename { pane, .. }) => pane.clone(),
                    _ => String::new(),
                };
                if let Some(name) = crate::ask::rename_choice(&submit) {
                    self.apply(Event::Rename { pane, name });
                    self.answer(w, false);
                } else if submit.action == berth_shell::form::CANCEL {
                    self.answer(w, false);
                }
            }
            SidebarAction::Form(submit)
                if matches!(self.asks.borrow().get(&w), Some(Ask::Commands(_))) =>
            {
                let step = match self.asks.borrow_mut().get_mut(&w) {
                    Some(Ask::Commands(p)) => p.submit(&submit),
                    _ => None,
                };
                match step {
                    None => {}
                    Some(Step::Redraw) => self.update_sidebar(),
                    Some(Step::Close) => self.answer(w, false),
                    Some(Step::Run(run)) => {
                        self.update_sidebar();
                        self.command_request(w, Some(run));
                    }
                }
            }
            SidebarAction::Form(submit) if self.asks.borrow().contains_key(&w) => {
                let restoring = self.asks.borrow().get(&w).and_then(|a| match a {
                    Ask::Restore { .. } => Some(crate::ask::restore_choice(a, &submit)),
                    _ => None,
                });
                if let Some(choice) = restoring {
                    let answered = choice.is_some();
                    if let Some((restore, discard, auto)) = choice {
                        self.apply(Event::Restore {
                            restore,
                            discard,
                            auto,
                        });
                    }
                    // 关掉（Esc、取消）也收起：这次运行不再问，下次启动再问。
                    if answered || submit.action == berth_shell::form::CANCEL {
                        self.answer(w, false);
                    }
                    return;
                }
                // 只认它自己的两个按钮：刚被它盖住的弹层可能还有一个动作在路上。
                match submit.action.as_str() {
                    crate::ask::YES => self.answer(w, true),
                    berth_shell::form::CANCEL => self.answer(w, false),
                    _ => {}
                }
            }
            SidebarAction::Form(submit) if self.find_shown(w) => self.find_input(w, &submit),
            SidebarAction::Form(submit) if self.shell_shown(win).is_some() => {
                let pane = self.shell_shown(win).unwrap_or_default();
                if let Some(i) = submit
                    .action
                    .strip_prefix(crate::ask::SH_PICK)
                    .and_then(|i| i.parse::<usize>().ok())
                {
                    self.shell(w, &pane, berth_ui_model::shell_input::Input::Pick(i));
                } else if submit.action == crate::ask::SH_SEARCH {
                    self.open_history_search(w, pane, String::new());
                } else if submit.action == crate::ask::SH_FIX
                    || submit.action == crate::ask::SH_DISMISS
                {
                    let seq = self.runs.borrow().get(&pane).map_or(0, |r| r.0);
                    self.shelf_dismissed.borrow_mut().insert(pane.clone(), seq);
                    if submit.action == crate::ask::SH_FIX {
                        // 选中失败的那一块，把它的输出交给 agent（和右键菜单的「把输出交给 agent」一样）。
                        let top = self
                            .model
                            .borrow()
                            .blocks(w)
                            .iter()
                            .rev()
                            .find(|b| b.exit.is_some())
                            .map(|b| i32::from(b.top));
                        if let Some(y) = top {
                            self.apply(Event::SelectBlock { window: w, y });
                            self.apply(Event::Command {
                                window: w,
                                key: berth_ui_model::model::CommandKey::HandOff,
                            });
                        }
                    }
                    self.update_sidebar();
                } else if let Some(kind) = submit.action.strip_prefix("shell.chip:") {
                    self.chip_menu(win, w, &pane, kind);
                } else if let Some(input) = crate::ask::shell_input(&submit) {
                    // 输入框得到 / 失去焦点也走这里：重画画布，提示符那几行跟着藏起 / 露出来。
                    let v = self.active(w);
                    post_ui(Box::new(move || with_app(|a| a.shell.redraw(slot(v)))));
                    self.shell(w, &pane, input);
                }
            }
            SidebarAction::Form(submit) if self.compose_shown(win) => {
                if let Some(input) = crate::ask::compose_input(&submit) {
                    self.compose(win, input);
                }
            }
            SidebarAction::Form(submit) => {
                let input = {
                    let wtui = self.wtui.borrow();
                    crate::worktree::input_of(&submit, wtui.get(&win).and_then(|u| u.popup()))
                };
                let closing = matches!(input, Some(WtInput::Close));
                if let Some(input) = input {
                    self.wt_input(win, input);
                }
                if closing {
                    self.focus_canvas(w);
                }
            }
            SidebarAction::Attach { files, refused } => self.attach(win, files, refused),
            SidebarAction::OpenItem(id) => {
                self.apply(Event::OpenInboxItem { window: w, id });
                self.focus_canvas(self.active(win));
            }
        }
    }

    /// 看 `pane` 的改动：它的工作区已经有这个改动标签就切过去，否则新开一个（出现后切过去）。
    fn open_review(self: &Rc<App>, win: WindowId, pane: String) {
        let win = self.window(win);
        let found = {
            let model = self.model.borrow();
            model
                .tab_of_pane(&pane)
                .map(|(w, _)| (w.id.clone(), crate::review::existing_tab(w, &pane)))
        };
        match found {
            Some((ws, Some(tab))) => self.show_tab(win, &ws, &tab),
            Some((ws, None)) => {
                let after = self
                    .tabs
                    .borrow()
                    .current(win)
                    .map_or(String::new(), |(_, t)| t.to_string());
                self.pending_review
                    .borrow_mut()
                    .insert(win, (pane.clone(), Instant::now()));
                self.apply(Event::Daemon(
                    term_proto::msg::command_envelope::Command::TabNew(term_proto::msg::TabNew {
                        workspace: ws,
                        tab: Some(term_proto::msg::Tab {
                            kind: Some(term_proto::msg::tab::Kind::Review(
                                term_proto::msg::ReviewTab { pane },
                            )),
                            ..Default::default()
                        }),
                        after,
                        from_pane: String::new(),
                    }),
                ));
            }
            None => {}
        }
    }

    /// 窗口切到文件标签：先盖上「加载中」，后台读好、着好色再换上。
    fn show_file(self: &Rc<App>, win: WindowId, tab: &str, path: String, line: u32) {
        let seq = self.file_shown.borrow().get(&win).map_or(0, |f| f.4) + 1;
        // 修改时间在后台读（读文件时一起），先记成没有。
        self.file_shown
            .borrow_mut()
            .insert(win, (tab.to_string(), path.clone(), line, None, seq));
        berth_shell::nsh::set_file(
            handle(win),
            Some(berth_shell::nsh::FileView {
                path: path.clone(),
                lines: Vec::new(),
                scroll_to: None,
                note: Some(tr!("加载中…").to_string()),
            }),
        );
        let colors = crate::file_tab::Colors::from_theme(&self.settings.borrow().theme);
        std::thread::spawn(move || {
            let p = std::path::PathBuf::from(&path);
            let mtime = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
            let view = crate::file_tab::view(&p, crate::file_tab::load(&p), line, &colors);
            post_ui(Box::new(move || {
                with_app(|a| {
                    // 读的时候切走了、又读了一次：不盖回去（只认最后一次读的）。
                    let mut shown = a.file_shown.borrow_mut();
                    let Some(f) = shown.get_mut(&win).filter(|f| f.4 == seq) else {
                        return;
                    };
                    f.3 = mtime;
                    drop(shown);
                    berth_shell::nsh::set_file(handle(win), Some(view));
                });
            }));
        });
    }

    fn hide_file(&self, win: WindowId) {
        if self.file_shown.borrow_mut().remove(&win).is_some() {
            berth_shell::nsh::set_file(handle(win), None);
        }
    }

    /// 窗口得到焦点：显示着的文件改过了就重读（滚回打开时的那一行）。
    fn reload_file(self: &Rc<App>, win: WindowId) {
        let shown = self.file_shown.borrow().get(&win).cloned();
        let Some((tab, path, line, mtime, seq)) = shown else {
            return;
        };
        // 还在第一次读（修改时间还没回来）：不重读。
        if mtime.is_none() {
            return;
        }
        // 读修改时间放到后台（网络盘可能卡住）；改过了、还是同一次显示的才重读。
        std::thread::spawn(move || {
            let now = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
            if now == mtime {
                return;
            }
            post_ui(Box::new(move || {
                with_app(|a| {
                    let same = a.file_shown.borrow().get(&win).is_some_and(|f| f.4 == seq);
                    if same {
                        a.show_file(win, &tab, path, line);
                    }
                })
            }));
        });
    }

    /// 开一个文件标签（选文件框、终端里点的路径、审查里的文件、`berth tab open` 之外的入口）：
    /// 当前工作区已有就切过去，否则新开，出现后切过去。`line` 从 1 数，0 = 开头。
    fn open_file(self: &Rc<App>, win: WindowId, path: String, line: u32) {
        // 同一个文件不同写法（./a.rs、链接）开成同一个标签：规整路径在后台做（网络盘、自动挂载会卡住界面）。
        std::thread::spawn(move || {
            let path = std::fs::canonicalize(&path)
                .map(|p| p.display().to_string())
                .unwrap_or(path);
            post_ui(Box::new(move || {
                with_app(|a| a.open_file_at(win, path, line));
            }));
        });
    }

    /// `open_file` 规整好路径之后。
    fn open_file_at(self: &Rc<App>, win: WindowId, path: String, line: u32) {
        let win = self.window(win);
        let found = {
            let tabs = self.tabs.borrow();
            let model = self.model.borrow();
            tabs.current(win).and_then(|(ws, _)| {
                let w = model.workspace(ws)?;
                let existing = w.tabs.iter().find_map(|t| match &t.kind {
                    Some(term_proto::msg::tab::Kind::File(f)) if f.path == path => {
                        Some(t.id.clone())
                    }
                    _ => None,
                });
                Some((ws.to_string(), existing))
            })
        };
        let Some((ws, existing)) = found else {
            set_status(tr!("先开一个终端标签，文件标签开在它的工作区里"));
            return;
        };
        if let Some(tab) = existing {
            self.show_tab(win, &ws, &tab);
            return;
        }
        let after = self
            .tabs
            .borrow()
            .current(win)
            .map_or(String::new(), |(_, t)| t.to_string());
        self.pending_file
            .borrow_mut()
            .insert(win, (path.clone(), Instant::now()));
        self.apply(Event::Daemon(
            term_proto::msg::command_envelope::Command::TabNew(term_proto::msg::TabNew {
                workspace: ws,
                tab: Some(term_proto::msg::Tab {
                    kind: Some(term_proto::msg::tab::Kind::File(term_proto::msg::FileTab {
                        path,
                        line,
                    })),
                    ..Default::default()
                }),
                after,
                from_pane: String::new(),
            }),
        ));
    }

    /// Cmd+O：系统的选文件框，从当前工作区的目录开始。
    fn ask_open_file(&self, w: WindowId) {
        let win = self.window(w);
        let dir = {
            let tabs = self.tabs.borrow();
            let model = self.model.borrow();
            tabs.current(win)
                .and_then(|(ws, _)| model.workspace(ws))
                .map(|w| std::path::PathBuf::from(&w.path))
        };
        berth_shell::nsh::pick_file(handle(win), dir);
    }

    /// 审查里点了文件的「打开」：worktree 的根加上它的路径，开成文件标签。
    fn open_review_file(self: &Rc<App>, h: u32, rel: &str) {
        let root = self.reviews.borrow().get(&h).map(|m| m.root().to_string());
        let Some(root) = root.filter(|r| !r.is_empty()) else {
            return;
        };
        // 审查页按窗口的 handle 存。
        let win = window_of(WindowHandle(h));
        let path = std::path::Path::new(&root).join(rel);
        self.open_file(win, path.display().to_string(), 0);
    }

    /// 输入框上的小标签点了：目录、分支弹菜单（分支要问 git，放到后台），改动数打开审查。
    fn chip_menu(self: &Rc<App>, win: WindowId, view: WindowId, pane: &str, kind: &str) {
        let (cwd, others) = {
            let model = self.model.borrow();
            let dir_of = |p: &berth_ui_model::model::PaneView| {
                if p.dir.is_empty() {
                    p.cwd.clone()
                } else {
                    p.dir.clone()
                }
            };
            let cwd = model
                .panes()
                .iter()
                .find(|p| p.id == pane)
                .map(dir_of)
                .unwrap_or_default();
            let others: Vec<String> = model
                .panes()
                .iter()
                .filter(|p| p.id != pane)
                .map(dir_of)
                .collect();
            (cwd, others)
        };
        match kind {
            "dir" => {
                let home = std::env::var("HOME").unwrap_or_default();
                let choices = crate::chips::dir_choices(&cwd, &home, &others);
                let mut items = Vec::new();
                let mut runs = Vec::new();
                for (i, c) in choices.into_iter().enumerate() {
                    let id = CHIP_MENU + i as u32;
                    match c {
                        crate::chips::DirChoice::Go(d) => {
                            items.push((sidebar::short_dir(&d, &home), id));
                            runs.push(Some(crate::chips::cd_command(&d)));
                        }
                        crate::chips::DirChoice::Browse => {
                            items.push((String::new(), 0));
                            items.push((tr!("选择文件夹…").to_string(), id));
                            runs.push(None);
                        }
                    }
                }
                *self.chip_choices.borrow_mut() = Some((view, pane.to_string(), runs));
                berth_shell::nsh::popup_canvas_menu(handle(win), items);
            }
            "branch" => {
                let (pane, cwd) = (pane.to_string(), cwd.clone());
                std::thread::spawn(move || {
                    let git = |args: &[&str]| {
                        std::process::Command::new("git")
                            .args(args)
                            .current_dir(&cwd)
                            .output()
                            .ok()
                            .filter(|o| o.status.success())
                            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                    };
                    let current = git(&["branch", "--show-current"]).unwrap_or_default();
                    let list = git(&["branch", "--format=%(refname:short)"]).unwrap_or_default();
                    let branches = crate::chips::other_branches(&list, current.trim());
                    post_ui(Box::new(move || {
                        with_app(|a| {
                            if branches.is_empty() {
                                return;
                            }
                            let items = branches
                                .iter()
                                .enumerate()
                                .map(|(i, b)| (b.clone(), CHIP_MENU + i as u32))
                                .collect();
                            let runs = branches
                                .iter()
                                .map(|b| {
                                    Some(format!("git switch {}", crate::chips::shell_word(b)))
                                })
                                .collect();
                            *a.chip_choices.borrow_mut() = Some((view, pane, runs));
                            berth_shell::nsh::popup_canvas_menu(handle(win), items);
                        })
                    }));
                });
            }
            _ => self.open_review(win, pane.to_string()),
        }
    }

    /// 小标签菜单里选了第 `i` 项。
    fn chip_chosen(self: &Rc<App>, i: u32) {
        let picked = self
            .chip_choices
            .borrow()
            .as_ref()
            .and_then(|(v, p, runs)| Some((*v, p.clone(), runs.get(i as usize)?.clone())));
        match picked {
            Some((view, pane, Some(cmd))) => {
                self.chip_choices.borrow_mut().take();
                self.run_in_composer(view, &pane, cmd);
            }
            // 「选择文件夹…」：弹系统的框，从现在的目录开始（菜单记录留着，选好了用）。
            Some((view, pane, None)) => {
                let start = self
                    .model
                    .borrow()
                    .panes()
                    .iter()
                    .find(|p| p.id == pane)
                    .map(|p| std::path::PathBuf::from(&p.dir));
                berth_shell::nsh::pick_folder(handle(self.window(view)), start);
            }
            None => {}
        }
    }

    /// 在这个 pane 的输入框里执行一条命令（和自己打的一样：进历史、有命令块）。
    fn run_in_composer(self: &Rc<App>, view: WindowId, pane: &str, cmd: String) {
        let w = self.window(view);
        self.shell(w, pane, berth_ui_model::shell_input::Input::Fill(cmd));
        self.shell(w, pane, berth_ui_model::shell_input::Input::Send);
    }

    /// 窗口切到改动标签：内容区盖上这个 pane 的审查，每次切过来都重新拉取。
    fn show_review(self: &Rc<App>, win: WindowId, pane: String) {
        let h = handle(win).0;
        let same = self
            .reviews
            .borrow()
            .get(&h)
            .is_some_and(|m| m.pane() == pane);
        if !same {
            self.reviews.borrow_mut().insert(h, ReviewModel::new(pane));
        }
        self.review_input(h, ReviewInput::Open);
        self.apply_review_focus(h);
    }

    /// 从「看改动」文件菜单来的：切到没提交的改动，选中那个文件。
    fn apply_review_focus(self: &Rc<App>, h: u32) {
        if let Some(path) = self.review_focus.borrow_mut().remove(&h) {
            self.review_input(
                h,
                ReviewInput::SetBase(berth_ui_model::review::BaseChoice::Uncommitted),
            );
            self.review_input(h, ReviewInput::SelectFile(path));
        }
    }

    /// 窗口切走了改动标签：拿掉盖着的审查。
    fn hide_review(&self, win: WindowId) {
        let h = handle(win).0;
        if self.reviews.borrow_mut().remove(&h).is_some() {
            close_review_window(WindowHandle(h));
        }
    }

    /// 把一个输入交给审查窗口 `h` 的模型，落地它的输出（窗口已关就什么也不做）。
    fn review_input(self: &Rc<App>, h: u32, input: ReviewInput) {
        let is_reply = matches!(input, ReviewInput::Reply { .. });
        let outputs = {
            let mut reviews = self.reviews.borrow_mut();
            let Some(m) = reviews.get_mut(&h) else {
                return;
            };
            m.handle(input)
        };
        // 右栏点的那个文件：审查的改动回来了就选中它。
        if is_reply && let Some(path) = self.review_select.borrow_mut().remove(&h) {
            post_ui(Box::new(move || {
                with_app(|a| a.review_input(h, ReviewInput::SelectFile(path)))
            }));
        }
        if is_reply && self.smoke && !self.smoke_review_seen.replace(true) {
            println!("berth: smoke review reply");
        }
        let mut render = false;
        for o in outputs {
            match o {
                ReviewOutput::Request { req_id, req } => {
                    crate::review::spawn_request(self.daemon_at(), req, move |result| {
                        post_ui(Box::new(move || {
                            with_app(|a| a.review_input(h, ReviewInput::Reply { req_id, result }));
                        }));
                    });
                }
                ReviewOutput::Render => render = true,
            }
        }
        if render && let Some(m) = self.reviews.borrow().get(&h) {
            set_review(WindowHandle(h), crate::review::to_page(&m.page()));
        }
    }

    /// 每个审查窗口都收到一个输入。
    fn review_all(self: &Rc<App>, input: impl Fn() -> ReviewInput) {
        let handles: Vec<u32> = self.reviews.borrow().keys().copied().collect();
        for h in handles {
            self.review_input(h, input());
        }
    }

    /// 冒烟：在冒烟自己的临时目录里建一个空仓库，经「添加仓库」弹层加进来（没有 git 就跳过）。
    fn smoke_repo(self: &Rc<App>) {
        let dir = self.paths.data_dir.with_file_name("smoke-repo");
        let made = std::fs::create_dir_all(&dir).is_ok()
            && std::process::Command::new("git")
                .args(["init", "-q"])
                .arg(&dir)
                .stdin(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
        if !made {
            return;
        }
        self.wt_input(MAIN, WtInput::OpenAddRepo);
        self.wt_input(
            MAIN,
            WtInput::SubmitAddRepo {
                path: dir.to_string_lossy().into_owned(),
            },
        );
    }

    /// 冒烟：等到有 pane 就为第一个开审查窗口（最多等到 `deadline`）。
    fn smoke_review(self: &Rc<App>, deadline: Instant) {
        let first = self.model.borrow().panes().first().map(|p| p.id.clone());
        if let Some(pane) = first {
            self.open_review(MAIN, pane);
            return;
        }
        if Instant::now() >= deadline {
            return;
        }
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(100));
            post_ui(Box::new(move || with_app(|a| a.smoke_review(deadline))));
        });
    }

    /// 系统窗口 `w` 现在的弹层是不是 Compose 框。
    /// 窗口 `w` 现在显示的是现代输入框：它是哪个 pane 的。
    fn shell_shown(&self, w: WindowId) -> Option<String> {
        let shown = self.form_shown.borrow();
        shown
            .get(&w)
            .and_then(|(_, id)| id.strip_prefix("shell-").map(str::to_string))
    }

    /// 栏 `w` 开着现代输入框（它的 pane 就是这一栏选中的）：是哪个 pane 的。
    fn composer_of(&self, w: WindowId) -> Option<String> {
        self.shell_shown(self.window(w))
            .filter(|p| self.model.borrow().selected(w) == Some(p.as_str()))
    }

    /// ⌃R：问 daemon 搜历史，把搜到的显示出来（打字时再搜）。
    fn open_history_search(&self, w: WindowId, pane: String, query: String) {
        let opening =
            query.is_empty() && !matches!(self.asks.borrow().get(&w), Some(Ask::History { .. }));
        let at = self.daemon_at();
        std::thread::spawn(move || {
            let got = crate::review::request_once(
                &at,
                term_proto::msg::request::Req::History(term_proto::msg::HistoryRequest {
                    query: query.clone(),
                    limit: 40,
                }),
            );
            let entries = match got {
                Ok(term_proto::msg::response::Resp::History(h)) => h.entries,
                _ => Vec::new(),
            };
            post_ui(Box::new(move || {
                with_app(|a| {
                    // 打字更快时只认最后一次的；关掉了就不再打开（除非这就是打开时的那一次）。
                    let current = match a.asks.borrow().get(&w) {
                        Some(Ask::History { query: q, .. }) => Some(q.clone()),
                        _ => None,
                    };
                    let take = match current {
                        Some(q) => q == query,
                        None => opening,
                    };
                    if take {
                        a.ask(
                            w,
                            Ask::History {
                                pane,
                                query,
                                entries,
                            },
                        );
                    }
                })
            }));
        });
    }

    /// ⌃R 搜历史的表单：打字、挑一条。
    fn history_submit(self: &Rc<App>, w: WindowId, submit: &berth_shell::form::Submit) {
        let Some(Ask::History {
            pane,
            query,
            entries,
        }) = self.asks.borrow().get(&w).cloned()
        else {
            return;
        };
        let action = submit.action.as_str();
        if action == berth_shell::form::CANCEL {
            return self.answer(w, false);
        }
        if action == crate::ask::HIST_TYPE {
            let q = submit.text("q");
            if q != query {
                self.asks.borrow_mut().insert(
                    w,
                    Ask::History {
                        pane: pane.clone(),
                        query: q.clone(),
                        entries,
                    },
                );
                self.open_history_search(w, pane, q);
            }
            return;
        }
        if let Some(i) = action
            .strip_prefix(crate::ask::HIST_PICK)
            .and_then(|i| i.parse::<usize>().ok())
        {
            let Some(e) = entries.get(i) else { return };
            let text = e.text.clone();
            self.answer(w, false);
            self.shell(w, &pane, berth_ui_model::shell_input::Input::Fill(text));
        }
    }

    /// 取这台机器上执行过的命令，交给这个 pane 的输入框（自动建议、↑）。
    fn load_shell_history(&self, pane: String) {
        let at = self.daemon_at();
        std::thread::spawn(move || {
            let got = crate::review::request_once(
                &at,
                term_proto::msg::request::Req::History(term_proto::msg::HistoryRequest {
                    query: String::new(),
                    limit: 1000,
                }),
            );
            if let Ok(term_proto::msg::response::Resp::History(h)) = got {
                let texts = h.entries.into_iter().map(|e| e.text).collect();
                post_ui(Box::new(move || {
                    with_app(|a| {
                        if let Some(s) = a.shells.borrow_mut().get_mut(&pane) {
                            s.handle(berth_ui_model::shell_input::Input::History(texts));
                        }
                    })
                }));
            }
        });
    }

    /// 存下改过的行颜色（关掉的 pane 的不留）、收起了侧栏的窗口。
    fn save_ui_state(&self) {
        let alive: Vec<String> = self
            .model
            .borrow()
            .panes()
            .iter()
            .map(|p| p.id.clone())
            .collect();
        sidebar::prune_row_colors(&alive);
        let state = crate::ui_state::UiState {
            row_colors: sidebar::row_colors(),
            // 只存主窗口的：别的窗口重启后编号会变，存了也对不上。
            sidebar_hidden: self
                .sidebar_hidden
                .borrow()
                .iter()
                .copied()
                .filter(|w| *w == MAIN)
                .collect(),
            rail_width: self.rail_width.get(),
            palette_recent: self.palette_recent.borrow().clone(),
        };
        if let Err(e) = crate::ui_state::save(&self.paths.data_dir.join("ui-state.toml"), &state) {
            log::warn!("ui state: {e}");
        }
    }

    /// 读右栏开着的那个面板（界面重做 spec §5.6）：改动问 daemon（只要文件列表），文件在后台列目录，
    /// 端口、会话从侧栏的数据来。
    fn load_rail(&self, win: WindowId) {
        use berth_shell::nsh::rail_view::{RailData, RailRows};
        use berth_theme::form::RailPanel;
        let Some((panel, dir)) = self.rail_open.borrow().get(&win).cloned() else {
            return;
        };
        let h = handle(win);
        let active = self.active(win);
        let set =
            move |rows: RailRows| berth_shell::nsh::set_rail(h, Some(RailData { panel, rows }));
        // 后台读完的：那时这个窗口还开着同一个面板、同一个目录才换上（关掉了、换了面板就丢掉，界面重做审查 I4）。
        let asked = dir.clone();
        let later = move |rows: RailRows| {
            let asked = asked.clone();
            post_ui(Box::new(move || {
                with_app(|a| {
                    if a.rail_open.borrow().get(&win) == Some(&(panel, asked)) {
                        berth_shell::nsh::set_rail(h, Some(RailData { panel, rows }));
                    }
                })
            }));
        };
        let model = self.model.borrow();
        let pane = model.selected(active).map(str::to_string);
        match panel {
            RailPanel::Changes => {
                let Some(pane) = pane else {
                    return set(RailRows::Changes {
                        rows: Vec::new(),
                        note: Some(tr!("没有选中的 pane").to_string()),
                    });
                };
                set(RailRows::Loading);
                let at = self.daemon_at();
                std::thread::spawn(move || {
                    let req = term_proto::msg::request::Req::Diff(term_proto::msg::DiffRequest {
                        pane,
                        base: Some(term_proto::msg::diff_request::Base::LatestTurn(true)),
                        stat_only: true,
                        ..Default::default()
                    });
                    let rows = match crate::review::request_once(&at, req) {
                        Ok(term_proto::msg::response::Resp::Diff(r)) => RailRows::Changes {
                            rows: crate::rail::changes_rows(&r),
                            note: crate::rail::changes_note(Ok(&r)),
                        },
                        Ok(term_proto::msg::response::Resp::Error(e)) => RailRows::Changes {
                            rows: Vec::new(),
                            note: crate::rail::changes_note(Err(&e.message)),
                        },
                        Ok(_) => RailRows::Changes {
                            rows: Vec::new(),
                            note: crate::rail::changes_note(Err("?")),
                        },
                        Err(e) => RailRows::Changes {
                            rows: Vec::new(),
                            note: crate::rail::changes_note(Err(&e)),
                        },
                    };
                    later(rows);
                });
            }
            RailPanel::Files => {
                // 远端窗口：读的是这台机器的目录，没意义。
                if self.remote.is_some() {
                    return set(RailRows::Files {
                        dir: String::new(),
                        entries: Vec::new(),
                        truncated: false,
                        note: Some(tr!("远端窗口暂不支持文件面板").to_string()),
                        show_ignored: false,
                    });
                }
                let dir = dir.unwrap_or_else(|| {
                    pane.as_deref()
                        .and_then(|id| model.panes().iter().find(|p| p.id == id))
                        .map(|p| p.cwd.clone())
                        .unwrap_or_default()
                });
                let show_ignored = self.rail_show_ignored.borrow().contains(&win);
                std::thread::spawn(move || {
                    let (entries, truncated) = crate::rail::list_dir_with(
                        std::path::Path::new(&dir),
                        crate::rail::RAIL_FILE_CAP,
                        show_ignored,
                    );
                    let note = (entries.is_empty()).then(|| tr!("空目录或读不了").to_string());
                    later(RailRows::Files {
                        dir,
                        entries,
                        truncated,
                        note,
                        show_ignored,
                    });
                });
            }
            RailPanel::Ports => {
                let ports = sidebar::rows(&model, win)
                    .into_iter()
                    .flat_map(|r| r.ports)
                    .collect();
                set(RailRows::Ports(ports));
            }
            RailPanel::Sessions => {
                let rows = sidebar::rows(&model, win)
                    .into_iter()
                    .filter(|r| !r.agent.is_empty())
                    .map(|r| {
                        let waiting = r.ring == berth_shell::nsh::Ring::Attention;
                        (r.id, r.label, r.status, waiting)
                    })
                    .collect();
                set(RailRows::Sessions(rows));
            }
        }
    }

    /// 现代输入框上面的胶囊（界面重做 spec §5.1）：照风格的 `composer.chips` 顺序；拿不到的不出。
    fn composer_chips(&self, model: &AppModel, w: WindowId, pane: &str) -> Vec<(String, String)> {
        let form = self.settings.borrow().appearance.form.clone();
        let p = model.panes().iter().find(|p| p.id == pane);
        let home = std::env::var("HOME").unwrap_or_default();
        form.composer_chips
            .iter()
            .filter_map(|kind| {
                let label = match kind.as_str() {
                    "dir" => {
                        let dir = p.map(|p| p.cwd.clone()).unwrap_or_default();
                        match (home.is_empty(), dir.strip_prefix(&home)) {
                            (false, Some(rest)) => format!("~{rest}"),
                            _ => dir,
                        }
                    }
                    "branch" => sidebar::header(model, w)
                        .map(|h| h.branch)
                        .unwrap_or_default(),
                    // 改动数：后台问 daemon（没提交的改动），5 秒内用上次的；没有改动不出。
                    "changes" => match self.change_count(pane) {
                        Some(n) if n > 0 => format!("± {n}"),
                        _ => String::new(),
                    },
                    _ => String::new(),
                };
                (!label.is_empty()).then(|| (kind.clone(), sidebar::clean(&label)))
            })
            .collect()
    }

    /// 这个 pane 有几个没提交的改动文件：用上次问到的；超过 5 秒就在后台再问一次（问到了重画侧栏与输入框）。
    fn change_count(&self, pane: &str) -> Option<u32> {
        self.changed_files(pane).map(|f| f.len() as u32)
    }

    /// 这个 pane 没提交的改动（后台问 daemon，5 秒内用上次的；问回来变了就刷新侧栏和顶栏）。
    fn changed_files(&self, pane: &str) -> Option<Vec<berth_shell::nsh::ChangedFile>> {
        let now = Instant::now();
        let (fresh, last) = match self.change_counts.borrow().get(pane) {
            Some((at, n)) => (
                now.duration_since(*at) < std::time::Duration::from_secs(5),
                n.clone(),
            ),
            None => (false, None),
        };
        if !fresh {
            // 先记下这次问的时间（问的路上不再问）。
            self.change_counts
                .borrow_mut()
                .insert(pane.to_string(), (now, last.clone()));
            let at = self.daemon_at();
            let pane = pane.to_string();
            std::thread::spawn(move || {
                let req = term_proto::msg::request::Req::Diff(term_proto::msg::DiffRequest {
                    pane: pane.clone(),
                    base: Some(term_proto::msg::diff_request::Base::Uncommitted(true)),
                    stat_only: true,
                    ..Default::default()
                });
                let n = match crate::review::request_once(&at, req) {
                    Ok(term_proto::msg::response::Resp::Diff(r)) => Some(
                        r.files
                            .into_iter()
                            .map(|f| berth_shell::nsh::ChangedFile {
                                path: f.path,
                                insertions: f.insertions,
                                deletions: f.deletions,
                            })
                            .collect::<Vec<_>>(),
                    ),
                    _ => None,
                };
                post_ui(Box::new(move || {
                    with_app(|a| {
                        let changed = a
                            .change_counts
                            .borrow()
                            .get(&pane)
                            .is_none_or(|(_, old)| *old != n);
                        a.change_counts
                            .borrow_mut()
                            .insert(pane, (Instant::now(), n));
                        if changed {
                            a.update_sidebar();
                        }
                    })
                }));
            });
        }
        last
    }

    /// 上一条命令失败了：(退出码, 从输入框执行的那条命令)；点过「×」的那一次不再出。
    fn last_failure(&self, model: &AppModel, w: WindowId, pane: &str) -> Option<(i32, String)> {
        use berth_ui_model::model::BlockState;
        let last = model
            .blocks(w)
            .into_iter()
            .rev()
            .find(|b| b.exit.is_some())?;
        if last.state != BlockState::Failed {
            return None;
        }
        let (seq, text) = self.runs.borrow().get(pane).cloned().unwrap_or_default();
        if self.shelf_dismissed.borrow().get(pane) == Some(&seq) {
            return None;
        }
        Some((last.exit?, text))
    }

    /// 把一个输入交给 pane 的现代输入框，落地它的输出（窗口 `w` 里）。
    fn shell(self: &Rc<App>, w: WindowId, pane: &str, input: berth_ui_model::shell_input::Input) {
        use berth_ui_model::shell_input::Output;
        let outputs = match self.shells.borrow_mut().get_mut(pane) {
            Some(s) => s.handle(input),
            None => return,
        };
        let view = self.active(w);
        for o in outputs {
            // agent 写的、原样执行的：先记下现在提示符上这条命令（它的块带 ✦），再和普通的一样执行。
            let o = match o {
                Output::RunAgent(text) => {
                    self.model.borrow_mut().mark_agent_command(view);
                    Output::Run(text)
                }
                o => o,
            };
            match o {
                Output::RunAgent(_) => {}
                Output::Run(text) => {
                    {
                        let mut runs = self.runs.borrow_mut();
                        let e = runs.entry(pane.to_string()).or_default();
                        e.0 += 1;
                        e.1.clone_from(&text);
                    }
                    // 框里有字：先把 shell 自己行上可能有的字（比如命令在跑时提前打的）清掉——到行尾（Ctrl+E）、
                    // 删到行首（Ctrl+U）——整段粘贴（多行也是一条），再回车。框是空的：只回车，执行的就是 shell
                    // 那一行上看得见的字。
                    if !text.is_empty() {
                        self.apply(Event::Text {
                            window: view,
                            text: "\u{5}\u{15}".into(),
                        });
                        self.apply(Event::Paste {
                            window: view,
                            pane: pane.to_string(),
                            text,
                            confirmed: true,
                        });
                    }
                    self.apply(Event::Text {
                        window: view,
                        text: "\r".into(),
                    });
                }
                Output::Complete { text, caret } => {
                    let at = self.daemon_at();
                    let pane = pane.to_string();
                    std::thread::spawn(move || {
                        let asked = text[..caret.min(text.len())].to_string();
                        let got = crate::review::request_once(
                            &at,
                            term_proto::msg::request::Req::Complete(
                                term_proto::msg::CompleteRequest {
                                    pane: pane.clone(),
                                    text,
                                    caret: u32::try_from(caret).unwrap_or(0),
                                },
                            ),
                        );
                        if let Ok(term_proto::msg::response::Resp::Complete(c)) = got {
                            post_ui(Box::new(move || {
                                with_app(|a| {
                                    let input = berth_ui_model::shell_input::Input::Completions {
                                        asked,
                                        from: c.from as usize,
                                        items: c.items,
                                    };
                                    a.shell(w, &pane, input);
                                })
                            }));
                        }
                    });
                }
                Output::AskAgent(q) => self.ask_agent_for_command(w, pane.to_string(), q),
                Output::Redraw => self.update_sidebar(),
            }
        }
    }

    /// 输入框里 `#` 开头的一句话：在这台机器上非交互地问一次 agent，它写的命令填回输入框（不执行）。
    /// 只发那句话和 pane 的目录，不带终端内容；60 秒没答就算了。
    fn ask_agent_for_command(self: &Rc<App>, w: WindowId, pane: String, ask: String) {
        // daemon 来做：用 pane 所在那台机器上的 agent（远程窗口里就是远程机器上的），写出来的命令也照那台机器。
        let at = self.daemon_at();
        std::thread::spawn(move || {
            let req =
                term_proto::msg::request::Req::WriteCommand(term_proto::msg::WriteCommandRequest {
                    pane: pane.clone(),
                    ask,
                });
            let wait = std::time::Duration::from_secs(70);
            let result = match crate::review::request_within(&at, req, wait) {
                Ok(term_proto::msg::response::Resp::WriteCommand(r)) if r.error.is_empty() => {
                    Ok(r.command)
                }
                Ok(term_proto::msg::response::Resp::WriteCommand(r)) => Err(r.error),
                Ok(term_proto::msg::response::Resp::Error(e)) => Err(e.message),
                Ok(_) => Err(tr!("意外的响应").to_string()),
                Err(e) => Err(e),
            };
            post_ui(Box::new(move || {
                with_app(|a| {
                    a.shell(
                        w,
                        &pane,
                        berth_ui_model::shell_input::Input::Written(result),
                    )
                })
            }));
        });
    }

    fn compose_shown(&self, w: WindowId) -> bool {
        let shown = self.form_shown.borrow();
        shown
            .get(&w)
            .is_some_and(|(_, id)| id.starts_with("compose-"))
    }

    /// 打开着的 Compose 框跟着窗口选中的 pane 走；pane 没了就收起。
    fn follow_compose(self: &Rc<App>) {
        use berth_ui_model::compose::Input;
        let todo: Vec<(WindowId, Input)> = {
            let model = self.model.borrow();
            let mut all = self.composes.borrow_mut();
            let mut todo = Vec::new();
            for (w, c) in all.iter_mut() {
                c.tidy(&|pane| model.panes().iter().any(|p| p.id == pane));
                let Some(pane) = c.pane() else { continue };
                match model.selected(self.active(*w)) {
                    Some(now) if now == pane => {}
                    Some(now) => todo.push((*w, Input::Open(now.to_string()))),
                    None => todo.push((*w, Input::Close)),
                }
            }
            todo
        };
        for (w, input) in todo {
            self.compose(w, input);
        }
    }

    /// `w`：系统窗口，或它里面的任何一栏。
    fn compose(self: &Rc<App>, w: WindowId, input: berth_ui_model::compose::Input) {
        use berth_ui_model::compose::{Input, Output};
        let w = self.window(w);
        let outputs = self
            .composes
            .borrow_mut()
            .entry(w)
            .or_default()
            .handle(input);
        for o in outputs {
            let paths = self.daemon_at();
            match o {
                Output::Send { pane, text } => {
                    std::thread::spawn(move || {
                        let result = crate::worktree::send_prompt(&paths, pane.clone(), text);
                        post_ui(Box::new(move || {
                            with_app(|a| a.compose(w, Input::Sent { pane, result }));
                        }));
                    });
                }
                Output::Files(pane) => {
                    std::thread::spawn(move || {
                        let files = crate::worktree::list_files(&paths, pane.clone());
                        post_ui(Box::new(move || {
                            with_app(|a| a.compose(w, Input::Files { pane, paths: files }));
                        }));
                    });
                }
                Output::Prompts(pane) => {
                    std::thread::spawn(move || {
                        let items = crate::worktree::list_prompts(&paths, pane.clone());
                        post_ui(Box::new(move || {
                            with_app(|a| a.compose(w, Input::Prompts { pane, items }));
                        }));
                    });
                }
                Output::Context { pane, kind, token } => {
                    use berth_ui_model::compose::Context;
                    match kind {
                        Context::Diff => {
                            std::thread::spawn(move || {
                                let result =
                                    crate::worktree::last_turn_diff(&paths, pane).map(|patch| {
                                        let label = tr!(
                                            "上一轮的改动（{n} 行）",
                                            n = patch.lines().count()
                                        )
                                        .to_string();
                                        (context_block(&patch, "diff"), label)
                                    });
                                post_ui(Box::new(move || {
                                    with_app(|a| a.compose(w, Input::Attached { token, result }));
                                }));
                            });
                        }
                        Context::Selection | Context::Output => self.apply(Event::ComposeContext {
                            window: self.active(w),
                            selection: kind == Context::Selection,
                            token,
                        }),
                    }
                }
                Output::Redraw => self.update_sidebar(),
                Output::Closed => self.focus_canvas(self.active(w)),
            }
        }
    }

    /// 图片贴进、拖进了 Compose 框：存到 daemon 那台机器上，发送时把占位换成那边的路径。
    fn attach(
        self: &Rc<App>,
        win: WindowId,
        files: Vec<(String, berth_shell::form::Dropped)>,
        refused: Option<String>,
    ) {
        use berth_ui_model::compose::Input;
        if !self.compose_shown(win) {
            return;
        }
        let names = files.iter().map(|(t, f)| (t.clone(), f.name())).collect();
        self.compose(
            win,
            Input::Attach {
                files: names,
                refused,
            },
        );
        let at = self.daemon_at();
        std::thread::spawn(move || {
            crate::attach::attach(&at, files, &|token, result| {
                let done = Input::Attached { token, result };
                post_ui(Box::new(move || with_app(|a| a.compose(win, done))));
            })
        });
    }

    /// `w` 这一栏的弹层是不是查找（见 `update_sidebar` 的先后）。
    fn find_shown(&self, w: WindowId) -> bool {
        let busy = self
            .wtui
            .borrow()
            .get(&self.window(w))
            .is_some_and(|u| u.popup().is_some());
        !busy && self.model.borrow().find_view(w).is_some()
    }

    fn find_input(self: &Rc<App>, w: WindowId, submit: &berth_shell::form::Submit) {
        use crate::ask::{
            FIND_DOWN, FIND_LIST, FIND_REGEX, FIND_SCOPE, FIND_SHOW, FIND_TYPE, FIND_UP,
        };
        use berth_ui_model::model::FindOption;
        let text = submit.text("text");
        // 每个动作都让还在等停顿的那一次作废。
        let n = self.find_typed.get() + 1;
        self.find_typed.set(n);
        match submit.action.as_str() {
            FIND_TYPE => {
                std::thread::spawn(move || {
                    std::thread::sleep(FIND_SETTLE);
                    post_ui(Box::new(move || {
                        with_app(|a| {
                            if a.find_typed.get() == n {
                                a.apply(Event::FindText { window: w, text });
                            }
                        });
                    }));
                });
            }
            FIND_UP | FIND_DOWN => {
                let up = submit.action == FIND_UP;
                // 停顿还没到就按了回车：先找新的，这一下不再多走一步。
                let changed = self
                    .model
                    .borrow()
                    .find_view(w)
                    .is_some_and(|v| v.text != text);
                self.apply(match changed {
                    true => Event::FindText { window: w, text },
                    false => Event::FindStep { window: w, up },
                });
            }
            action @ (FIND_REGEX | FIND_LIST | FIND_SCOPE) => {
                // 打字的停顿还没到：先把现在的文字交过去，免得按旧的找。
                self.apply(Event::FindText { window: w, text });
                let what = match action {
                    FIND_REGEX => FindOption::Regex,
                    FIND_LIST => FindOption::List,
                    _ => FindOption::Scope,
                };
                self.apply(Event::FindOption { window: w, what });
                // 列表用上下键、回车走：键盘给画布。
                if self.model.borrow().listing(w) {
                    self.focus_canvas(w);
                }
            }
            FIND_SHOW => {
                self.apply(Event::FindShow(w));
                self.focus_canvas(w);
            }
            berth_shell::form::CANCEL => {
                self.apply(Event::FindClose(w));
                self.focus_canvas(w);
            }
            _ => {}
        }
    }

    /// 弹层关掉后把键盘焦点还给这个窗口的终端画布（下一轮：外壳可能正借着注册表）。
    fn focus_canvas(&self, w: WindowId) {
        post_ui(Box::new(move || {
            with_app(|a| a.shell.with_canvas(slot(w), |c| c.request_focus()));
        }));
    }

    /// 键盘输入来自窗口 `w`：它就是当前窗口（点标题栏、Cmd+` 切换窗口时画布收不到
    /// 焦点通知，只能靠输入判断）。
    fn touch(self: &Rc<App>, w: WindowId) {
        // 走开过：一动键盘就算回来了，不等下一次查看。
        if self.current.get() != w || self.away.replace(false) {
            self.activate(w);
            self.apply(Event::WindowFocused(w));
        }
    }

    /// 每隔几秒看一次人在不在。走开了，窗口还停在那个 pane 上也不算「正在看」：
    /// 它的新条目不会自动标为已读，该提醒的照常提醒（通知接外部命令规格 3.2）。
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn check_presence(self: &Rc<App>, idle: std::time::Duration) {
        let w = self.current.get();
        let focused = self.canvases.borrow().get(&w).is_some_and(|c| c.focused);
        let away = idle >= AWAY_AFTER;
        if self.away.replace(away) == away || !focused {
            return;
        }
        self.apply(match away {
            true => Event::WindowBlurred(w),
            false => Event::WindowFocused(w),
        });
    }

    /// 栏所在的系统窗口。已经是系统窗口的编号时原样返回（它的第一栏可能已经收起）。
    fn window(&self, v: WindowId) -> WindowId {
        self.splits.borrow().window_of(v).unwrap_or(v)
    }

    /// 系统窗口的当前栏。
    fn active(&self, win: WindowId) -> WindowId {
        self.splits.borrow().active(win).unwrap_or(win)
    }

    /// 系统窗口现在画着的弹层是哪一栏的。
    fn form_view(&self, win: WindowId) -> WindowId {
        match self.form_shown.borrow().get(&win) {
            Some((v, id)) if !id.is_empty() && self.canvases.borrow().contains_key(v) => *v,
            _ => self.active(win),
        }
    }

    /// `v` 成了当前栏。
    fn activate(&self, v: WindowId) {
        self.current.set(v);
        let win = self.window(v);
        let zoomed = self.splits.borrow().covered(win) > 0;
        let changed = self.splits.borrow_mut().focus(v);
        if changed && zoomed {
            self.rearranged(win);
        }
        if changed {
            // 压暗的换了一栏。
            self.redraw_all();
        }
    }

    /// 把焦点移到 `v` 这一栏；刚分出来、还没挂上的，挂上时得到焦点。
    fn focus_view(&self, v: WindowId) {
        self.activate(v);
        post_ui(Box::new(move || with_app(|a| a.shell.focus(slot(v)))));
    }

    /// 布局变了，画布的容器会重建；重建时键盘焦点可能掉在外面（容器先拆、画布后挂）。
    /// 过一会儿看一眼：还是当前栏、没有弹层、画布却没有焦点，就再给一次。
    fn refocus_later(&self, v: WindowId) {
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(250));
            post_ui(Box::new(move || {
                with_app(|a| {
                    let lost = a.canvases.borrow().get(&v).is_some_and(|c| !c.focused);
                    let win = a.window(v);
                    // 给焦点会当场回调进来：之前借的都要还掉。
                    let covered = a
                        .form_shown
                        .borrow()
                        .get(&win)
                        .is_some_and(|(_, id)| !id.is_empty());
                    if lost && !covered && a.current.get() == v {
                        a.shell.focus(slot(v));
                    }
                });
            }));
        });
    }

    /// 栏还是那几栏，摆法变了：重新摆，焦点留在当前栏。
    fn rearranged(&self, win: WindowId) {
        self.apply_layout(win);
        self.refocus_later(self.active(win));
        // 可能正借着模型、侧栏：下一轮再画。
        post_ui(Box::new(|| {
            with_app(|a| {
                a.redraw_all();
                a.update_sidebar();
            })
        }));
    }

    fn apply_layout(&self, win: WindowId) {
        let tree = self.splits.borrow().layout(win);
        if let Some(tree) = tree {
            let sidebar_pt = match self.sidebar_hidden.borrow().contains(&win) {
                true => None,
                false => Some(self.settings.borrow().appearance.form.sidebar_width),
            };
            self.shell
                .apply_layout(handle(win), &Layout { sidebar_pt, tree });
        }
    }

    /// 把 `from` 这一栏分成两栏，新的在后面。`show`：显示这个 pane；None = 开一个新 shell。
    fn split(self: &Rc<App>, from: WindowId, axis: Axis, show: Option<String>) {
        if self.model.borrow().conn() != ConnState::Connected {
            return set_status(tr!("没连上 daemon，不能分屏"));
        }
        // 还没画过的（刚分出来、按着快捷键不放）不知道多大：不分。
        let (size, zoom) = match self.canvases.borrow().get(&from) {
            Some(c) => (c.size_pt, c.zoom),
            None => return,
        };
        let Some((mut width, mut height)) = size else {
            return;
        };
        let win = self.window(from);
        let zoomed = self.splits.borrow().covered(win) > 0;
        // 放大着的：按还原之后的大小算。
        if zoomed && let Some((w, h)) = self.splits.borrow().share(from) {
            (width, height) = (width * f64::from(w), height * f64::from(h));
        }
        let along = match axis {
            Axis::Horizontal => width,
            Axis::Vertical => height,
        };
        if along < MIN_SPLIT_PT {
            let text = tr!("这一栏太小，不能再分").to_string();
            return self.apply(Event::Say { window: from, text });
        }
        let Some(new) = self.splits.borrow_mut().split(from, axis) else {
            return;
        };
        if !self.mount_view(new, win) {
            self.splits.borrow_mut().collapse(new);
            self.rearranged(win);
            return;
        }
        if let Some(c) = self.canvases.borrow_mut().get_mut(&new) {
            c.zoom = zoom;
        }
        self.apply_layout(win);
        // 新建的 pane 放进窗口当前的标签（归那个工作区，不管来源 pane 的当前目录在哪）。
        let tab = self
            .tabs
            .borrow()
            .current(self.window(from))
            .map_or(String::new(), |(_, t)| t.to_string());
        self.apply(Event::Split {
            window: new,
            from,
            show,
            argv: default_shell()
                .into_iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect(),
            cwd: home().to_string_lossy().into_owned(),
            tab,
        });
        self.focus_view(new);
        self.redraw_all();
    }

    /// 收起一栏，pane 继续跑。窗口的最后一栏不收。
    fn close_view(self: &Rc<App>, v: WindowId) {
        let win = self.window(v);
        let next = self.splits.borrow_mut().collapse(v);
        let Some(next) = next else {
            return self.apply(Event::ViewKept(v));
        };
        let focused = self.current.get() == v;
        // 正在别处打字（弹层、审查窗口）的，收起一栏不该把焦点拿回终端。
        let current = self.current.get();
        let typing = self
            .canvases
            .borrow()
            .get(&current)
            .is_some_and(|c| c.focused);
        // 「重启后恢复哪些」这次运行只问一次：问它的那一栏收起时换到旁边接着问。
        let asked = self.asks.borrow_mut().remove(&v);
        if let Some(ask @ Ask::Restore { .. }) = asked {
            self.asks.borrow_mut().entry(next).or_insert(ask);
        }
        self.drop_view(win, v);
        self.apply_layout(win);
        self.apply(Event::WindowClosed(v));
        if focused {
            self.focus_view(next);
            self.refocus_later(next);
        } else if typing && self.window(current) == win {
            self.refocus_later(current);
        }
        self.redraw_all();
        self.update_sidebar();
    }

    /// 卸下一栏的画布，忘掉它的状态。
    fn drop_view(&self, win: WindowId, v: WindowId) {
        self.shell.unmount_canvas(handle(win), slot(v));
        self.canvases.borrow_mut().remove(&v);
        self.asks.borrow_mut().remove(&v);
    }

    /// 按上次开着的窗口摆好（工作区与标签页规格 5.3）。只在第一次连上时、模型收到快照之前做。
    fn restore_layouts(self: &Rc<App>, snapshot: &Snapshot) {
        if self.restored.replace(true) {
            return;
        }
        let known = |id: &str| snapshot.panes.iter().any(|p| p.id == id);
        let mut first = true;
        for v in &snapshot.windows {
            let Some(tab) = snapshot
                .workspaces
                .iter()
                .find(|w| w.id == v.workspace)
                .and_then(|w| w.tabs.iter().find(|t| t.id == v.tab))
            else {
                continue;
            };
            let Some(saved) = crate::tabs::layout_of(tab) else {
                continue;
            };
            let win = match first {
                true => {
                    self.lay_out(MAIN, &saved, &known);
                    Some(MAIN)
                }
                false => self.open_laid_out(&saved, &known),
            };
            if let Some(win) = win {
                first = false;
                self.tabs.borrow_mut().show(win, &v.workspace, &v.tab);
            }
        }
    }

    /// 按 `saved` 开一个新窗口；一个还在的 pane 都没有就不开。
    fn open_laid_out(
        self: &Rc<App>,
        saved: &WindowLayout,
        known: &dyn Fn(&str) -> bool,
    ) -> Option<WindowId> {
        let mut trial = Splits::default();
        if trial.restore(MAIN, saved, known).is_empty() {
            return None;
        }
        let h = self.shell.open_window(WindowSpec {
            title: window_title(),
            size_pt: (1000, 700),
            form: self.settings.borrow().appearance.form.clone(),
        });
        self.open_canvas(window_of(h), h);
        self.lay_out(window_of(h), saved, known);
        Some(window_of(h))
    }

    /// 把系统窗口 `win` 按 `saved` 摆好（原来的栏换掉）。
    fn lay_out(self: &Rc<App>, win: WindowId, saved: &WindowLayout, known: &dyn Fn(&str) -> bool) {
        let before = self.splits.borrow().views(win);
        let shown = self.splits.borrow_mut().restore(win, saved, known);
        if shown.is_empty() {
            return;
        }
        for (v, pane) in shown {
            // 画布建不成的那一栏收起来，别留个空洞。
            if v != win && !self.mount_view(v, win) {
                self.splits.borrow_mut().collapse(v);
                continue;
            }
            self.apply(Event::Restored {
                window: v,
                host: win,
                pane,
            });
        }
        let after = self.splits.borrow().views(win);
        for v in before.into_iter().filter(|v| !after.contains(v)) {
            self.drop_view(win, v);
            if self.current.get() == v {
                self.current.set(win);
            }
            self.apply(Event::WindowClosed(v));
        }
        self.apply_layout(win);
        self.focus_view(self.active(win));
    }

    /// 窗口 `win` 换成看工作区 `ws` 的标签 `tab`：按 daemon 存的分屏重摆。
    fn show_tab(self: &Rc<App>, win: WindowId, ws: &str, tab: &str) {
        self.relayout.borrow_mut().remove(&win);
        // 排着的时候窗口关了。
        if !self.splits.borrow().windows().contains(&win) {
            return;
        }
        let kind = {
            let model = self.model.borrow();
            model
                .workspace(ws)
                .and_then(|w| w.tabs.iter().find(|t| t.id == tab))
                .and_then(|t| t.kind.clone())
        };
        self.tabs.borrow_mut().show(win, ws, tab);
        use term_proto::msg::tab::Kind;
        let saved = match kind {
            Some(Kind::Terminal(l)) => l,
            Some(Kind::Review(r)) => {
                self.hide_file(win);
                self.show_review(win, r.pane);
                self.redraw_all();
                self.update_sidebar();
                return;
            }
            Some(Kind::File(f)) => {
                self.hide_review(win);
                self.show_file(win, tab, f.path, f.line);
                self.update_sidebar();
                return;
            }
            None => {
                self.hide_review(win);
                self.hide_file(win);
                self.update_sidebar();
                return;
            }
        };
        self.hide_review(win);
        self.hide_file(win);
        self.tab_kept
            .borrow_mut()
            .insert(win, crate::tabs::synced_to(&saved));
        let panes: Vec<String> = self
            .model
            .borrow()
            .panes()
            .iter()
            .map(|p| p.id.clone())
            .collect();
        self.lay_out(win, &saved, &|id| panes.iter().any(|p| p == id));
        self.redraw_all();
        self.update_sidebar();
    }

    /// 新开一个终端标签：直接用默认 shell（照 Mac 的终端；要别的命令走「用命令新建…」），pane 出现后切到它的标签。
    fn new_tab(self: &Rc<App>, w: WindowId) {
        self.new_pane(w);
    }

    /// 关掉标签：是窗口当前的就先切到右边（没有就左边）的；终端标签里的 pane 一起关（能撤销）。
    fn close_tab(self: &Rc<App>, win: WindowId, tab: &str) {
        let found = self.model.borrow().workspaces().iter().find_map(|w| {
            w.tabs
                .iter()
                .any(|t| t.id == tab)
                .then(|| (w.id.clone(), crate::tabs::after_close(w, tab)))
        });
        let Some((ws, next)) = found else { return };
        let current = self.tabs.borrow().current(win).map(|(_, t)| t == tab);
        if current == Some(true)
            && let Some(next) = next
        {
            self.show_tab(win, &ws, &next);
        }
        self.apply(Event::Daemon(
            term_proto::msg::command_envelope::Command::TabClose(term_proto::msg::TabClose {
                tab: tab.to_string(),
                from_pane: String::new(),
            }),
        ));
    }

    /// 标签的右键菜单。
    fn tab_menu(
        self: &Rc<App>,
        win: WindowId,
        w: WindowId,
        tab: &str,
        what: berth_shell::nsh::TabWhat,
    ) {
        use berth_shell::nsh::TabWhat as W;
        use term_proto::msg::command_envelope::Command as C;
        let found = self.model.borrow().workspaces().iter().find_map(|ws| {
            let t = ws.tabs.iter().find(|t| t.id == tab)?;
            Some((ws.clone(), t.clone()))
        });
        let Some((ws, t)) = found else { return };
        match what {
            W::Left | W::Right => {
                let by = if what == W::Left { -1 } else { 1 };
                if let Some(index) = crate::tabs::moved(&ws, tab, by) {
                    self.apply(Event::Daemon(C::TabMove(term_proto::msg::TabMove {
                        tab: tab.to_string(),
                        index,
                        from_pane: String::new(),
                    })));
                }
            }
            W::Rename => self.ask(
                w,
                Ask::RenameTab {
                    tab: tab.to_string(),
                    current: t.title.clone(),
                },
            ),
            W::Close => self.close_tab(win, tab),
            W::CloseOthers => {
                // 先切到它，再关别的（关的时候不用再挑下一个）。
                self.show_tab(win, &ws.id, tab);
                for other in crate::tabs::others(&ws, tab) {
                    self.close_tab(win, &other);
                }
            }
            W::CopyPath => {
                if let Some(term_proto::msg::tab::Kind::File(f)) = &t.kind {
                    let path = f.path.clone();
                    self.shell
                        .with_canvas(slot(self.active(win)), |c| c.write_clipboard(&path));
                }
            }
        }
    }

    /// 窗口的当前工作区最多一个标签：这时 ⌘1…⌘9 切侧栏的 pane（窗口布局改版 spec §4）。
    fn one_tab(&self, model: &AppModel, win: WindowId) -> bool {
        self.tabs
            .borrow()
            .current(win)
            .and_then(|(ws, _)| model.workspace(ws))
            .is_none_or(|w| w.tabs.len() <= 1)
    }

    /// 当前工作区的第 `i` 个标签（从 0 数）；没有那么多就不动。只有一个标签时是侧栏的第 `i` 个 pane。
    fn nth_tab(self: &Rc<App>, win: WindowId, i: usize) {
        let pane = {
            let model = self.model.borrow();
            match self.one_tab(&model, win) {
                true => sidebar::nth_pane(&sidebar::entries(&model, win), i),
                false => None,
            }
        };
        if let Some(p) = pane {
            self.select_pane(win, p);
            return;
        }
        let target = {
            let tabs = self.tabs.borrow();
            let model = self.model.borrow();
            tabs.current(win).and_then(|(ws, _)| {
                let t = model.workspace(ws)?.tabs.get(i)?;
                Some((ws.to_string(), t.id.clone()))
            })
        };
        if let Some((ws, tab)) = target {
            self.show_tab(win, &ws, &tab);
        }
    }

    /// 下一个 / 上一个标签（转圈）。
    fn step_tab(self: &Rc<App>, win: WindowId, by: isize) {
        let target = {
            let tabs = self.tabs.borrow();
            let model = self.model.borrow();
            tabs.current(win).and_then(|(ws, cur)| {
                let list = &model.workspace(ws)?.tabs;
                let i = list.iter().position(|t| t.id == cur)? as isize;
                let n = list.len() as isize;
                let t = &list[(i + by).rem_euclid(n) as usize];
                Some((ws.to_string(), t.id.clone()))
            })
        };
        if let Some((ws, tab)) = target {
            self.show_tab(win, &ws, &tab);
        }
    }

    /// 侧栏点了一个 pane：它在别的标签里就先切过去，再把焦点放到显示它的那一栏。
    fn select_pane(self: &Rc<App>, win: WindowId, pane: String) {
        let target = self
            .model
            .borrow()
            .tab_of_pane(&pane)
            .map(|(w, t)| (w.id.clone(), t.id.clone()));
        let current = self
            .tabs
            .borrow()
            .current(win)
            .map(|(w, t)| (w.to_string(), t.to_string()));
        if let Some((ws, tab)) = target.filter(|t| Some(t) != current.as_ref()) {
            self.show_tab(win, &ws, &tab);
        }
        let views = self.splits.borrow().views(win);
        let shown = views
            .into_iter()
            .find(|v| self.model.borrow().selected(*v) == Some(pane.as_str()));
        match shown {
            Some(v) => self.focus_view(v),
            None => self.apply(Event::Select {
                window: self.active(win),
                pane,
            }),
        }
        // 键盘回到终端（点侧栏可能让画布失焦）。
        self.focus_canvas(self.active(win));
    }

    /// 窗口的分屏与 daemon 的标签对上（工作区与标签页规格 5.3）：
    /// daemon 那边变了（别处改的、pane 关了）就按它重摆；自己改了就交过去（换了 pane 马上交，只改大小停下来再交）。
    /// 只有一栏的窗口选了别的标签里的 pane（新开的、跳过去的）就切到那个标签。
    fn sync_tabs(&self, model: &AppModel, splits: &Splits) {
        use term_proto::msg::command_envelope::Command as C;
        use term_proto::msg::{SaveWindows, TabSetLayout, WindowView};
        if !self.restored.get() || self.shutting_down.get() || model.conn() != ConnState::Connected
        {
            return;
        }
        let mut wins = splits.windows();
        wins.sort();
        let mut views = Vec::new();
        let mut relayout: Vec<(WindowId, String, String)> = Vec::new();
        let mut sends: Vec<(String, WindowLayout, bool)> = Vec::new();
        for w in wins {
            let pane_of = |v: WindowId| model.selected(v).map(str::to_owned);
            // 还有栏在等它的 pane（刚分出来）：等到了再对，不然会把这半截的树当成改动。
            if splits.views(w).iter().any(|v| model.selected(*v).is_none()) {
                continue;
            }
            let Some(now) = splits.save_one(w, &pane_of) else {
                continue;
            };
            let cur = self
                .tabs
                .borrow()
                .current(w)
                .map(|(a, b)| (a.to_string(), b.to_string()));
            let of_active = model
                .tab_of_pane(&now.focused)
                .map(|(ws, t)| (ws.id.clone(), t.id.clone()));
            let daemon = cur.as_ref().and_then(|(ws, t)| {
                model
                    .workspace(ws)?
                    .tabs
                    .iter()
                    .find(|x| &x.id == t)
                    .map(crate::tabs::layout_of)
            });
            // 等着的改动 / 文件标签出现了：切过去。daemon 没答应（标签没出来）的，10 秒后就不等了，
            // 免得之后别处开了同一个文件时窗口被拉过去。
            let fresh = |at: &Instant| at.elapsed() < std::time::Duration::from_secs(10);
            self.pending_review
                .borrow_mut()
                .retain(|_, (_, at)| fresh(at));
            self.pending_file
                .borrow_mut()
                .retain(|_, (_, at)| fresh(at));
            let pending = self.pending_review.borrow().get(&w).map(|(p, _)| p.clone());
            let review = pending.and_then(|pane| {
                let (ws, _) = model.tab_of_pane(&pane)?;
                Some((ws.id.clone(), crate::review::existing_tab(ws, &pane)?))
            });
            let file = self
                .pending_file
                .borrow()
                .get(&w)
                .map(|(p, _)| p.clone())
                .and_then(|path| {
                    let (ws, _) = cur.as_ref()?;
                    let t = model.workspace(ws)?.tabs.iter().rev().find(|t| {
                    matches!(&t.kind, Some(term_proto::msg::tab::Kind::File(f)) if f.path == path)
                })?;
                    Some((ws.clone(), t.id.clone()))
                });
            if let Some((ws, tab)) = file {
                self.pending_file.borrow_mut().remove(&w);
                relayout.push((w, ws.clone(), tab.clone()));
                views.push(WindowView { workspace: ws, tab });
                continue;
            }
            if let Some((ws, tab)) = review {
                self.pending_review.borrow_mut().remove(&w);
                relayout.push((w, ws.clone(), tab.clone()));
                views.push(WindowView { workspace: ws, tab });
                continue;
            }
            // 当前是改动 / 文件标签：没有分屏要对。
            if let (Some((ws, tab)), Some(None)) = (&cur, &daemon) {
                views.push(WindowView {
                    workspace: ws.clone(),
                    tab: tab.clone(),
                });
                continue;
            }
            let single = splits.views(w).len() == 1;
            let adopt = match (&cur, &daemon) {
                (None, _) => of_active.clone(),
                // 标签没了（关掉了、最后一个 pane 走了）：工作区当前的标签，没有了才跟着当前 pane 走。
                (Some((ws, _)), None) => model
                    .workspace(ws)
                    .filter(|w| w.tabs.iter().any(|t| t.id == w.active))
                    .map(|w| (ws.clone(), w.active.clone()))
                    .or_else(|| of_active.clone()),
                (Some(c), Some(_))
                    if (single || self.new_tab.borrow().contains(&w))
                        && of_active.as_ref().is_some_and(|o| o != c) =>
                {
                    self.new_tab.borrow_mut().remove(&w);
                    of_active.clone()
                }
                _ => None,
            };
            if let Some((ws, tab)) = adopt {
                relayout.push((w, ws.clone(), tab.clone()));
                views.push(WindowView { workspace: ws, tab });
                continue;
            }
            let Some((ws, tab)) = cur else { continue };
            views.push(WindowView {
                workspace: ws.clone(),
                tab: tab.clone(),
            });
            let Some(Some(d)) = daemon else { continue };
            let mut kept = self.tab_kept.borrow_mut();
            match crate::tabs::reconcile(kept.entry(w).or_default(), &d, &now) {
                crate::tabs::Sync::Keep => {}
                crate::tabs::Sync::Relayout => relayout.push((w, ws, tab)),
                crate::tabs::Sync::Send { structural } => sends.push((tab, now, structural)),
            }
        }
        for (w, ws, tab) in relayout {
            if self.relayout.borrow_mut().insert(w) {
                post_ui(Box::new(move || with_app(|a| a.show_tab(w, &ws, &tab))));
            }
        }
        let send = |c: C| {
            post_ui(Box::new(move || with_app(|a| a.apply(Event::Daemon(c)))));
        };
        for (tab, layout, structural) in sends {
            // 每次交都记一笔：之前排着的（旧的大小）作废，不会晚到盖掉新的。
            let n = {
                let mut moves = self.layout_moves.borrow_mut();
                let n = moves.entry(tab.clone()).or_default();
                *n += 1;
                *n
            };
            let key = tab.clone();
            let c = C::TabSetLayout(TabSetLayout {
                tab,
                layout: Some(layout),
            });
            if structural {
                send(c);
                continue;
            }
            std::thread::spawn(move || {
                std::thread::sleep(LAYOUT_SETTLE);
                post_ui(Box::new(move || {
                    with_app(|a| {
                        let current = a.layout_moves.borrow().get(&key) == Some(&n);
                        let live = a.model.borrow().conn() == ConnState::Connected;
                        if current && live && !a.shutting_down.get() {
                            a.apply(Event::Daemon(c));
                        }
                    });
                }));
            });
        }
        if *self.windows_kept.borrow() != views {
            *self.windows_kept.borrow_mut() = views.clone();
            send(C::SaveWindows(SaveWindows { windows: views }));
        }
    }

    /// 冒烟：第一栏每画一帧看一次——分一栏；它变窄了、新的一栏也画出来了，就收起；再变宽才算通过。
    fn smoke_split(self: &Rc<App>, cols: u16) {
        let (step, before) = self.smoke_step.get();
        match step {
            0 => {
                self.smoke_step.set((1, cols));
                post_ui(Box::new(|| {
                    with_app(|a| a.split(MAIN, Axis::Horizontal, None));
                }));
            }
            1 if cols < before && smoke::seen(smoke::SPLIT) => {
                self.smoke_step.set((2, cols));
                let views = self.splits.borrow().views(MAIN);
                if let Some(v) = views.into_iter().find(|v| *v != MAIN) {
                    post_ui(Box::new(move || with_app(|a| a.close_view(v))));
                }
            }
            2 if cols > before => {
                self.smoke_step.set((3, cols));
                smoke::presented(smoke::COLLAPSED);
            }
            3 => return,
            _ => {}
        }
        // 没有新内容就不会再画：过一会儿自己再要一帧（同时只排一次）。
        if !self.smoke_tick.replace(true) {
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(200));
                post_ui(Box::new(|| {
                    with_app(|a| {
                        a.smoke_tick.set(false);
                        a.shell.redraw(slot(MAIN));
                    })
                }));
            });
        }
    }

    /// 为一栏建画布、挂上（在系统窗口 `win` 里）。
    fn mount_view(&self, w: WindowId, win: WindowId) -> bool {
        let mut canvas = match new_canvas(self.gpu.clone()) {
            Ok(c) => c,
            Err(e) => {
                fail("canvas", &e);
                return false;
            }
        };
        canvas.set_input_handler(Box::new(CanvasInput { w }));
        // 每一栏一个渲染器：两个窗口在不同缩放的显示器上时，共用一个会每帧重建字形。
        let r = match new_renderer(&self.gpu) {
            Ok(r) => Rc::new(RefCell::new(r)),
            Err(e) => {
                fail("fonts", &*e);
                return false;
            }
        };
        let g = self.gpu.clone();
        canvas
            .frame_sink()
            .request_redraw_callback(Box::new(move |sink, _timing| draw(w, &g, &r, sink)));
        self.canvases.borrow_mut().insert(w, CanvasState::new());
        self.shell.mount_canvas(handle(win), slot(w), canvas);
        true
    }

    /// 为系统窗口 `w`（外壳里的 `h`）建第一栏、布局，并告诉模型。
    fn open_canvas(self: &Rc<App>, w: WindowId, h: WindowHandle) {
        debug_assert_eq!(h, handle(w));
        if !self.mount_view(w, w) {
            return;
        }
        self.splits.borrow_mut().open(w);
        self.wtui
            .borrow_mut()
            .insert(w, berth_ui_model::wtui::WtUi::new());
        self.apply_layout(w);
        self.current.set(w);
        // 画布尺寸要等第一次画帧才知道（0 表示还不知道，模型不会发 0 尺寸）。
        self.apply(Event::WindowOpened {
            window: w,
            cols: 0,
            rows: 0,
        });
        self.update_sidebar();
    }

    /// Cmd+N：开一个新窗口（侧栏 + 画布，独立选择 pane）。
    fn new_window(self: &Rc<App>) {
        let h = self.shell.open_window(WindowSpec {
            title: window_title(),
            size_pt: (1000, 700),
            form: self.settings.borrow().appearance.form.clone(),
        });
        self.open_canvas(window_of(h), h);
    }

    /// 用户关掉了窗口 `w`：卸下画布，告诉模型（它退订不再有人看的 pane）。
    fn window_closed(self: &Rc<App>, w: WindowId) {
        // 用户关了设置窗口：当成取消（外观页没保存的预览撤回）。
        if self.prefs.get() == Some(w) {
            self.prefs.set(None);
            // 关的时候录制框可能还拿着焦点：菜单的快捷键换回来。
            berth_shell::nsh::menus::set_menus(self.menus.borrow().0.clone());
            if self.asks.borrow().contains_key(&w) {
                self.answer(w, false);
            }
            return;
        }
        let views = self.splits.borrow_mut().close_window(w);
        self.hide_review(w);
        self.pending_review.borrow_mut().remove(&w);
        self.pending_file.borrow_mut().remove(&w);
        self.hide_file(w);
        self.tabs.borrow_mut().forget(w);
        self.tab_kept.borrow_mut().remove(&w);
        self.inbox_open.borrow_mut().remove(&w);
        self.wtui.borrow_mut().remove(&w);
        self.composes.borrow_mut().remove(&w);
        self.form_shown.borrow_mut().remove(&w);
        for v in views {
            self.drop_view(w, v);
            if self.current.get() == v {
                self.current.set(self.active(MAIN));
            }
            self.apply(Event::WindowClosed(v));
        }
        self.update_sidebar();
    }

    /// 冒烟结束：关掉所有 pane，等它们从列表里消失（daemon 的停止不会结束 pane），
    /// 再停掉 daemon（冒烟的 daemon 与持有进程不该留下）。
    fn smoke_cleanup(self: &Rc<App>) {
        self.shutting_down.set(true);
        let reviews: Vec<u32> = self.reviews.borrow_mut().drain().map(|(h, _)| h).collect();
        for h in reviews {
            close_review_window(WindowHandle(h));
        }
        self.send_smoke(true);
        self.smoke_wait(Instant::now() + std::time::Duration::from_secs(3));
    }

    fn smoke_wait(self: &Rc<App>, deadline: Instant) {
        if self.model.borrow().panes().is_empty() || Instant::now() >= deadline {
            self.send_smoke(false);
            smoke::cleaned();
            return;
        }
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(100));
            post_ui(Box::new(move || with_app(|a| a.smoke_wait(deadline))));
        });
    }

    /// `close`：关掉所有 pane；否则停掉 daemon。
    fn send_smoke(&self, close: bool) {
        let panes: Vec<String> = self
            .model
            .borrow()
            .panes()
            .iter()
            .map(|p| p.id.clone())
            .collect();
        let mut link = self.link.borrow_mut();
        let Some(link) = link.as_mut() else {
            return;
        };
        let mut cmd_id = 1_000_000;
        let mut send = |command| {
            cmd_id += 1;
            link.send(&Frame::Command(CommandEnvelope {
                cmd_id,
                base_epoch: 0,
                command: Some(command),
            }));
        };
        if close {
            for pane in panes {
                send(command_envelope::Command::ClosePane(ClosePane {
                    undo: false,
                    pane,
                    grace_ms: 0,
                }));
            }
        } else {
            send(command_envelope::Command::StopDaemon(StopDaemon {}));
        }
    }
}

/// 冒烟结束前在 UI 线程调用。
pub fn smoke_cleanup() {
    with_app(|a| a.smoke_cleanup());
}

struct CanvasInput {
    w: WindowId,
}

impl CanvasInput {
    fn pressed(w: WindowId) {
        with_app(|a| {
            let mut canvases = a.canvases.borrow_mut();
            let Some(c) = canvases.get_mut(&w) else {
                return;
            };
            let now = Instant::now();
            c.latency.pressed(now);
            if c.stage
                .is_none_or(|(key, _)| now.saturating_duration_since(key) > ECHO_WINDOW)
            {
                c.stage = Some((now, None));
            }
        });
    }
}

impl CanvasInput {
    fn asking(&self) -> bool {
        let mut asking = false;
        with_app(|a| asking = a.asks.borrow().contains_key(&self.w));
        asking
    }
}

impl CanvasInput {
    /// 这一栏所在的窗口当前显示的是改动 / 文件标签（盖住了终端）。
    fn covered(&self) -> bool {
        let w = self.w;
        let mut covered = false;
        with_app(|a| covered = a.covered(w));
        covered
    }
}

impl InputHandler for CanvasInput {
    fn key(&mut self, key: &KeyInput) -> bool {
        // 有事在等确认：键盘还在画布上，但这时按的键不能落到底下的程序里。Esc 取消，别的都吞掉。
        if self.asking() {
            if key.code == KeyCode::Escape && !key.release {
                let w = self.w;
                with_app(|a| a.answer(w, false));
            }
            return false;
        }
        // 当前标签是改动 / 文件：终端盖在下面，按的键不能落到看不见的 shell 里（快捷键在这之前已经处理了）。
        if self.covered() {
            return false;
        }
        // 打字时光标先亮着（闪烁从亮开始）。
        with_app(|a| {
            a.blink_off.set(false);
            a.last_key.set(Some(Instant::now()));
        });
        // 备用屏没有历史可翻：这几个键照样给程序。
        if let Some(by) = scroll_key(key) {
            let mut taken = false;
            with_app(|a| {
                taken = a.model.borrow().can_scroll(self.w);
                if taken {
                    a.touch(self.w);
                    a.apply(Event::Scroll { window: self.w, by });
                }
            });
            if taken {
                return false;
            }
        }
        let Some(k) = to_proto_key(key) else {
            return false;
        };
        let w = self.w;
        // 松开不算一次输入（不计延迟）。
        if !key.release {
            CanvasInput::pressed(w);
        }
        with_app(|a| {
            a.touch(w);
            a.apply(Event::Key { window: w, key: k });
        });
        false
    }

    fn mouse(&mut self, ev: &MouseInput) -> bool {
        let w = self.w;
        // 有事在等确认：点击不落到底下的程序里，也不再点开别的链接。松开照送：它的按下可能已经给出去了。
        if ev.kind != MouseKind::Release && self.asking() {
            return false;
        }
        with_app(|a| {
            if a.link_mouse(w, ev) {
                return;
            }
            let wanted = a.model.borrow().program_wants_mouse(w);
            let mut paste = false;
            let mut outside = false;
            let mouse = {
                let mut canvases = a.canvases.borrow_mut();
                let Some(c) = canvases.get_mut(&w) else {
                    return;
                };
                let local = mouse_is_local(&mut c.mouse_local, ev, wanted);
                if ev.button == Some(MouseButton::Left) && ev.kind != MouseKind::Move {
                    c.drag = None;
                }
                let wheel = wheel_step(ev);
                if local && wheel.is_none() {
                    let Some(grid) = c.grid_size else { return };
                    let Some(at) = pointer_at(ev, c.cell, grid) else {
                        return;
                    };
                    // 被按钮吞掉的那次按下：它的拖动、松开也不交给选字。
                    let (swallow, still) = button_gate(c.button_press, ev.kind, ev.button);
                    c.button_press = still;
                    if swallow {
                        return;
                    }
                    // 点在命令块头的「↻ ⋯」上：重跑、弹块菜单，这一下不再交给选字。
                    if (ev.kind, ev.button) == (MouseKind::Press, Some(MouseButton::Left))
                        && at.0 >= 0
                    {
                        let swallow = |a: &App| {
                            if let Some(c) = a.canvases.borrow_mut().get_mut(&w) {
                                c.button_press = true;
                            }
                        };
                        drop(canvases);
                        // 右下角的「回到底部」。
                        // 按画面网格（pane）的大小找按钮：和画的时候一致。
                        let shown_dims = {
                            let g = frame_grid(a, w, grid.0, grid.1).0;
                            (g.cols, g.rows)
                        };
                        if a.model.borrow().scrolled(w) && jump_hit(shown_dims, at.0 as u16, at.1) {
                            swallow(a);
                            a.apply(Event::Scroll {
                                window: w,
                                by: ScrollBy::Bottom,
                            });
                            return;
                        }
                        match a.block_action_at(w, grid, at.0 as u16, at.1) {
                            Some(BlockClick::Rerun) => {
                                swallow(a);
                                a.apply(Event::SelectBlock { window: w, y: at.0 });
                                a.block_menu_chosen(w, 3);
                                return;
                            }
                            Some(BlockClick::Menu) => {
                                swallow(a);
                                a.block_menu(w, at.0);
                                return;
                            }
                            None => {}
                        }
                        canvases = a.canvases.borrow_mut();
                    }
                    let Some(c) = canvases.get_mut(&w) else {
                        return;
                    };
                    let what = match (ev.kind, ev.button) {
                        (MouseKind::Press, Some(MouseButton::Left)) => Pointer::Press {
                            clicks: c
                                .clicks
                                .press(Instant::now(), (u32::from(at.1), at.0 as u32)),
                            block: ev.mods.alt,
                        },
                        (MouseKind::Move, Some(MouseButton::Left)) => Pointer::Drag,
                        (MouseKind::Release, Some(MouseButton::Left)) => Pointer::Release,
                        // Linux 的中键：粘贴主选区。
                        (MouseKind::Press, Some(MouseButton::Middle)) => {
                            paste = true;
                            Pointer::Release
                        }
                        // 右键：选中那里的命令块，弹出它的菜单（终端像 Mac 的 spec B7）。
                        (MouseKind::Press, Some(MouseButton::Right)) => {
                            let y = at.0;
                            drop(canvases);
                            a.block_menu(w, y);
                            return;
                        }
                        _ => return,
                    };
                    let was = c.drag;
                    if what == Pointer::Drag {
                        c.drag = Some(at);
                    }
                    if what == Pointer::Drag && was == c.drag {
                        return;
                    }
                    let out = |at: (i32, u16, u16)| at.0 < 0 || at.0 >= i32::from(grid.1);
                    outside = c.drag.is_some_and(out);
                    Event::Pointer {
                        window: w,
                        what,
                        y: at.0,
                        cell: at.1,
                        edge: at.2,
                    }
                } else {
                    let Some(m) = c
                        .grid_size
                        .and_then(|grid| to_proto_mouse(ev, c.cell, grid))
                    else {
                        return;
                    };
                    if m.kind == 2 {
                        let at = (m.x, m.y, m.button);
                        if c.last_move.replace(at) == Some(at) {
                            return;
                        }
                    } else {
                        c.last_move = None;
                    }
                    match wheel {
                        Some((up, lines)) => Event::Wheel {
                            window: w,
                            mouse: term_proto::msg::MouseInput {
                                button: if up { 4 } else { 5 },
                                ..m
                            },
                            lines,
                            local,
                        },
                        None => Event::Mouse {
                            window: w,
                            mouse: m,
                        },
                    }
                }
            };
            if paste {
                return a.paste(w, true);
            }
            let release = matches!(
                mouse,
                Event::Pointer {
                    what: Pointer::Release,
                    ..
                }
            );
            a.apply(mouse);
            // 现代输入框开着：在终端区点一下（没选字）焦点回到输入框（照 Warp）。
            if release && !a.model.borrow().has_selection(w) && a.composer_of(w).is_some() {
                berth_shell::nsh::focus_composer(handle(a.window(w)), String::new());
            }
            if outside {
                a.drag_later(w);
            }
        });
        false
    }

    fn text(&mut self, text: &str) -> bool {
        let w = self.w;
        if self.asking() || self.covered() {
            return false;
        }
        CanvasInput::pressed(w);
        let text = text.to_owned();
        with_app(|a| {
            a.touch(w);
            // 现代输入框开着、焦点却在终端区（比如刚选了字）：打的字进输入框，不漏给藏起来的提示符。
            if a.composer_of(w).is_some() {
                berth_shell::nsh::focus_composer(handle(a.window(w)), text);
                return;
            }
            a.apply(Event::Text { window: w, text });
        });
        false
    }

    fn preedit(&mut self, p: Option<Preedit>) -> bool {
        let w = self.w;
        let mut changed = false;
        with_app(|a| {
            // 翻看时没有光标，组合中的字画不出来：先回到底部。
            // 列着匹配的行时字不会送给程序，别把列表翻走。
            let away = a.model.borrow().scrolled(w) && !a.model.borrow().listing(w);
            if p.as_ref().is_some_and(|p| !p.text.is_empty()) && away {
                a.apply(Event::Scroll {
                    window: w,
                    by: ScrollBy::Bottom,
                });
            }
            if let Some(c) = a.canvases.borrow_mut().get_mut(&w) {
                changed = c.preedit != p;
                c.preedit = p;
            }
        });
        changed
    }

    fn focus(&mut self, focused: bool) -> bool {
        let w = self.w;
        with_app(|a| {
            if let Some(c) = a.canvases.borrow_mut().get_mut(&w) {
                c.focused = focused;
            }
            if focused {
                a.refresh_settings();
                a.away.set(false);
                a.activate(w);
                a.reload_file(a.window(w));
                a.apply(Event::WindowFocused(w));
            } else {
                // 画布失焦（切到别的应用、别的窗口、最小化、弹层拿走键盘）：不再算「正在看」。
                a.apply(Event::WindowBlurred(w));
                // 松开 Cmd / Ctrl 的那一下到不了这里：别留着下划线与手形指针。
                if let Some(c) = a.canvases.borrow_mut().get_mut(&w) {
                    c.hover = None;
                }
                a.apply(Event::Hover {
                    window: w,
                    at: None,
                });
            }
        });
        true
    }
}

/// 画布像素尺寸为 0（窗口还没显示）时不改终端尺寸。
pub fn terminal_size(size_px: (u32, u32), grid: (u16, u16)) -> Option<(u16, u16)> {
    (size_px.0 > 0 && size_px.1 > 0).then_some(grid)
}

/// 跟着底部时：(pane, 历史的 epoch 与 end)。
type Follow = (Option<String>, Option<(u64, u64)>);

/// 把这一帧交给读屏：画面变了、或者有到时候的新输出才交。`follow`：(pane, 历史的 epoch 与 end)，
/// 跟着底部时才有，这时挑新输出；翻看历史时只更新画面。
fn accessible(
    w: WindowId,
    c: &mut CanvasState,
    grid: &RenderGrid,
    cursor: Option<(u16, u16)>,
    selected: &[[u16; 3]],
    follow: Option<Follow>,
) {
    let rows: Vec<String> = (0..grid.rows).map(|y| line_text(grid, y)).collect();
    let selection = selected
        .iter()
        .map(|&[y, from, to]| {
            (from..to.min(grid.cols))
                .map(|x| grid.cell(x, y).text())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n");
    let snap = AccessibleSnapshot {
        line: cursor
            .and_then(|(_, y)| rows.get(usize::from(y)).cloned())
            .unwrap_or_default(),
        cursor: cursor.map(|(x, y)| {
            let before: String = (0..x.min(grid.cols))
                .map(|x| grid.cell(x, y).text())
                .collect();
            let len = rows
                .get(usize::from(y))
                .map_or(0, |r| r.encode_utf16().count());
            let col = before.encode_utf16().count().min(len);
            (y, u16::try_from(col).unwrap_or(u16::MAX))
        }),
        rows,
        selection,
        new_output: Vec::new(),
    };
    match follow {
        Some((pane, history)) => {
            let seen = crate::a11y::Seen {
                pane,
                rows: snap.rows.clone(),
                cursor: cursor.map(|(_, y)| usize::from(y)),
                history,
            };
            if let Some(prev) = c.a11y_seen.replace(seen.clone()) {
                c.announcer.push(crate::a11y::new_lines(&prev, &seen));
            }
        }
        None => c.a11y_seen = None,
    }
    let now = Instant::now();
    let out = c.announcer.take(now);
    if snap != c.a11y_sent || out.is_some() {
        c.a11y_sent = snap.clone();
        let snap = AccessibleSnapshot {
            new_output: out.unwrap_or_default(),
            ..snap
        };
        // 画帧时注册表可能正被借用：下一轮再交给画布。
        post_ui(Box::new(move || {
            with_app(|a| {
                a.shell
                    .with_canvas(slot(w), |cv| cv.set_accessible_text(snap))
            });
        }));
    }
    schedule_flush(w, c, now);
}

/// 有攒着、还没到时候的新输出：排一次补播（同时只有一条）。
fn schedule_flush(w: WindowId, c: &mut CanvasState, now: Instant) {
    if let Some(after) = c.announcer.wait(now)
        && !std::mem::replace(&mut c.a11y_timer, true)
    {
        std::thread::spawn(move || {
            std::thread::sleep(after);
            post_ui(Box::new(move || with_app(|a| a.flush_announcements(w))));
        });
    }
}

fn line_text(grid: &RenderGrid, y: u16) -> String {
    (0..grid.cols)
        .map(|x| grid.cell(x, y).text())
        .collect::<String>()
        .trim_end()
        .to_owned()
}

/// 断线中的画面：前景换成暗灰。
fn dim(grid: &mut RenderGrid) {
    for c in &mut grid.cells {
        *c = RenderCell::new(c.text(), STALE_FG, c.bg(), false, c.inverse(), c.width());
    }
}

/// 落地页上的三个键：新建 pane、命令面板、设置（照快捷键表，`[keys]` 改了跟着变）。
fn landing_keys(table: &ShortcutTable, mac: bool) -> (String, String, String) {
    let k = |id| crate::landing::key_label(table.chord_of(id), mac);
    (k(NEW_PANE), k(COMMANDS), k(SETTINGS))
}

fn frame_grid(app: &App, w: WindowId, cols: u16, rows: u16) -> (RenderGrid, bool) {
    let model = app.model.borrow();
    if let Some(mut g) = model.screen(w) {
        let stale = model.is_stale(w);
        if stale {
            dim(&mut g);
        }
        // 断线中：旧画面调暗，底行写明在重连（审查 I2）。
        if model.conn() != ConnState::Connected {
            with_notice(&mut g, tr!("daemon 已断开，正在重连…"));
        }
        return (g, !stale);
    }
    // 没有画面可画：落地页（设计基础 spec §3）盖在上面写状态，画布留空。
    let grid = message_grid(cols, rows, &[]);
    (grid, false)
}

fn draw(w: WindowId, gpu: &GpuContext, renderer: &RefCell<Renderer>, sink: &mut dyn FrameSink) {
    with_app(|app| draw_app(app, w, gpu, renderer, sink));
}

fn draw_app(
    app: &Rc<App>,
    w: WindowId,
    gpu: &GpuContext,
    renderer: &RefCell<Renderer>,
    sink: &mut dyn FrameSink,
) {
    let (size, scale) = sink.target_size();
    let mut renderer = renderer.borrow_mut();
    if let Err(e) = renderer.set_scale(scale) {
        eprintln!("berth: font at scale {scale}: {e}");
    }
    {
        let settings = app.settings.borrow();
        let zoom = app.canvases.borrow().get(&w).map_or(0.0, |c| c.zoom);
        if let Err(e) = renderer.set_font(&settings.families, settings.size(zoom)) {
            log::warn!("font: {e}");
        }
        let form = &settings.appearance.form;
        if let Err(e) = renderer.set_chrome(form.line_height, form.inactive_dim) {
            log::warn!("line height: {e}");
        }
    }
    let grid_size = renderer.grid_size(size);
    if let Some(c) = app.canvases.borrow_mut().get_mut(&w) {
        let pt = |px: u32| f64::from(px) / scale.max(0.1);
        c.size_pt = (size.0 > 0 && size.1 > 0).then(|| (pt(size.0), pt(size.1)));
    }
    // 单元格的像素大小变了（第一帧、换了缩放）：告诉 daemon，程序问文字区多大时用。
    let cell = renderer.cell();
    let cell_px = (cell.width, cell.height);
    let cell_changed = app
        .canvases
        .borrow_mut()
        .get_mut(&w)
        .is_some_and(|c| std::mem::replace(&mut c.cell, cell_px) != cell_px);
    if cell_changed {
        let px = |v: u32| u16::try_from(v).unwrap_or(u16::MAX);
        app.apply(Event::CellSize {
            window: w,
            width: px(cell.width),
            height: px(cell.height),
        });
    }
    if let Some((cols, rows)) = terminal_size(size, grid_size) {
        let changed = app
            .canvases
            .borrow_mut()
            .get_mut(&w)
            .is_some_and(|c| c.grid_size.replace((cols, rows)) != Some((cols, rows)));
        if changed {
            app.apply(Event::CanvasResized {
                window: w,
                cols,
                rows,
            });
        }
    }
    app.fetch_images(w);
    let before_acquire = Instant::now();
    let frame = match sink.acquire(size, scale) {
        Ok(frame) => frame,
        Err(FrameError::Skipped(reason)) => {
            if let Some(c) = app.canvases.borrow_mut().get_mut(&w)
                && c.last_skip != Some(reason)
            {
                println!("berth: skip {reason:?}");
                c.last_skip = Some(reason);
            }
            return;
        }
        Err(e) => {
            eprintln!("berth: frame error: {e}");
            return;
        }
    };
    let acquired = Instant::now();
    let (mut grid, from_pane) = frame_grid(app, w, grid_size.0, grid_size.1);
    let mut canvases = app.canvases.borrow_mut();
    let Some(c) = canvases.get_mut(&w) else {
        return;
    };
    let cursor = grid.cursor;
    // 闪烁：有焦点、要闪（外观里开了、或程序要了）的画布，在暗的那半拍不画光标。
    let blinks = c.focused && app.wants_blink(w);
    if blinks {
        app.start_blink();
        if app.blink_off.get() {
            grid.cursor = None;
        }
    }
    if !c.focused {
        grid.cursor = None;
    }
    let overlay = match (&c.preedit, cursor) {
        (Some(p), Some((x, y))) if c.focused => Some(PreeditOverlay {
            x,
            y,
            text: p.text.clone(),
        }),
        _ => None,
    };
    // 光标的形状、整屏反显、程序改过的颜色跟着 pane；闪烁先画成常亮。
    let base = app.settings.borrow().theme.clone();
    let dimmed = app.splits.borrow().is_dimmed(w);
    let (found, found_now) = app.model.borrow().found_cells(w);
    let (decor, theme) = match app.model.borrow().mirror(w).filter(|_| from_pane) {
        Some(m) => {
            let colors = m.colors();
            let palette = colors.palette.iter().map(|p| (p.index, p.rgb));
            (
                Decor {
                    cursor: cursor_shape(
                        m.cursor_style(),
                        m.cursor_explicit(),
                        &app.settings.borrow().appearance.form,
                    ),
                    reverse_video: m.reverse_video(),
                    selection: app.model.borrow().selected_cells(w),
                    link: app.model.borrow().link_cells(w),
                    failed: app.model.borrow().failed_rows(w),
                    bookmarks: app.model.borrow().bookmarked_rows(w),
                    current: app.model.borrow().current_command(w),
                    found,
                    found_now,
                    dimmed,
                    jump: app.model.borrow().scrolled(w),
                    // 这一栏开着现代输入框：提示符那几行不画（照 Warp，不重复显示提示符）。
                    // 输入框开着、没翻上去、提示符确实在等输入时藏（点终端区焦点会回到输入框，照 Warp）。
                    hide_from: app
                        .composer_of(w)
                        .filter(|_| {
                            let m = app.model.borrow();
                            m.prompt_ready(w) && !m.scrolled(w)
                        })
                        .and_then(|_| prompt_top(&app.model.borrow().blocks(w))),
                    blocks: match app.settings.borrow().blocks() {
                        true => block_decor(
                            &app.model.borrow().blocks(w),
                            &app.settings.borrow().appearance.form,
                        ),
                        false => Vec::new(),
                    },
                },
                base.overridden(colors.fg, colors.bg, colors.cursor, palette),
            )
        }
        None => (
            Decor {
                dimmed,
                ..Decor::default()
            },
            base,
        ),
    };
    renderer.set_theme(&theme);
    // 断线中照旧画手上的；重连了、快照还没来时不画（句柄可能已经不是那张图）。
    let placements: Vec<ImagePlacement> = {
        let model = app.model.borrow();
        let offline = model.conn() != ConnState::Connected;
        let usable = from_pane || offline;
        let mut out: Vec<_> = if usable {
            model.screen_images(w).iter().map(placement).collect()
        } else {
            Vec::new()
        };
        if offline {
            // 别盖住底行「正在重连」的提示。
            out.iter_mut().for_each(|p| p.z = p.z.min(-1));
        }
        out
    };
    let mut textures = app.textures.borrow_mut();
    let images = (!placements.is_empty()).then_some((&mut *textures, &placements[..]));
    let cmd = renderer.render_images(&grid, overlay.as_ref(), decor, images, &frame);
    gpu.queue.submit([cmd]);
    sink.present(frame);
    if renderer.unfinished() {
        post_ui(Box::new(move || with_app(|a| a.shell.redraw(slot(w)))));
    }
    c.last_skip = None;
    if c.focused {
        let model = app.model.borrow();
        let following = from_pane && !model.scrolled(w);
        let history = model
            .mirror(w)
            .and_then(|m| m.history())
            .map(|h| (h.epoch, h.end));
        let selected = if from_pane {
            model.selected_cells(w)
        } else {
            Vec::new()
        };
        let pane = model.selected(w).map(str::to_owned);
        // 列着匹配的行时没有光标：读屏读现在选中的那一条。
        let cursor = cursor.or(model.list_cursor(w));
        drop(model);
        let follow = following.then_some((pane, history));
        accessible(w, c, &grid, cursor, &selected, follow);
    } else {
        // 没有焦点时不看画面：回来时从头对齐，不把这期间的输出当新的播。
        c.a11y_seen = None;
    }
    let link = app
        .model
        .borrow()
        .link(w)
        .filter(|_| from_pane)
        .map(str::to_owned);
    if c.link_shown.as_ref().map(|(uri, _)| uri) != link.as_ref() {
        c.link_shown = link.map(|uri| (uri, Instant::now()));
    }
    if from_pane && app.smoke {
        smoke::presented(slot(w));
        if w == MAIN {
            app.smoke_split(grid_size.0);
        }
        if placements.iter().any(|p| textures.drawable(p.handle)) {
            smoke::presented(smoke::IMAGE);
        }
        if cfg!(unix) && w == MAIN && !app.smoke_image_started.replace(true) {
            post_ui(Box::new(|| with_app(|a| a.smoke_image())));
        }
    }
    if let Some(sample) = c.latency.presented(Instant::now()) {
        if let Some((key, Some(got))) = c.stage.take() {
            let done = Instant::now();
            c.stages[0].record(got.saturating_duration_since(key));
            c.stages[1].record(acquired.saturating_duration_since(got.max(before_acquire)));
            c.stages[2].record(done.saturating_duration_since(acquired));
        }
        c.stats.record(sample);
        c.since_report += 1;
        if c.since_report >= LATENCY_EVERY {
            c.since_report = 0;
            let ms =
                |s: &LatencyStats, p| s.percentile(p).unwrap_or_default().as_secs_f64() * 1000.0;
            println!(
                "berth: latency key→present n={} p50={:.1}ms p99={:.1}ms",
                c.stats.len(),
                ms(&c.stats, 0.5),
                ms(&c.stats, 0.99)
            );
            println!(
                "berth: latency stages p50/p99 ms: key→screen {:.1}/{:.1}  screen→acquire {:.1}/{:.1}  acquire→present {:.1}/{:.1}",
                ms(&c.stages[0], 0.5),
                ms(&c.stages[0], 0.99),
                ms(&c.stages[1], 0.5),
                ms(&c.stages[1], 0.99),
                ms(&c.stages[2], 0.5),
                ms(&c.stages[2], 0.99)
            );
        }
    }
    if let Some((x, y)) = cursor {
        let cell = renderer.cell();
        let rect = RectPx {
            x: i32::from(x) * cell.width as i32,
            y: i32::from(y) * cell.height as i32,
            w: cell.width,
            h: cell.height,
        };
        let ime = (rect, line_text(&grid, y));
        if c.ime_sent.as_ref() != Some(&ime) {
            c.ime_sent = Some(ime.clone());
            // 画帧时注册表可能正被借用：下一轮再交给画布。
            post_ui(Box::new(move || {
                with_app(|a| {
                    a.shell.with_canvas(slot(w), |canvas| {
                        canvas.set_ime_cursor_rect(ime.0);
                    });
                });
            }));
        }
    }
}

fn placement(p: &term_proto::msg::ImagePlacement) -> ImagePlacement {
    ImagePlacement {
        handle: p.handle,
        col: u16::try_from(p.col).unwrap_or(u16::MAX),
        row: p.row,
        x: p.x,
        y: p.y,
        width: p.width,
        height: p.height,
        source: [p.source_x, p.source_y, p.source_width, p.source_height],
        z: p.z,
    }
}

#[cfg(target_os = "macos")]
fn new_canvas(gpu: Rc<GpuContext>) -> Result<Box<dyn CanvasHost>, GpuError> {
    berth_host_macos::new_canvas(gpu)
}

#[cfg(target_os = "windows")]
fn new_canvas(gpu: Rc<GpuContext>) -> Result<Box<dyn CanvasHost>, GpuError> {
    berth_host_windows::new_canvas(gpu)
}

#[cfg(target_os = "linux")]
fn new_canvas(gpu: Rc<GpuContext>) -> Result<Box<dyn CanvasHost>, GpuError> {
    berth_host_linux::new_canvas(gpu)
}

/// 外壳快捷键：macOS 用 Cmd，其他平台用 Ctrl+Shift；`shift` 再加一个 Shift（Cmd+Shift+W）。
fn chord(c: char, shift: bool) -> Chord {
    let mods = match ShortcutStyle::current() {
        ShortcutStyle::MacCmd => Mods {
            logo: true,
            shift,
            ..Mods::default()
        },
        ShortcutStyle::CtrlShift => Mods {
            ctrl: true,
            shift: true,
            ..Mods::default()
        },
    };
    Chord {
        code: KeyCode::Char(c),
        mods,
    }
}

/// 光标的形状：程序明说过（DECSCUSR 1–6）的照程序；默认（没设、DECSCUSR 0）照外观设置。
/// 旧 daemon 不说明说没明说（`explicit` 总是 false）：竖线、下划线一定是程序要的，照程序；方块当默认。
fn cursor_shape(
    (shape, _blink): (term_core::engine::CursorShape, bool),
    explicit: bool,
    form: &berth_theme::Form,
) -> term_core::engine::CursorShape {
    use berth_theme::form::CursorStyle;
    use term_core::engine::CursorShape;
    if explicit || shape != CursorShape::Block {
        return shape;
    }
    match form.cursor_style {
        CursorStyle::Block => CursorShape::Block,
        CursorStyle::Bar => CursorShape::Bar,
        CursorStyle::Underline => CursorShape::Underline,
    }
}

/// 用系统的文本编辑器打开配置文件（还没有就先建一个空的）。
fn open_in_editor(path: &std::path::Path) {
    if !path.exists() {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, "");
    }
    let spawned = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
            .arg("-t")
            .arg(path)
            .spawn()
    } else if cfg!(windows) {
        std::process::Command::new("notepad").arg(path).spawn()
    } else {
        std::process::Command::new("xdg-open").arg(path).spawn()
    };
    if let Err(e) = spawned {
        set_status(&tr!("打不开配置文件：{e}", e = e));
    }
}

fn new_renderer(gpu: &Rc<GpuContext>) -> Result<Renderer, Box<dyn std::error::Error>> {
    let (fonts, families) = platform_fonts()?;
    Ok(Renderer::new(
        gpu.clone(),
        fonts,
        RendererConfig::with_families(families),
        1.0,
    )?)
}

fn fail(what: &str, e: &dyn std::fmt::Display) {
    eprintln!("berth: {what}: {e}");
    log::error!("{what}: {e}");
    set_status(&format!("{what}: {e}"));
}

/// `[keys]` 能改的动作 → 快捷键编号（名字与 `config::KEY_ACTIONS` 一一对应）。
pub(crate) const NAMED: [(&str, ShortcutId); 32] = [
    ("open_file", OPEN_FILE),
    ("new_tab", NEW_PANE),
    ("close_tab", CLOSE_TAB),
    ("next_tab", NEXT_TAB),
    ("prev_tab", PREV_TAB),
    ("tab_1", TAB_N[0]),
    ("tab_2", TAB_N[1]),
    ("tab_3", TAB_N[2]),
    ("tab_4", TAB_N[3]),
    ("tab_5", TAB_N[4]),
    ("tab_6", TAB_N[5]),
    ("tab_7", TAB_N[6]),
    ("tab_8", TAB_N[7]),
    ("tab_9", TAB_N[8]),
    ("close_pane", CLOSE_PANE),
    ("new_window", NEW_WINDOW),
    ("copy", COPY),
    ("paste", PASTE),
    ("find", FIND),
    ("copy_output", COPY_OUTPUT),
    ("undo_close", UNDO_CLOSE),
    ("compose", COMPOSE),
    ("hand_off", HAND_OFF),
    ("remote", REMOTE),
    ("rename", RENAME),
    ("split_right", SPLIT_RIGHT),
    ("split_down", SPLIT_DOWN),
    ("collapse", COLLAPSE),
    ("bookmark", BOOKMARK),
    ("commands", COMMANDS),
    ("maximize", MAXIMIZE),
    ("settings", SETTINGS),
];

/// `"cmd+shift+n"` → 组合键。修饰：cmd / super / win、ctrl、shift、alt / option；`mod` 是这个平台的主修饰
/// （macOS 的 Cmd，别的平台 Ctrl+Shift）。键：一个字，或 enter、tab、esc、space、up、down、left、right、
/// home、end、pageup、pagedown、delete、f1–f12、plus（+ 本身）。
fn parse_chord(text: &str) -> Result<Chord, String> {
    let mut mods = Mods::default();
    let mut code = None;
    let parts: Vec<String> = text
        .split('+')
        .map(|p| p.trim().to_ascii_lowercase())
        .collect();
    for (i, part) in parts.iter().enumerate() {
        let last = i + 1 == parts.len();
        match part.as_str() {
            // 和 Mac 共用的配置：别的平台上 cmd 就是那个平台的主修饰（Ctrl+Shift）。
            "cmd" | "command" if !last && ShortcutStyle::current() == ShortcutStyle::CtrlShift => {
                mods.ctrl = true;
                mods.shift = true;
            }
            "cmd" | "command" | "super" | "win" | "logo" if !last => mods.logo = true,
            "ctrl" | "control" if !last => mods.ctrl = true,
            "shift" if !last => mods.shift = true,
            "alt" | "option" | "opt" if !last => mods.alt = true,
            "mod" if !last => {
                let m = chord('a', false).mods;
                mods.logo |= m.logo;
                mods.ctrl |= m.ctrl;
                mods.shift |= m.shift;
            }
            key if last => {
                code = Some(match key {
                    "enter" | "return" => KeyCode::Enter,
                    "tab" => KeyCode::Tab,
                    "esc" | "escape" => KeyCode::Escape,
                    "space" => KeyCode::Char(' '),
                    "up" => KeyCode::Up,
                    "down" => KeyCode::Down,
                    "left" => KeyCode::Left,
                    "right" => KeyCode::Right,
                    "home" => KeyCode::Home,
                    "end" => KeyCode::End,
                    "pageup" => KeyCode::PageUp,
                    "pagedown" => KeyCode::PageDown,
                    "delete" => KeyCode::Delete,
                    "plus" => KeyCode::Char('+'),
                    f if f.len() > 1
                        && f.starts_with('f')
                        && f[1..].parse::<u8>().is_ok_and(|n| (1..=12).contains(&n)) =>
                    {
                        KeyCode::F(f[1..].parse().unwrap_or(1))
                    }
                    k if k.chars().count() == 1 => KeyCode::Char(k.chars().next().unwrap_or(' ')),
                    _ => return Err(tr!("看不懂的键：{key}", key = key)),
                });
            }
            other => return Err(tr!("看不懂的修饰键：{other}", other = other)),
        }
    }
    code.map(|code| Chord { code, mods })
        .ok_or_else(|| tr!("没有写键").to_string())
}

/// 登记一个默认快捷键；`[keys]` 改过这个动作的：先放进 `skipped`（改过的登记不上时再拿回来）。
fn insert(
    table: &mut ShortcutTable,
    over: &HashMap<ShortcutId, Chord>,
    skipped: &mut Vec<(Chord, ShortcutId)>,
    chord: Chord,
    id: ShortcutId,
) -> Result<(), berth_shell::keys::ShortcutError> {
    if over.contains_key(&id) {
        skipped.push((chord, id));
        return Ok(());
    }
    table.insert(chord, id)
}

/// Compose 里 `@上下文` 换进去的那一段：围栏代码块，最多 64 KiB（再长截断并说明）。
fn context_block(text: &str, lang: &str) -> String {
    const MAX: usize = 64 * 1024;
    let mut body: String = text.trim_end().to_string();
    let mut note = String::new();
    if body.len() > MAX {
        let mut cut = MAX;
        while !body.is_char_boundary(cut) {
            cut -= 1;
        }
        body.truncate(cut);
        note = format!("\n{}", tr!("（太长，只放了开头 64 KiB）"));
    }
    // 围栏比正文里最长的一串反引号还长一个。
    let mut longest = 0;
    let mut run = 0;
    for c in body.chars() {
        run = if c == '`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    let fence = "`".repeat(longest.max(2) + 1);
    format!("\n{fence}{lang}\n{body}\n{fence}{note}\n")
}

/// 一台别的机器现在怎样（ADE F5）。
/// 侧栏里一台别的机器下面的行：它的 pane 与在等回答的请求。
fn host_lines(
    s: &berth_client::hosts::Summary,
) -> (
    Vec<berth_shell::nsh::HostRow>,
    Vec<berth_shell::nsh::HostRequest>,
) {
    use berth_client::hosts::PaneLook;
    use berth_shell::nsh::{HostLook, HostRequest, HostRow};
    let rows = s
        .rows
        .iter()
        .map(|r| HostRow {
            id: r.id.clone(),
            label: r.label.clone(),
            group: r.workspace.clone(),
            look: match r.state {
                PaneLook::Idle => HostLook::Idle,
                PaneLook::Working => HostLook::Working,
                PaneLook::Waiting => HostLook::Waiting,
            },
        })
        .collect();
    let requests = s
        .feed
        .iter()
        .map(|f| HostRequest {
            id: f.id,
            pane: f.pane.clone(),
            pane_label: f.pane_label.clone(),
            summary: f.summary.clone(),
            full: f.full.clone(),
            form: f.form,
        })
        .collect();
    (rows, requests)
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum HostState {
    Connecting,
    Up(berth_client::hosts::Summary),
    Down(String),
}

/// 自动更新的进度（C1）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum AutoUpdate {
    #[default]
    Idle,
    /// 有签过名的新版本、这台机器有它的包。
    Available(berth_client::update_manifest::Manifest),
    Downloading(String),
    /// 下好、校验过了。
    Ready(berth_client::update_manifest::Manifest, std::path::PathBuf),
}

/// 模型的命令块 → 画法。
fn block_decor(
    blocks: &[berth_ui_model::model::BlockSpan],
    form: &berth_theme::Form,
) -> Vec<berth_render::batch::BlockDecor> {
    use berth_render::batch::BlockLook;
    use berth_theme::form::{BlocksMeta, BlocksStyle};
    use berth_ui_model::model::BlockState;
    let look = match form.blocks_style {
        BlocksStyle::Edge => BlockLook::Edge,
        BlocksStyle::Card => BlockLook::Card,
        BlocksStyle::Line => BlockLook::Line,
    };
    blocks
        .iter()
        .map(|b| berth_render::batch::BlockDecor {
            look,
            meta_always: form.blocks_meta == BlocksMeta::Always,
            hovered: b.hovered,
            agent: form.agent_mark && b.agent,
            radius: form.radii().0.round() as u16,
            top: b.top,
            end: b.end,
            failed: b.state == BlockState::Failed,
            running: b.state == BlockState::Running,
            continues: b.continues,
            current: b.current,
            exit: b.exit,
            duration_ms: b.duration_ms,
            // 正在跑的不给：点 ↻ 会把命令打进正在跑的程序。
            actions: (b.hovered || b.current) && b.state != BlockState::Running,
        })
        .collect()
}

/// 画面网格 `shown`（pane 自己的大小，不是窗口的）上第 (`y`, `x`) 格是不是某块头上的「↻ ⋯」。
/// 越出网格的行、列不算（窗口刚缩放、或 attach 的客户端定了 pane 大小时，两者会不一样）。
fn block_hit(
    shown: &RenderGrid,
    decor: &[berth_render::batch::BlockDecor],
    y: u16,
    x: u16,
) -> Option<BlockClick> {
    let cols = shown.cols;
    if y >= shown.rows || x >= cols {
        return None;
    }
    let d = decor
        .iter()
        .find(|d| d.actions && !d.continues && d.top == y)?;
    let len = berth_render::batch::block_label(d)?.chars().count() as u16;
    let from = cols.checked_sub(len + 1)?;
    let blank = (from..cols).all(|c| matches!(shown.cell(c, y).text(), "" | " "));
    blank.then(|| block_click(cols, len, x)).flatten()
}

/// 第 (`y`, `x`) 格是不是右下角的「回到底部」（两格宽）。
fn jump_hit(grid: (u16, u16), y: u16, x: u16) -> bool {
    berth_render::batch::jump_cells(grid.0, grid.1)
        .is_some_and(|(jx, jy)| y == jy && (x == jx || x == jx + 1))
}

/// 现代输入框该不该开着：shell 在等输入；或者翻上去看输出时，本来就开着的留着（照 Warp）。
fn composer_wanted(ready: bool, scrolled: bool, shown: bool) -> bool {
    ready || (scrolled && shown)
}

/// 小标签菜单：哪一栏、哪个 pane、每一项选了执行什么（`None` = 弹选文件夹框）。
type ChipChoices = (WindowId, String, Vec<Option<String>>);

/// 输入框小标签菜单的编号从这里起（和命令块菜单的分开）。
const CHIP_MENU: u32 = 20_000;

/// 命令面板的风格（名字、英文名）、主题名单，和列的时间。
type LookList = (Instant, Vec<(String, Option<String>)>, Vec<String>);

/// 一个 pane 没提交的改动：问的时间、问到的文件（还没问到 = None）。
type ChangeCache = (Instant, Option<Vec<berth_shell::nsh::ChangedFile>>);

/// 块头按钮吞掉一次按下之后：这次鼠标事件还交不交给选字（true = 吞掉），和吞的标记还在不在。
/// 新的一次左键按下总是作废旧标记（菜单弹出时松开被菜单吃掉，没清到）；标记在时左键的拖动、
/// 松开都吞掉，松开后标记清掉。
fn button_gate(marked: bool, kind: MouseKind, button: Option<MouseButton>) -> (bool, bool) {
    let left = button == Some(MouseButton::Left);
    match (marked, kind) {
        (_, MouseKind::Press) if left => (false, false),
        (true, MouseKind::Release) if left => (true, false),
        (true, _) if left => (true, true),
        (m, _) => (false, m),
    }
}

/// 在等输入的那一块（最后一个、没在跑、没退出码）从哪一行开始。
fn prompt_top(blocks: &[berth_ui_model::model::BlockSpan]) -> Option<u16> {
    use berth_ui_model::model::BlockState;
    blocks
        .last()
        .filter(|b| b.state != BlockState::Running && b.exit.is_none() && !b.continues)
        .map(|b| b.top)
}

/// 块头上点中了哪个：重跑、更多。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BlockClick {
    Rerun,
    Menu,
}

/// 标签（`len` 个字）画在 `cols` 列宽最右边时，第 `x` 列是不是 ↻ / ⋯。
fn block_click(cols: u16, len: u16, x: u16) -> Option<BlockClick> {
    let (rerun, menu) = berth_render::batch::block_actions_cols(cols, len)?;
    match x {
        x if x == rerun => Some(BlockClick::Rerun),
        x if x == menu => Some(BlockClick::Menu),
        _ => None,
    }
}

/// 菜单项的 SF Symbols 图标（macOS 系统应用的习惯：只给常用的几项）。
fn menu_symbol(action: ShortcutId) -> Option<&'static str> {
    Some(match action {
        a if a == SETTINGS => "gearshape",
        a if a == CHECK_UPDATE => "arrow.down.circle",
        a if a == PAIR_DEVICE => "qrcode",
        a if a == NEW_PANE => "plus",
        a if a == NEW_WINDOW => "macwindow.badge.plus",
        a if a == OPEN_FILE => "doc",
        a if a == SPLIT_RIGHT => "rectangle.split.2x1",
        a if a == SPLIT_DOWN => "rectangle.split.1x2",
        a if a == FIND => "magnifyingglass",
        a if a == COPY => "doc.on.doc",
        a if a == PASTE => "doc.on.clipboard",
        a if a == RENAME => "pencil",
        a if a == CLOSE_PANE || a == CLOSE_TAB => "xmark",
        a if a == MAXIMIZE => "arrow.up.left.and.arrow.down.right",
        a if a == COMMANDS => "command",
        a if a == REMOTE => "network",
        _ => return None,
    })
}

/// 系统菜单栏（工作区与标签页规格 5.9）。菜单项就是快捷键的动作，显示的键从快捷键表取（`[keys]` 改了跟着变）。
/// 键只在 macOS 的菜单上显示：别的平台菜单的加速键会和快捷键表各触发一次。
fn menu_specs(table: &ShortcutTable, mac: bool) -> Vec<berth_shell::nsh::menus::MenuSpec> {
    use berth_shell::nsh::menus::{MenuEntry as E, MenuSpec, Role, keystroke};
    let item = |label: &str, action: ShortcutId| E::Item {
        symbol: mac.then(|| menu_symbol(action)).flatten(),
        label: label.to_string(),
        action,
        keystroke: mac
            .then(|| table.chord_of(action).and_then(|c| keystroke(&c)))
            .flatten(),
    };
    let menu = |title: &str, items: Vec<E>| MenuSpec {
        title: title.to_string(),
        items,
    };
    let mut app = vec![
        E::Role(Role::About),
        E::Separator,
        item(tr!("设置…"), SETTINGS),
        item(tr!("检查更新…"), CHECK_UPDATE),
        item(tr!("配对新设备…"), PAIR_DEVICE),
    ];
    if mac {
        app.extend([
            E::Separator,
            E::Role(Role::Hide),
            E::Role(Role::HideOthers),
            E::Role(Role::ShowAll),
        ]);
    }
    app.extend([E::Separator, E::Role(Role::Quit)]);
    let mut view = vec![
        item(tr!("上一个标签"), PREV_TAB),
        item(tr!("下一个标签"), NEXT_TAB),
        E::Separator,
    ];
    view.extend((0..9).map(|i| item(&tr!("第 {n} 个标签", n = i + 1), TAB_N[i])));
    view.extend([
        E::Separator,
        item(tr!("放大字号"), ZOOMS[0].1),
        item(tr!("缩小字号"), ZOOMS[2].1),
        item(tr!("原始字号"), ZOOMS[3].1),
        E::Separator,
        item(tr!("放大这一栏"), MAXIMIZE),
        E::Role(Role::FullScreen),
    ]);
    vec![
        menu("Berth", app),
        menu(
            tr!("文件"),
            vec![
                item(tr!("新标签"), NEW_PANE),
                item(tr!("新窗口"), NEW_WINDOW),
                item(tr!("打开文件…"), OPEN_FILE),
                E::Separator,
                item(tr!("向右分屏"), SPLIT_RIGHT),
                item(tr!("向下分屏"), SPLIT_DOWN),
                item(tr!("收起这一栏"), COLLAPSE),
                E::Separator,
                item(tr!("关闭标签"), CLOSE_TAB),
                item(tr!("关闭 pane"), CLOSE_PANE),
                item(tr!("恢复刚关掉的"), UNDO_CLOSE),
            ],
        ),
        menu(
            tr!("编辑"),
            // 系统的编辑项（输入框里的 Cmd+C、V、X、A、Z 靠它们）；终端里的复制粘贴走快捷键表。
            vec![
                E::Role(Role::Undo),
                E::Role(Role::Redo),
                E::Separator,
                E::Role(Role::Cut),
                E::Role(Role::Copy),
                E::Role(Role::Paste),
                E::Role(Role::SelectAll),
                E::Separator,
                item(tr!("查找"), FIND),
                item(tr!("复制上一条命令的输出"), COPY_OUTPUT),
                E::Separator,
                item(tr!("命令…"), COMMANDS),
                item(tr!("看改动"), REVIEW_CHANGES),
                item(tr!("写一段长的再发给 agent"), COMPOSE),
                item(tr!("改名"), RENAME),
            ],
        ),
        menu(tr!("显示"), view),
        menu(
            tr!("窗口"),
            vec![E::Role(Role::Minimize), E::Role(Role::Zoom)],
        ),
    ]
}

/// 快捷键与菜单项：动作 `id` 作用在窗口（栏）`w` 上。
fn run_shortcut(a: &Rc<App>, id: ShortcutId, w: WindowId) {
    a.touch(w);
    if id == NEW_PANE {
        a.new_tab(w);
    } else if id == CLOSE_TAB {
        let win = a.window(w);
        let tab = a.tabs.borrow().current(win).map(|(_, t)| t.to_string());
        match tab {
            Some(tab) => a.close_tab(win, &tab),
            None => a.close_selected(w),
        }
    } else if id == OPEN_FILE {
        a.ask_open_file(w);
    } else if id == NEXT_TAB || id == PREV_TAB {
        a.step_tab(a.window(w), if id == NEXT_TAB { 1 } else { -1 });
    } else if let Some(i) = TAB_N.iter().position(|t| *t == id) {
        a.nth_tab(a.window(w), i);
    } else if id == CLOSE_PANE {
        a.close_selected(w);
    } else if id == NEW_WINDOW {
        a.new_window();
    } else if id == PASTE {
        a.paste(w, false);
    } else if let Some((_, _, by)) = ZOOMS.into_iter().find(|z| z.1 == id) {
        a.zoom(w, by);
    } else if id == REMOTE {
        let names = a
            .settings
            .borrow()
            .remotes()
            .into_iter()
            .map(|r| r.name)
            .collect();
        a.ask(w, Ask::Remote { names });
    } else if id == SETTINGS {
        a.open_prefs();
    } else if id == CHECK_UPDATE {
        a.update_step(w);
    } else if id == PAIR_DEVICE {
        a.pair_device(w);
    } else if id == RENAME {
        let model = a.model.borrow();
        let picked = model.selected(w).and_then(|id| {
            let p = model.panes().iter().find(|p| p.id == id)?;
            Some((p.id.clone(), p.given.clone()))
        });
        drop(model);
        if let Some((pane, current)) = picked {
            a.ask(w, Ask::Rename { pane, current });
        }
    } else if id == SPLIT_RIGHT {
        a.split(w, Axis::Horizontal, None);
    } else if id == SPLIT_DOWN {
        a.split(w, Axis::Vertical, None);
    } else if id == BOOKMARK {
        a.apply(Event::ToggleBookmark(w));
    } else if id == COLLAPSE {
        // 正在这个画布的按键回调里：下一轮再拆它。
        post_ui(Box::new(move || with_app(|a| a.close_view(w))));
    } else if let Some((_, _, side)) = SIDES.into_iter().find(|s| s.1 == id) {
        let next = a.splits.borrow().neighbor(w, side);
        if let Some(v) = next {
            a.focus_view(v);
        }
    } else if id == COMMANDS {
        let pane = a.model.borrow().selected(w).map(str::to_owned);
        let id = a.palettes.get() + 1;
        a.palettes.set(id);
        let palette = Palette::new(id, pane.unwrap_or_default());
        a.ask(w, Ask::Commands(Box::new(palette)));
        a.command_request(w, None);
    } else if id == MAXIMIZE {
        let win = a.window(w);
        let done = a.splits.borrow_mut().toggle_zoom(win);
        if done {
            a.rearranged(win);
        }
    } else if let Some((_, _, side)) = SWAPS.into_iter().find(|s| s.1 == id) {
        let done = a.splits.borrow_mut().swap(w, side);
        if done {
            a.rearranged(a.window(w));
        }
    } else if id == REVIEW_CHANGES {
        let pane = a.model.borrow().selected(w).map(str::to_owned);
        if let Some(pane) = pane {
            a.open_review(w, pane);
        }
    } else if id == HAND_OFF {
        let key = CommandKey::HandOff;
        a.apply(Event::Command { window: w, key });
    } else if id == COMPOSE {
        let pane = a.model.borrow().selected(w).map(str::to_owned);
        if let Some(pane) = pane {
            a.compose(w, berth_ui_model::compose::Input::Open(pane));
        }
    } else if id == UNDO_CLOSE {
        a.apply(Event::UndoClose(w));
    } else if id == FIND {
        a.apply(Event::FindOpen(w));
    } else if id == COPY {
        a.apply(Event::Copy(w));
    } else if id == COPY_OUTPUT {
        let key = CommandKey::CopyOutput;
        a.apply(Event::Command { window: w, key });
    } else if let Some((_, _, key)) = JUMPS.into_iter().find(|j| j.1 == id) {
        a.apply(Event::Command { window: w, key });
    } else if let Some((_, _, by)) = SCROLLS.into_iter().find(|s| s.1 == id) {
        a.apply(Event::Scroll { window: w, by });
    }
}

/// 全部外壳快捷键，与没能登记上的（冲突、这个平台不许用、`[keys]` 写错的）。
fn shortcuts(keys: &[(String, String)]) -> (ShortcutTable, Vec<String>) {
    let mut table = ShortcutTable::new(ShortcutStyle::current());
    let mut problems = Vec::new();
    let mut over: HashMap<ShortcutId, Chord> = HashMap::new();
    let mut skipped = Vec::new();
    for (action, text) in keys {
        // 以前叫 new_pane，现在是 new_tab。
        let action = if action == "new_pane" {
            "new_tab"
        } else {
            action.as_str()
        };
        let Some(id) = NAMED.iter().find(|(n, _)| *n == action).map(|(_, id)| *id) else {
            continue;
        };
        match parse_chord(text) {
            Ok(c) => {
                over.insert(id, c);
            }
            Err(why) => problems.push(format!("keys.{action}: {why}")),
        }
    }
    for (c, shift, id) in [
        ('t', false, NEW_PANE),
        ('w', false, CLOSE_TAB),
        ('n', false, NEW_WINDOW),
        ('v', false, PASTE),
        ('c', false, COPY),
        ('f', false, FIND),
    ]
    .into_iter()
    .chain(ZOOMS.map(|(c, id, _)| (c, false, id)))
    {
        if let Err(e) = insert(&mut table, &over, &mut skipped, chord(c, shift), id) {
            problems.push(format!("{c}: {e}"));
        }
    }
    if ShortcutStyle::current() == ShortcutStyle::MacCmd {
        // 「Cmd 加」多半是按着 Shift 按的。
        if let Err(e) = insert(
            &mut table,
            &over,
            &mut skipped,
            chord('=', true),
            ZOOMS[0].1,
        ) {
            problems.push(format!("+: {e}"));
        }
        for (code, id, _) in SCROLLS {
            let mods = chord('v', false).mods;
            if let Err(e) = insert(&mut table, &over, &mut skipped, Chord { code, mods }, id) {
                problems.push(format!("{code:?}: {e}"));
            }
        }
    }
    // Ctrl+Shift+C 已经是复制选区、Ctrl+Shift+T 是新建、Ctrl+Shift+O 是开文件：别的平台用 Y、Z。
    let (output, undo) = match ShortcutStyle::current() {
        ShortcutStyle::MacCmd => (chord('c', true), chord('t', true)),
        ShortcutStyle::CtrlShift => (chord('y', true), chord('z', true)),
    };
    // 关 pane：macOS Cmd+Shift+W；别的平台 Ctrl+Shift+W 是关标签，关 pane 用 Ctrl+Shift+K。
    // 切标签：macOS Cmd+Shift+] / [、Cmd+1…9；别的平台 Ctrl+Shift+PageDown / PageUp、Ctrl+Shift+1…9。
    let (close_pane, next, prev) = match ShortcutStyle::current() {
        ShortcutStyle::MacCmd => (chord('w', true), chord(']', true), chord('[', true)),
        ShortcutStyle::CtrlShift => {
            let m = chord('w', true).mods;
            (
                chord('k', true),
                Chord {
                    code: KeyCode::PageDown,
                    mods: m,
                },
                Chord {
                    code: KeyCode::PageUp,
                    mods: m,
                },
            )
        }
    };
    // 别的平台也是 Ctrl+Shift 加数字：快捷键表只收带 Ctrl+Shift 的，单按 Alt 的留给终端。
    let digit = |d: char| chord(d, false);
    for (c, id) in [
        (close_pane, CLOSE_PANE),
        (next, NEXT_TAB),
        (prev, PREV_TAB),
        (chord('o', false), OPEN_FILE),
    ]
    .into_iter()
    .chain(('1'..='9').zip(TAB_N).map(|(d, id)| (digit(d), id)))
    {
        if let Err(e) = insert(&mut table, &over, &mut skipped, c, id) {
            problems.push(format!("{c:?}: {e}"));
        }
    }
    // Ctrl+Shift+D 已经是向右分：别的平台向下分用 S。
    let split_down = match ShortcutStyle::current() {
        ShortcutStyle::MacCmd => chord('d', true),
        ShortcutStyle::CtrlShift => chord('s', true),
    };
    let mods = output.mods;
    for (chord, id) in JUMPS
        .map(|(code, id, _)| (Chord { code, mods }, id))
        .into_iter()
        .chain([
            (output, COPY_OUTPUT),
            (undo, UNDO_CLOSE),
            (chord('e', true), COMPOSE),
            (chord('a', true), HAND_OFF),
            (chord('g', true), REVIEW_CHANGES),
            (chord('r', true), REMOTE),
            (chord('l', true), RENAME),
            (chord('d', false), SPLIT_RIGHT),
            (split_down, SPLIT_DOWN),
            (chord('x', true), COLLAPSE),
            (chord('b', false), BOOKMARK),
            (chord('p', true), COMMANDS),
            (chord(',', false), SETTINGS),
            (
                Chord {
                    code: KeyCode::Enter,
                    mods,
                },
                MAXIMIZE,
            ),
        ])
        .chain(
            SWAPS
                .into_iter()
                .filter(|_| ShortcutStyle::current() == ShortcutStyle::MacCmd)
                .map(|(code, id, _)| {
                    let mods = Mods { alt: true, ..mods };
                    (Chord { code, mods }, id)
                }),
        )
        .chain(SIDES.map(|(code, id, _)| {
            // Cmd+Option / Ctrl+Shift+Alt。
            let mods = Mods {
                alt: true,
                ..chord('d', false).mods
            };
            (Chord { code, mods }, id)
        }))
    {
        if let Err(e) = insert(&mut table, &over, &mut skipped, chord, id) {
            problems.push(format!("{chord:?}: {e}"));
        }
    }
    // 按固定的顺序登记改过的：两个动作写了同一个组合键时，每次都是前面那个赢。
    for (name, id) in NAMED {
        let Some(c) = over.get(&id) else {
            continue;
        };
        if let Err(e) = table.insert(*c, id) {
            problems.push(format!("keys.{name}: {e}"));
            // 登记不上：用回默认的，别让这个动作一个键也没有。
            for (c, _) in skipped.iter().filter(|(_, x)| *x == id) {
                if let Err(e) = table.insert(*c, id) {
                    problems.push(format!("{name}: {e}"));
                }
            }
        }
    }
    table.once(MAXIMIZE);
    (table, problems)
}

/// `berth_shell::nsh::run` 的 setup：在 UI 线程上建 GPU、画布、快捷键与侧栏，开始连接 daemon。
pub fn setup(shell: &NshShellHost) {
    let gpu = match GpuContext::new(&GpuOptions::platform_default()) {
        Ok(gpu) => Rc::new(gpu),
        Err(e) => return fail("GPU", &e),
    };
    let gpu_line = format!(
        "gpu {:?} {} software={}",
        gpu.info.backend, gpu.info.name, gpu.info.software
    );
    // 冒烟在标准输出里认这一行；日志里也记一份给 `berth doctor`。
    println!("berth: {gpu_line}");
    log::info!("{gpu_line}");
    // 字体在这里先试一次：失败就在侧栏写明，不开窗口。
    if let Err(e) = new_renderer(&gpu) {
        return fail("fonts", &e);
    }
    let paths = Paths::from_env();
    let mut settings = Settings::new(berth_client::config::default_path());
    settings.reload();
    berth_shell::nsh::set_config_warnings(settings.warnings.len());
    // 升级到有主题的版本后说一次（第一次用 Berth 的有欢迎弹层，不说）。冒烟不说。
    if !std::env::args().any(|a| a == "--smoke") && settings.problem.is_empty() {
        let marker = paths.data_dir.join("appearance-noticed");
        if !marker.exists() {
            if crate::welcome::marker(&paths.data_dir).exists() {
                set_status(tr!("界面换了新主题，可在设置 → 外观里换"));
            }
            let _ = std::fs::create_dir_all(&paths.data_dir);
            let _ = std::fs::write(&marker, "");
        }
    }
    // 上次点出来的小状态：改过的行颜色、收起了侧栏的窗口。
    let ui = crate::ui_state::load(&paths.data_dir.join("ui-state.toml"));
    sidebar::load_row_colors(ui.row_colors);
    if let Some(w) = ui.rail_width {
        berth_shell::nsh::set_rail_width(w as f32);
    }
    let rail_width = Cell::new(ui.rail_width);
    let palette_recent = RefCell::new(ui.palette_recent);
    let app = Rc::new(App {
        shell: shell.clone(),
        paths,
        model: RefCell::new({
            // 窗口画默认色用的主题：订阅时告诉 daemon，程序查询颜色时答的就是用户看到的。
            let mut model = AppModel::new();
            model.set_primary(cfg!(target_os = "linux"));
            settings.apply(&mut model);
            model
        }),
        settings: RefCell::new(settings),
        link: RefCell::new(None),
        generation: Cell::new(0),
        snapshot: RefCell::new(None),
        splits: RefCell::new(Splits::default()),
        restored: Cell::new(false),
        tabs: RefCell::new(Default::default()),
        tab_kept: RefCell::new(HashMap::new()),
        relayout: RefCell::new(Default::default()),
        new_tab: RefCell::new(Default::default()),
        pending_review: RefCell::new(HashMap::new()),
        review_select: RefCell::new(HashMap::new()),
        pending_file: RefCell::new(HashMap::new()),
        file_shown: RefCell::new(HashMap::new()),
        windows_kept: RefCell::new(Vec::new()),
        layout_moves: RefCell::new(HashMap::new()),
        prefs: Cell::new(None),
        menus: RefCell::new((Vec::new(), Vec::new())),
        sheets: RefCell::new(HashMap::new()),
        next_sheet: Cell::new(0),
        blurring: RefCell::new(None),
        washing: RefCell::new(None),
        blink_off: Cell::new(false),
        blink_running: Cell::new(false),
        last_key: Cell::new(None),
        canvases: RefCell::new(HashMap::new()),
        inbox_open: RefCell::new(std::collections::HashSet::new()),
        reviews: RefCell::new(HashMap::new()),
        smoke_review_seen: Cell::new(false),
        smoke_image_started: Cell::new(false),
        smoke_step: Cell::new((0, 0)),
        smoke_tick: Cell::new(false),
        asks: RefCell::new(HashMap::new()),
        composes: RefCell::new(HashMap::new()),
        shells: RefCell::new(HashMap::new()),
        // 只认主窗口的（别的窗口重启后编号会变）。
        sidebar_hidden: RefCell::new(
            ui.sidebar_hidden
                .into_iter()
                .filter(|w| *w == MAIN)
                .collect(),
        ),
        runs: RefCell::new(HashMap::new()),
        shelf_dismissed: RefCell::new(HashMap::new()),
        change_counts: RefCell::new(HashMap::new()),
        review_focus: RefCell::new(HashMap::new()),
        look_list: RefCell::new(None),
        chip_choices: RefCell::new(None),
        rail_open: RefCell::new(HashMap::new()),
        rail_show_ignored: RefCell::new(HashSet::new()),
        rail_width,
        palette_recent,
        shell_ready: RefCell::new(HashMap::new()),
        form_shown: RefCell::new(HashMap::new()),
        find_typed: Cell::new(0),
        restore_asked: RefCell::new(Default::default()),
        images: RefCell::new(ImageLoader::default()),
        textures: RefCell::new(ImageTextures::new(IMAGE_TEXTURES)),
        wtui: RefCell::new(HashMap::new()),
        smoke_tree_seen: Cell::new(false),
        current: Cell::new(MAIN),
        away: Cell::new(false),
        palettes: Cell::new(0),
        update: RefCell::new(None),
        hosts: RefCell::new(Default::default()),
        watched: RefCell::new(Vec::new()),
        appearance_gen: Cell::new(0),
        menu_target: Cell::new(None),
        auto_update: RefCell::new(AutoUpdate::Idle),
        gpu: gpu.clone(),
        smoke: std::env::args().any(|a| a == "--smoke"),
        smoke_created: Cell::new(false),
        welcome_asked: Cell::new(false),
        shutting_down: Cell::new(false),
        chats: RefCell::new(Default::default()),
        resolved: RefCell::new(HashSet::new()),
        local_names: RefCell::new(HashSet::new()),
        last_error: RefCell::new(String::new()),
        remote: remote_arg().map(|name| RemoteTarget { name }),
        forwards: RefCell::new(crate::forward::Forwards::default()),
    });
    APP.with(|a| *a.0.borrow_mut() = Some(app.clone()));

    let keys = app.settings.borrow().config().keys;
    let (table, problems) = shortcuts(&keys);
    for p in &problems {
        eprintln!("berth: shortcut {p}");
    }
    // 用户自己写的 [keys] 有问题：状态行说一声（默认的快捷键登记不上只记日志）。
    if let Some(p) = problems.iter().find(|p| p.starts_with("keys.")) {
        set_status(&tr!("快捷键：{p}", p = p));
    }
    shell.register_shortcuts(&table);
    let full = menu_specs(&table, cfg!(target_os = "macos"));
    berth_shell::nsh::menus::set_menus(full.clone());
    // 录快捷键时换上不带快捷键的那份（菜单不占键，按下的才到得了录制框）。
    *app.menus.borrow_mut() = (full, menu_specs(&table, false));
    // 快捷键作用在最近获得焦点的窗口上。
    shell.set_shortcut_handler(Box::new(|id, s| {
        // 按下快捷键时有焦点的画布所在的窗口。
        with_app(|a| run_shortcut(a, id, u64::from(s.0)));
    }));
    // 菜单栏：同一个入口，作用在最近用过的窗口上。
    berth_shell::nsh::menus::set_menu_handler(Box::new(|id| {
        post_ui(Box::new(move || {
            with_app(|a| {
                // 设置窗口在前面：「关闭」关的是它（不是主窗口里的终端标签）；别的动作照旧作用在最近用过的那一栏。
                if let Some(pw) = a.prefs.get().filter(|_| berth_shell::nsh::prefs_focused())
                    && (id == CLOSE_TAB || id == CLOSE_PANE)
                {
                    a.answer(pw, false);
                    return;
                }
                // 有焦点的窗口里正在用的那一栏；没有（焦点在别处）才用最近用过的。
                let target = berth_shell::nsh::focused_window()
                    .map(window_of)
                    .filter(|win| a.splits.borrow().windows().contains(win))
                    .map_or(a.current.get(), |win| a.active(win));
                run_shortcut(a, id, target)
            });
        }));
    }));
    // 系统的强调色、深浅变了：用「系统」主题时跟着换（原生风格 spec §2）。
    berth_shell::nsh::set_system_look_handler(Box::new(|accent, dark| {
        post_ui(Box::new(move || {
            with_app(|a| {
                let look = berth_theme::SystemLook {
                    accent: accent.map(berth_theme::Rgba::rgb),
                    dark,
                };
                let redraw = {
                    let mut s = a.settings.borrow_mut();
                    let redraw = s.set_system(look);
                    if redraw {
                        s.apply(&mut a.model.borrow_mut());
                    }
                    redraw
                };
                if redraw {
                    a.apply(Event::ThemeChanged);
                    a.redraw_all();
                }
            })
        }));
    }));
    // 点了系统通知：回到那个 pane（S2b）。
    berth_shell::nsh::set_notice_handler(Box::new(|id| {
        post_ui(Box::new(move || {
            with_app(|a| a.apply(Event::NoticePressed(id)));
        }));
    }));
    set_sidebar_handler(Box::new(|h, action| {
        post_ui(Box::new(move || {
            with_app(|a| a.on_sidebar(window_of(h), action));
        }));
    }));
    // 拖完了分隔条：记下各栏的尺寸，再分、收起、重建时照着来。
    berth_shell::nsh::set_resize_handler(std::sync::Arc::new(|h, path, sizes| {
        post_ui(Box::new(move || {
            with_app(|a| {
                let win = window_of(h);
                a.splits.borrow_mut().set_sizes(win, &path, &sizes);
                a.apply_layout(win);
                let v = a.active(win);
                if a.current.get() == v {
                    a.refocus_later(v);
                }
                a.update_sidebar();
            });
        }));
    }));
    set_window_closed_handler(Box::new(|h| {
        post_ui(Box::new(move || {
            with_app(|a| {
                // 审查窗口：丢掉它的模型（批注在 daemon 里）；否则是带画布的窗口。
                if a.reviews.borrow_mut().remove(&h.0).is_none() {
                    a.window_closed(window_of(h));
                }
            })
        }));
    }));
    set_review_handler(Box::new(|h, action| {
        post_ui(Box::new(move || {
            with_app(|a| match action {
                // 开成文件标签：不交给审查的模型。
                berth_shell::review_page::ReviewAction::OpenFile(rel) => {
                    a.open_review_file(h.0, &rel)
                }
                action => a.review_input(h.0, crate::review::to_input(action)),
            });
        }));
    }));

    app.open_canvas(MAIN, shell.main_window());
    #[cfg(target_os = "macos")]
    dock_icon(&app.settings.borrow().app_icon());
    app.connect();
    app.blur_backdrop();
    // 调试版：带着 BERTH_OPEN_SETTINGS 启动直接开设置窗口（截图核对用，发布版没有）。
    if cfg!(debug_assertions) && std::env::var_os("BERTH_OPEN_SETTINGS").is_some() {
        app.open_prefs();
    }
    if app.remote.is_none() {
        app.update_on_start();
        app.watch_hosts();
    }
    std::thread::spawn(|| {
        loop {
            // 先重读配置：关掉之后窗口可能一直没再得到焦点，不能照旧的去联网。
            post_ui(Box::new(|| {
                with_app(|a| {
                    let changed = a.settings.borrow().changed();
                    match changed {
                        true => a.refresh_settings(),
                        false => a.check_update(),
                    }
                })
            }));
            std::thread::sleep(std::time::Duration::from_secs(3600));
        }
    });
    // 别的平台还没有接：窗口有焦点就算在看。
    #[cfg(target_os = "macos")]
    std::thread::spawn(|| {
        loop {
            std::thread::sleep(std::time::Duration::from_secs(5));
            let idle = berth_host_macos::idle();
            post_ui(Box::new(move || with_app(|a| a.check_presence(idle))));
        }
    });
}

/// `[app] icon`：从 App 里带的几套里换程序坞图标（`Berth.app/Contents/Resources/icons/<名字>.png`）。
/// 不是从 App 里运行的（开发时直接跑）没有这些图，什么也不做。
#[cfg(target_os = "macos")]
fn dock_icon(name: &str) {
    if name.is_empty() {
        return;
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let png = exe
        .with_file_name("../Resources/icons")
        .join(format!("{name}.png"));
    if !berth_host_macos::set_dock_icon(&png) {
        log::info!("dock icon {name}: {} not found", png.display());
    }
}

/// 转发只监听 127.0.0.1：打开时也写 127.0.0.1，`localhost` 可能先解析到 ::1 上本机自己的服务。
const FORWARDED: &str = "127.0.0.1";

/// 在本机浏览器打开 `http://<host>:<port>/`。地址是我们自己拼的（只有端口号来自外面）：不用过链接判断。
fn open_port(w: WindowId, host: &'static str, port: u16) {
    let uri = format!("http://{host}:{port}/");
    post_ui(Box::new(move || {
        with_app(|a| a.shell.with_canvas(slot(w), |c| c.open_url(&uri)));
    }));
}

/// 远端没装 Berth、或版本对不上时的下一步（远端自动安装规格 2）。`ssh_remote`：连的是 `ssh` 配的远端时它的名字
/// （`command` 配的远端装不了，不提示）。
fn install_hint(ssh_remote: Option<&str>, error: &str) -> String {
    let lower = error.to_ascii_lowercase();
    let Some(name) = ssh_remote.map(sidebar::clean) else {
        return String::new();
    };
    if lower.contains("not found") {
        tr!(
            "。装同版本：在 Mac 上跑 berth remote install {name}",
            name = name
        )
    } else if lower.contains("refused") {
        // proxy 连的是远端已经在跑的 daemon：只装新的不够，旧 daemon 也要停掉。
        tr!(
            "。两边主版本要相同：在 Mac 上跑 berth remote install {name}，再在远端停掉旧的 daemon（berth daemon stop）",
            name = name
        )
    } else {
        String::new()
    }
}

#[cfg(test)]
mod tests {

    /// 判断点击用画面网格自己的大小（pane 的），不用窗口的：越界不读、不崩。
    #[test]
    fn block_hit_stays_inside_the_shown_grid() {
        let shown = crate::message::message_grid(20, 4, &[]);
        let d = berth_render::batch::BlockDecor {
            top: 3,
            end: 4,
            actions: true,
            ..Default::default()
        };
        // 标签 "↻ ⋯" 3 个字：20 列时从 16 起，↻ 在 16，⋯ 在 18。
        assert_eq!(
            super::block_hit(&shown, &[d], 3, 16),
            Some(super::BlockClick::Rerun)
        );
        // 窗口比 pane 宽：点在 pane 外面的列、行，不算也不崩。
        assert_eq!(super::block_hit(&shown, &[d], 3, 30), None);
        assert_eq!(super::block_hit(&shown, &[d], 9, 16), None);
    }

    /// 正在跑的块不给「↻ ⋯」：点了会把命令打进正在跑的程序。
    #[test]
    fn running_blocks_get_no_actions() {
        use berth_ui_model::model::{BlockSpan, BlockState};
        let span = |state| BlockSpan {
            top: 0,
            end: 2,
            state,
            continues: false,
            current: false,
            exit: None,
            duration_ms: None,
            hovered: true,
            agent: false,
        };
        let form = berth_theme::form::glass();
        assert!(!super::block_decor(&[span(BlockState::Running)], &form)[0].actions);
        assert!(super::block_decor(&[span(BlockState::Done)], &form)[0].actions);
    }

    /// 现代输入框开着时从哪一行起藏：最后一个在等输入（没在跑、没退出码）的块的顶上。
    #[test]
    fn prompt_rows_start_at_the_waiting_block() {
        use berth_ui_model::model::{BlockSpan, BlockState};
        let span = |top, state, exit| BlockSpan {
            top,
            end: top + 2,
            state,
            continues: false,
            current: false,
            exit,
            duration_ms: None,
            hovered: false,
            agent: false,
        };
        let done = span(0, BlockState::Done, Some(0));
        let waiting = span(4, BlockState::Done, None);
        assert_eq!(super::prompt_top(&[done, waiting]), Some(4));
        assert_eq!(super::prompt_top(&[done]), None);
        assert_eq!(
            super::prompt_top(&[span(4, BlockState::Running, None)]),
            None
        );
        // 等输入的块顶在视口上面（接着上面的）：不藏，免得整屏都藏掉。
        let mut cont = waiting;
        cont.continues = true;
        assert_eq!(super::prompt_top(&[done, cont]), None);
    }

    /// 翻上去看输出时，开着的输入框不收起（照 Warp）；本来没开的，翻上去也不打开。
    #[test]
    fn composer_stays_while_scrolled() {
        assert!(super::composer_wanted(true, false, false));
        assert!(super::composer_wanted(false, true, true));
        assert!(!super::composer_wanted(false, true, false));
        assert!(!super::composer_wanted(false, false, true));
    }

    /// 块按钮吞掉的按下：它的拖动、松开也吞掉；下一次按下照常（哪怕松开被菜单吃了）。
    #[test]
    fn button_press_is_swallowed_until_release() {
        use berth_shell::keys::{MouseButton as B, MouseKind};
        let l = Some(B::Left);
        assert_eq!(super::button_gate(true, MouseKind::Move, l), (true, true));
        assert_eq!(
            super::button_gate(true, MouseKind::Release, l),
            (true, false)
        );
        assert_eq!(
            super::button_gate(true, MouseKind::Press, l),
            (false, false)
        );
        assert_eq!(
            super::button_gate(false, MouseKind::Release, l),
            (false, false)
        );
        assert_eq!(
            super::button_gate(true, MouseKind::Press, Some(B::Right)),
            (false, true)
        );
    }

    #[test]
    fn jump_button_is_two_cells() {
        assert!(super::jump_hit((80, 24), 22, 76));
        assert!(super::jump_hit((80, 24), 22, 77));
        assert!(!super::jump_hit((80, 24), 22, 78));
        assert!(!super::jump_hit((80, 24), 21, 76));
    }

    #[test]
    fn click_outside_actions_is_ignored() {
        use super::BlockClick;
        assert_eq!(super::block_click(80, 8, 76), Some(BlockClick::Rerun));
        assert_eq!(super::block_click(80, 8, 78), Some(BlockClick::Menu));
        assert_eq!(super::block_click(80, 8, 40), None);
        assert_eq!(super::block_click(6, 8, 3), None);
    }

    #[test]
    fn landing_uses_rebound_key() {
        let mac = cfg!(target_os = "macos");
        let (table, _) = super::shortcuts(&[("new_pane".into(), "mod+shift+u".into())]);
        let rebound = super::landing_keys(&table, mac).0;
        let (table, _) = super::shortcuts(&[]);
        let (new, palette, settings) = super::landing_keys(&table, mac);
        if mac {
            assert_eq!(rebound, "⇧⌘U");
            assert_eq!(
                (new.as_str(), palette.as_str(), settings.as_str()),
                ("⌘T", "⇧⌘P", "⌘,")
            );
        } else {
            // 别的平台主修饰是 Ctrl：只看用的是改过的键。
            assert!(
                rebound.starts_with("Ctrl+") && rebound.ends_with("+U"),
                "{rebound}"
            );
            assert!(
                new.ends_with("+T") && palette.ends_with("+P"),
                "{new} {palette}"
            );
        }
    }
    use super::{dns_name, local_address, resolves_here};

    #[test]
    fn addresses_of_this_machine_are_told_apart() {
        for yes in [
            "http://localhost:5173/",
            "http://LOCALHOST/",
            "http://127.0.0.1:8000/x",
            "http://[::1]:3000/",
            "http://0.0.0.0:8080",
            "http://app.localhost/",
            "http://user@localhost:1/",
        ] {
            assert!(local_address(yes), "{yes}");
        }
        // 终审 I3：各种写法的本机地址，与远端的文件。
        for yes in [
            "http://localhost./",
            "http://2130706433/",
            "http://0x7f000001/",
            "http://0177.0.0.1/",
            "http://0/",
            "http://127.1/",
            "http://[::ffff:127.0.0.1]/",
            "http://[0:0:0:0:0:0:0:1]/",
            "file:///etc/hosts",
        ] {
            assert!(local_address(yes), "{yes}");
        }
        for no in [
            "https://github.com/o/r/pull/1",
            "http://devbox:8080/",
            "mailto:a@b",
            "http://localhost.example.com/",
        ] {
            assert!(!local_address(no), "{no}");
        }
    }

    /// 名字要查 DNS 才知道是不是本机（C4）：只挑出名字，字面地址不查。
    #[test]
    fn names_are_resolved_to_tell_this_machine_apart() {
        assert_eq!(dns_name("http://devbox:8080/x").as_deref(), Some("devbox"));
        assert_eq!(
            dns_name("https://Foo.nip.io./").as_deref(),
            Some("foo.nip.io")
        );
        assert_eq!(dns_name("http://127.0.0.1/"), None);
        assert_eq!(dns_name("http://[::1]/"), None);
        assert_eq!(dns_name("http://localhost/"), None);
        assert_eq!(dns_name("mailto:a@b"), None);
        // localhost 在 hosts 文件里（不用联网）：解析出来是本机。
        assert!(resolves_here("localhost"));
        assert!(!resolves_here("no-such-host.invalid"));
    }

    /// `[keys]`：改过的生效、默认的那个让出来；写错的、撞了的说出来。
    #[test]
    fn keys_can_be_changed() {
        use berth_shell::keys::{KeyCode, KeyInput};
        let press = |c: super::Chord| KeyInput {
            code: c.code,
            mods: c.mods,
            text: None,
            repeat: false,
            release: false,
        };
        let new = super::parse_chord("mod+shift+u").unwrap();
        // new_tab 与旧名字 new_pane 都认。
        let (t2, p2) = super::shortcuts(&[("new_tab".into(), "mod+shift+u".into())]);
        assert!(p2.is_empty(), "{p2:?}");
        let (table, problems) = super::shortcuts(&[("new_pane".into(), "mod+shift+u".into())]);
        assert_eq!(t2.lookup(&press(new)), table.lookup(&press(new)));
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(table.lookup(&press(new)), Some(super::NEW_PANE));
        // 原来的 mod+t 让出来了。
        let old = super::parse_chord("mod+t").unwrap();
        assert_eq!(table.lookup(&press(old)), None);
        assert_eq!(super::parse_chord("mod+f5").unwrap().code, KeyCode::F(5));
        assert!(super::parse_chord("mod+hyper+x").is_err());
        assert!(super::parse_chord("mod+").is_err());
        let (_, problems) = super::shortcuts(&[("copy".into(), "mod+wat".into())]);
        assert_eq!(problems.len(), 1, "{problems:?}");
        // 撞了别的快捷键（mod+f 是查找）：说出来，compose 用回默认的。
        let (table, problems) = super::shortcuts(&[("compose".into(), "mod+f".into())]);
        assert_eq!(problems.len(), 1, "{problems:?}");
        let compose = super::parse_chord("mod+shift+e").unwrap();
        assert_eq!(table.lookup(&press(compose)), Some(super::COMPOSE));
        // 两个写了同一个：前面那个（new_pane）赢，后面的用回默认。
        let (table, problems) = super::shortcuts(&[
            ("rename".into(), "mod+shift+j".into()),
            ("new_pane".into(), "mod+shift+j".into()),
        ]);
        assert_eq!(problems.len(), 1, "{problems:?}");
        let y = super::parse_chord("mod+shift+j").unwrap();
        assert_eq!(table.lookup(&press(y)), Some(super::NEW_PANE));
    }

    /// 登记不上的快捷键按了没有反应，只在启动时的错误输出里有一行：三个平台都要一个不差。
    #[test]
    fn every_shortcut_registers() {
        assert_eq!(super::shortcuts(&[]).1, Vec::<String>::new());
    }

    #[test]
    fn the_install_hint_only_follows_a_missing_or_mismatched_berth() {
        let hint = super::install_hint;
        assert!(
            hint(Some("dev"), "sh: 1: exec: berth: not found").contains("berth remote install dev")
        );
        assert!(
            hint(Some("dev"), "daemon refused the connection: major version")
                .contains("install dev")
        );
        assert_eq!(hint(Some("dev"), "Permission denied (publickey)."), "");
        assert!(
            hint(Some("dev"), "daemon refused the connection: major version")
                .contains("daemon stop")
        );
        assert_eq!(hint(None, "berth: not found"), "");
    }

    #[test]
    fn every_menu_item_has_a_shortcut_action() {
        use berth_shell::nsh::menus::MenuEntry;
        let (table, _) = super::shortcuts(&[]);
        let menus = super::menu_specs(&table, true);
        let items: Vec<_> = menus
            .iter()
            .flat_map(|m| &m.items)
            .filter_map(|e| match e {
                MenuEntry::Item {
                    action, keystroke, ..
                } => Some((*action, keystroke.clone())),
                _ => None,
            })
            .collect();
        assert!(items.len() > 20);
        // 每一项都有键（这个平台登记上了的动作）。
        for (action, key) in &items {
            assert!(
                key.is_some() == table.chord_of(*action).is_some(),
                "{action:?}"
            );
        }
        // 别的平台的菜单不显示键。
        let plain = super::menu_specs(&table, false);
        assert!(plain.iter().flat_map(|m| &m.items).all(|e| !matches!(
            e,
            MenuEntry::Item {
                keystroke: Some(_),
                ..
            }
        )));
    }

    #[test]
    fn keystrokes_follow_keys_table() {
        use berth_shell::nsh::menus::MenuEntry;
        let (table, _) = super::shortcuts(&[("new_tab".into(), "mod+shift+u".into())]);
        let menus = super::menu_specs(&table, true);
        let new_tab = menus.iter().flat_map(|m| &m.items).find_map(|e| match e {
            MenuEntry::Item {
                action, keystroke, ..
            } if *action == super::NEW_PANE => keystroke.clone(),
            _ => None,
        });
        let want = berth_shell::nsh::menus::keystroke(&super::parse_chord("mod+shift+u").unwrap());
        assert_eq!(new_tab, want);
        assert!(new_tab.unwrap().ends_with("+u"));
    }

    #[test]
    fn cursor_style_applies_with_blink() {
        use term_core::engine::CursorShape;
        let form = berth_theme::form::Form {
            cursor_style: berth_theme::form::CursorStyle::Bar,
            ..berth_theme::form::preset("flat").unwrap()
        };
        // 默认的方块（没设、DECSCUSR 0）：照外观的样式。
        assert_eq!(
            super::cursor_shape((CursorShape::Block, true), false, &form),
            CursorShape::Bar
        );
        assert_eq!(
            super::cursor_shape((CursorShape::Block, false), false, &form),
            CursorShape::Bar
        );
        // 程序明说了方块（vim 的普通模式 DECSCUSR 1、2）：照程序，不变竖线。
        assert_eq!(
            super::cursor_shape((CursorShape::Block, true), true, &form),
            CursorShape::Block
        );
        // 程序明说了别的形状：照程序。
        assert_eq!(
            super::cursor_shape((CursorShape::Underline, true), false, &form),
            CursorShape::Underline
        );
    }
}
