//! 屏幕同步的编码（docs/08 第 3.4 节的 S1b 子集）：把终端内核的一行编码成 `RowPatch`，按订阅
//! 比较出变化的行。daemon 用它发，客户端的镜像与测试用它对照。纯逻辑。

use term_core::{CellWidth, Color, RenderCell, TermEngine, Terminal};

use crate::msg::{
    Cluster, CursorShape, DeltaOp, GridSize, RowPatch, RowsOp, Run, ScreenColor, ScreenCursor,
    ScreenDelta, ScreenSnapshot, ScreenStyle, delta_op, screen_color,
};

#[derive(Clone, Copy, PartialEq, Eq)]
struct StyleKey {
    fg: Color,
    bg: Color,
    bold: bool,
    inverse: bool,
}

impl StyleKey {
    const DEFAULT: StyleKey = StyleKey {
        fg: Color::Default,
        bg: Color::Default,
        bold: false,
        inverse: false,
    };

    fn of(c: &RenderCell) -> StyleKey {
        StyleKey {
            fg: c.fg(),
            bg: c.bg(),
            bold: c.bold(),
            inverse: c.inverse(),
        }
    }

    /// 默认样式不写（`style` 缺省、`style_id` 为 0 即默认）。
    fn to_proto(self) -> Option<ScreenStyle> {
        if self == StyleKey::DEFAULT {
            return None;
        }
        Some(ScreenStyle {
            fg: color(self.fg),
            bg: color(self.bg),
            bold: self.bold,
            inverse: self.inverse,
        })
    }
}

fn color(c: Color) -> Option<ScreenColor> {
    let v = match c {
        Color::Default => return None,
        Color::Indexed(i) => screen_color::V::Indexed(u32::from(i)),
        Color::Rgb(r, g, b) => {
            screen_color::V::Rgb(u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b))
        }
    };
    Some(ScreenColor { v: Some(v) })
}

fn is_blank(c: &RenderCell) -> bool {
    matches!(c.text(), "" | " ") && StyleKey::of(c) == StyleKey::DEFAULT
}

/// 把一行格编码成整行替换：相邻同样式的格合成一个 run，空白格写成空格，行尾默认样式的
/// 空白不写；宽字符的尾格由头格的 `cells = 2` 隐含。
pub fn encode_row(y: u16, cells: &[RenderCell]) -> RowPatch {
    let end = cells
        .iter()
        .rposition(|c| !is_blank(c))
        .map_or(0, |i| i + 1);
    let mut runs: Vec<Run> = Vec::new();
    let mut current: Option<(StyleKey, Run, bool)> = None; // (样式, run, 需要 clusters)
    for (x, cell) in cells[..end].iter().enumerate() {
        if cell.width() == CellWidth::WideTail {
            continue;
        }
        let text = match cell.text() {
            "" => " ",
            t => t,
        };
        let width = if cell.width() == CellWidth::WideHead {
            2
        } else {
            1
        };
        let style = StyleKey::of(cell);
        if current.as_ref().is_none_or(|(s, _, _)| *s != style) {
            if let Some((_, run, complex)) = current.take() {
                runs.push(finish(run, complex));
            }
            let run = Run {
                x: x as u32,
                style: style.to_proto(),
                ..Default::default()
            };
            current = Some((style, run, false));
        }
        let (_, run, complex) = current.as_mut().expect("run started above");
        run.text.push_str(text);
        run.clusters.push(Cluster {
            bytes: text.len() as u32,
            cells: width,
        });
        *complex |= width != 1 || text.chars().count() != 1;
    }
    if let Some((_, run, complex)) = current {
        runs.push(finish(run, complex));
    }
    RowPatch {
        y: u32::from(y),
        // term-core 还不跟踪折行与行尾占位格（S4）。
        wrapped: false,
        runs,
        trailing_spacer: false,
    }
}

/// 每格都是单个窄字符的 run 用 Narrow 布局（不带 clusters）。
fn finish(mut run: Run, complex: bool) -> Run {
    if !complex {
        run.clusters.clear();
    }
    run
}

/// 光标位置与可见性。term-core 还不跟踪光标形状（DECSCUSR），恒为方块。
pub fn cursor_of(term: &Terminal) -> ScreenCursor {
    let (x, y) = term.cursor();
    ScreenCursor {
        x: u32::from(x),
        y: u32::from(y),
        shape: CursorShape::Block as i32,
        visible: !term.modes().cursor_hidden,
    }
}

/// 一个订阅（客户端 × pane）记住的状态：下一帧的 seq、上次发出去的屏幕。
#[derive(Debug)]
pub struct Subscription {
    /// 下一帧的 seq：单调递增、永不回退。
    pub seq: u64,
    /// 连接队列满过：停发增量，追上后补快照（规格 5.3）。
    pub lagging: bool,
    rows: Vec<RowPatch>,
    cursor: Option<ScreenCursor>,
    size: Option<(u16, u16)>,
    need_snapshot: bool,
}

impl Default for Subscription {
    fn default() -> Self {
        Subscription::new()
    }
}

impl Subscription {
    pub fn new() -> Subscription {
        Subscription {
            seq: 0,
            lagging: false,
            rows: Vec::new(),
            cursor: None,
            size: None,
            need_snapshot: true,
        }
    }

    /// 下一帧发快照（重复订阅、落后后恢复）。
    pub fn force_snapshot(&mut self) {
        self.need_snapshot = true;
    }
}

pub enum Update {
    Snapshot(ScreenSnapshot),
    Delta(ScreenDelta),
}

