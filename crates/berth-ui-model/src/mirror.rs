//! 屏幕镜像：把 `ScreenSnapshot` / `ScreenDelta` 还原成 `RenderGrid`（S1b 规格 5.1）。
//!
//! 接受规则（计划 2 Global Constraints）：快照总是接受；增量只在已有快照、`seq` 正好是上一帧
//! 加 1、尺寸一致、没有不认识的操作时应用，否则返回 `NeedSnapshot`，调用方重新订阅。
//! 越界的行、格与光标直接忽略（daemon 出错或尺寸竞态时不 panic）。

use term_core::{CellWidth, Color, RenderCell, RenderGrid};
use term_proto::msg::{
    GridSize, RowPatch, ScreenColor, ScreenCursor, ScreenDelta, ScreenSnapshot, delta_op,
    screen_color,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applied {
    Ok,
    /// 这一帧接不上：重新订阅以取得快照。
    NeedSnapshot,
}

#[derive(Default)]
pub struct ScreenMirror {
    grid: Option<RenderGrid>,
    seq: u64,
}

impl ScreenMirror {
    pub fn new() -> ScreenMirror {
        ScreenMirror::default()
    }

    /// 还没有快照（新建或 `reset` 之后）时为 None。
    pub fn grid(&self) -> Option<&RenderGrid> {
        self.grid.as_ref()
    }

    /// 回到没有快照的状态（断线重连：旧流的 seq 作废）。
    pub fn reset(&mut self) {
        self.grid = None;
        self.seq = 0;
    }

    pub fn apply_snapshot(&mut self, s: &ScreenSnapshot) -> Applied {
        let (cols, rows) = dims(s.size.as_ref());
        let mut grid = RenderGrid {
            cols,
            rows,
            cells: vec![blank(); usize::from(cols) * usize::from(rows)],
            cursor: None,
        };
        for row in &s.rows {
            write_row(&mut grid, row);
        }
        grid.cursor = cursor(&grid, s.cursor.as_ref());
        self.grid = Some(grid);
        self.seq = s.seq;
        Applied::Ok
    }

    pub fn apply_delta(&mut self, d: &ScreenDelta) -> Applied {
        let Some(grid) = self.grid.as_mut() else {
            return Applied::NeedSnapshot;
        };
        if d.seq != self.seq.wrapping_add(1)
            || dims(d.size.as_ref()) != (grid.cols, grid.rows)
            || d.ops.iter().any(|op| op.op.is_none())
        {
            return Applied::NeedSnapshot;
        }
        for op in &d.ops {
            match &op.op {
                Some(delta_op::Op::Rows(r)) => {
                    for row in &r.rows {
                        write_row(grid, row);
                    }
                }
                Some(delta_op::Op::Cursor(c)) => grid.cursor = cursor(grid, Some(c)),
                None => unreachable!("checked above"),
            }
        }
        self.seq = d.seq;
        Applied::Ok
    }
}

fn dims(size: Option<&GridSize>) -> (u16, u16) {
    let clamp = |v: u32| u16::try_from(v).unwrap_or(u16::MAX).max(1);
    size.map_or((1, 1), |s| (clamp(s.cols), clamp(s.rows)))
}

fn blank() -> RenderCell {
    RenderCell::new(
        " ",
        Color::Default,
        Color::Default,
        false,
        false,
        CellWidth::Narrow,
    )
}

fn color(c: Option<&ScreenColor>) -> Color {
    match c.and_then(|c| c.v.as_ref()) {
        None => Color::Default,
        Some(screen_color::V::Indexed(i)) => Color::Indexed(u8::try_from(*i).unwrap_or(u8::MAX)),
        Some(screen_color::V::Rgb(v)) => Color::Rgb((v >> 16) as u8, (v >> 8) as u8, *v as u8),
    }
}

fn cursor(grid: &RenderGrid, c: Option<&ScreenCursor>) -> Option<(u16, u16)> {
    let c = c.filter(|c| c.visible)?;
    let (x, y) = (u16::try_from(c.x).ok()?, u16::try_from(c.y).ok()?);
    (x < grid.cols && y < grid.rows).then_some((x, y))
}

/// 整行替换：先清成默认空白，再按 run 写；越界的格与放不下的宽字符不写。
fn write_row(grid: &mut RenderGrid, row: &RowPatch) {
    let Ok(y) = u16::try_from(row.y) else { return };
    if y >= grid.rows {
        return;
    }
    let cols = usize::from(grid.cols);
    let base = usize::from(y) * cols;
    grid.cells[base..base + cols].fill(blank());
    for run in &row.runs {
        let style = run.style.clone().unwrap_or_default();
        let (fg, bg) = (color(style.fg.as_ref()), color(style.bg.as_ref()));
        let cell =
            |text: &str, width| RenderCell::new(text, fg, bg, style.bold, style.inverse, width);
        let mut x = run.x as usize;
        if run.clusters.is_empty() {
            let mut buf = [0u8; 4];
            for ch in run.text.chars() {
                if x >= cols {
                    break;
                }
                grid.cells[base + x] = cell(ch.encode_utf8(&mut buf), CellWidth::Narrow);
                x += 1;
            }
            continue;
        }
        let mut at = 0usize;
        for c in &run.clusters {
            let end = at + c.bytes as usize;
            let Some(text) = run.text.get(at..end) else {
                break; // 字节数与文本对不上：丢掉这个 run 剩下的部分
            };
            at = end;
            let wide = c.cells == 2;
            if x >= cols || (wide && x + 1 >= cols) {
                break;
            }
            if wide {
                grid.cells[base + x] = cell(text, CellWidth::WideHead);
                grid.cells[base + x + 1] = cell("", CellWidth::WideTail);
                x += 2;
            } else {
                grid.cells[base + x] = cell(text, CellWidth::Narrow);
                x += 1;
            }
        }
    }
}
