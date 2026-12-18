//! 改宽度时重排（S6b）：把主屏与历史里写满折到下一行的那些行拼回逻辑行，按新的宽度重新切。
//!
//! 边读边切：读到一格就放进新的一行，不先拼出整段逻辑行。自己一行、新宽度放得下的历史行原样搬过去，不展开。
//! 旧历史与新历史同时在内存里，峰值约是两份。

use std::collections::VecDeque;

use crate::grid::{CellWidth, FullCell, Grid, Pen};
use crate::history::{History, RowMeta};

/// 一段逻辑行最多拼多少格：没有换行的超长输出在这里断开。
const MAX_LINE: usize = 1 << 16;
/// 点的下标里，这个表示光标。
const CURSOR: usize = usize::MAX;

/// (绝对行号, 列)。
pub(crate) type Point = (u64, u16);

pub(crate) struct Reflowed {
    pub history: History,
    /// 正好 `rows` 行，每行正好 `cols` 格。
    pub screen: Vec<(Vec<FullCell>, RowMeta)>,
    /// 光标的新位置与它是不是「待换行」。
    pub cursor: (u16, u16, bool),
    /// 和传进来的点一一对应的新位置（绝对行号按新的编法），与它是不是「待换行」。
    pub points: Vec<(Point, bool)>,
}

fn blank(c: &FullCell) -> bool {
    *c == FullCell::BLANK
}

/// 还没定去处的一行：切出来的格子，或者原样不动的历史第几行。
enum Pending {
    Cells(Vec<FullCell>, RowMeta),
    Raw(usize),
}

struct Writer<'a> {
    old: &'a History,
    cols: usize,
    history: History,
    pending: VecDeque<Pending>,
    /// 一共切出了几行（新的绝对行号 = `first` + 这个序号）。
    produced: u64,
    first: u64,
    /// 已经写进新历史的行数（前 `committed` 行）。
    committed: u64,
    /// 读到屏幕的行了：之后切出来的都先留着。
    holding: bool,
    points: Vec<(Point, bool)>,
    cursor: Option<(u64, u16, bool)>,
    /// 正在切的这一行。
    cur: Vec<FullCell>,
    /// 这段逻辑行开头那一行的标记（OSC 133、命令编号），只给切出来的第一行。
    line_meta: Option<RowMeta>,
    /// 这段逻辑行已经放了几格。
    line_len: usize,
    /// 宽度 1 放不下宽字符：头换成了空格，它的后半格不要了。
    skip_tail: bool,
}

