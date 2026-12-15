//! 滚动历史（S4a 规格 6.9）：主屏滚出顶部的行。按估算的字节数封顶，超了从最旧的一端丢。
//!
//! 行用紧凑的办法存：文字连成一串、每格的字节数、属性变化的位置，行尾的空白去掉——一行通常
//! 一两百字节（屏幕上的单元格一格就有几十字节）。真正的 8 字节单元格与分页在 S4b。

use std::collections::VecDeque;

use crate::engine::{MarkKind, RenderCell};
use crate::grid::{CellText, CellWidth, FullCell, Pen, Row};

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
    fn new(row: Row<'_>, meta: RowMeta) -> Stored {
        let row = row.trimmed();
        let mut text = String::new();
        let mut lens = Vec::with_capacity(row.len());
        let mut runs: Vec<(u16, Pen)> = Vec::new();
        row.encode(&mut text, &mut lens, |x, pen| runs.push((x, pen)));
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
    fn expand(&self, cols: u16) -> Vec<FullCell> {
        let cols = usize::from(cols);
        let mut out = vec![FullCell::BLANK; cols];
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
            out[x] = FullCell {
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
            *last = FullCell::erased(last.pen);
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
    pub fn push(&mut self, row: Row<'_>, meta: RowMeta) {
        if self.limit == 0 {
            return;
        }
        let row = Stored::new(row, meta);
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
    pub fn pop(&mut self, cols: u16) -> Option<(Vec<FullCell>, RowMeta)> {
        let row = self.rows.pop_back()?;
        self.bytes -= row.bytes();
        Some((row.expand(cols), row.meta))
    }

    /// 第 `index` 行（0 = 最旧的）。
    pub fn row(&self, index: usize, cols: u16) -> Option<(Vec<FullCell>, RowMeta)> {
        let row = self.rows.get(index)?;
        Some((row.expand(cols), row.meta))
    }

    /// 历史里用到的超链接编号（回收时要知道哪些还有人用）。
    pub fn links(&self) -> impl Iterator<Item = u16> {
        self.rows
            .iter()
            .flat_map(|r| r.runs.iter().map(|(_, p)| p.link))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::{Attrs, Color, Grid};

    /// 一行的网格，从头写着 `s`。
    fn grid(cols: u16, s: &str) -> Grid {
        let mut g = Grid::new(cols, 1);
        for (x, c) in s.chars().enumerate() {
            g.put(x as u16, 0, c, Pen::DEFAULT, false);
        }
        g
    }

    #[test]
    fn round_trip_keeps_cells_and_trims_trailing_blanks() {
        let mut g = grid(10, "ab  cd    ");
        for x in [1, 4] {
            g.edit_pen(x, 0, |pen| {
                pen.fg = Color::Indexed(1);
                pen.attrs.set(Attrs::BOLD, true);
            });
        }
        let row: Vec<FullCell> = g.row(0).iter().collect();
        let stored = Stored::new(g.row(0), RowMeta::default());
        assert_eq!(stored.text, "ab  cd");
        assert_eq!(stored.runs.len(), 4);
        assert_eq!(stored.expand(10), row);
        // 窄了截断，宽了补空白。
        assert_eq!(stored.expand(3), row[..3]);
        assert_eq!(stored.expand(12)[..10], row[..]);
        assert_eq!(stored.expand(12)[11], FullCell::BLANK);
        // 带背景色的行尾空格不是「空白」，要留着。
        let mut tail = grid(2, "a ");
        tail.edit_pen(1, 0, |pen| pen.bg = Color::Indexed(4));
        assert_eq!(Stored::new(tail.row(0), RowMeta::default()).lens.len(), 2);
    }

    #[test]
    fn accounting_matches_what_is_stored() {
        let mut h = History::new(10_000);
        for i in 0..50 {
            h.push(grid(10, &format!("row {i}")).row(0), RowMeta::default());
        }
        let sum: usize = h.rows.iter().map(Stored::bytes).sum();
        assert_eq!(h.bytes, sum);
        while h.pop(10).is_some() {}
        assert_eq!((h.bytes, h.len()), (0, 0));
    }
}
