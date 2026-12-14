//! 滚动历史（S4a 规格 6.9）：主屏滚出顶部的行。按估算的字节数封顶，超了从最旧的一端丢。
//!
//! 行用紧凑的办法存：文字连成一串、每格的字节数、属性变化的位置，行尾的空白去掉——一行通常
//! 一两百字节（屏幕上的单元格一格就有几十字节）。真正的 8 字节单元格与分页在 S4b。

use std::collections::VecDeque;

use crate::engine::{MarkKind, RenderCell};
use crate::grid::{Cell, CellText, CellWidth, Pen};

/// 默认的上限：8 MiB。
pub const DEFAULT_SCROLLBACK_BYTES: usize = 8 * 1024 * 1024;

/// 历史现在有多少。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScrollbackStats {
    pub rows: usize,
    /// 估算的占用（字节）。
    pub bytes: usize,
    /// 上限（字节）；0 = 不留历史。
    pub limit: usize,
}

/// 导出的一行历史：按现在的屏幕宽度给（短了补空、长了截断）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryRow {
    pub cells: Vec<RenderCell>,
    /// 这一行是写满之后折到下一行的（不是程序自己换的行）。
    pub wrapped: bool,
    /// shell 集成（OSC 133）标在这一行上的标记（提示符那一行通常同时有「提示符开始」与「命令开始」）。
    pub marks: RowMarks,
}

/// 一行上的 OSC 133 标记：四种里的任意几种。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RowMarks(u8);

impl RowMarks {
    fn bit(kind: MarkKind) -> u8 {
        match kind {
            MarkKind::PromptStart => 1,
            MarkKind::CommandStart => 2,
            MarkKind::OutputStart => 4,
            MarkKind::CommandEnd => 8,
        }
    }

    pub fn contains(self, kind: MarkKind) -> bool {
        self.0 & RowMarks::bit(kind) != 0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub(crate) fn insert(&mut self, kind: MarkKind) {
        self.0 |= RowMarks::bit(kind);
    }
}

/// 行的元数据：跟着行一起滚动、一起进历史。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RowMeta {
    pub wrapped: bool,
    pub marks: RowMarks,
}

/// 存着的一行。
#[derive(Clone, Debug)]
struct Stored {
    /// 各格的文字连在一起。
    text: String,
    /// 每格文字的字节数；0 = 宽字符的后半格。
    lens: Vec<u8>,
    /// 属性从哪一列起变成什么；第一段之前是默认属性。
    runs: Vec<(u16, Pen)>,
    meta: RowMeta,
}

impl Stored {
    fn new(cells: &[Cell], meta: RowMeta) -> Stored {
        // 行尾的空白（默认属性的空格）不存。
        let used = cells
            .iter()
            .rposition(|c| *c != Cell::BLANK)
            .map_or(0, |i| i + 1);
        let mut text = String::new();
        let mut lens = Vec::with_capacity(used);
        let mut runs: Vec<(u16, Pen)> = Vec::new();
        let mut pen = Pen::DEFAULT;
        for (x, cell) in cells[..used].iter().enumerate() {
            if cell.pen != pen {
                pen = cell.pen;
                runs.push((x as u16, pen));
            }
            let s = if cell.width == CellWidth::WideTail {
                ""
            } else {
                cell.text.as_str()
            };
            text.push_str(s);
            lens.push(s.len() as u8);
        }
        text.shrink_to_fit();
        runs.shrink_to_fit();
        Stored {
            text,
            lens,
            runs,
            meta,
        }
    }

    /// 估算的占用。
    fn bytes(&self) -> usize {
        std::mem::size_of::<Stored>()
            + self.text.capacity()
            + self.lens.capacity()
            + self.runs.capacity() * std::mem::size_of::<(u16, Pen)>()
    }

