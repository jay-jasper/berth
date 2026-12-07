//! 两栏纯色 spike：每栏一个画布，按键轮换颜色，焦点栏更亮；外壳快捷键交换两栏、切换焦点。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use berth_render::clear::{Rgba, encode_clear};
use berth_render::gpu::{GpuContext, GpuError, GpuOptions};
use berth_render::sink::{FrameError, FrameSink, SkipReason};
use berth_shell::host::{CanvasHost, InputHandler, ShellHost};
use berth_shell::keys::{Chord, KeyCode, KeyInput, Mods, ShortcutId, ShortcutStyle, ShortcutTable};
use berth_shell::layout::Layout;
use berth_shell::nsh::{NshShellHost, set_status};
use berth_shell::types::{PaneId, SlotId};

use crate::smoke;

const BLUE: Rgba = Rgba {
    r: 0.10,
    g: 0.30,
    b: 0.80,
    a: 1.0,
};
const ORANGE: Rgba = Rgba {
    r: 0.80,
    g: 0.30,
    b: 0.10,
    a: 1.0,
};
const SWAP: ShortcutId = ShortcutId(1);
const FOCUS_OTHER: ShortcutId = ShortcutId(2);

struct Pane {
    slot: SlotId,
    color: Rgba,
    focused: bool,
    last_skip: Option<SkipReason>,
}

struct PaneInput(Rc<RefCell<Pane>>);

impl InputHandler for PaneInput {
    fn key(&mut self, key: &KeyInput) -> bool {
        let mut pane = self.0.borrow_mut();
        println!(
            "berth: key slot={} {:?} mods={:?} text={:?}",
            pane.slot.0, key.code, key.mods, key.text
        );
        if let KeyCode::Char(_) = key.code {
            let c = pane.color;
            pane.color = Rgba {
                r: c.g,
                g: c.b,
                b: c.r,
                a: c.a,
            };
            return true;
        }
        false
    }

    fn focus(&mut self, focused: bool) -> bool {
        let mut pane = self.0.borrow_mut();
        println!("berth: focus slot={} {focused}", pane.slot.0);
        pane.focused = focused;
        true
    }
}

fn draw(gpu: &GpuContext, pane: &RefCell<Pane>, sink: &mut dyn FrameSink) {
    let (size, scale) = sink.target_size();
    let mut pane = pane.borrow_mut();
    match sink.acquire(size, scale) {
        Ok(frame) => {
            let k = if pane.focused { 1.0 } else { 0.6 };
            let c = pane.color;
            let color = Rgba {
                r: c.r * k,
                g: c.g * k,
                b: c.b * k,
                a: 1.0,
            };
            let encoder = encode_clear(gpu, &frame.view, color);
            gpu.queue.submit([encoder.finish()]);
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

fn fail(e: &dyn std::fmt::Display) {
    eprintln!("berth: {e}");
    set_status(&format!("GPU: {e}"));
}

/// `berth_shell::nsh::run` 的 setup：在 UI 线程上创建 GPU、两个画布、快捷键与布局。
pub fn setup(shell: &NshShellHost) {
    let gpu = match GpuContext::new(&GpuOptions::platform_default()) {
        Ok(gpu) => Rc::new(gpu),
        Err(e) => return fail(&e),
    };
    println!(
        "berth: gpu {:?} {} software={}",
        gpu.info.backend, gpu.info.name, gpu.info.software
    );
    let w = shell.main_window();
    for (slot, color) in [(SlotId(1), BLUE), (SlotId(2), ORANGE)] {
        let mut canvas = match new_canvas(gpu.clone()) {
            Ok(c) => c,
            Err(e) => return fail(&e),
        };
        let pane = Rc::new(RefCell::new(Pane {
            slot,
            color,
            focused: false,
            last_skip: None,
        }));
        canvas.set_input_handler(Box::new(PaneInput(pane.clone())));
        let g = gpu.clone();
        canvas
            .frame_sink()
            .request_redraw_callback(Box::new(move |sink, _timing| draw(&g, &pane, sink)));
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
