//! 网格（crate 内部）：屏幕上的格子，按行存。一格 8 字节（`cell.rs`），样式与多码点的簇在旁路表里；
//! 外面拿到的是展开的 `FullCell`。
//!
//! 不变量：`WideHead` 的右邻一定是 `WideTail`，`WideTail` 的左邻一定是 `WideHead`。
//! 所有会改动 cell 的方法都负责维持它；被拆开的另一半变成空白（保留原画笔）。

use crate::cell::{Cell, PenBits, Tables};
use crate::history::RowMeta;
use std::fmt;

/// 单个 cell 的字素簇上限（UTF-8 字节数）；放不下的码点整个丢弃。
pub(crate) const MAX_CLUSTER_BYTES: usize = 31;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Color {
    #[default]
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

/// 下划线的样式（SGR 4、21、`4:x`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Underline {
    #[default]
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

/// 单元格的属性：一组开关（位标志）加下划线的样式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Attrs {
    bits: u16,
    pub underline: Underline,
}

impl Attrs {
    pub const BOLD: u16 = 1 << 0;
    pub const FAINT: u16 = 1 << 1;
    pub const ITALIC: u16 = 1 << 2;
    pub const BLINK: u16 = 1 << 3;
    pub const INVERSE: u16 = 1 << 4;
    pub const HIDDEN: u16 = 1 << 5;
    pub const STRIKE: u16 = 1 << 6;
    pub const OVERLINE: u16 = 1 << 7;
    /// 保护属性（DECSCA / SPA）：某些擦除会跳过带它的格子。不是图形属性，SGR 0 不清它，也不画出来。
    pub const PROTECTED: u16 = 1 << 8;

    pub const NONE: Attrs = Attrs {
        bits: 0,
        underline: Underline::None,
    };

    /// 全部内容写成一个整数（12 位以内）：开关在低 9 位，下划线样式在上面。
    pub fn to_bits(self) -> u16 {
        self.bits | (self.underline as u16) << 9
    }

    pub fn has(self, flag: u16) -> bool {
        self.bits & flag != 0
    }

    pub fn set(&mut self, flag: u16, on: bool) {
        if on {
            self.bits |= flag;
        } else {
            self.bits &= !flag;
        }
    }

    /// 两边都有的开关；下划线样式一样才留。
    pub fn intersect(self, other: Attrs) -> Attrs {
        Attrs {
            bits: self.bits & other.bits,
            underline: if self.underline == other.underline {
                self.underline
            } else {
                Underline::None
            },
        }
    }

    /// 画出来的那部分（去掉保护属性）。
    pub fn visible(mut self) -> Attrs {
        self.set(Attrs::PROTECTED, false);
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Pen {
    pub fg: Color,
    pub bg: Color,
    /// 下划线的颜色（SGR 58）；默认 = 跟前景色。
    pub underline_color: Color,
    pub attrs: Attrs,
    /// 属于哪个超链接（OSC 8）：`links` 表里的编号，0 = 没有。不是图形属性，SGR 0 不清它。
    pub link: u16,
}

impl Pen {
    pub const DEFAULT: Pen = Pen {
        fg: Color::Default,
        bg: Color::Default,
        underline_color: Color::Default,
        attrs: Attrs::NONE,
        link: 0,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellWidth {
    Narrow,
    WideHead,
    WideTail,
}

/// 定长内联存储的字素簇文本。未用到的字节恒为 0，所以可以直接按字节比较。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct CellText {
    len: u8,
    buf: [u8; MAX_CLUSTER_BYTES],
}

impl CellText {
    pub const EMPTY: CellText = CellText {
        len: 0,
        buf: [0; MAX_CLUSTER_BYTES],
    };

    pub const SPACE: CellText = {
        let mut buf = [0; MAX_CLUSTER_BYTES];
        buf[0] = b' ';
        CellText { len: 1, buf }
    };

    pub fn from_char(c: char) -> CellText {
        let mut text = CellText::EMPTY;
        text.push(c);
        text
    }

    /// 放不下的码点整个丢掉。
    pub fn from_str(s: &str) -> CellText {
        let mut text = CellText::EMPTY;
        if s.len() <= MAX_CLUSTER_BYTES {
            text.len = s.len() as u8;
            text.buf[..s.len()].copy_from_slice(s.as_bytes());
        } else {
            s.chars().take_while(|c| text.push(*c)).for_each(drop);
        }
        text
    }

    /// 追加一个码点；放不下时返回 false，内容不变。
    pub fn push(&mut self, c: char) -> bool {
        let start = self.len as usize;
        let end = start + c.len_utf8();
        if end > MAX_CLUSTER_BYTES {
            return false;
        }
        c.encode_utf8(&mut self.buf[start..end]);
        self.len = end as u8;
        true
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.buf[..self.len as usize]).unwrap_or("")
    }
}

impl fmt::Debug for CellText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

/// 展开的一格：文字、画笔、宽度。`Grid` 里存的是它的 8 字节形式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FullCell {
    pub text: CellText,
    pub pen: Pen,
    pub width: CellWidth,
}

impl FullCell {
    pub const BLANK: FullCell = FullCell {
        text: CellText::SPACE,
        pen: Pen::DEFAULT,
        width: CellWidth::Narrow,
    };

