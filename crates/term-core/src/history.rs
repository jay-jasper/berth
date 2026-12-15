//! 滚动历史（S4a 规格 6.9、S4b 规格 5.4）：主屏滚出顶部的行。按实际占用的字节封顶，超了从最旧的一端整块丢。
//!
//! 行一块一块地存（每块约 64 KiB）：一块里所有行的文字连成一串，样式存成「从哪一列起是哪支画笔」，画笔在
//! 块里去重；行尾的空白不存，整行都是单字节字符时不存每格的长度。滚走一行就是往最后一块的几个缓冲后面接
//! 一段，不为每一行单独分配内存。

use std::collections::VecDeque;

use crate::engine::{MarkKind, RenderCell};
use crate::grid::{CellText, CellWidth, FullCell, Pen, Row};

/// 默认的上限：16 MiB（120 列的普通文本约十二万行）。
pub const DEFAULT_SCROLLBACK_BYTES: usize = 16 * 1024 * 1024;

/// 一块大约多少字节。上限很小时块也跟着小，免得一丢就丢掉大半。
const CHUNK_BYTES: usize = 64 * 1024;

/// 历史现在有多少。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScrollbackStats {
    pub rows: usize,
    /// 占用（字节，按缓冲的容量算）。
    pub bytes: usize,
    /// 上限（字节）；0 = 不留历史。
    pub limit: usize,
}

/// 历史的范围，用**绝对行号**：从开始记历史以来滚走的第几行。屏幕第一行的绝对行号就是 `end`。
///
/// 同一个 `epoch` 里，一个行号的内容永远不变（只会因为淘汰而没有了）。取回行、清空历史之后 `epoch` 加一。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HistoryRange {
    pub first: u64,
    pub end: u64,
    pub epoch: u64,
}

/// 导出的一行历史：按现在的屏幕宽度给（短了补空、长了截断）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryRow {
    pub cells: Vec<RenderCell>,
    /// 这一行是写满之后折到下一行的（不是程序自己换的行）。
    pub wrapped: bool,
    /// shell 集成（OSC 133）标在这一行上的标记（提示符那一行通常同时有「提示符开始」与「命令开始」）。
    pub marks: RowMarks,
    /// 这一行是哪条命令的提示符。
    pub command: Option<crate::commands::CommandMark>,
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
    /// 折行时这一行写满了多少格（最后一格放不下宽字符、空着的不算）。之后改过宽度的话，后面的格子不是内容。
    pub full: u16,
    pub marks: RowMarks,
    /// 这一行是哪条命令的提示符（`commands` 的编号）；0 = 不是。
    pub command: u32,
}

/// 一行在块里的位置：各个缓冲到哪里为止（从上一行的结尾开始）。
#[derive(Clone, Copy, Debug, Default)]
struct Entry {
    text: u32,
    lens: u32,
    runs: u32,
    pens: u32,
    /// 存了多少格（行尾的空白不算）。
    used: u16,
    meta: RowMeta,
}

#[derive(Clone, Debug, Default)]
struct Chunk {
    /// 第一行是从开始记历史以来的第几行（清空之后不归零）。
    first: usize,
    rows: Vec<Entry>,
    /// 各行各格的文字连在一起。
    text: String,
    /// 每格文字的字节数；0 = 宽字符的后半格。整行都是单字节的行不存。
    lens: Vec<u8>,
    /// 画笔从哪一列起变成 `pens` 里的哪一支；第一段之前是默认画笔。
    runs: Vec<(u16, u16)>,
    pens: Vec<Pen>,
}

/// 找重复的画笔时往回看几支：日志之类的输出来回用的就是那么几支。
const PEN_WINDOW: usize = 16;

impl Chunk {
    fn bytes(&self) -> usize {
        size_of::<Chunk>()
            + self.rows.capacity() * size_of::<Entry>()
            + self.text.capacity()
            + self.lens.capacity()
            + self.runs.capacity() * size_of::<(u16, u16)>()
            + self.pens.capacity() * size_of::<Pen>()
    }

    /// 该换新的一块了。
    fn full(&self, target: usize) -> bool {
        let len = self.rows.len() * size_of::<Entry>()
            + self.text.len()
            + self.lens.len()
            + self.runs.len() * size_of::<(u16, u16)>()
            + self.pens.len() * size_of::<Pen>();
        // 画笔的编号是 16 位；一行最多用 `MAX_COLS` 支新的。
        len >= target || self.pens.len() + usize::from(crate::MAX_COLS) > usize::from(u16::MAX)
    }