impl Writer<'_> {
    fn commit_one(&mut self) {
        match self.pending.pop_front() {
            Some(Pending::Cells(cells, meta)) => self.history.push_cells(&cells, meta),
            Some(Pending::Raw(index)) => self.history.copy_row_from(self.old, index),
            None => return,
        }
        self.committed += 1;
    }

    /// 历史里的行直接写进新历史；读到屏幕之后切出来的先留着，最后再定哪些上屏幕。
    fn push(&mut self, row: Pending) {
        self.pending.push_back(row);
        self.produced += 1;
        if !self.holding {
            self.commit_one();
        }
    }

    /// 快路：一段全在历史里、上面没有点的逻辑行（`index..=last`），按存着的字节切，不展开成格子。
    fn fast_line(&mut self, index: usize, last: usize) {
        let old = self.old;
        let cols = self.cols as u16;
        let mut first_meta = old.shape(index).map(|s| s.1);
        self.history.begin_row();
        // 切出一行；`full`：写满了几格（宽字符放不下时，行尾空着的那一格不算）。
        let finish = |w: &mut Writer, wrapped: bool, full: u16, meta: &mut Option<RowMeta>| {
            let mut m = RowMeta {
                wrapped,
                full,
                ..RowMeta::default()
            };
            if let Some(first) = meta.take() {
                (m.marks, m.command) = (first.marks, first.command);
            }
            w.history.finish_row(m);
            w.produced += 1;
            w.committed += 1;
        };
        for i in index..=last {
            let Some((_, lens, used, meta)) = old.text(i) else {
                continue;
            };
            // 宽字符的后半格（长度 0）不能放在一行的开头。
            let tail = |x: u16| lens.get(usize::from(x)).is_some_and(|n| *n == 0);
            let mut spaces = match meta.wrapped {
                true => meta.full.saturating_sub(used),
                false => 0,
            };
            let mut from = 0;
            while from < used || spaces > 0 {
                let built = self.history.built();
                if built == cols {
                    finish(self, true, cols, &mut first_meta);
                    self.history.begin_row();
                    continue;
                }
                let room = cols - built;
                if from >= used {
                    let n = spaces.min(room);
                    self.history.append_spaces(n, Pen::DEFAULT);
                    spaces -= n;
                    continue;
                }
                let mut to = used.min(from + room);
                if to < used && tail(to) {
                    to -= 1;
                }
                if to == from {
                    // 宽字符放不下：剩下那一格用它的背景色空着（和直接写出来一样），换到下一行。
                    // 默认画笔的空白不存（和别的行一样），不然它会算成内容。
                    let pen = FullCell::erased(old.pen_at(i, from)).pen;
                    if pen != Pen::DEFAULT {
                        self.history.append_spaces(room, pen);
                    }
                    finish(self, true, built, &mut first_meta);
                    self.history.begin_row();
                    continue;
                }
                self.history.append_cells(old, i, from, to);
                from = to;
            }
        }
        let full = self.history.built();
        finish(self, false, full, &mut first_meta);
    }

    /// 切出正在切的这一行；`wrapped`：逻辑行还没完。
    fn emit(&mut self, wrapped: bool) {
        let full = self.cur.len();
        self.emit_full(wrapped, full);
    }

    /// 同 `emit`；`full`：写满了几格（宽字符放不下时，最后那一格空着、不算）。
    fn emit_full(&mut self, wrapped: bool, full: usize) {
        let mut cells = std::mem::replace(&mut self.cur, Vec::with_capacity(self.cols));
        let mut meta = RowMeta {
            wrapped,
            full: full as u16,
            ..RowMeta::default()
        };
        if let Some(first) = self.line_meta.take() {
            (meta.marks, meta.command) = (first.marks, first.command);
        }
        cells.resize(self.cols, FullCell::BLANK);
        self.push(Pending::Cells(cells, meta));
    }

    /// 下一格要放的地方：这一行放不下就先切出这一行。
    fn make_room(&mut self, width: usize) {
        if !self.cur.is_empty() && self.cur.len() + width > self.cols {
            self.emit(true);
        }
    }

    /// 放 `c` 之前腾地方。宽字符放不下：剩下那一格用它的背景色空着（和直接写出来一样），换到下一行。
    fn room_for(&mut self, c: &FullCell) {
        if c.width == CellWidth::WideTail {
            return;
        }
        let width = if c.width == CellWidth::WideHead && self.cols >= 2 {
            2
        } else {
            1
        };
        if self.cur.is_empty() || self.cur.len() + width <= self.cols {
            return;
        }
        let full = self.cur.len();
        self.cur.resize(self.cols, FullCell::erased(c.pen));
        self.emit_full(true, full);
    }

    /// 现在放的话，在哪一行、哪一列。
    fn here(&self) -> (u64, u16) {
        (self.first + self.produced, self.cur.len() as u16)
    }

    fn place(&mut self, i: usize, at: (u64, u16), pending: bool) {
        match i {
            CURSOR => self.cursor = Some((at.0, at.1, pending)),
            i => self.points[i] = (at, pending),
        }
    }

    fn feed(&mut self, c: FullCell) {
        match c.width {
            CellWidth::WideTail if self.skip_tail => self.skip_tail = false,
            CellWidth::WideTail => self.cur.push(c),
            CellWidth::WideHead if self.cols < 2 => {
                // 一行连一个宽字符都放不下：换成空格，不切开它。
                self.room_for(&c);
                self.cur.push(FullCell::BLANK);
                self.skip_tail = true;
            }
            CellWidth::WideHead | CellWidth::Narrow => {
                self.room_for(&c);
                self.cur.push(c);
            }
        }
        self.line_len += 1;
    }

    /// 一段逻辑行完了：切出最后一行，把落在内容后面的点放好。
    fn end_line(&mut self, joined: bool, late: &mut Vec<(usize, usize)>) {
        let (row, x) = self.here();
        for (i, extra) in late.drain(..) {
            // 落在行尾或更后面（后面是打的空格）：和直接写出来一样，是「待换行」。
            // shortcut: 超过一行的那些空格不另起新行，光标停在这一行末尾；真遇到再补。
            let pending = usize::from(x) + extra >= self.cols;
            let col = (usize::from(x) + extra).min(self.cols - 1) as u16;
            self.place(i, (row, col), pending);
        }
        self.emit(joined);
        self.line_meta = None;
        self.line_len = 0;
        self.skip_tail = false;
    }
}