    /// 擦除后的空白格：保留当前背景色（BCE），其余属性复位。
    pub fn erased(pen: Pen) -> FullCell {
        FullCell {
            text: CellText::SPACE,
            pen: erased(pen),
            width: CellWidth::Narrow,
        }
    }
}

/// 擦除用的画笔：只留背景色（BCE），其余复位。
fn erased(pen: Pen) -> Pen {
    Pen {
        bg: pen.bg,
        ..Pen::DEFAULT
    }
}

/// 网格里的一行。
#[derive(Clone, Copy)]
pub(crate) struct Row<'a> {
    cells: &'a [Cell],
    tables: &'a Tables,
}

impl<'a> Row<'a> {
    pub fn iter(self) -> impl DoubleEndedIterator<Item = FullCell> + ExactSizeIterator + 'a {
        self.cells.iter().map(move |c| self.tables.full(*c))
    }

    pub fn get(self, x: usize) -> Option<FullCell> {
        self.cells.get(x).map(|c| self.tables.full(*c))
    }

    /// 去掉行尾的空白（默认属性的空格）。
    pub fn trimmed(self) -> Row<'a> {
        let used = self.cells.iter().rposition(|c| *c != Cell::BLANK);
        Row {
            cells: &self.cells[..used.map_or(0, |i| i + 1)],
            tables: self.tables,
        }
    }

    pub fn len(self) -> usize {
        self.cells.len()
    }

    /// 每格的文字接到 `text` 后面、字节数记进 `lens`；`pen` 在画笔变了的那些列调用。
    pub fn encode(self, text: &mut String, lens: &mut Vec<u8>, mut pen: impl FnMut(u16, Pen)) {
        let mut last = Cell::BLANK.pen();
        for (x, cell) in self.cells.iter().enumerate() {
            if cell.pen() != last {
                last = cell.pen();
                pen(x as u16, self.tables.pen(last));
            }
            lens.push(self.tables.push_text(*cell, text) as u8);
        }
    }

    /// 用到的超链接编号（0 = 没有）。
    pub fn links(self) -> impl Iterator<Item = u16> + 'a {
        self.cells.iter().map(|c| c.link())
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Grid {
    cols: u16,
    rows: u16,
    /// 按行存：滚动只移动行（指针），不搬运 cell（`yes` 之类的大量输出每行都要滚一次）。
    lines: Vec<Vec<Cell>>,
    /// 每行的元数据（软换行、命令标记），和 `lines` 一起滚动。
    meta: Vec<RowMeta>,
    tables: Tables,
}

impl Grid {
    pub fn new(cols: u16, rows: u16) -> Grid {
        assert!(cols > 0 && rows > 0, "grid must be at least 1x1");
        Grid {
            cols,
            rows,
            lines: vec![vec![Cell::BLANK; cols as usize]; rows as usize],
            meta: vec![RowMeta::default(); rows as usize],
            tables: Tables::new(usize::from(cols) * usize::from(rows)),
        }
    }

    pub fn cols(&self) -> u16 {
        self.cols
    }

    pub fn rows(&self) -> u16 {
        self.rows
    }

    fn check(&self, x: u16, y: u16) {
        assert!(
            x < self.cols && y < self.rows,
            "cell ({x},{y}) out of bounds"
        );
    }

    pub fn cell(&self, x: u16, y: u16) -> FullCell {
        self.tables.full(self.raw(x, y))
    }

