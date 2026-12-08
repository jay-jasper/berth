//! Berth 窗口（S1b 计划 3）：连 daemon，侧栏列出 pane，画布画选中 pane 的镜像。
//!
//! 线程：`AppModel`、画布、外壳都在 UI 线程。连接线程（`conn::spawn_connect`）把消息经
//! `post_ui` 送回来，按连接代次过滤后交给模型；模型吐出的效果在这里落地。

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use berth_client::client::apply_patch;
use berth_client::paths::Paths;
use berth_render::batch::PreeditOverlay;
use berth_render::gpu::{GpuContext, GpuError, GpuOptions};
use berth_render::renderer::{Renderer, RendererConfig};
use berth_render::sink::{FrameError, FrameSink, SkipReason};
use berth_session::latency::{ECHO_WINDOW, KeyToPresent, LatencyStats};
use berth_session::locate::default_shell;
use berth_shell::host::{CanvasHost, InputHandler, Preedit, ShellHost};
use berth_shell::keys::{Chord, KeyCode, KeyInput, Mods, ShortcutId, ShortcutStyle, ShortcutTable};
use berth_shell::layout::{Layout, LayoutTree};
use berth_shell::nsh::{
    NshShellHost, SidebarAction, post_ui, set_sidebar, set_sidebar_handler, set_status,
};
use berth_shell::types::{AccessibleSnapshot, RectPx, SlotId};
use berth_ui_model::model::{AppModel, ConnState, Effect, Event, ScreenFrameIn, WindowId};
use term_core::{Color, RenderCell, RenderGrid};
use term_proto::frame_msg::Frame;
use term_proto::msg::{ClosePane, CommandEnvelope, Snapshot, StopDaemon, command_envelope};

use crate::conn::{ConnMsg, Link, spawn_connect};
use crate::fonts::platform_fonts;
use crate::input::to_proto_key;
use crate::message::{message_grid, with_notice};
use crate::sidebar;
use crate::smoke;

/// S1b 计划 3 每个窗口一个画布；多窗口在计划 4。
const WIN: WindowId = 1;
const SLOT: SlotId = SlotId(1);
const NEW_PANE: ShortcutId = ShortcutId(1);
const CLOSE_PANE: ShortcutId = ShortcutId(2);
/// 每攒这么多个按键到上屏的样本打印一行。
const LATENCY_EVERY: usize = 50;
/// 过期画面（断线中）的前景色：暗灰。
const STALE_FG: Color = Color::Indexed(8);

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

/// 画布这一侧的状态（焦点、预编辑、延迟计时）。
struct CanvasState {
    focused: bool,
    preedit: Option<Preedit>,
    last_skip: Option<SkipReason>,
    grid_size: Option<(u16, u16)>,
    latency: KeyToPresent,
    stats: LatencyStats,
    since_report: usize,
    /// 分段计时：按键时刻与 UI 线程收到屏幕帧的时刻。
    stage: Option<(Instant, Option<Instant>)>,
    /// 按键 → 收到屏幕帧、收到 → 取到画布、取到 → 提交完成。
    stages: [LatencyStats; 3],
    ime_sent: Option<(RectPx, String)>,
}

pub struct App {
    shell: NshShellHost,
    paths: Paths,
    model: RefCell<AppModel>,
    link: RefCell<Option<Link>>,
    /// 当前连接的代次：其他代次的消息丢弃。
    generation: Cell<u64>,
    /// daemon 状态的完整镜像（重连时作为 resume 的基础）。
    snapshot: RefCell<Option<Snapshot>>,
    canvas: RefCell<CanvasState>,
    smoke: bool,
    smoke_created: Cell<bool>,
    /// 冒烟收尾中：daemon 是我们自己停的，不再重连（否则会把它重新拉起来，留下一个 daemon）。
    shutting_down: Cell<bool>,
    /// 上次显示的连接错误（同样的错误不重复刷新状态行）。
    last_error: RefCell<String>,
}

