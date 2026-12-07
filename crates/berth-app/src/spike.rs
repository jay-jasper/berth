//! 两栏终端 spike（计划 3）：每栏一个 term-core 终端，经共用的渲染器画出；按键本地回显（不接 PTY）。
//! 外壳快捷键交换两栏、切换焦点。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use berth_render::gpu::{GpuContext, GpuError, GpuOptions};
use berth_render::renderer::{Renderer, RendererConfig};
use berth_render::sink::{FrameError, FrameSink, SkipReason};
use berth_shell::host::{CanvasHost, InputHandler, ShellHost};
use berth_shell::keys::{Chord, KeyCode, KeyInput, Mods, ShortcutId, ShortcutStyle, ShortcutTable};
use berth_shell::layout::Layout;
use berth_shell::nsh::{NshShellHost, set_status};
use berth_shell::types::{PaneId, SlotId};
use term_core::keys::Key;
use term_core::{TermEngine, Terminal};

use crate::fonts::platform_fonts;
use crate::input::to_term_key;
use crate::smoke;

const SWAP: ShortcutId = ShortcutId(1);
const FOCUS_OTHER: ShortcutId = ShortcutId(2);

/// 每栏开场的示例内容：ASCII、中文宽字符、box drawing 表格、背景色、emoji，最后是提示符。
const SAMPLE: &str = concat!(
    "\x1b[1mBerth\x1b[0m P0a text pipeline\r\n",
    "ASCII  The quick brown fox 0123456789\r\n",
    "CJK    中文 宽字符 日本語\r\n",
    "┌────┬────┐\r\n",
    "│ ab │ cd │\r\n",
    "└────┴────┘\r\n",
    "\x1b[40m  \x1b[41m  \x1b[42m  \x1b[43m  \x1b[44m  \x1b[45m  \x1b[46m  \x1b[47m  \x1b[0m\r\n",
    "\x1b[31mred \x1b[32mgreen \x1b[33myellow \x1b[34mblue\x1b[0m \x1b[7m inverse \x1b[0m\r\n",
    "Emoji  😀 🚀\r\n",
    "$ "
);

struct Pane {
    slot: SlotId,
    term: Terminal,
    focused: bool,
    last_skip: Option<SkipReason>,
}

impl Pane {
    fn feed(&mut self, bytes: &[u8]) {
        let mut events = Vec::new();
        self.term.feed(bytes, &mut events);
    }
}

struct PaneInput(Rc<RefCell<Pane>>);

impl InputHandler for PaneInput {
    fn key(&mut self, key: &KeyInput) -> bool {
        let mut pane = self.0.borrow_mut();
        println!(
            "berth: key slot={} {:?} mods={:?} text={:?}",
            pane.slot.0, key.code, key.mods, key.text
        );
        let Some(ev) = to_term_key(key) else {
            return false;
        };
        // 本地回显（计划 4 改为写进 PTY）。
        match ev.key {
            Key::Enter => pane.feed(b"\r\n$ "),
            Key::Backspace => pane.feed(b"\x08 \x08"),
            Key::Char(c) if !ev.mods.ctrl && !ev.mods.alt => {
                let mut buf = [0u8; 4];
                pane.feed(c.encode_utf8(&mut buf).as_bytes());
            }
            _ => return false,
        }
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

fn draw(
    gpu: &GpuContext,
    renderer: &RefCell<Renderer>,
    pane: &RefCell<Pane>,
    sink: &mut dyn FrameSink,
) {
    let (size, scale) = sink.target_size();
    let mut renderer = renderer.borrow_mut();
    let mut pane = pane.borrow_mut();
    if let Err(e) = renderer.set_scale(scale) {
        eprintln!("berth: font at scale {scale}: {e}");
    }
    if let Some((cols, rows)) = terminal_size(size, renderer.grid_size(size))
        && pane.term.size() != (cols, rows)
    {
        pane.term.resize(cols, rows);
        println!("berth: grid slot={} {cols}x{rows}", pane.slot.0);
    }
    match sink.acquire(size, scale) {
        Ok(frame) => {
            let mut grid = pane.term.snapshot();
            if !pane.focused {
                grid.cursor = None;
            }
            let cmd = renderer.render(&grid, &frame);
            gpu.queue.submit([cmd]);
            sink.present(frame);
            smoke::presented(pane.slot);
            pane.last_skip = None;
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
    let w = shell.main_window();
    for slot in [SlotId(1), SlotId(2)] {
        let mut canvas = match new_canvas(gpu.clone()) {
            Ok(c) => c,
            Err(e) => return fail("canvas", &e),
        };
        let mut pane = Pane {
            slot,
            term: Terminal::new(80, 24),
            focused: false,
            last_skip: None,
        };
        pane.feed(SAMPLE.as_bytes());
        let pane = Rc::new(RefCell::new(pane));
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