    fn raw(&self, x: u16, y: u16) -> Cell {
        self.check(x, y);
        self.lines[y as usize][x as usize]
    }

    fn raw_mut(&mut self, x: u16, y: u16) -> &mut Cell {
        self.check(x, y);
        &mut self.lines[y as usize][x as usize]
    }

    /// 画笔在格子里的写法。表攒多了的话先重建一遍，格子里的编号会变：所以调用之前拿到的 `Cell` 与
    /// `PenBits` 不能再用，拿到的这个要在下一次调用之前写进格子。
    #[inline]
    fn pen_bits(&mut self, pen: Pen) -> PenBits {
        if let Some(bits) = self.tables.cached(pen) {
            return bits;
        }
        if self.tables.wants_sweep() {
            self.sweep();
        }
        self.tables.pen_bits(pen)
    }

    fn sweep(&mut self) {
        self.tables.rebuild(self.lines.iter_mut().flatten());
    }

    /// 擦出来的空白格。
    fn erased(&mut self, pen: Pen) -> Cell {
        // 默认背景最常见，不动「上次用的画笔」。
        if pen.bg == Color::Default {
            return Cell::BLANK;
        }
        Cell::blank(self.pen_bits(erased(pen)))
    }

    /// 改 (x, y) 这一格的画笔（矩形的属性修改用）。
    pub fn edit_pen(&mut self, x: u16, y: u16, f: impl FnOnce(&mut Pen)) {
        let mut pen = self.tables.pen(self.raw(x, y).pen());
        f(&mut pen);
        let bits = self.pen_bits(pen);
        let cell = self.raw_mut(x, y);
        *cell = cell.with_pen(bits);
    }