    /// 展开成 `cols` 格宽的一行：短了补空白，长了截断（切到宽字符中间的整个去掉）。
    fn expand(&self, cols: u16) -> Vec<Cell> {
        let cols = usize::from(cols);
        let mut out = vec![Cell::BLANK; cols];
        let mut offset = 0;
        let mut runs = self.runs.iter().peekable();
        let mut pen = Pen::DEFAULT;
        for (x, &len) in self.lens.iter().enumerate() {
            while let Some((_, p)) = runs.next_if(|(start, _)| usize::from(*start) <= x) {
                pen = *p;
            }
            let s = &self.text[offset..offset + usize::from(len)];
            offset += usize::from(len);
            if x >= cols {
                continue;
            }
            let tail = len == 0;
            let head = self.lens.get(x + 1) == Some(&0);
            let mut text = CellText::EMPTY;
            for c in s.chars() {
                text.push(c);
            }
            out[x] = Cell {
                text,
                pen,
                width: if tail {
                    CellWidth::WideTail
                } else if head {
                    CellWidth::WideHead
                } else {
                    CellWidth::Narrow
                },
            };
        }
        // 截断把一个宽字符切成了两半：前半格留不得。
        if let Some(last) = out.last_mut()
            && last.width == CellWidth::WideHead
        {
            *last = Cell::erased(last.pen);
        }
        out
    }
}

#[derive(Clone, Debug)]
pub(crate) struct History {
    rows: VecDeque<Stored>,
    bytes: usize,
    limit: usize,
}

impl History {
    pub fn new(limit: usize) -> History {
        History {
            rows: VecDeque::new(),
            bytes: 0,
            limit,
        }
    }

    pub fn stats(&self) -> ScrollbackStats {
        ScrollbackStats {
            rows: self.rows.len(),
            bytes: self.bytes,
            limit: self.limit,
        }
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    pub fn clear(&mut self) {
        self.rows.clear();
        self.bytes = 0;
    }

    /// 一行滚出了屏幕。放不下就从最旧的一端丢；一行自己就比上限大的不留。
    pub fn push(&mut self, cells: &[Cell], meta: RowMeta) {
        if self.limit == 0 {
            return;
        }
        let row = Stored::new(cells, meta);
        let size = row.bytes();
        if size > self.limit {
            return;
        }
        self.bytes += size;
        self.rows.push_back(row);
        while self.bytes > self.limit {
            match self.rows.pop_front() {
                Some(old) => self.bytes -= old.bytes(),
                None => break,
            }
        }
    }

    /// 取回最新的一行（屏幕变高时用）。
    pub fn pop(&mut self, cols: u16) -> Option<(Vec<Cell>, RowMeta)> {
        let row = self.rows.pop_back()?;
        self.bytes -= row.bytes();
        Some((row.expand(cols), row.meta))
    }

    /// 第 `index` 行（0 = 最旧的）。
    pub fn row(&self, index: usize, cols: u16) -> Option<(Vec<Cell>, RowMeta)> {
        let row = self.rows.get(index)?;
        Some((row.expand(cols), row.meta))
    }

    /// 历史里用到的所有画笔（回收超链接时要知道哪些链接还有人用）。
    pub fn pens(&self) -> impl Iterator<Item = &Pen> {
        self.rows.iter().flat_map(|r| r.runs.iter().map(|(_, p)| p))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::{Attrs, Color};

    fn cells(s: &str) -> Vec<Cell> {
        s.chars()
            .map(|c| Cell {
                text: CellText::from_char(c),
                pen: Pen::DEFAULT,
                width: CellWidth::Narrow,
            })
            .collect()
    }

    #[test]
    fn round_trip_keeps_cells_and_trims_trailing_blanks() {
        let mut row = cells("ab  cd    ");
        let mut red = Pen::DEFAULT;
        red.fg = Color::Indexed(1);
        red.attrs.set(Attrs::BOLD, true);
        row[1].pen = red;
        row[4].pen = red;
        let stored = Stored::new(&row, RowMeta::default());
        assert_eq!(stored.text, "ab  cd");
        assert_eq!(stored.runs.len(), 4);
        assert_eq!(stored.expand(10), row);
        // 窄了截断，宽了补空白。
        assert_eq!(stored.expand(3), row[..3]);
        assert_eq!(stored.expand(12)[..10], row[..]);
        assert_eq!(stored.expand(12)[11], Cell::BLANK);
        // 带背景色的行尾空格不是「空白」，要留着。
        let mut tail = cells("a ");
        tail[1].pen.bg = Color::Indexed(4);
        assert_eq!(Stored::new(&tail, RowMeta::default()).lens.len(), 2);
    }

    #[test]
    fn accounting_matches_what_is_stored() {
        let mut h = History::new(10_000);
        for i in 0..50 {
            h.push(&cells(&format!("row {i}")), RowMeta::default());
        }
        let sum: usize = h.rows.iter().map(Stored::bytes).sum();
        assert_eq!(h.bytes, sum);
        while h.pop(10).is_some() {}
        assert_eq!((h.bytes, h.len()), (0, 0));
    }
}