    /// 不会再往里加了：多占的还回去。
    fn close(&mut self) {
        self.rows.shrink_to_fit();
        self.text.shrink_to_fit();
        self.lens.shrink_to_fit();
        self.runs.shrink_to_fit();
        self.pens.shrink_to_fit();
    }

    fn push(&mut self, row: Row<'_>, meta: RowMeta) {
        let row = row.trimmed();
        let (text, lens) = (self.text.len(), self.lens.len());
        let (runs, pens) = (&mut self.runs, &mut self.pens);
        row.encode(&mut self.text, &mut self.lens, |x, pen| {
            let recent = pens.len().saturating_sub(PEN_WINDOW);
            let n = match pens[recent..].iter().rposition(|p| *p == pen) {
                Some(i) => recent + i,
                None => {
                    pens.push(pen);
                    pens.len() - 1
                }
            };
            runs.push((x, n as u16));
        });
        // 每格正好一个字节：长度表是多余的。（宽字符的头至少两个字节，不会凑巧相等又混着别的长度：
        // 那样的行一定有 0 或大于 1 的长度。）
        if self.text.len() - text == row.len() && self.lens[lens..].iter().all(|n| *n == 1) {
            self.lens.truncate(lens);
        }
        self.rows.push(Entry {
            text: self.text.len() as u32,
            lens: self.lens.len() as u32,
            runs: self.runs.len() as u32,
            pens: self.pens.len() as u32,
            used: row.len() as u16,
            meta,
        });
    }

    fn before(&self, i: usize) -> Entry {
        i.checked_sub(1).map_or(Entry::default(), |i| self.rows[i])
    }

    /// 去掉最后一行，连同它带来的画笔（前面的行不会用到后来才有的）：留着的话，画笔里的超链接一直算有人用。
    fn pop(&mut self) {
        self.rows.pop();
        let end = self.before(self.rows.len());
        self.text.truncate(end.text as usize);
        self.lens.truncate(end.lens as usize);
        self.runs.truncate(end.runs as usize);
        self.pens.truncate(end.pens as usize);
    }

