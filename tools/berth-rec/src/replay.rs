//! 把录制回放进 term-core，导出文本快照（S4a 规格 6.1）。

use term_core::{
    CellWidth, Color, Modes, MouseEncoding, MouseTracking, RenderGrid, TermEngine, Terminal,
    Underline,
};

use crate::Record;
use crate::snapshot::{CellView, Col, Head, Line, Paint, Sink, Snap, drive};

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
        (m.backarrow_bs, "backarrow-bs"),
        (m.reverse_video, "reverse"),
        (m.cursor_blink, "blink"),
        (m.grapheme_clusters, "graphemes"),
        (m.reverse_wrap, "rev-wrap"),
        (m.reverse_wrap_ext, "rev-wrap-ext"),
    ] {
        if on {
            out.push(word.to_string());
        }
    }
    // 1 起；用短横隔开（逗号是词之间的分隔符）。
    if let Some((left, right)) = m.lr_margins {
        out.push(format!("lr={}-{}", left + 1, right + 1));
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
    snap_with(grid, modes, cursor, index, t_ms, |p| p)
}

/// 同上，每一格的画法先过一遍 `adjust`。对照工具用它去掉对照内核表达不了的属性——
/// 在合并区间之前去掉，所以两边的区间划分仍然可比。
pub fn snap_with(
    grid: &RenderGrid,
    modes: &Modes,
    cursor: (u16, u16),
    index: usize,
    t_ms: u32,
    adjust: impl Fn(Paint) -> Paint,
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
            paint: adjust(Paint {
                fg: col(c.fg()),
                bg: col(c.bg()),
                bold: c.bold(),
                inverse: c.inverse(),
                faint: c.faint(),
                italic: c.italic(),
                blink: c.blink(),
                hidden: c.hidden(),
                strike: c.strike(),
                overline: c.overline(),
                underline: match c.underline() {
                    Underline::None => Line::None,
                    Underline::Single => Line::Single,
                    Underline::Double => Line::Double,
                    Underline::Curly => Line::Curly,
                    Underline::Dotted => Line::Dotted,
                    Underline::Dashed => Line::Dashed,
                },
                underline_color: col(c.underline_color()),
            }),
        }
    })
}

struct Core<F: Fn(Paint) -> Paint>(Terminal, F);

impl<F: Fn(Paint) -> Paint> Sink for Core<F> {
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
        snap_with(
            &self.0.snapshot(),
            &self.0.modes(),
            self.0.cursor(),
            index,
            t_ms,
            &self.1,
        )
    }
}

/// 回放一段录制：`(cols, rows)` 是录制头里的初始尺寸。
pub fn replay(size: (u16, u16), records: &[Record]) -> Vec<Snap> {
    replay_with(size, records, |p| p)
}

/// 同上，每一格的画法先过一遍 `adjust`（见 `snap_with`）。
pub fn replay_with(
    (cols, rows): (u16, u16),
    records: &[Record],
    adjust: impl Fn(Paint) -> Paint,
) -> Vec<Snap> {
    let mut core = Core(Terminal::new(cols.max(1), rows.max(1)), adjust);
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
