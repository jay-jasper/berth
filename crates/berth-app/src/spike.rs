//! 两栏终端 spike（计划 4）：每栏一个 `berth_session::Session`（真 shell，经 berth-pty 持有进程），
//! 经共用的渲染器画出。外壳快捷键交换两栏、切换焦点。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use berth_render::batch::PreeditOverlay;
use berth_render::gpu::{GpuContext, GpuError, GpuOptions};
use berth_render::renderer::{Renderer, RendererConfig};
use berth_render::sink::{FrameError, FrameSink, SkipReason};
use berth_session::latency::{ECHO_WINDOW, KeyToPresent, LatencyStats};
use berth_session::locate::default_shell;
use berth_session::session::{Session, SessionConfig};
use berth_shell::host::{CanvasHost, InputHandler, Preedit, ShellHost};
use berth_shell::keys::{Chord, KeyCode, KeyInput, Mods, ShortcutId, ShortcutStyle, ShortcutTable};
use berth_shell::layout::Layout;
use berth_shell::nsh::{NshShellHost, post_ui, set_status};
use berth_shell::types::{AccessibleSnapshot, PaneId, RectPx, SlotId};
use term_core::RenderGrid;

use crate::fonts::platform_fonts;
use crate::input::to_term_key;
use crate::smoke;

const SWAP: ShortcutId = ShortcutId(1);
const FOCUS_OTHER: ShortcutId = ShortcutId(2);
/// 每攒这么多个按键到上屏的样本打印一行。
const LATENCY_EVERY: usize = 50;
/// 重启 shell 时等上一个持有进程退出（它发完 Exited 就结束）的最长时间。
const RESTART_WAIT: Duration = Duration::from_secs(2);

thread_local! {
    static PANES: RefCell<HashMap<u32, Rc<RefCell<Pane>>>> = RefCell::new(HashMap::new());
    static SHELL: RefCell<Option<NshShellHost>> = const { RefCell::new(None) };
    /// 重连上的 slot（侧栏只有一行状态，所以合在一起显示）。
    static RECONNECTED: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
}

struct Pane {
    slot: SlotId,
    id: String,
    session: Option<Session>,
    focused: bool,
    last_skip: Option<SkipReason>,
    preedit: Option<Preedit>,
    latency: KeyToPresent,
    stats: LatencyStats,
    since_report: usize,
    /// 分段计时（诊断 p99）：按键时刻与 UI 线程收到输出的时刻。
    stage: Option<(Instant, Option<Instant>)>,
    /// 按键 → UI 线程收到输出、收到 → 取到画布、取到 → 提交完成。
    stages: [LatencyStats; 3],
    /// 上次交给画布的光标矩形与当前行（只在变化时再交）。
    ime_sent: Option<(RectPx, String)>,
}

fn session_config(id: &str, size: (u16, u16)) -> SessionConfig {
    let cwd = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    SessionConfig {
        id: id.to_owned(),
        argv: default_shell(),
        cwd,
        cols: size.0,
        rows: size.1,
    }
}

