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
        self.0 & !RowMarks::BOOKMARK == 0
    }

    /// 用户打的书签（不是程序说的）：和标记一样跟着行走，所以放在一起，不多占地方。
    const BOOKMARK: u8 = 16;

    pub(crate) fn bookmarked(self) -> bool {
        self.0 & RowMarks::BOOKMARK != 0
    }

    pub(crate) fn set_bookmark(&mut self, on: bool) {
        self.0 = self.0 & !RowMarks::BOOKMARK | if on { RowMarks::BOOKMARK } else { 0 };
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
    /// 长度表没存：每格正好一个字（`char_width` 是 2 的后面跟一格后半格），从文字推得出来（`derive_lens`）。
    derived: bool,
    meta: RowMeta,
}

/// 每格正好一个字时的长度表：每个字一格，宽的（`char_width` 为 2）后面跟一格后半格（0）。
/// 中文的行这样省下长度表（每格一个字节，占一行的三分之一上下）。
fn derive_lens(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for c in text.chars() {
        out.push(c.len_utf8() as u8);
        if crate::width::char_width(c) == 2 {
            out.push(0);
        }
    }
    out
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
    /// 有书签的是第几行，升序。
    bookmarks: Vec<u32>,
}

/// 画笔在这一块里的编号：最近用过的就复用，没有就加一支。
fn intern(pens: &mut Vec<Pen>, pen: Pen) -> u16 {
    let recent = pens.len().saturating_sub(PEN_WINDOW);
    let n = match pens[recent..].iter().rposition(|p| *p == pen) {
        Some(i) => recent + i,
        None => {
            pens.push(pen);
            pens.len() - 1
        }
    };
    n as u16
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
            runs.push((x, intern(pens, pen)));
        });
        self.finish_row(text, lens, row.len(), meta);
    }

    /// 同 `push`，从展开的格子写（重排用：不必先放进一个网格）。
    fn push_cells(&mut self, cells: &[FullCell], meta: RowMeta) {
        let used = cells
            .iter()
            .rposition(|c| *c != FullCell::BLANK)
            .map_or(0, |i| i + 1);
        let (text, lens) = (self.text.len(), self.lens.len());
        let mut last = Pen::DEFAULT;
        for (x, cell) in cells[..used].iter().enumerate() {
            if cell.pen != last {
                last = cell.pen;
                let n = intern(&mut self.pens, cell.pen);
                self.runs.push((x as u16, n));
            }
            let s = cell.text.as_str();
            self.text.push_str(s);
            self.lens.push(s.len() as u8);
        }
        self.finish_row(text, lens, used, meta);
    }

    /// 把 `src` 的第 `i` 行原样搬过来（重排时用：不展开、不重新编码）。
    fn copy_row(&mut self, src: &Chunk, i: usize) {
        let (from, to) = (src.before(i), src.rows[i]);
        self.text
            .push_str(&src.text[from.text as usize..to.text as usize]);
        self.lens
            .extend_from_slice(&src.lens[from.lens as usize..to.lens as usize]);
        for (x, n) in &src.runs[from.runs as usize..to.runs as usize] {
            let pen = src.pens[usize::from(*n)];
            let n = intern(&mut self.pens, pen);
            self.runs.push((*x, n));
        }
        self.rows.push(Entry {
            text: self.text.len() as u32,
            lens: self.lens.len() as u32,
            runs: self.runs.len() as u32,
            pens: self.pens.len() as u32,
            used: to.used,
            derived: to.derived,
            meta: to.meta,
        });
        self.note_bookmark();
    }

    /// 记下刚写完的一行。
    fn finish_row(&mut self, text: usize, lens: usize, used: usize, meta: RowMeta) {
        // 每格正好一个字节：长度表是多余的。（宽字符的头至少两个字节，不会凑巧相等又混着别的长度：
        // 那样的行一定有 0 或大于 1 的长度。）
        let mut derived = false;
        if self.text.len() - text == used && self.lens[lens..].iter().all(|n| *n == 1) {
            self.lens.truncate(lens);
        } else if self.lens.len() > lens && derive_lens(&self.text[text..]) == self.lens[lens..] {
            self.lens.truncate(lens);
            derived = true;
        }
        let row_len = used;
        self.rows.push(Entry {
            text: self.text.len() as u32,
            lens: self.lens.len() as u32,
            runs: self.runs.len() as u32,
            pens: self.pens.len() as u32,
            used: row_len as u16,
            derived,
            meta,
        });
        self.note_bookmark();
    }

    /// 刚加的一行有书签：记下。
    fn note_bookmark(&mut self) {
        if self.rows.last().is_some_and(|r| r.meta.marks.bookmarked()) {
            self.bookmarks.push(self.rows.len() as u32 - 1);
        }
    }

    fn before(&self, i: usize) -> Entry {
        i.checked_sub(1).map_or(Entry::default(), |i| self.rows[i])
    }

    /// 第 `i` 行各格的字节数（空 = 每格一个字节）。
    fn lens(&self, i: usize) -> std::borrow::Cow<'_, [u8]> {
        let (from, to) = (self.before(i), self.rows[i]);
        match to.derived {
            true => derive_lens(&self.text[from.text as usize..to.text as usize]).into(),
            false => self.lens[from.lens as usize..to.lens as usize].into(),
        }
    }

    /// 去掉最后一行，连同它带来的画笔（前面的行不会用到后来才有的）：留着的话，画笔里的超链接一直算有人用。
    fn pop(&mut self) {
        self.rows.pop();
        let left = self.rows.len() as u32;
        self.bookmarks.pop_if(|i| *i >= left);
        let end = self.before(self.rows.len());
        self.text.truncate(end.text as usize);
        self.lens.truncate(end.lens as usize);
        self.runs.truncate(end.runs as usize);
        self.pens.truncate(end.pens as usize);
    }

    /// 第 `i` 行存着的各格，一格一格地给（不展开整行；长度表是推出来的行分配一张小表）。
    fn cells(&self, i: usize) -> impl Iterator<Item = FullCell> + '_ {
        let (from, to) = (self.before(i), self.rows[i]);
        let mut text = &self.text[from.text as usize..to.text as usize];
        let lens = self.lens(i);
        let mut runs = self.runs[from.runs as usize..to.runs as usize]
            .iter()
            .peekable();
        let len_at = move |x: usize| usize::from(lens.get(x).copied().unwrap_or(1));
        let used = usize::from(to.used);
        let mut pen = Pen::DEFAULT;
        (0..used).map(move |x| {
            while let Some((_, n)) = runs.next_if(|(start, _)| usize::from(*start) <= x) {
                pen = self.pens[usize::from(*n)];
            }
            let (s, rest) = text.split_at(len_at(x));
            text = rest;
            FullCell {
                text: CellText::from_str(s),
                pen,
                width: if s.is_empty() {
                    CellWidth::WideTail
                } else if x + 1 < used && len_at(x + 1) == 0 {
                    CellWidth::WideHead
                } else {
                    CellWidth::Narrow
                },
            }
        })
    }

    /// 把第 `i` 行展开成 `cols` 格宽：短了补空白，长了截断（切到宽字符中间的整个去掉）。
    fn expand(&self, i: usize, cols: u16) -> (Vec<FullCell>, RowMeta) {
        let (from, to) = (self.before(i), self.rows[i]);
        let mut text = &self.text[from.text as usize..to.text as usize];
        let lens = self.lens(i);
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

/// 正在拼的一行：拼到第几格了、现在的画笔、这一行的文字与长度表从哪里开始。
#[derive(Clone, Copy, Debug)]
struct Build {
    x: u16,
    pen: Pen,
    text: usize,
    lens: usize,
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
    /// 正在拼的一行（重排的快路）。
    build: Option<Build>,
}

impl History {
    pub fn new(limit: usize) -> History {
        History {
            chunks: VecDeque::new(),
            closed: 0,
            limit,
            next: 0,
            epoch: 0,
            build: None,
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

    /// 一个空的历史，行号从这一份的第一行接着编、`epoch` 加一（重排用：内容换了，旧行号作废）。
    pub fn renumbered(&self) -> History {
        let range = self.range();
        History {
            chunks: VecDeque::new(),
            closed: 0,
            limit: self.limit,
            next: range.first as usize,
            epoch: self.epoch + 1,
            build: None,
        }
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
        if let Some(chunk) = self.open_chunk() {
            chunk.push(row, meta);
            self.trim();
        }
    }

    /// 同 `push`，从展开的格子写（重排用）。
    pub(crate) fn push_cells(&mut self, cells: &[FullCell], meta: RowMeta) {
        if let Some(chunk) = self.open_chunk() {
            chunk.push_cells(cells, meta);
            self.trim();
        }
    }

    /// 把 `src` 的第 `index` 行原样搬过来（重排用）。
    pub(crate) fn copy_row_from(&mut self, src: &History, index: usize) {
        let Some((chunk, i)) = src.locate(index) else {
            return;
        };
        if let Some(dst) = self.open_chunk() {
            dst.copy_row(chunk, i);
            self.trim();
        }
    }

    /// 第 `index` 行在哪一块的第几行。
    fn locate(&self, index: usize) -> Option<(&Chunk, usize)> {
        let at = self.chunks.front()?.first + index;
        let i = self.chunks.partition_point(|c| c.first <= at) - 1;
        let chunk = &self.chunks[i];
        let row = at - chunk.first;
        (row < chunk.rows.len()).then_some((chunk, row))
    }

    /// 有书签的行（绝对行号，升序）。
    pub(crate) fn bookmarks(&self) -> impl Iterator<Item = u64> + '_ {
        self.chunks.iter().flat_map(|c| {
            let at = |i: &u32| (c.first + *i as usize) as u64;
            c.bookmarks.iter().map(at)
        })
    }

    /// 第 `index` 行打上、去掉书签。
    pub(crate) fn set_bookmark(&mut self, index: usize, on: bool) {
        let Some((first, i)) = self.locate(index).map(|(c, i)| (c.first, i)) else {
            return;
        };
        let at = self.chunks.partition_point(|c| c.first < first);
        let c = &mut self.chunks[at];
        c.rows[i].meta.marks.set_bookmark(on);
        match (c.bookmarks.binary_search(&(i as u32)), on) {
            (Err(to), true) => c.bookmarks.insert(to, i as u32),
            (Ok(from), false) => {
                c.bookmarks.remove(from);
            }
            _ => {}
        }
    }

    /// 第 `index` 行存着的各格（行尾的空白没存）与它的标记，一格一格地给。
    pub(crate) fn row_cells(
        &self,
        index: usize,
    ) -> Option<(impl Iterator<Item = FullCell> + '_, RowMeta)> {
        let (chunk, i) = self.locate(index)?;
        Some((chunk.cells(i), chunk.rows[i].meta))
    }

    /// 第 `index` 行第 `x` 格的画笔。
    pub(crate) fn pen_at(&self, index: usize, x: u16) -> Pen {
        let Some((chunk, i)) = self.locate(index) else {
            return Pen::DEFAULT;
        };
        let (from, to) = (chunk.before(i), chunk.rows[i]);
        chunk.runs[from.runs as usize..to.runs as usize]
            .iter()
            .take_while(|(rx, _)| *rx <= x)
            .last()
            .map_or(Pen::DEFAULT, |(_, n)| chunk.pens[usize::from(*n)])
    }

    /// 开始拼一行（重排的快路：`append_cells`、`append_spaces`，最后 `finish_row`）。
    pub(crate) fn begin_row(&mut self) {
        if let Some(dst) = self.open_chunk() {
            let (text, lens) = (dst.text.len(), dst.lens.len());
            self.build = Some(Build {
                x: 0,
                pen: Pen::DEFAULT,
                text,
                lens,
            });
        }
    }

    /// 把 `src` 第 `index` 行的第 `from..to` 格接到正在拼的行后面（按字节搬，不展开）。
    /// 调用的一方保证不切开宽字符。
    pub(crate) fn append_cells(&mut self, src: &History, index: usize, from: u16, to: u16) {
        let (Some(mut b), Some((chunk, i))) = (self.build, src.locate(index)) else {
            return;
        };
        let Some(dst) = self.chunks.back_mut() else {
            return;
        };
        let (start, end) = (chunk.before(i), chunk.rows[i]);
        let runs = &chunk.runs[start.runs as usize..end.runs as usize];
        // `from` 那一格的画笔，与这一段里换画笔的地方。
        let at_from = runs
            .iter()
            .take_while(|(rx, _)| *rx <= from)
            .last()
            .map_or(Pen::DEFAULT, |(_, n)| chunk.pens[usize::from(*n)]);
        let changes = std::iter::once((from, at_from)).chain(
            runs.iter()
                .filter(|(rx, _)| *rx > from && *rx < to)
                .map(|(rx, n)| (*rx, chunk.pens[usize::from(*n)])),
        );
        for (rx, p) in changes {
            if p != b.pen {
                b.pen = p;
                let n = intern(&mut dst.pens, p);
                dst.runs.push((b.x + (rx - from), n));
            }
        }
        let text = &chunk.text[start.text as usize..end.text as usize];
        let lens = chunk.lens(i);
        let (from, to) = (usize::from(from), usize::from(to));
        let (a, z) = match lens.is_empty() {
            // 每格一个字节。
            true => {
                dst.lens.extend(std::iter::repeat_n(1, to - from));
                (from, to)
            }
            false => {
                dst.lens.extend_from_slice(&lens[from..to]);
                let a: usize = lens[..from].iter().map(|n| usize::from(*n)).sum();
                let n: usize = lens[from..to].iter().map(|n| usize::from(*n)).sum();
                (a, a + n)
            }
        };
        dst.text.push_str(&text[a..z]);
        b.x += (to - from) as u16;
        self.build = Some(b);
    }

    /// 正在拼的行后面接 `n` 个用 `pen` 的空格。
    pub(crate) fn append_spaces(&mut self, n: u16, pen: Pen) {
        let (Some(mut b), Some(dst)) = (self.build, self.chunks.back_mut()) else {
            return;
        };
        if n == 0 {
            return;
        }
        if pen != b.pen {
            let k = intern(&mut dst.pens, pen);
            dst.runs.push((b.x, k));
            b.pen = pen;
        }
        dst.text.extend(std::iter::repeat_n(' ', usize::from(n)));
        dst.lens.extend(std::iter::repeat_n(1, usize::from(n)));
        b.x += n;
        self.build = Some(b);
    }

    /// 拼到第几格了。
    pub(crate) fn built(&self) -> u16 {
        self.build.map_or(0, |b| b.x)
    }

    /// 拼完一行。
    pub(crate) fn finish_row(&mut self, meta: RowMeta) {
        let (Some(b), Some(dst)) = (self.build.take(), self.chunks.back_mut()) else {
            return;
        };
        dst.finish_row(b.text, b.lens, usize::from(b.x), meta);
        self.trim();
    }

    /// 第 `index` 行存了几格、标记（不展开）。
    pub(crate) fn shape(&self, index: usize) -> Option<(u16, RowMeta)> {
        let (chunk, i) = self.locate(index)?;
        let e = chunk.rows[i];
        Some((e.used, e.meta))
    }

    /// 要写的那一块（满了就开新的）；不留历史时是 None。
    fn open_chunk(&mut self) -> Option<&mut Chunk> {
        if self.limit == 0 {
            // 不留历史也照样编号：滚走的行占一个号，屏幕上的行号才跟着走。
            self.next += 1;
            return None;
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
        self.chunks.back_mut()
    }

    /// 砍到 `bytes` 字节以下：从最旧的一端整块丢（正在写的那块留着）。上限不变，之后照常长回去
    ///（daemon 的全局内存预算用：没人看的 pane 先让出来）。
    pub fn trim_to(&mut self, bytes: usize) {
        while self.bytes() > bytes && self.chunks.len() > 1 {
            if let Some(old) = self.chunks.pop_front() {
                self.closed -= old.bytes();
            }
        }
    }

    /// 超了上限：从最旧的一端整块丢。
    fn trim(&mut self) {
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
    pub fn text(&self, index: usize) -> Option<(&str, std::borrow::Cow<'_, [u8]>, u16, RowMeta)> {
        let at = self.chunks.front()?.first + index;
        let i = self.chunks.partition_point(|c| c.first <= at) - 1;
        let chunk = &self.chunks[i];
        let to = chunk.rows.get(at - chunk.first)?;
        let from = chunk.before(at - chunk.first);
        Some((
            &chunk.text[from.text as usize..to.text as usize],
            chunk.lens(at - chunk.first),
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
    fn rows_of_whole_characters_do_not_store_their_lengths() {
        use crate::engine::TermEngine;
        let mut t = crate::Terminal::with_scrollback(20, 2, 1 << 20);
        let lines = ["中文 ab 字", "e\u{301}x 中", "plain", "end"];
        for l in lines {
            t.feed(format!("{l}\r\n").as_bytes(), &mut Vec::new());
        }
        let h = &t.screen.history;
        let chunk = h.chunks.back().unwrap();
        let derived: Vec<bool> = chunk.rows.iter().map(|r| r.derived).collect();
        // 中文的行推得出来；带组合字符的（一格两个码点）推不出来，照旧存；ASCII 的本来就不存。
        assert_eq!(derived, [true, false, false]);
        assert_eq!(
            chunk.lens.len(),
            5,
            "only the combining row keeps its table"
        );
        for (i, l) in lines[..3].iter().enumerate() {
            let (text, lens, ..) = h.text(i).unwrap();
            assert_eq!(text, *l);
            let row = t.history_row(i).unwrap();
            let shown: String = row.cells.iter().map(|c| c.text()).collect();
            assert_eq!(shown.trim_end(), *l);
            assert_eq!(
                lens.iter().filter(|n| **n == 0).count(),
                row.cells
                    .iter()
                    .filter(|c| c.width() == crate::CellWidth::WideTail)
                    .count()
            );
        }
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