fn with_app(f: impl FnOnce(&Rc<App>)) {
    let app = APP.with(|a| a.borrow().clone());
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
    fn connect(self: &Rc<App>) {
        if self.shutting_down.get() {
            return;
        }
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        let base = self.snapshot.borrow().clone();
        spawn_connect(generation, self.paths.clone(), base, true, |g, msg| {
            post_ui(Box::new(move || with_app(|a| a.on_conn(g, msg))));
        });
    }

    fn on_conn(self: &Rc<App>, generation: u64, msg: ConnMsg) {
        if generation != self.generation.get() {
            return; // 旧连接的消息（`Connected` 带的写端随之丢弃，daemon 收到 Bye）
        }
        match msg {
            ConnMsg::Connected { snapshot, writer } => {
                if !self.last_error.borrow().is_empty() {
                    self.last_error.borrow_mut().clear();
                    set_status("");
                }
                *self.link.borrow_mut() = Some(Link::new(writer));
                *self.snapshot.borrow_mut() = Some(snapshot.clone());
                let empty = snapshot.panes.is_empty();
                self.apply(Event::Connected(snapshot));
                if self.smoke && empty && !self.smoke_created.replace(true) {
                    self.new_pane();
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
                self.apply(ev);
            }
            ConnMsg::Lost => self.lost(),
            ConnMsg::Failed(e) => {
                log::warn!("connect: {e}");
                if self.smoke {
                    eprintln!("berth: connect failed: {e}");
                }
                // 侧栏状态行写明原因（例如找不到 berthd），同样的错误不重复刷新（审查 I3）。
                if *self.last_error.borrow() != e {
                    set_status(&format!("连不上 daemon：{e}"));
                    *self.last_error.borrow_mut() = e;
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

    /// 连接断了（读到结尾或写失败）：作废这一代，交给模型排重连。
    fn lost(self: &Rc<App>) {
        *self.link.borrow_mut() = None;
        self.generation.set(self.generation.get() + 1);
        self.apply(Event::Disconnected);
    }

    fn screen_arrived(&self, frame: &ScreenFrameIn) {
        let pane = match frame {
            ScreenFrameIn::Snapshot(s) => &s.pane,
            ScreenFrameIn::Delta(d) => &d.pane,
        };
        if self.model.borrow().selected(WIN) != Some(pane.as_str()) {
            return;
        }
        let mut c = self.canvas.borrow_mut();
        c.latency.output_arrived();
        if let Some((_, got @ None)) = c.stage.as_mut() {
            *got = Some(Instant::now());
        }
    }

    /// 把一个事件交给模型，落地它的效果。
    fn apply(self: &Rc<App>, ev: Event) {
        let effects = self.model.borrow_mut().handle(ev);
        let mut lost = false;
        for fx in effects {
            match fx {
                Effect::Send(f) => {
                    let sent = self.link.borrow_mut().as_mut().is_some_and(|l| l.send(&f));
                    lost |= !sent && self.link.borrow().is_some();
                }
                // 画布可能正被借用（输入回调、画帧回调里调到这里）：下一轮再要一帧。
                Effect::RedrawCanvas(_) => {
                    post_ui(Box::new(|| with_app(|a| a.shell.redraw(SLOT))));
                }
                Effect::RedrawSidebar => self.update_sidebar(),
                Effect::Reconnect { .. } if self.shutting_down.get() => {}
                Effect::Reconnect { after } => {
                    std::thread::spawn(move || {
                        std::thread::sleep(after);
                        post_ui(Box::new(|| with_app(|a| a.connect())));
                    });
                }
            }
        }
        if lost {
            self.lost();
        }
    }

    fn update_sidebar(&self) {
        let model = self.model.borrow();
        set_sidebar(sidebar::rows(&model, WIN), sidebar::footer(model.conn()));
    }

    fn new_pane(self: &Rc<App>) {
        let argv = default_shell()
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let cwd = home().to_string_lossy().into_owned();
        self.apply(Event::NewPane {
            window: WIN,
            argv,
            cwd,
        });
    }

    fn close_selected(self: &Rc<App>) {
        let selected = self.model.borrow().selected(WIN).map(str::to_owned);
        if let Some(id) = selected {
            self.apply(Event::ClosePane(id));
        }
    }

    fn on_sidebar(self: &Rc<App>, action: SidebarAction) {
        match action {
            SidebarAction::Select(pane) => self.apply(Event::Select { window: WIN, pane }),
            SidebarAction::Close(pane) => self.apply(Event::ClosePane(pane)),
            SidebarAction::New => self.new_pane(),
        }
    }

    /// 冒烟结束：关掉所有 pane，等它们从列表里消失（daemon 的停止不会结束 pane），
    /// 再停掉 daemon（冒烟的 daemon 与持有进程不该留下）。
    fn smoke_cleanup(self: &Rc<App>) {
        self.shutting_down.set(true);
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

struct CanvasInput;

impl CanvasInput {
    fn pressed() {
        with_app(|a| {
            let mut c = a.canvas.borrow_mut();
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

impl InputHandler for CanvasInput {
    fn key(&mut self, key: &KeyInput) -> bool {
        let Some(k) = to_proto_key(key) else {
            return false;
        };
        CanvasInput::pressed();
        with_app(|a| {
            a.apply(Event::Key {
                window: WIN,
                key: k,
            })
        });
        false
    }

    fn text(&mut self, text: &str) -> bool {
        CanvasInput::pressed();
        let text = text.to_owned();
        with_app(|a| a.apply(Event::Text { window: WIN, text }));
        false
    }

    fn preedit(&mut self, p: Option<Preedit>) -> bool {
        let mut changed = false;
        with_app(|a| {
            let mut c = a.canvas.borrow_mut();
            changed = c.preedit != p;
            c.preedit = p;
        });
        changed
    }

    fn focus(&mut self, focused: bool) -> bool {
        with_app(|a| {
            a.canvas.borrow_mut().focused = focused;
            if focused {
                a.apply(Event::WindowFocused(WIN));
            }
        });
        true
    }
}

/// 画布像素尺寸为 0（窗口还没显示）时不改终端尺寸。
pub fn terminal_size(size_px: (u32, u32), grid: (u16, u16)) -> Option<(u16, u16)> {
    (size_px.0 > 0 && size_px.1 > 0).then_some(grid)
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

fn new_pane_hint() -> &'static str {
    match ShortcutStyle::current() {
        ShortcutStyle::MacCmd => "没有 pane。按 Cmd+T 新建",
        ShortcutStyle::CtrlShift => "没有 pane。按 Ctrl+Shift+T 新建",
    }
}

/// 这一帧要画的网格，以及它是否来自 pane 的镜像（冒烟用）。
fn frame_grid(app: &App, cols: u16, rows: u16) -> (RenderGrid, bool) {
    let model = app.model.borrow();
    if let Some(g) = model.grid(WIN) {
        let mut g = g.clone();
        let stale = model.is_stale(WIN);
        if stale {
            dim(&mut g);
        }
        // 断线中：旧画面调暗，底行写明在重连（审查 I2）。
        if model.conn() != ConnState::Connected {
            with_notice(&mut g, "daemon 已断开，正在重连…");
        }
        return (g, !stale);
    }
    let grid = match model.conn() {
        ConnState::Disconnected => message_grid(cols, rows, &["daemon 已断开，正在重连…"]),
        ConnState::Connecting => message_grid(cols, rows, &["正在连接 daemon…"]),
        ConnState::Connected if model.panes().is_empty() => {
            message_grid(cols, rows, &[new_pane_hint()])
        }
        ConnState::Connected => message_grid(cols, rows, &[]),
    };
    (grid, false)
}

fn draw(gpu: &GpuContext, renderer: &RefCell<Renderer>, sink: &mut dyn FrameSink) {
    with_app(|app| draw_app(app, gpu, renderer, sink));
}

fn draw_app(
    app: &Rc<App>,
    gpu: &GpuContext,
    renderer: &RefCell<Renderer>,
    sink: &mut dyn FrameSink,
) {
    let (size, scale) = sink.target_size();
    let mut renderer = renderer.borrow_mut();
    if let Err(e) = renderer.set_scale(scale) {
        eprintln!("berth: font at scale {scale}: {e}");
    }
    let grid_size = renderer.grid_size(size);
    if let Some((cols, rows)) = terminal_size(size, grid_size) {
        let changed = app.canvas.borrow().grid_size != Some((cols, rows));
        if changed {
            app.canvas.borrow_mut().grid_size = Some((cols, rows));
            app.apply(Event::CanvasResized {
                window: WIN,
                cols,
                rows,
            });
        }
    }
    let before_acquire = Instant::now();
    let frame = match sink.acquire(size, scale) {
        Ok(frame) => frame,
        Err(FrameError::Skipped(reason)) => {
            let mut c = app.canvas.borrow_mut();
            if c.last_skip != Some(reason) {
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
    let (mut grid, from_pane) = frame_grid(app, grid_size.0, grid_size.1);
    let mut c = app.canvas.borrow_mut();
    let c = &mut *c;
    let cursor = grid.cursor;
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
    let cmd = renderer.render_with(&grid, overlay.as_ref(), &frame);
    gpu.queue.submit([cmd]);
    sink.present(frame);
    c.last_skip = None;
    if from_pane && app.smoke {
        smoke::presented(SLOT);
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
                    a.shell.with_canvas(SLOT, |canvas| {
                        canvas.set_ime_cursor_rect(ime.0);
                        canvas.set_accessible_text(AccessibleSnapshot { line: ime.1 });
                    });
                });
            }));
        }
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

fn fail(what: &str, e: &dyn std::fmt::Display) {
    eprintln!("berth: {what}: {e}");
    set_status(&format!("{what}: {e}"));
}

/// `berth_shell::nsh::run` 的 setup：在 UI 线程上建 GPU、画布、快捷键与侧栏，开始连接 daemon。
pub fn setup(shell: &NshShellHost) {
    let gpu = match GpuContext::new(&GpuOptions::platform_default()) {
        Ok(gpu) => Rc::new(gpu),
        Err(e) => return fail("GPU", &e),
    };
    println!(
        "berth: gpu {:?} {} software={}",
        gpu.info.backend, gpu.info.name, gpu.info.software
    );
    let renderer = match platform_fonts().and_then(|(fonts, families)| {
        Renderer::new(
            gpu.clone(),
            fonts,
            RendererConfig::with_families(families),
            1.0,
        )
    }) {
        Ok(r) => Rc::new(RefCell::new(r)),
        Err(e) => return fail("fonts", &e),
    };
    let paths = Paths::from_env();
    let app = Rc::new(App {
        shell: shell.clone(),
        paths,
        model: RefCell::new(AppModel::new()),
        link: RefCell::new(None),
        generation: Cell::new(0),
        snapshot: RefCell::new(None),
        canvas: RefCell::new(CanvasState {
            focused: false,
            preedit: None,
            last_skip: None,
            grid_size: None,
            latency: KeyToPresent::new(),
            stats: LatencyStats::new(1000),
            since_report: 0,
            stage: None,
            stages: std::array::from_fn(|_| LatencyStats::new(1000)),
            ime_sent: None,
        }),
        smoke: std::env::args().any(|a| a == "--smoke"),
        smoke_created: Cell::new(false),
        shutting_down: Cell::new(false),
        last_error: RefCell::new(String::new()),
    });
    APP.with(|a| *a.borrow_mut() = Some(app.clone()));

    let w = shell.main_window();
    let mut canvas = match new_canvas(gpu.clone()) {
        Ok(c) => c,
        Err(e) => return fail("canvas", &e),
    };
    canvas.set_input_handler(Box::new(CanvasInput));
    let (g, r) = (gpu.clone(), renderer.clone());
    canvas
        .frame_sink()
        .request_redraw_callback(Box::new(move |sink, _timing| draw(&g, &r, sink)));
    shell.mount_canvas(w, SLOT, canvas);

    let mut table = ShortcutTable::new(ShortcutStyle::current());
    for (c, shift, id) in [('t', false, NEW_PANE), ('w', true, CLOSE_PANE)] {
        if let Err(e) = table.insert(chord(c, shift), id) {
            eprintln!("berth: shortcut {c}: {e}");
        }
    }
    shell.register_shortcuts(&table);
    shell.set_shortcut_handler(Box::new(|id| {
        with_app(|a| {
            if id == NEW_PANE {
                a.new_pane();
            } else if id == CLOSE_PANE {
                a.close_selected();
            }
        });
    }));
    set_sidebar_handler(Box::new(|action| {
        post_ui(Box::new(move || with_app(|a| a.on_sidebar(action))));
    }));

    shell.apply_layout(
        w,
        &Layout {
            sidebar_pt: Some(220.0),
            tree: LayoutTree::Leaf(SLOT),
        },
    );
    app.apply(Event::WindowOpened {
        window: WIN,
        cols: 80,
        rows: 24,
    });
    app.update_sidebar();
    app.connect();
}