fn argv_text(argv: &[OsString]) -> String {
    argv.iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

impl Pane {
    /// 打开（或重连）会话。`fresh`：要一个新 shell——遇到还没退出完的旧持有进程就等它结束。
    fn open(&mut self, size: (u16, u16), fresh: bool) {
        let cfg = session_config(&self.id, size);
        let slot = self.slot;
        let deadline = Instant::now() + RESTART_WAIT;
        loop {
            let notify = Box::new(move || post_ui(Box::new(move || pump(slot))));
            match Session::open(&cfg, notify) {
                Ok(session) if fresh && session.reconnected() && Instant::now() < deadline => {
                    drop(session);
                    std::thread::sleep(Duration::from_millis(50));
                }
                Ok(session) => {
                    if session.reconnected() {
                        let slots = RECONNECTED.with(|r| {
                            let mut r = r.borrow_mut();
                            if !r.contains(&slot.0) {
                                r.push(slot.0);
                            }
                            r.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")
                        });
                        set_status(&format!("reconnected: slot {slots}"));
                    }
                    println!(
                        "berth: session slot={} {} reconnected={}",
                        slot.0,
                        argv_text(&cfg.argv),
                        session.reconnected()
                    );
                    self.session = Some(session);
                    return;
                }
                Err(e) => {
                    let msg = format!("slot {}: {e}", slot.0);
                    eprintln!("berth: {msg}");
                    set_status(&msg);
                    self.session = None;
                    return;
                }
            }
        }
    }

    /// 没有会话、shell 已退出或连接已断：按回车重启。
    fn exited(&self) -> bool {
        self.session.as_ref().is_none_or(Session::is_dead)
    }
}

/// UI 线程：取出该栏会话攒下的事件；有变化就要一帧。
fn pump(slot: SlotId) {
    let Some(pane) = PANES.with(|p| p.borrow().get(&slot.0).cloned()) else {
        return;
    };
    let changed = {
        let mut pane = pane.borrow_mut();
        let changed = pane.session.as_mut().is_some_and(Session::pump);
        if changed {
            pane.latency.output_arrived();
            if let Some((_, got @ None)) = pane.stage.as_mut() {
                *got = Some(Instant::now());
            }
        }
        changed
    };
    if changed {
        SHELL.with(|s| {
            if let Some(shell) = s.borrow().as_ref() {
                shell.redraw(slot);
            }
        });
    }
}

/// 结束全部 shell（冒烟结束时用：冒烟开的持有进程不该留下来）。
pub fn shutdown_sessions() {
    PANES.with(|p| {
        for pane in p.borrow().values() {
            if let Some(session) = pane.borrow_mut().session.as_mut() {
                session.shutdown();
            }
        }
    });
}

struct PaneInput(Rc<RefCell<Pane>>);

impl InputHandler for PaneInput {
    fn key(&mut self, key: &KeyInput) -> bool {
        let mut pane = self.0.borrow_mut();
        let Some(ev) = to_term_key(key) else {
            return false;
        };
        if pane.exited() {
            if key.code == KeyCode::Enter {
                let size = pane
                    .session
                    .as_ref()
                    .map_or((80, 24), |s| term_core::TermEngine::size(s.terminal()));
                pane.session = None;
                pane.open(size, true);
                return true;
            }
            return false;
        }
        let now = Instant::now();
        pane.latency.pressed(now);
        if pane
            .stage
            .is_none_or(|(key, _)| now.saturating_duration_since(key) > ECHO_WINDOW)
        {
            pane.stage = Some((now, None));
        }
        if let Some(session) = pane.session.as_mut() {
            session.key(&ev);
        }
        false
    }

    fn text(&mut self, text: &str) -> bool {
        let mut pane = self.0.borrow_mut();
        if pane.exited() {
            return false;
        }
        let now = Instant::now();
        pane.latency.pressed(now);
        if pane
            .stage
            .is_none_or(|(key, _)| now.saturating_duration_since(key) > ECHO_WINDOW)
        {
            pane.stage = Some((now, None));
        }
        if let Some(session) = pane.session.as_mut() {
            session.text(text);
        }
        false
    }

    fn preedit(&mut self, p: Option<Preedit>) -> bool {
        let mut pane = self.0.borrow_mut();
        if pane.preedit == p {
            return false;
        }
        pane.preedit = p;
        true
    }

    fn focus(&mut self, focused: bool) -> bool {
        let mut pane = self.0.borrow_mut();
        println!("berth: focus slot={} {focused}", pane.slot.0);
        pane.focused = focused;
        true
    }
}

/// 画布像素尺寸为 0（窗口还没显示、分屏被拖到最小）时不改终端尺寸，否则内容会被截成 1×1。
pub fn terminal_size(size_px: (u32, u32), grid: (u16, u16)) -> Option<(u16, u16)> {
    (size_px.0 > 0 && size_px.1 > 0).then_some(grid)
}

/// 光标所在行的文本（无障碍读出用）。
fn line_text(grid: &RenderGrid, y: u16) -> String {
    (0..grid.cols)
        .map(|x| grid.cell(x, y).text())
        .collect::<String>()
        .trim_end()
        .to_owned()
}

fn draw(
    gpu: &GpuContext,
    renderer: &RefCell<Renderer>,
    pane: &RefCell<Pane>,
    sink: &mut dyn FrameSink,
) {
    let (size, scale) = sink.target_size();
    let mut renderer = renderer.borrow_mut();
    let mut pane = pane.borrow_mut();
    let pane = &mut *pane;
    if let Err(e) = renderer.set_scale(scale) {
        eprintln!("berth: font at scale {scale}: {e}");
    }
    if let Some((cols, rows)) = terminal_size(size, renderer.grid_size(size))
        && let Some(session) = pane.session.as_mut()
    {
        session.resize(cols, rows);
    }
    let Some(session) = pane.session.as_ref() else {
        // 打开失败：只画背景。
        if let Ok(frame) = sink.acquire(size, scale) {
            let empty = RenderGrid {
                cols: 0,
                rows: 0,
                cells: Vec::new(),
                cursor: None,
            };
            gpu.queue.submit([renderer.render(&empty, &frame)]);
            sink.present(frame);
            smoke::presented(pane.slot);
        }
        return;
    };
    let before_acquire = Instant::now();
    match sink.acquire(size, scale) {
        Ok(frame) => {
            let acquired = Instant::now();
            let mut grid = term_core::TermEngine::snapshot(session.terminal());
            let cursor = grid.cursor;
            if !pane.focused {
                grid.cursor = None;
            }
            let overlay = match (&pane.preedit, cursor) {
                (Some(p), Some((x, y))) if pane.focused => Some(PreeditOverlay {
                    x,
                    y,
                    text: p.text.clone(),
                }),
                _ => None,
            };
            let cmd = renderer.render_with(&grid, overlay.as_ref(), &frame);
            gpu.queue.submit([cmd]);
            sink.present(frame);
            smoke::presented(pane.slot);
            pane.last_skip = None;
            if let Some(sample) = pane.latency.presented(Instant::now()) {
                if let Some((key, Some(got))) = pane.stage.take() {
                    let done = Instant::now();
                    pane.stages[0].record(got.saturating_duration_since(key));
                    pane.stages[1]
                        .record(acquired.saturating_duration_since(got.max(before_acquire)));
                    pane.stages[2].record(done.saturating_duration_since(acquired));
                }
                pane.stats.record(sample);
                pane.since_report += 1;
                if pane.since_report >= LATENCY_EVERY {
                    pane.since_report = 0;
                    let ms =
                        |p| pane.stats.percentile(p).unwrap_or_default().as_secs_f64() * 1000.0;
                    println!(
                        "berth: latency key→present n={} p50={:.1}ms p99={:.1}ms",
                        pane.stats.len(),
                        ms(0.5),
                        ms(0.99)
                    );
                    let stage = |i: usize, p| {
                        pane.stages[i]
                            .percentile(p)
                            .unwrap_or_default()
                            .as_secs_f64()
                            * 1000.0
                    };
                    println!(
                        "berth: latency stages p50/p99 ms: key→pump {:.1}/{:.1}  pump→acquire {:.1}/{:.1}  acquire→present {:.1}/{:.1}",
                        stage(0, 0.5),
                        stage(0, 0.99),
                        stage(1, 0.5),
                        stage(1, 0.99),
                        stage(2, 0.5),
                        stage(2, 0.99)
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
                if pane.ime_sent.as_ref() != Some(&ime) {
                    pane.ime_sent = Some(ime.clone());
                    let slot = pane.slot;
                    // 画帧时注册表可能正被借用（宿主触发的重画）：下一轮再交给画布。
                    post_ui(Box::new(move || {
                        SHELL.with(|s| {
                            if let Some(shell) = s.borrow().as_ref() {
                                shell.with_canvas(slot, |c| {
                                    c.set_ime_cursor_rect(ime.0);
                                    c.set_accessible_text(AccessibleSnapshot { line: ime.1 });
                                });
                            }
                        });
                    }));
                }
            }
        }
        Err(FrameError::Skipped(reason)) => {
            if pane.last_skip != Some(reason) {
                println!("berth: skip slot={} {reason:?}", pane.slot.0);
                pane.last_skip = Some(reason);
            }
        }
        Err(e) => eprintln!("berth: frame error slot={}: {e}", pane.slot.0),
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

fn chord(c: char) -> Chord {
    let mods = match ShortcutStyle::current() {
        ShortcutStyle::MacCmd => Mods {
            logo: true,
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

/// `berth_shell::nsh::run` 的 setup：在 UI 线程上创建 GPU、两个画布、快捷键与布局。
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
    SHELL.with(|s| *s.borrow_mut() = Some(shell.clone()));
    let smoke_mode = std::env::args().any(|a| a == "--smoke");
    let w = shell.main_window();
    for slot in [SlotId(1), SlotId(2)] {
        let mut canvas = match new_canvas(gpu.clone()) {
            Ok(c) => c,
            Err(e) => return fail("canvas", &e),
        };
        let id = if smoke_mode {
            format!("berth-smoke-{}-{}", std::process::id(), slot.0)
        } else {
            format!("berth-spike-{}", slot.0)
        };
        let mut pane = Pane {
            slot,
            id,
            session: None,
            focused: false,
            last_skip: None,
            preedit: None,
            latency: KeyToPresent::new(),
            stats: LatencyStats::new(1000),
            since_report: 0,
            stage: None,
            stages: std::array::from_fn(|_| LatencyStats::new(1000)),
            ime_sent: None,
        };
        pane.open((80, 24), false);
        let pane = Rc::new(RefCell::new(pane));
        PANES.with(|p| p.borrow_mut().insert(slot.0, pane.clone()));
        canvas.set_input_handler(Box::new(PaneInput(pane.clone())));
        let (g, r) = (gpu.clone(), renderer.clone());
        canvas
            .frame_sink()
            .request_redraw_callback(Box::new(move |sink, _timing| draw(&g, &r, &pane, sink)));
        shell.mount_canvas(w, slot, canvas);
    }

    let mut table = ShortcutTable::new(ShortcutStyle::current());
    for (c, id) in [('k', SWAP), (']', FOCUS_OTHER)] {
        if let Err(e) = table.insert(chord(c), id) {
            eprintln!("berth: shortcut {c}: {e}");
        }
    }
    shell.register_shortcuts(&table);

    let swapped = Cell::new(false);
    let focus_right = Cell::new(false);
    let host = shell.clone();
    shell.set_shortcut_handler(Box::new(move |id| {
        println!("berth: shortcut {id:?}");
        if id == SWAP {
            swapped.set(!swapped.get());
            let (a, b) = if swapped.get() {
                (SlotId(2), SlotId(1))
            } else {
                (SlotId(1), SlotId(2))
            };
            host.apply_layout(w, &Layout::two_panes(a, b));
        } else if id == FOCUS_OTHER {
            focus_right.set(!focus_right.get());
            let pane = if focus_right.get() {
                PaneId(2)
            } else {
                PaneId(1)
            };
            host.focus_pane(w, pane);
        }
    }));
    shell.apply_layout(w, &Layout::two_panes(SlotId(1), SlotId(2)));
}