/// 主屏 `grid` 与它上面的 `history` 按 `cols` 列、`rows` 行重排。`cursor` 是主屏的光标 (x, y)；
/// `points` 是要跟着内容走的位置（绝对行号）。
/// 从历史第 `index` 行开始的一段逻辑行：全在历史里、上面没有点，就返回它的最后一行。
fn fast_run(
    history: &History,
    index: usize,
    len: u64,
    wanted: &[(u64, u16, usize)],
    cols: u16,
) -> Option<usize> {
    let range = history.range();
    let mut last = index;
    let mut cells = 0usize;
    loop {
        let (_, lens, used, meta) = history.text(last)?;
        // 一格放不下宽字符的，按慢路的规矩换成空格。
        if cols < 2 && lens.contains(&0) {
            return None;
        }
        // 折行处后面还存着东西（宽字符放不下时涂了背景色的那一格）：按慢路的规矩只算到写满的地方。
        if meta.wrapped && used > meta.full {
            return None;
        }
        cells += usize::from(used.max(meta.full));
        if !meta.wrapped {
            // 行尾存着空格：是带背景色的空白，要按慢路的规矩放（不往下折）。
            if history.text(last).is_some_and(|t| t.0.ends_with(' ')) {
                return None;
            }
            break;
        }
        last += 1;
        if last as u64 >= len || cells >= MAX_LINE {
            return None;
        }
    }
    let rows = range.first + index as u64..=range.first + last as u64;
    // `wanted` 按行排好，第一个就是这一行或更后面的点。
    (!wanted.first().is_some_and(|p| p.0 <= *rows.end())).then_some(last)
}