/// 这个订阅的下一帧：需要快照（新订阅、`force_snapshot`、尺寸变了）时是快照；否则只含变了的
/// 行与光标的增量；什么都没变是 `None`。返回 `Some` 时 seq 加 1 并记下发出的内容。
pub fn next_update(pane: &str, term: &Terminal, sub: &mut Subscription) -> Option<Update> {
    let (cols, rows) = term.size();
    let mut cells = Vec::new();
    let current: Vec<RowPatch> = (0..rows)
        .map(|y| {
            term.snapshot_row(y, &mut cells);
            encode_row(y, &cells)
        })
        .collect();
    let cursor = cursor_of(term);
    let size = Some(GridSize {
        cols: u32::from(cols),
        rows: u32::from(rows),
    });
    let update = if sub.need_snapshot || sub.size != Some((cols, rows)) {
        Update::Snapshot(ScreenSnapshot {
            pane: pane.to_string(),
            seq: sub.seq,
            size,
            rows: current.clone(),
            cursor: Some(cursor.clone()),
        })
    } else {
        let changed: Vec<RowPatch> = current
            .iter()
            .zip(&sub.rows)
            .filter(|(now, before)| now != before)
            .map(|(now, _)| now.clone())
            .collect();
        let mut ops = Vec::new();
        if !changed.is_empty() {
            ops.push(DeltaOp {
                op: Some(delta_op::Op::Rows(RowsOp { rows: changed })),
            });
        }
        if sub.cursor.as_ref() != Some(&cursor) {
            ops.push(DeltaOp {
                op: Some(delta_op::Op::Cursor(cursor.clone())),
            });
        }
        if ops.is_empty() {
            return None;
        }
        Update::Delta(ScreenDelta {
            pane: pane.to_string(),
            seq: sub.seq,
            size,
            ops,
        })
    };
    sub.seq += 1;
    sub.rows = current;
    sub.cursor = Some(cursor);
    sub.size = Some((cols, rows));
    sub.need_snapshot = false;
    Some(update)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::msg::{RowPatch, ScreenDelta, delta_op, screen_color};
    use term_core::{TermEngine, Terminal};

    fn encode(bytes: &[u8], y: u16) -> RowPatch {
        let mut t = Terminal::new(20, 3);
        t.feed(bytes, &mut Vec::new());
        let mut cells = Vec::new();
        t.snapshot_row(y, &mut cells);
        encode_row(y, &cells)
    }

    fn rows_of(d: &ScreenDelta) -> Vec<RowPatch> {
        d.ops
            .iter()
            .filter_map(|op| match &op.op {
                Some(delta_op::Op::Rows(r)) => Some(r.rows.clone()),
                _ => None,
            })
            .flatten()
            .collect()
    }

    #[test]
    fn encode_row_merges_same_style_and_trims_trailing_blanks() {
        // "ab" 默认样式 + "cd" 红色，之后全是空白
        let row = encode(b"ab\x1b[31mcd\x1b[0m", 0);
        assert_eq!(row.runs.len(), 2);
        assert_eq!((row.runs[0].x, row.runs[0].text.as_str()), (0, "ab"));
        assert_eq!((row.runs[1].x, row.runs[1].text.as_str()), (2, "cd"));
        assert_eq!(
            row.runs[1].style.as_ref().unwrap().fg.as_ref().unwrap().v,
            Some(screen_color::V::Indexed(1))
        );
        assert!(row.runs.iter().all(|r| r.clusters.is_empty()));
    }

    #[test]
    fn encode_row_uses_clusters_for_wide_and_combining() {
        let row = encode("中a e\u{301}".as_bytes(), 0);
        let run = &row.runs[0];
        assert_eq!(run.text, "中a e\u{301}");
        let cl: Vec<(u32, u32)> = run.clusters.iter().map(|c| (c.bytes, c.cells)).collect();
        assert_eq!(cl, vec![(3, 2), (1, 1), (1, 1), (3, 1)]);
    }

    #[test]
    fn first_update_is_snapshot_then_only_changed_rows() {
        let mut t = Terminal::new(20, 3);
        let mut sub = Subscription::new();
        t.feed(b"one\r\ntwo", &mut Vec::new());
        assert!(
            matches!(next_update("p", &t, &mut sub), Some(Update::Snapshot(s)) if s.seq == 0 && s.rows.len() == 3)
        );
        assert!(next_update("p", &t, &mut sub).is_none());
        t.feed(b"!", &mut Vec::new());
        let Some(Update::Delta(d)) = next_update("p", &t, &mut sub) else {
            panic!("expected a delta")
        };
        assert_eq!(d.seq, 1);
        let ys: Vec<u32> = rows_of(&d).iter().map(|r| r.y).collect();
        assert_eq!(ys, vec![1]);
    }

    #[test]
    fn diff_reports_every_changed_row_after_clear() {
        let mut t = Terminal::new(10, 3);
        let mut sub = Subscription::new();
        t.feed(b"a\r\nb\r\nc", &mut Vec::new());
        next_update("p", &t, &mut sub);
        t.feed(b"\x1b[2J", &mut Vec::new());
        let Some(Update::Delta(d)) = next_update("p", &t, &mut sub) else {
            panic!("expected a delta")
        };
        assert_eq!(rows_of(&d).len(), 3);
    }

    #[test]
    fn resize_and_force_produce_snapshots_with_increasing_seq() {
        let mut t = Terminal::new(10, 3);
        let mut sub = Subscription::new();
        next_update("p", &t, &mut sub); // seq 0
        t.resize(12, 4);
        assert!(matches!(next_update("p", &t, &mut sub), Some(Update::Snapshot(s)) if s.seq == 1));
        sub.force_snapshot();
        assert!(matches!(next_update("p", &t, &mut sub), Some(Update::Snapshot(s)) if s.seq == 2));
    }
}
