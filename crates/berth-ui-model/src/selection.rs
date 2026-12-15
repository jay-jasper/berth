//! 鼠标选区（S5a 规格 6.4）。只算选中了什么；文本由 daemon 拼（`TextFetch`），因为选区可能跨进手上没有的历史。
//!
//! 行是绝对行号，列是格子之间的缝（缝 `n` 在第 `n` 格左边）：新输出把内容往上推时选区跟着内容走。

use std::ops::Range;

use term_core::selection::Span;
use term_core::{CellWidth, RenderCell};

/// 双击时除了字母、数字，这些也算词的一部分（路径、网址、参数整个选中）。用户可以改。
pub const WORD_CHARS: &str = "-_./~:@%+=";
/// 选词、选逻辑行时往两边最多找多少行。
const MAX_ROWS: u64 = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Cell,
    Word,
    /// 逻辑行：连同自动折行的几段。
    Line,
}

/// (绝对行号, 缝)。
pub(crate) type Point = (u64, u16);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Selection {
    /// 按下的地方（选词、选行时是那个词、那一行）。
    anchor: Range<Point>,
    head: Range<Point>,
    unit: Unit,
    block: bool,
    pub epoch: u64,
    /// 还按着。
    pub dragging: bool,
}

/// 按行号取一行：格子，以及是不是折到下一行。
pub(crate) type Lines<'a> = &'a dyn Fn(u64) -> Option<(&'a [RenderCell], bool)>;

impl Selection {
    pub fn start(
        lines: Lines<'_>,
        words: &str,
        (row, cell, edge): (u64, u16, u16),
        unit: Unit,
        block: bool,
        epoch: u64,
    ) -> Selection {
        let at = expand(lines, words, row, cell, edge, unit);
        Selection {
            anchor: at.clone(),
            head: at,
            unit,
            block: block && unit == Unit::Cell,
            epoch,
            dragging: true,
        }
    }

    /// 正好选中 `span`（不是拖出来的）。
    pub fn of(span: Span, epoch: u64) -> Selection {
        Selection {
            anchor: span.start..span.start,
            head: span.end..span.end,
            unit: Unit::Cell,
            block: span.block,
            epoch,
            dragging: false,
        }
    }

    pub fn is_block(&self) -> bool {
        self.block
    }

    pub fn drag(&mut self, lines: Lines<'_>, words: &str, row: u64, cell: u16, edge: u16) {
        self.head = expand(lines, words, row, cell, edge, self.unit);
    }

    /// 选中的那一块；什么都没选中时是 None。
    pub fn span(&self) -> Option<Span> {
        if self.block {
            let (a, b) = (self.anchor.start, self.head.start);
            return (a.1 != b.1).then_some(Span {
                start: (a.0.min(b.0), a.1),
                end: (a.0.max(b.0), b.1),
                block: true,
            });
        }
        let start = self.anchor.start.min(self.head.start);
        let end = self.anchor.end.max(self.head.end);
        (start != end).then_some(Span {
            start,
            end,
            block: false,
        })
    }
}

fn expand(
    lines: Lines<'_>,
    words: &str,
    row: u64,
    cell: u16,
    edge: u16,
    unit: Unit,
) -> Range<Point> {
    match unit {
        Unit::Cell => (row, edge)..(row, edge),
        Unit::Word => word(lines, words, row, cell),
        Unit::Line => line(lines, row),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Word,
    Blank,
    Other,
}

fn class(cells: &[RenderCell], words: &str, x: usize) -> Class {
    let x = match cells[x].width() {
        CellWidth::WideTail => x.saturating_sub(1),
        _ => x,
    };
    match cells[x].text().chars().next() {
        None | Some(' ') => Class::Blank,
        Some(c) if c.is_alphanumeric() || words.contains(c) => Class::Word,
        Some(_) => Class::Other,
    }
}

/// 这一格所在的词：同一类的连着的一段，跨过自动折行。标点自己算一个。
fn word(lines: Lines<'_>, words: &str, row: u64, cell: u16) -> Range<Point> {
    let at = usize::from(cell);
    let Some((cells, _)) = lines(row).filter(|(cells, _)| at < cells.len()) else {
        return (row, cell)..(row, cell);
    };
    let kind = class(cells, words, at);
    let same = |cells: &[RenderCell], x: usize| class(cells, words, x) == kind;
    if kind == Class::Other {
        let picked = term_core::selection::snap(cells, at..at + 1);
        return (row, picked.start as u16)..(row, picked.end as u16);
    }
    let (mut start, mut end) = ((row, at), (row, at + 1));
    for _ in 0..MAX_ROWS {
        let Some((cells, _)) = lines(start.0) else {
            break;
        };
        start.1 = (0..start.1)
            .rev()
            .find(|x| !same(cells, *x))
            .map_or(0, |x| x + 1);
        // 到了行首：上一行是折过来的就接着找。
        let before = start.0.checked_sub(1).and_then(|r| Some((r, lines(r)?)));
        match before {
            Some((r, (above, true))) if start.1 == 0 => {
                let len = above.len() - hole(above, cells);
                if len == 0 || !same(above, len - 1) {
                    break;
                }
                start = (r, len);
            }
            _ => break,
        }
    }
    for _ in 0..MAX_ROWS {
        let Some((cells, wrapped)) = lines(end.0) else {
            break;
        };
        end.1 = (end.1..cells.len())
            .find(|x| !same(cells, *x))
            .unwrap_or(cells.len());
        match lines(end.0 + 1) {
            Some((next, _))
                if wrapped && end.1 >= cells.len() - hole(cells, next) && same(next, 0) =>
            {
                end = (end.0 + 1, 0);
            }
            _ => break,
        }
    }
    (start.0, start.1 as u16)..(end.0, end.1 as u16)
}

/// 折行处最后一格是不是为下一行开头的宽字符空出来的（是的话 1）。
fn hole(cells: &[RenderCell], next: &[RenderCell]) -> usize {
    let wide = next.first().map(RenderCell::width) == Some(CellWidth::WideHead);
    let blank = cells.len() > 1 && matches!(cells[cells.len() - 1].text(), "" | " ");
    usize::from(wide && blank)
}

fn line(lines: Lines<'_>, row: u64) -> Range<Point> {
    let (mut first, mut last) = (row, row);
    for _ in 0..MAX_ROWS {
        match first.checked_sub(1).and_then(lines) {
            Some((_, true)) => first -= 1,
            _ => break,
        }
    }
    for _ in 0..MAX_ROWS {
        match lines(last) {
            Some((_, true)) if lines(last + 1).is_some() => last += 1,
            _ => break,
        }
    }
    let cols = lines(last).map_or(0, |(cells, _)| cells.len());
    (first, 0)..(last, cols as u16)
}

#[cfg(test)]
mod tests {
    use super::*;
    use term_core::{TermEngine, Terminal};

    /// 用一块屏幕当行的来源（没有历史，行号从 0 起）。
    fn pick(cols: u16, s: &str, row: u64, cell: u16, unit: Unit) -> Range<Point> {
        let mut t = Terminal::new(cols, 6);
        t.feed(s.as_bytes(), &mut Vec::new());
        let g = t.snapshot();
        let n = usize::from(cols);
        let wrapped: Vec<bool> = (0..6).map(|y| t.row_wrapped(y)).collect();
        let lines = |at: u64| {
            let y = at as usize;
            Some((g.cells.get(y * n..(y + 1) * n)?, wrapped[y]))
        };
        expand(&lines, WORD_CHARS, row, cell, cell, unit)
    }

    #[test]
    fn words_include_paths_and_cross_wrapped_rows() {
        let s = "ls ~/a-b/c.rs (x) 中文 y";
        assert_eq!(pick(40, s, 0, 5, Unit::Word), (0, 3)..(0, 13));
        assert_eq!(pick(40, s, 0, 2, Unit::Word), (0, 2)..(0, 3));
        assert_eq!(pick(40, s, 0, 14, Unit::Word), (0, 14)..(0, 15));
        // 宽字符：点在后半格上也一样。
        assert_eq!(pick(40, s, 0, 19, Unit::Word), (0, 18)..(0, 22));
        assert_eq!(pick(40, s, 0, 21, Unit::Word), (0, 18)..(0, 22));
        // 折成三行的网址，从中间点。
        let url = "see https://example.com/some/long/path ok";
        assert_eq!(pick(15, url, 1, 3, Unit::Word), (0, 4)..(2, 8));
        // 折行处为宽字符空出来的一格不打断词。
        assert_eq!(pick(5, "中文汉字词语", 0, 1, Unit::Word), (0, 0)..(2, 4));
        assert_eq!(pick(5, "中文汉字词语", 2, 1, Unit::Word), (0, 0)..(2, 4));
        // 真的换行不接。
        assert_eq!(pick(3, "abc\r\ndef", 0, 1, Unit::Word), (0, 0)..(0, 3));
    }

    #[test]
    fn lines_are_logical_lines() {
        let s = "first\r\nabcdefghijklmno\r\nlast";
        assert_eq!(pick(6, s, 2, 1, Unit::Line), (1, 0)..(3, 6));
        assert_eq!(pick(6, s, 0, 1, Unit::Line), (0, 0)..(0, 6));
        // 屏幕最底下的空行也能选。
        assert_eq!(pick(6, s, 5, 0, Unit::Line), (5, 0)..(5, 6));
    }

    #[test]
    fn dragging_works_both_ways_and_keeps_the_first_word() {
        let none = |_: u64| None;
        let mut s = Selection::start(&none, WORD_CHARS, (5, 4, 4), Unit::Cell, false, 0);
        assert_eq!(s.span(), None);
        s.drag(&none, WORD_CHARS, 4, 7, 8);
        let span = s.span().unwrap();
        assert_eq!((span.start, span.end), ((4, 8), (5, 4)));
        // 矩形：左右、上下都可以反着拖；没有宽度就是没选。
        let mut s = Selection::start(&none, WORD_CHARS, (5, 4, 4), Unit::Cell, true, 0);
        s.drag(&none, WORD_CHARS, 3, 1, 1);
        let span = s.span().unwrap();
        assert_eq!((span.start, span.end, span.block), ((3, 4), (5, 1), true));
        s.drag(&none, WORD_CHARS, 9, 4, 4);
        assert_eq!(s.span(), None);
    }
}
