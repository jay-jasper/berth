//! 选区的文本（S5a 规格 6.4）。窗口画高亮与这里拼文本用同一条取整规则（`snap`），复制出来的才和看到的一样。

use crate::engine::RenderCell;
use crate::grid::CellWidth;
use crate::history::RowMeta;

/// 一块选区：从 (行, 缝) 到 (行, 缝)。行是绝对行号（见 `history::HistoryRange`，屏幕第一行是 `end`），
/// 缝 `n` 在第 `n` 格的左边。`start` 不在 `end` 后面；矩形选区两个缝是左右两边。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: (u64, u16),
    pub end: (u64, u16),
    pub block: bool,
}

impl Span {
    /// 第 `row` 行选中哪些格（还没按宽字符取整）；不在选区里时是空的。
    pub fn columns(&self, row: u64, cols: u16) -> std::ops::Range<usize> {
        if row < self.start.0 || row > self.end.0 {
            return 0..0;
        }
        let (from, to) = if self.block {
            (self.start.1.min(self.end.1), self.start.1.max(self.end.1))
        } else {
            let from = if row == self.start.0 { self.start.1 } else { 0 };
            let to = if row == self.end.0 { self.end.1 } else { cols };
            (from, to)
        };
        let to = usize::from(to.min(cols));
        usize::from(from).min(to)..to
    }
}

/// 按宽字符取整：有一半落在范围里就整个算。
pub fn snap(cells: &[RenderCell], range: std::ops::Range<usize>) -> std::ops::Range<usize> {
    let tail = |x: usize| cells.get(x).map(RenderCell::width) == Some(CellWidth::WideTail);
    let (mut from, mut to) = (range.start, range.end.min(cells.len()));
    if from >= to {
        return from..from;
    }
    if tail(from) {
        from = from.saturating_sub(1);
    }
    if tail(to) {
        to += 1;
    }
    from..to
}

fn blank(c: &RenderCell) -> bool {
    matches!(c.text(), "" | " ") && c.width() == CellWidth::Narrow
}

/// 一行一行接成文本。
#[derive(Debug)]
pub(crate) struct Builder {
    span: Span,
    cols: u16,
    max: usize,
    out: String,
    /// 上一行折到这一行：直接接上。
    joined: bool,
    started: bool,
    truncated: bool,
}

impl Builder {
    pub fn new(span: Span, cols: u16, max: usize) -> Builder {
        Builder {
            span,
            cols,
            max,
            out: String::new(),
            joined: false,
            started: false,
            truncated: false,
        }
    }

    /// 接上第 `row` 行；放不下了返回 false。`cells` 可以比屏幕窄：没给的是行尾的空白。
    pub fn row(&mut self, row: u64, cells: &[RenderCell], meta: RowMeta) -> bool {
        let columns = self.span.columns(row, self.cols);
        let end = columns.end;
        let range = snap(cells, columns.clone());
        let picked = cells.get(range.clone()).unwrap_or(&[]);
        let flows = meta.wrapped && !self.span.block && row < self.span.end.0;
        // 行尾的空白是没写过的，不是内容。范围停在行中间、后面还有字时，选到的空格是内容；
        // 折到下一行的行，写满了的空格也是内容，只有为宽字符空出来的那一格不是。
        let (mut keep, mut pad) = (picked.len(), 0);
        if flows {
            pad = end.saturating_sub(cells.len().max(columns.start));
            if meta.hole && pad > 0 {
                pad -= 1;
            } else if meta.hole && picked.last().is_some_and(blank) {
                keep -= 1;
            }
        } else if self.span.block || cells.iter().skip(range.end).all(blank) {
            keep = picked.iter().rposition(|c| !blank(c)).map_or(0, |i| i + 1);
        }
        if self.started && !self.joined {
            self.out.push('\n');
        }
        for c in &picked[..keep] {
            match c.text() {
                "" if c.width() == CellWidth::WideTail => {}
                "" => self.out.push(' '),
                text => self.out.push_str(text),
            }
        }
        self.out.extend(std::iter::repeat_n(' ', pad));
        (self.started, self.joined) = (true, flows);
        if self.out.len() > self.max {
            let mut at = self.max;
            while !self.out.is_char_boundary(at) {
                at -= 1;
            }
            self.out.truncate(at);
            self.truncated = true;
        }
        !self.truncated
    }

    /// 文本，以及是不是因为太长截断了。
    pub fn finish(self) -> (String, bool) {
        (self.out, self.truncated)
    }
}