    /// 把第 `i` 行展开成 `cols` 格宽：短了补空白，长了截断（切到宽字符中间的整个去掉）。
    fn expand(&self, i: usize, cols: u16) -> (Vec<FullCell>, RowMeta) {
        let (from, to) = (self.before(i), self.rows[i]);
        let mut text = &self.text[from.text as usize..to.text as usize];
        let lens = &self.lens[from.lens as usize..to.lens as usize];
        let mut runs = self.runs[from.runs as usize..to.runs as usize]
            .iter()
            .peekable();
        let len_at = |x: usize| usize::from(lens.get(x).copied().unwrap_or(1));
        let cols = usize::from(cols);
        let used = usize::from(to.used);
        let mut out = vec![FullCell::BLANK; cols];
        let mut pen = Pen::DEFAULT;
        for (x, cell) in out.iter_mut().enumerate().take(used) {
            while let Some((_, n)) = runs.next_if(|(start, _)| usize::from(*start) <= x) {
                pen = self.pens[usize::from(*n)];
            }
            let (s, rest) = text.split_at(len_at(x));
            text = rest;
            *cell = FullCell {
                text: CellText::from_str(s),
                pen,
                width: if s.is_empty() {
                    CellWidth::WideTail
                } else if x + 1 < used && len_at(x + 1) == 0 {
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
        (out, to.meta)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct History {
    /// 最旧的在前；最后一块还在往里加。没有空的块。
    chunks: VecDeque<Chunk>,
    /// 除了最后一块，别的一共占多少字节。
    closed: usize,
    limit: usize,
    /// 一块都没有时，下一行是第几行。
    next: usize,
    epoch: u64,
}

impl History {
    pub fn new(limit: usize) -> History {
        History {
            chunks: VecDeque::new(),
            closed: 0,
            limit,
            next: 0,
            epoch: 0,
        }
    }

    fn bytes(&self) -> usize {
        self.closed + self.chunks.back().map_or(0, Chunk::bytes)
    }

    pub fn stats(&self) -> ScrollbackStats {
        ScrollbackStats {
            rows: self.len(),
            bytes: self.bytes(),
            limit: self.limit,
        }
    }

    pub fn len(&self) -> usize {
        match (self.chunks.front(), self.chunks.back()) {
            (Some(first), Some(last)) => last.first + last.rows.len() - first.first,
            _ => 0,
        }
    }

    pub fn range(&self) -> HistoryRange {
        let end = self.end();
        HistoryRange {
            first: (end - self.len()) as u64,
            end: end as u64,
            epoch: self.epoch,
        }
    }

    /// 历史里的东西变了（图片被删）：之前给出去的行作废。
    pub fn changed(&mut self) {
        self.epoch += 1;
    }

    fn end(&self) -> usize {
        self.chunks
            .back()
            .map_or(self.next, |c| c.first + c.rows.len())
    }

    /// 全丢掉。行号接着往下数，不归零。
    pub fn clear(&mut self) {
        self.next = self.end();
        self.epoch += 1;
        self.chunks.clear();
        self.closed = 0;
    }

    /// 一行滚出了屏幕。放不下就从最旧的一端整块丢；一行自己就比上限大的不留。
    pub fn push(&mut self, row: Row<'_>, meta: RowMeta) {
        if self.limit == 0 {
            return;
        }
        let target = CHUNK_BYTES.min(self.limit / 8);
        if self.chunks.back().is_none_or(|c| c.full(target)) {
            let first = self.end();
            if let Some(last) = self.chunks.back_mut() {
                last.close();
                self.closed += last.bytes();
            }
            self.chunks.push_back(Chunk {
                first,
                ..Chunk::default()
            });
        }
        if let Some(last) = self.chunks.back_mut() {
            last.push(row, meta);
        }
        while self.bytes() > self.limit {
            if self.chunks.len() == 1 {
                // 只剩正在写的这一块还超：缓冲翻倍时多要了，或者这一行自己比上限还大（上限很小时才会，
                // 这时前面的也已经丢了）。
                self.squeeze();
                break;
            }
            if let Some(old) = self.chunks.pop_front() {
                self.closed -= old.bytes();
            }
        }
    }

    fn squeeze(&mut self) {
        if let Some(last) = self.chunks.back_mut() {
            last.close();
            if last.bytes() > self.limit {
                self.clear();
            }
        }
    }

    /// 取回最新的一行（屏幕变高时用）。
    pub fn pop(&mut self, cols: u16) -> Option<(Vec<FullCell>, RowMeta)> {
        let last = self.chunks.back_mut()?;
        let row = last.expand(last.rows.len() - 1, cols);
        last.pop();
        // 编号退回去了，之后滚走的行会重用它。
        self.epoch += 1;
        if last.rows.is_empty() {
            self.next = last.first;
            self.chunks.pop_back();
            self.closed -= self.chunks.back().map_or(0, Chunk::bytes);
        }
        Some(row)
    }

    /// 第 `index` 行存着的文字与各格的字节数（空 = 每格一个字节），不展开内容。行尾的空白没有存。
    pub fn text(&self, index: usize) -> Option<(&str, &[u8], u16, RowMeta)> {
        let at = self.chunks.front()?.first + index;
        let i = self.chunks.partition_point(|c| c.first <= at) - 1;
        let chunk = &self.chunks[i];
        let to = chunk.rows.get(at - chunk.first)?;
        let from = chunk.before(at - chunk.first);
        Some((
            &chunk.text[from.text as usize..to.text as usize],
            &chunk.lens[from.lens as usize..to.lens as usize],
            to.used,
            to.meta,
        ))
    }

    /// 第 `index` 行的标记（0 = 最旧的），不展开内容。
    pub fn meta(&self, index: usize) -> Option<RowMeta> {
        let at = self.chunks.front()?.first + index;
        let i = self.chunks.partition_point(|c| c.first <= at) - 1;
        let chunk = &self.chunks[i];
        Some(chunk.rows.get(at - chunk.first)?.meta)
    }

    /// 第 `index` 行（0 = 最旧的）。
    pub fn row(&self, index: usize, cols: u16) -> Option<(Vec<FullCell>, RowMeta)> {
        let at = self.chunks.front()?.first + index;
        let i = self.chunks.partition_point(|c| c.first <= at) - 1;
        let chunk = &self.chunks[i];
        let row = at - chunk.first;
        (row < chunk.rows.len()).then(|| chunk.expand(row, cols))
    }

    /// 第 `index` 行存着的那些格（行尾的空白没有存，所以可能比屏幕窄；最多 `cols` 格）。
    /// 拼选区的文本用：不为每一行展开一整行的空白。
    pub fn stored_row(&self, index: usize, cols: u16) -> Option<(Vec<FullCell>, RowMeta)> {
        let at = self.chunks.front()?.first + index;
        let i = self.chunks.partition_point(|c| c.first <= at) - 1;
        let chunk = &self.chunks[i];
        let row = at - chunk.first;
        let used = chunk.rows.get(row)?.used;
        Some(chunk.expand(row, used.min(cols)))
    }

    /// 历史里用到的超链接编号（回收时要知道哪些还有人用）。
    pub fn links(&self) -> impl Iterator<Item = u16> {
        self.chunks
            .iter()
            .flat_map(|c| c.pens.iter().map(|p| p.link))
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
        let mut c = Chunk::default();
        c.push(g.row(0), RowMeta::default());
        assert_eq!((c.text.as_str(), c.lens.len()), ("ab  cd", 0));
        // 四段，两支画笔。
        assert_eq!((c.runs.len(), c.pens.len()), (4, 2));
        let expand = |cols| c.expand(0, cols).0;
        assert_eq!(expand(10), row);
        // 窄了截断，宽了补空白。
        assert_eq!(expand(3), row[..3]);
        assert_eq!(expand(12)[..10], row[..]);
        assert_eq!(expand(12)[11], FullCell::BLANK);
        // 带背景色的行尾空格不是「空白」，要留着。
        let mut tail = grid(2, "a ");
        tail.edit_pen(1, 0, |pen| pen.bg = Color::Indexed(4));
        c.push(tail.row(0), RowMeta::default());
        assert_eq!(c.rows[1].used, 2);
        assert!(c.expand(1, 2).0.into_iter().eq(tail.row(0).iter()));
    }

    /// 各种行随便进、随便取回，和一份逐行存的模型比；字节数一直不超上限。
    #[test]
    fn chunks_behave_like_a_queue_of_rows() {
        let mut seed = 0x2545_F491_4F6C_DD1D_u64;
        let mut rand = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let limit = 64 * 1024;
        let mut h = History::new(limit);
        let mut model: VecDeque<(Vec<FullCell>, RowMeta)> = VecDeque::new();
        for step in 0..30_000 {
            if rand(5) == 0 {
                let got = h.pop(30);
                assert_eq!(got, model.pop_back());
            } else {
                let mut g = Grid::new(30, 1);
                let mut x = 0;
                while x + 1 < 30 && rand(12) > 0 {
                    let mut pen = Pen::DEFAULT;
                    pen.fg = Color::Indexed(rand(40) as u8 / 8);
                    let wide = rand(6) == 0;
                    let c = if wide {
                        '中'
                    } else {
                        ['a', ' ', 'é'][rand(3) as usize]
                    };
                    g.put(x, 0, c, pen, wide);
                    if rand(8) == 0 {
                        g.append(x, 0, '\u{301}');
                    }
                    x += if wide { 2 } else { 1 };
                }
                let meta = RowMeta {
                    wrapped: rand(2) == 0,
                    ..RowMeta::default()
                };
                h.push(g.row(0), meta);
                model.push_back((g.row(0).iter().collect(), meta));
            }
            // 丢的只会是最旧的。
            assert!(h.len() <= model.len());
            model.drain(..model.len() - h.len());
            assert!(h.bytes() <= limit);
            let sum: usize = h.chunks.iter().map(Chunk::bytes).sum();
            assert_eq!(h.bytes(), sum);
            if step % 100 == 0 {
                for (i, want) in model.iter().enumerate() {
                    assert_eq!(h.row(i, 30).as_ref(), Some(want));
                }
                assert!(h.row(model.len(), 30).is_none());
            }
        }
        assert!(h.len() > 200);
        while h.pop(30).is_some() {}
        assert_eq!((h.bytes(), h.len()), (0, 0));
    }

    /// 取回的行带走它的画笔：不然里面的超链接一直算有人用，表满了新链接就记不下。
    #[test]
    fn popped_rows_release_their_links() {
        let mut h = History::new(1 << 20);
        let push = |h: &mut History, link| {
            let mut g = grid(10, "x");
            g.edit_pen(0, 0, |pen| pen.link = link);
            h.push(g.row(0), RowMeta::default());
        };
        (1..=3).for_each(|n| push(&mut h, n));
        h.pop(10);
        h.pop(10);
        assert_eq!(h.links().collect::<Vec<_>>(), [1]);
        push(&mut h, 9);
        assert_eq!(h.row(1, 10).unwrap().0[0].pen.link, 9);
        assert_eq!(h.row(0, 10).unwrap().0[0].pen.link, 1);
    }

    #[test]
    fn a_row_larger_than_the_limit_is_not_kept() {
        let mut h = History::new(400);
        h.push(grid(1000, &"x".repeat(1000)).row(0), RowMeta::default());
        assert_eq!((h.len(), h.bytes()), (0, 0));
        h.push(grid(10, "ok").row(0), RowMeta::default());
        assert_eq!(h.len(), 1);
    }
}