pub(crate) fn reflow(
    history: &History,
    grid: &Grid,
    cursor: (u16, u16),
    points: &[Point],
    cols: u16,
    rows: u16,
) -> Reflowed {
    let range = history.range();
    let first = range.first;
    let mut w = Writer {
        old: history,
        cols: usize::from(cols),
        history: history.renumbered(),
        pending: VecDeque::new(),
        produced: 0,
        first,
        committed: 0,
        holding: false,
        points: points.iter().map(|p| (*p, false)).collect(),
        cursor: None,
        cur: Vec::with_capacity(usize::from(cols)),
        line_meta: None,
        line_len: 0,
        skip_tail: false,
    };
    // 屏幕上只读到最后一行有内容的（至少到光标那一行）；下面的空行最后再补。
    let used = (0..grid.rows())
        .rev()
        .find(|y| grid.row(*y).trimmed().len() > 0 || grid.row_meta(*y) != RowMeta::default())
        .map_or(0, |y| y + 1)
        .max(cursor.1 + 1)
        .min(grid.rows());
    let cursor_at = range.end + u64::from(cursor.1);
    // 按行排好的点：(行, 列, 下标)。
    let mut wanted: Vec<(u64, u16, usize)> = points
        .iter()
        .enumerate()
        .map(|(i, p)| (p.0, p.1, i))
        .collect();
    wanted.push((cursor_at, cursor.0, CURSOR));
    wanted.sort_unstable();
    let mut next = 0;
    let mut late: Vec<(usize, usize)> = Vec::new();
    let total = range.end - range.first + u64::from(used);
    let mut row_cells: Vec<FullCell> = Vec::new();
    let mut i = 0;
    while i < total {
        let at = range.first + i;
        i += 1;
        while next < wanted.len() && wanted[next].0 < at {
            next += 1;
        }
        let has_points = wanted.get(next).is_some_and(|p| p.0 == at);
        let in_line = w.line_meta.is_some() || w.line_len > 0 || !w.cur.is_empty();
        // 自己一行、新宽度放得下、上面没有点：原样搬过去，不展开（日志里绝大多数行都是这样）。
        if at < range.end && !in_line && !has_points {
            let index = (at - range.first) as usize;
            if let Some((used, meta)) = history.shape(index)
                && !meta.wrapped
                && used <= cols
            {
                w.push(Pending::Raw(index));
                continue;
            }
            // 整段逻辑行都在历史里、上面没有点：按存着的字节切。
            if let Some(last) = fast_run(
                history,
                index,
                range.end - range.first,
                &wanted[next..],
                cols,
            ) {
                w.fast_line(index, last);
                i = (last + 1) as u64;
                continue;
            }
        }
        row_cells.clear();
        let meta = match at.checked_sub(range.end) {
            None => {
                let index = (at - range.first) as usize;
                let Some((cells, meta)) = history.row_cells(index) else {
                    continue;
                };
                row_cells.extend(cells);
                // 存的时候去掉了行尾的空白；折到下一行的那几格空格是内容，补回来。
                if meta.wrapped && row_cells.len() < usize::from(meta.full) {
                    row_cells.resize(usize::from(meta.full), FullCell::BLANK);
                }
                meta
            }
            Some(y) => {
                w.holding = true;
                let y = y as u16;
                row_cells.extend(grid.row(y).iter());
                grid.row_meta(y)
            }
        };
        if !in_line {
            w.line_meta = Some(meta);
        }
        // 算内容的格数：折到下一行的取到折行时写满的那一格（后面又写过字的算到那个字；为宽字符空着、
        // 带着背景色的那一格不算），没折的取到最后一个不是默认空白的格子。
        let len = match meta.wrapped {
            true => {
                let text = |c: &FullCell| !matches!(c.text.as_str(), "" | " ");
                let written = row_cells.iter().rposition(text).map_or(0, |i| i + 1);
                written.max(usize::from(meta.full)).min(row_cells.len())
            }
            false => row_cells
                .iter()
                .rposition(|c| !blank(c))
                .map_or(0, |i| i + 1),
        };
        // 这一行上的点，按列排好。
        let mut here: Vec<(u16, usize)> = Vec::new();
        while next < wanted.len() && wanted[next].0 == at {
            here.push((wanted[next].1, wanted[next].2));
            next += 1;
        }
        let mut p = 0;
        // 一段逻辑行末尾只带背景色的空白（清屏、滚动时按当时的背景色擦出来的）：只放到这一行的行尾，
        // 不往下折。不然变窄时会多出整行整行的背景色。
        let erased = |c: &FullCell| *c == FullCell::erased(c.pen);
        let solid = match meta.wrapped {
            true => len,
            false => row_cells[..len]
                .iter()
                .rposition(|c| !erased(c))
                .map_or(0, |i| i + 1),
        };
        // 放到了第几格（后面的背景色空白丢掉时，比 `len` 小）。
        let mut stop = len;
        for (x, c) in row_cells[..len].iter().enumerate() {
            if x >= solid && (w.cur.is_empty() && w.line_len > 0 || w.cur.len() >= w.cols) {
                stop = x;
                break;
            }
            while p < here.len() && usize::from(here[p].0) <= x {
                // 放这一格之前先腾地方，记下它落在哪里。
                w.room_for(c);
                let at = w.here();
                w.place(here[p].1, at, false);
                p += 1;
            }
            w.feed(*c);
        }
        let joined = meta.wrapped && w.line_len >= MAX_LINE;
        if meta.wrapped && !joined {
            // 落在折行处空着的那几格上的：放在下一格要去的地方。
            for &(_, i) in &here[p..] {
                w.make_room(1);
                let at = w.here();
                w.place(i, at, false);
            }
            continue;
        }
        late.extend(
            here[p..]
                .iter()
                .map(|&(col, i)| (i, usize::from(col).saturating_sub(stop))),
        );
        w.end_line(joined, &mut late);
    }
    if w.line_meta.is_some() || !w.cur.is_empty() {
        w.end_line(false, &mut late);
    }
    // 光标那一行要留在屏幕上；放不下的（光标下面太多）丢掉。
    let cursor = w.cursor.unwrap_or((first + w.produced, 0, false));
    let cursor_index = (cursor.0.saturating_sub(first + w.committed)) as usize;
    let top = w
        .pending
        .len()
        .saturating_sub(usize::from(rows))
        .min(cursor_index);
    for _ in 0..top {
        w.commit_one();
    }
    let blank_row = || (vec![FullCell::BLANK; usize::from(cols)], RowMeta::default());
    let old = w.old;
    let mut screen: Vec<_> = w
        .pending
        .drain(..)
        .take(usize::from(rows))
        .map(|row| match row {
            Pending::Cells(cells, meta) => (cells, meta),
            Pending::Raw(index) => old.row(index, cols).unwrap_or_else(blank_row),
        })
        .collect();
    // 屏幕上的内容不够一屏（变宽了）：历史里最近的行回到屏幕上面。
    let mut pulled = Vec::new();
    while screen.len() + pulled.len() < usize::from(rows) {
        let Some(row) = w.history.pop(cols) else {
            break;
        };
        pulled.push(row);
        w.committed -= 1;
    }
    pulled.reverse();
    pulled.append(&mut screen);
    let mut screen = pulled;
    screen.resize_with(usize::from(rows), blank_row);
    let end = first + w.committed;
    let y = cursor.0.saturating_sub(end).min(u64::from(rows - 1)) as u16;
    Reflowed {
        history: w.history,
        screen,
        cursor: (cursor.1, y, cursor.2),
        points: w.points,
    }
}
