//! 把录制回放进 term-core，导出文本快照（S4a 规格 6.1）。

use term_core::{
    CellWidth, Color, Modes, MouseEncoding, MouseTracking, RenderGrid, TermEngine, Terminal,
};

use crate::Record;
use crate::snapshot::{CellView, Col, Head, Paint, Sink, Snap, drive};

fn col(c: Color) -> Col {
    match c {
        Color::Default => Col::Default,
        Color::Indexed(n) => Col::Indexed(n),
        Color::Rgb(r, g, b) => Col::Rgb(r, g, b),
    }
}

/// 模式的词表（顺序固定；对照工具照着同一张表、同一个顺序写）。
pub fn mode_words(m: &Modes) -> Vec<String> {
    let mut out = Vec::new();
    if m.app_cursor {
        out.push("app-cursor".to_string());
    }
    if m.bracketed_paste {
        out.push("paste".to_string());
    }
    match m.mouse {
        MouseTracking::Off => {}
        MouseTracking::Normal => out.push("mouse=normal".to_string()),
        MouseTracking::Button => out.push("mouse=button".to_string()),
        MouseTracking::Any => out.push("mouse=any".to_string()),
    }
    match m.mouse_encoding {
        MouseEncoding::Default => {}
        MouseEncoding::Sgr => out.push("mouse-enc=sgr".to_string()),
        MouseEncoding::Urxvt => out.push("mouse-enc=urxvt".to_string()),
    }
    if m.focus_reporting {
        out.push("focus".to_string());
    }
    if m.kitty_flags != 0 {
        out.push(format!("kitty={}", m.kitty_flags));
    }
    if m.modify_other_keys != 0 {
        out.push(format!("mok={}", m.modify_other_keys));
    }
    for (on, word) in [
        (m.insert, "insert"),
        (m.newline, "lnm"),
        (m.origin, "origin"),
        (m.autowrap_off, "no-wrap"),
        (m.app_keypad, "keypad"),
        (m.reverse_video, "reverse"),
        (m.cursor_blink, "blink"),
    ] {
        if on {
            out.push(word.to_string());
        }
    }
    out
}

/// term-core 的一屏 → 快照。`cursor` 是光标的位置（隐藏时 `grid.cursor` 里没有）。
pub fn snap_of(
    grid: &RenderGrid,
    modes: &Modes,
    cursor: (u16, u16),
    index: usize,
    t_ms: u32,
) -> Snap {
    let head = Head {
        cursor,
        cursor_hidden: modes.cursor_hidden,
        alt: modes.alt_screen,
        modes: mode_words(modes),
    };
    Snap::build(index, t_ms, (grid.cols, grid.rows), head, |x, y| {
        let c = grid.cell(x, y);
        CellView {
            text: c.text().to_string(),
            skip: c.width() == CellWidth::WideTail,
            paint: Paint {
                fg: col(c.fg()),
                bg: col(c.bg()),
                bold: c.bold(),
                inverse: c.inverse(),
            },
        }
    })
}

struct Core(Terminal);

impl Sink for Core {
    fn output(&mut self, bytes: &[u8]) {
        let mut events = Vec::new();
        self.0.feed(bytes, &mut events);
        // 应答没有人收：丢掉（回放里程序当时收到的应答已经体现在它之后的输出里）。
        let _ = self.0.take_replies();
    }

    fn resize(&mut self, cols: u16, rows: u16) {
        self.0.resize(cols, rows);
    }

    fn snap(&mut self, index: usize, t_ms: u32) -> Snap {
        snap_of(
            &self.0.snapshot(),
            &self.0.modes(),
            self.0.cursor(),
            index,
            t_ms,
        )
    }
}

/// 回放一段录制：`(cols, rows)` 是录制头里的初始尺寸。
pub fn replay((cols, rows): (u16, u16), records: &[Record]) -> Vec<Snap> {
    let mut core = Core(Terminal::new(cols.max(1), rows.max(1)));
    drive(records, &mut core)
}

/// 录制头里的初始尺寸（缺了按 80×24）。
pub fn size_of(head: &serde_json::Value) -> (u16, u16) {
    let get = |k: &str, d: u16| {
        head.get(k)
            .and_then(serde_json::Value::as_u64)
            .and_then(|n| u16::try_from(n).ok())
            .filter(|n| *n > 0)
            .unwrap_or(d)
    };
    (get("cols", 80), get("rows", 24))
}