    pub fn row(&self, y: u16) -> Row<'_> {
        self.check(0, y);
        Row {
            cells: &self.lines[y as usize],
            tables: &self.tables,
        }
    }

    /// 一行的可见文本：宽字符尾部占位的文本为空，行尾空白被裁掉。
    pub fn row_text(&self, y: u16) -> String {
        let mut s = String::new();
        self.row(y).encode(&mut s, &mut Vec::new(), |_, _| {});
        s.trim_end().to_string()
    }

    /// 把一个 cell 变成空白，保留它的画笔。
    fn blank(&mut self, x: u16, y: u16) {
        let cell = self.raw_mut(x, y);
        *cell = Cell::blank(cell.pen());
    }

    /// 若 (x, y) 是宽字符的一半，把两半都变成空白。
    fn split_wide(&mut self, x: u16, y: u16) {
        match self.raw(x, y).width() {
            CellWidth::Narrow => {}
            CellWidth::WideHead => {
                self.blank(x, y);
                if x + 1 < self.cols {
                    self.blank(x + 1, y);
                }
            }
            CellWidth::WideTail => {
                self.blank(x, y);
                if x > 0 {
                    self.blank(x - 1, y);
                }
            }
        }
    }

    /// 在第 `x` 列的左边切一刀：切到宽字符中间（这一列是它的后半格）时把它整个清掉。
    /// 宽字符正好从这一列开始的不算切到。`x` 等于列数时没有东西可切。
    fn cut_wide(&mut self, x: u16, y: u16) {
        if x < self.cols && self.raw(x, y).width() == CellWidth::WideTail {
            self.split_wide(x, y);
        }
    }

    /// 清掉一行里落单的宽字符半边（整行移位、改变列数之后调用）。
    fn repair_row(&mut self, y: u16) {
        let mut x = 0;
        while x < self.cols {
            match self.raw(x, y).width() {
                CellWidth::Narrow => {}
                CellWidth::WideHead
                    if x + 1 < self.cols && self.raw(x + 1, y).width() == CellWidth::WideTail =>
                {
                    x += 1;
                }
                _ => self.blank(x, y),
            }
            x += 1;
        }
    }

    /// 在 (x, y) 写入一个字符；`wide` 时占 x 与 x + 1 两格（调用方保证 x + 1 < cols）。
    /// 被覆盖到的宽字符先整体清掉。
    pub fn put(&mut self, x: u16, y: u16, c: char, pen: Pen, wide: bool) {
        let pen = self.pen_bits(pen);
        self.split_wide(x, y);
        let width = if wide {
            self.split_wide(x + 1, y);
            *self.raw_mut(x + 1, y) = Cell::tail(pen);
            CellWidth::WideHead
        } else {
            CellWidth::Narrow
        };
        *self.raw_mut(x, y) = Cell::new(c, pen, width);
    }

    /// 从 (x, y) 起写一串可打印的 ASCII（调用方保证放得下、不空）。和逐个 `put` 一样。
    pub fn put_ascii(&mut self, x: u16, y: u16, text: &[u8], pen: Pen) {
        let pen = self.pen_bits(pen);
        let end = x + text.len() as u16;
        // 两头切到的宽字符整个清掉；中间的整个被盖住。
        self.split_wide(x, y);
        self.split_wide(end - 1, y);
        let cells = &mut self.lines[usize::from(y)][usize::from(x)..usize::from(end)];
        for (cell, b) in cells.iter_mut().zip(text) {
            *cell = Cell::ascii(*b, pen);
        }
    }

    /// 把 (x, y) 的窄格改成宽字符的头，(x + 1, y) 成为它的尾（调用方保证 x + 1 < cols）。
    /// 右边那一格原来的内容被盖掉（是宽字符的话整个清掉）。已经是宽的就什么都不做。
    pub fn widen(&mut self, x: u16, y: u16) {
        let cell = self.raw(x, y);
        if cell.width() != CellWidth::Narrow {
            return;
        }
        self.split_wide(x + 1, y);
        *self.raw_mut(x + 1, y) = Cell::tail(cell.pen());
        *self.raw_mut(x, y) = cell.with_width(CellWidth::WideHead);
    }

    /// (x, y) 所属字素簇的起始列：宽字符尾部归到头部。
    fn cluster_x(&self, x: u16, y: u16) -> u16 {
        if self.raw(x, y).width() == CellWidth::WideTail && x > 0 {
            x - 1
        } else {
            x
        }
    }

    /// 把一个码点并入 (x, y) 所在 cell 的字素簇；超过 `MAX_CLUSTER_BYTES` 时丢弃并返回 false。
    pub fn append(&mut self, x: u16, y: u16, c: char) -> bool {
        let x = self.cluster_x(x, y);
        if self.tables.wants_sweep() {
            self.sweep();
        }
        match self.tables.append(self.raw(x, y), c) {
            Some(cell) => {
                *self.raw_mut(x, y) = cell;
                true
            }
            None => false,
        }
    }

    /// 把第 y 行的 [x0, x1) 擦成空白；边界上被切开的宽字符整体清掉。
    pub fn erase(&mut self, y: u16, x0: u16, x1: u16, pen: Pen) {
        let x1 = x1.min(self.cols);
        if x0 >= x1 {
            return;
        }
        self.split_wide(x0, y);
        self.split_wide(x1 - 1, y);
        let blank = self.erased(pen);
        self.lines[y as usize][x0 as usize..x1 as usize].fill(blank);
    }

    /// 和 `erase` 一样，但带保护属性的格子不动。
    pub fn erase_unprotected(&mut self, y: u16, x0: u16, x1: u16, pen: Pen) {
        let x1 = x1.min(self.cols);
        let mut x = x0;
        while x < x1 {
            // 连着的一段没保护的格子一起擦（宽字符在段的两头被切开时由 `erase` 修好）。
            if self.raw(x, y).protected() {
                x += 1;
                continue;
            }
            let mut end = x + 1;
            while end < x1 && !self.raw(end, y).protected() {
                end += 1;
            }
            self.erase(y, x, end, pen);
            x = end;
        }
    }

    /// ICH：在 (x, y) 处插入 n 个空白，右侧内容右移，移出第 `end` 列的丢弃
    /// （`end` 是右边距的下一列；右边距之外的内容不动）。
    pub fn insert_blanks_until(&mut self, x: u16, y: u16, n: u16, end: u16, pen: Pen) {
        let end = end.min(self.cols);
        if x >= end {
            return;
        }
        let n = n.min(end - x) as usize;
        // 区间的边界切到宽字符时，先把它整个清掉（不然会留下半个）。
        self.cut_wide(x, y);
        self.cut_wide(end, y);
        self.check(x, y);
        let blank = self.erased(pen);
        let line = &mut self.lines[y as usize][x as usize..end as usize];
        line.rotate_right(n);
        line[..n].fill(blank);
        self.repair_row(y);
    }

    /// DCH：删除 (x, y) 起的 n 个 cell，第 `end` 列之前的内容左移，空白补在那里。
    pub fn delete_chars_until(&mut self, x: u16, y: u16, n: u16, end: u16, pen: Pen) {
        let end = end.min(self.cols);
        if x >= end {
            return;
        }
        let n = n.min(end - x) as usize;
        self.cut_wide(x, y);
        self.cut_wide(end, y);
        self.check(x, y);
        let blank = self.erased(pen);
        let line = &mut self.lines[y as usize][x as usize..end as usize];
        line.rotate_left(n);
        let len = line.len();
        line[len - n..].fill(blank);
        self.repair_row(y);
    }

    /// 在 [top, bottom] 行区域内上滚 n 行，底部补空白行。
    pub fn scroll_up(&mut self, top: u16, bottom: u16, n: u16, pen: Pen) {
        let blank = self.erased(pen);
        let region = &mut self.lines[top as usize..=bottom as usize];
        let shift = (n as usize).min(region.len());
        region.rotate_left(shift);
        let len = region.len();
        for line in &mut region[len - shift..] {
            line.fill(blank);
        }
        let meta = &mut self.meta[top as usize..=bottom as usize];
        meta.rotate_left(shift);
        meta[len - shift..].fill(RowMeta::default());
    }

    /// 把矩形（行 [top, bottom]、列 [x0, x1)）里的内容上滚（`up`）或下滚 n 行，空出来的行段用 `pen` 擦掉。
    /// 矩形之外的格子不动；矩形左右边界上被切开的宽字符先整个清掉。行的元数据（折行标记）不跟着走：
    /// 它是整行的属性，而这里动的只是一段。
    pub fn scroll_rect(
        &mut self,
        (top, bottom): (u16, u16),
        (x0, x1): (u16, u16),
        n: u16,
        up: bool,
        pen: Pen,
    ) {
        let x1 = x1.min(self.cols);
        if top > bottom || bottom >= self.rows || x0 >= x1 {
            return;
        }
        for y in top..=bottom {
            self.cut_wide(x0, y);
            self.cut_wide(x1, y);
        }
        let height = usize::from(bottom - top) + 1;
        let shift = usize::from(n).min(height);
        let (a, b) = (usize::from(x0), usize::from(x1));
        let blank = self.erased(pen);
        let rows = &mut self.lines[usize::from(top)..=usize::from(bottom)];
        // 逐行把那一段换到目的行：先把整块旋转等价于逐行搬（行数不多，段也短）。
        if up {
            for i in 0..height - shift {
                let (dst, src) = rows.split_at_mut(i + shift);
                dst[i][a..b].clone_from_slice(&src[0][a..b]);
            }
            for row in &mut rows[height - shift..] {
                row[a..b].fill(blank);
            }
        } else {
            for i in (shift..height).rev() {
                let (src, dst) = rows.split_at_mut(i);
                dst[0][a..b].clone_from_slice(&src[i - shift][a..b]);
            }
            for row in &mut rows[..shift] {
                row[a..b].fill(blank);
            }
        }
    }

    /// 把矩形（行 `rows`、列 `cols`）里的格子原样拷到以 (dst_x, dst_y) 为左上角的地方，
    /// 目的出了 (max_x, max_y)（不含）的部分裁掉。源与目的可以重叠（先取出来再写）。
    /// 拷完之后目的各行里落单的宽字符半边清掉。
    pub fn copy_rect(
        &mut self,
        rows: std::ops::Range<u16>,
        cols: std::ops::Range<u16>,
        (dst_x, dst_y): (u16, u16),
        (max_x, max_y): (u16, u16),
    ) {
        let (max_x, max_y) = (max_x.min(self.cols), max_y.min(self.rows));
        let block: Vec<Vec<Cell>> = rows
            .map(|y| {
                self.lines[usize::from(y)][usize::from(cols.start)..usize::from(cols.end)].to_vec()
            })
            .collect();
        for (dy, row) in block.iter().enumerate() {
            let Some(y) = u16::try_from(dy).ok().and_then(|dy| dst_y.checked_add(dy)) else {
                break;
            };
            if y >= max_y {
                break;
            }
            for (dx, cell) in row.iter().enumerate() {
                let Some(x) = u16::try_from(dx).ok().and_then(|dx| dst_x.checked_add(dx)) else {
                    break;
                };
                if x >= max_x {
                    break;
                }
                *self.raw_mut(x, y) = *cell;
            }
            self.repair_row(y);
        }
    }

    pub fn row_meta(&self, y: u16) -> RowMeta {
        self.meta[y as usize]
    }

    pub fn row_meta_mut(&mut self, y: u16) -> &mut RowMeta {
        &mut self.meta[y as usize]
    }

    /// 把第 y 行整行换成 `cells`（长度要等于列数；从滚动历史取回一行时用）。
    pub fn set_row(&mut self, y: u16, cells: &[FullCell], meta: RowMeta) {
        debug_assert_eq!(cells.len(), self.cols as usize);
        if self.tables.wants_sweep() {
            self.sweep();
        }
        for (x, cell) in cells.iter().enumerate() {
            self.lines[y as usize][x] = self.tables.pack(cell);
        }
        self.meta[y as usize] = meta;
    }

    /// 在 [top, bottom] 行区域内下滚 n 行，顶部补空白行。
    pub fn scroll_down(&mut self, top: u16, bottom: u16, n: u16, pen: Pen) {
        let blank = self.erased(pen);
        let region = &mut self.lines[top as usize..=bottom as usize];
        let shift = (n as usize).min(region.len());
        region.rotate_right(shift);
        for line in &mut region[..shift] {
            line.fill(blank);
        }
        let meta = &mut self.meta[top as usize..=bottom as usize];
        meta.rotate_right(shift);
        meta[..shift].fill(RowMeta::default());
    }

    /// 改变尺寸，保留左上角内容（P0a 不重排，重排见 docs/01 第 5 节）。
    pub fn resize(&mut self, cols: u16, rows: u16) {
        assert!(cols > 0 && rows > 0, "grid must be at least 1x1");
        self.lines
            .resize(rows as usize, vec![Cell::BLANK; self.cols as usize]);
        self.meta.resize(rows as usize, RowMeta::default());
        // 切掉的格子不再是内容，之后加宽也不会回来。
        for meta in &mut self.meta {
            meta.full = meta.full.min(cols);
        }
        for line in &mut self.lines {
            line.resize(cols as usize, Cell::BLANK);
        }
        self.cols = cols;
        self.rows = rows;
        for y in 0..rows {
            self.repair_row(y);
        }
        // 变小了的话旧的表可能大得多：还回去。
        self.sweep();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PEN: Pen = Pen::DEFAULT;

    fn put_str(g: &mut Grid, x: u16, y: u16, s: &str) {
        let mut x = x;
        for c in s.chars() {
            let wide = c as u32 >= 0x2E80;
            g.put(x, y, c, PEN, wide);
            x += if wide { 2 } else { 1 };
        }
    }

    fn widths(g: &Grid, y: u16) -> String {
        g.row(y)
            .iter()
            .map(|c| match c.width {
                CellWidth::Narrow => 'n',
                CellWidth::WideHead => 'H',
                CellWidth::WideTail => 'T',
            })
            .collect()
    }

    fn assert_no_orphans(g: &Grid) {
        for y in 0..g.rows() {
            let w = widths(g, y);
            assert!(!w.replace("HT", "").contains(['H', 'T']), "row {y}: {w}");
        }
    }

    #[test]
    fn new_grid_is_blank() {
        let g = Grid::new(4, 2);
        assert_eq!((g.cols(), g.rows()), (4, 2));
        assert_eq!(g.row_text(0), "");
        assert_eq!(g.cell(3, 1), FullCell::BLANK);
    }

    #[test]
    fn scroll_up_moves_rows_and_blanks_bottom() {
        let mut g = Grid::new(3, 3);
        put_str(&mut g, 0, 1, "b");
        put_str(&mut g, 0, 2, "c");
        g.scroll_up(0, 2, 1, PEN);
        assert_eq!(g.row_text(0), "b");
        assert_eq!(g.row_text(1), "c");
        assert_eq!(g.row_text(2), "");
    }

    #[test]
    fn scroll_down_within_region() {
        let mut g = Grid::new(2, 3);
        put_str(&mut g, 0, 0, "a");
        put_str(&mut g, 0, 1, "b");
        g.scroll_down(1, 2, 1, PEN);
        assert_eq!(g.row_text(0), "a");
        assert_eq!(g.row_text(1), "");
        assert_eq!(g.row_text(2), "b");
    }

    #[test]
    fn scroll_by_more_than_region_clears_it() {
        let mut g = Grid::new(2, 4);
        for y in 0..4 {
            put_str(&mut g, 0, y, "x");
        }
        g.scroll_up(1, 2, 2, PEN);
        g.scroll_down(1, 2, 9, PEN);
        assert_eq!(g.row_text(0), "x");
        assert_eq!(g.row_text(1), "");
        assert_eq!(g.row_text(2), "");
        assert_eq!(g.row_text(3), "x");
    }

    #[test]
    fn erase_keeps_background_only() {
        let mut g = Grid::new(3, 1);
        let pen = Pen {
            fg: Color::Indexed(1),
            bg: Color::Indexed(4),
            ..Pen::DEFAULT
        };
        put_str(&mut g, 1, 0, "x");
        g.erase(0, 0, 3, pen);
        let c = g.cell(1, 0);
        assert_eq!(c.text.as_str(), " ");
        assert_eq!(c.pen.bg, Color::Indexed(4));
        assert_eq!(c.pen.fg, Color::Default);
    }

    #[test]
    fn wide_char_occupies_head_and_tail() {
        let mut g = Grid::new(4, 1);
        put_str(&mut g, 0, 0, "中a");
        assert_eq!(widths(&g, 0), "HTnn");
        assert_eq!(g.cell(1, 0).text.as_str(), "");
        assert_eq!(g.row_text(0), "中a");
    }

    #[test]
    fn overwriting_half_of_wide_clears_the_other_half() {
        let mut g = Grid::new(6, 2);
        put_str(&mut g, 0, 0, "中中");
        g.put(1, 0, 'a', PEN, false);
        assert_eq!(widths(&g, 0), "nnHTnn");
        assert_eq!(g.row_text(0), " a中");
        g.put(2, 0, 'b', PEN, false);
        assert_eq!(widths(&g, 0), "nnnnnn");
        assert_eq!(g.row_text(0), " ab");
        put_str(&mut g, 0, 1, "中中");
        g.put(1, 1, '文', PEN, true);
        assert_eq!(widths(&g, 1), "nHTnnn");
        assert_eq!(g.row_text(1), " 文");
    }

    #[test]
    fn erase_splits_wide_at_both_edges() {
        let mut g = Grid::new(6, 1);
        put_str(&mut g, 0, 0, "中中中");
        g.erase(0, 1, 5, PEN);
        assert_eq!(widths(&g, 0), "nnnnnn");
        assert_eq!(g.row_text(0), "");
    }

    #[test]
    fn insert_and_delete_never_leave_orphans() {
        let mut g = Grid::new(4, 3);
        put_str(&mut g, 0, 0, "ab中");
        g.insert_blanks_until(0, 0, 1, u16::MAX, PEN);
        assert_eq!(widths(&g, 0), "nnnn");
        assert_eq!(g.row_text(0), " ab");
        put_str(&mut g, 0, 1, "中b");
        g.insert_blanks_until(1, 1, 1, u16::MAX, PEN);
        assert_eq!(g.row_text(1), "   b");
        put_str(&mut g, 0, 2, "中b");
        g.delete_chars_until(0, 2, 1, u16::MAX, PEN);
        assert_eq!(widths(&g, 2), "nnnn");
        assert_eq!(g.row_text(2), " b");
        assert_no_orphans(&g);
    }

    #[test]
    fn resize_keeps_top_left_and_drops_cut_wide_char() {
        let mut g = Grid::new(3, 2);
        put_str(&mut g, 0, 0, "a中");
        put_str(&mut g, 2, 1, "z");
        g.resize(2, 3);
        assert_eq!((g.cols(), g.rows()), (2, 3));
        assert_eq!(g.row_text(0), "a");
        assert_eq!(g.row_text(1), "");
        assert_no_orphans(&g);
    }

    #[test]
    fn append_builds_a_cluster_and_caps_its_length() {
        let mut g = Grid::new(4, 1);
        put_str(&mut g, 0, 0, "e");
        assert!(g.append(0, 0, '\u{301}'));
        assert_eq!(g.cell(0, 0).text.as_str(), "e\u{301}");
        for _ in 0..40 {
            g.append(0, 0, '\u{301}');
        }
        assert_eq!(g.cell(0, 0).text.as_str().len(), MAX_CLUSTER_BYTES);
        assert!(!g.append(0, 0, '\u{301}'));
    }

    #[test]
    fn append_on_wide_tail_targets_the_head() {
        let mut g = Grid::new(4, 1);
        put_str(&mut g, 0, 0, "中");
        assert!(g.append(1, 0, '\u{200D}'));
        assert_eq!(g.cell(0, 0).text.as_str(), "中\u{200D}");
        assert_eq!(g.cell(1, 0).text.as_str(), "");
    }

    /// 随便写、擦、滚、搬、改尺寸，和一份不压缩的模型逐格比；表里没有比用着的多太多，扫过之后正好。
    #[test]
    fn packed_cells_behave_like_plain_ones() {
        let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
        let mut rand = move |n: u16| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % u64::from(n)) as u16
        };
        let mut g = Grid::new(20, 8);
        let mut pens = std::collections::HashSet::new();
        for step in 0..60_000u32 {
            let (cols, rows) = (g.cols(), g.rows());
            let mut pen = Pen::DEFAULT;
            if rand(3) > 0 {
                pen.fg = Color::Rgb(rand(256) as u8, rand(4) as u8, 0);
                pen.bg = Color::Indexed(rand(3) as u8);
                pen.link = rand(4);
                pen.attrs.set(Attrs::PROTECTED, rand(2) == 0);
            }
            let (x, y) = (rand(cols), rand(rows));
            let (x1, y1) = (x + 1 + rand(cols - x), y + rand(rows - y));
            match rand(12) {
                0..=3 => {
                    let wide = x + 1 < cols && rand(3) == 0;
                    g.put(x, y, if wide { '中' } else { 'a' }, pen, wide);
                    let cell = g.cell(x, y);
                    assert_eq!((cell.pen, cell.width == CellWidth::WideHead), (pen, wide));
                }
                4 | 5 => {
                    let before = g.cell(g.cluster_x(x, y), y);
                    let mut want = before;
                    let fits = want.text.push('\u{301}');
                    assert_eq!(g.append(x, y, '\u{301}'), fits);
                    assert_eq!(g.cell(g.cluster_x(x, y), y), want);
                }
                6 => g.erase(y, x, x1, pen),
                7 => g.scroll_up(y, y1, 1 + rand(3), pen),
                8 => g.scroll_rect((y, y1), (x, x1), 1 + rand(3), rand(2) == 0, pen),
                9 => {
                    // 拷一块：两处的簇指着同一条，改一处不能动另一处。
                    let to = (rand(cols), rand(rows));
                    g.copy_rect(y..y1 + 1, x..x1, to, (cols, rows));
                }
                10 => g.edit_pen(x, y, |p| p.fg = Color::Indexed(rand(200) as u8)),
                _ => {
                    let cells: Vec<FullCell> = g.row(y).iter().collect();
                    g.set_row(y1, &cells, RowMeta::default());
                    assert!(g.row(y1).iter().eq(cells));
                }
            }
            assert!(g.tables.len() <= 2 * 160 * 2 + 256 + 20);
            if step % 64 == 0 {
                let before: Vec<Vec<FullCell>> =
                    (0..rows).map(|y| g.row(y).iter().collect()).collect();
                g.sweep();
                for (y, row) in before.iter().enumerate() {
                    assert!(g.row(y as u16).iter().eq(row.iter().copied()));
                }
                // 没有泄漏、也没有提前回收：样式条目正好是屏幕上用到的种类数。
                pens.clear();
                pens.extend(before.iter().flatten().map(|c| {
                    let a = c.pen.attrs.visible().to_bits();
                    (
                        format!("{:?}{:?}{:?}", c.pen.fg, c.pen.bg, c.pen.underline_color),
                        a,
                    )
                }));
                let default = before.iter().flatten().any(|c| {
                    let p = c.pen;
                    (p.fg, p.bg, p.underline_color)
                        == (Color::Default, Color::Default, Color::Default)
                        && p.attrs.visible() == Attrs::NONE
                });
                assert_eq!(g.tables.style_count(), pens.len() - usize::from(default));
            }
            if step % 5000 == 4999 {
                g.resize(10 + rand(20), 4 + rand(8));
            }
        }
    }
}
