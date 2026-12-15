//! 8 字节的单元格与它的旁路表（S4b 规格 5.2）。
//!
//! 位布局（低位在前）：
//!
//! | 位 | 内容 |
//! |---|---|
//! | 0..24 | 码点；簇标志为 1 时是簇池的下标；宽字符的后半格是 0 |
//! | 24 | 簇标志：这一格有不止一个码点 |
//! | 25..27 | 宽度：0 窄、1 宽字符头、2 宽字符尾 |
//! | 27 | 保护属性（DECSCA） |
//! | 28..40 | 超链接编号（`links` 的表最多 4095 条） |
//! | 40..64 | 样式编号，0 = 默认样式 |
//!
//! 同样的内容一定是同样的 8 字节（簇除外），所以空白可以直接按值比较。
//!
//! 样式表与簇池只增不减，攒够一批再由 `Grid` 扫一遍整屏回收没人用的——不在每次写、擦、滚时维护引用计数
//!（那些是最热的路径；`links` 用的是同一个办法）。编号有 24 位，比一块屏幕的格子数还多，不会用完。

use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher, RandomState};

use crate::grid::{Attrs, CellText, CellWidth, Color, FullCell, Pen};

const CLUSTER: u64 = 1 << 24;
const WIDTH: u32 = 25;
const PROTECTED: u64 = 1 << 27;
const LINK: u32 = 28;
const STYLE: u32 = 40;
const CONTENT_MASK: u64 = (1 << 24) - 1;
/// 画笔占的那些位：样式、链接、保护。
const PEN_MASK: u64 = !0 << LINK | PROTECTED;

const _: () = assert!(crate::links::MAX_LINKS <= 1 << (STYLE - LINK));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Cell(u64);

impl Cell {
    pub const BLANK: Cell = Cell(b' ' as u64);

    pub fn new(c: char, pen: PenBits, width: CellWidth) -> Cell {
        let width = match width {
            CellWidth::Narrow => 0,
            CellWidth::WideHead => 1,
            CellWidth::WideTail => 2,
        };
        Cell(u64::from(u32::from(c)) | width << WIDTH | pen.0)
    }

    pub fn blank(pen: PenBits) -> Cell {
        Cell(Cell::BLANK.0 | pen.0)
    }

    /// 宽字符的后半格。
    pub fn tail(pen: PenBits) -> Cell {
        Cell::new('\0', pen, CellWidth::WideTail)
    }

    pub fn width(self) -> CellWidth {
        match self.0 >> WIDTH & 3 {
            0 => CellWidth::Narrow,
            1 => CellWidth::WideHead,
            _ => CellWidth::WideTail,
        }
    }

    pub fn with_width(self, width: CellWidth) -> Cell {
        Cell(self.0 & !(3 << WIDTH) | Cell::new('\0', PenBits(0), width).0)
    }

    pub fn pen(self) -> PenBits {
        PenBits(self.0 & PEN_MASK)
    }

    pub fn with_pen(self, pen: PenBits) -> Cell {
        Cell(self.0 & !PEN_MASK | pen.0)
    }

    pub fn protected(self) -> bool {
        self.0 & PROTECTED != 0
    }

    pub fn link(self) -> u16 {
        (self.0 >> LINK & 0xFFF) as u16
    }

    fn style(self) -> u32 {
        (self.0 >> STYLE) as u32
    }

    fn cluster(self) -> Option<u32> {
        (self.0 & CLUSTER != 0).then_some((self.0 & CONTENT_MASK) as u32)
    }

    fn with_cluster(self, index: u32) -> Cell {
        Cell(self.0 & !CONTENT_MASK | CLUSTER | u64::from(index))
    }

    /// 这一格的码点；簇与宽字符的后半格没有。
    fn char(self) -> Option<char> {
        if self.0 & CLUSTER != 0 || self.width() == CellWidth::WideTail {
            return None;
        }
        char::from_u32((self.0 & CONTENT_MASK) as u32)
    }
}

/// 一支画笔在格子里的那些位。只在给出它的那块网格里有意义。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PenBits(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Style {
    fg: Color,
    bg: Color,
    underline_color: Color,
    /// 不含保护属性：它在格子里单独占一位。
    attrs: Attrs,
}

impl Style {
    /// 打成一个整数当哈希表的键：三种颜色各 26 位，属性放在上面。不同的样式一定不同。
    fn key(&self) -> u128 {
        let color = |c: Color| match c {
            Color::Default => 0,
            Color::Indexed(n) => 1 << 24 | u128::from(n),
            Color::Rgb(r, g, b) => 2 << 24 | u128::from(u32::from_be_bytes([0, r, g, b])),
        };
        color(self.fg)
            | color(self.bg) << 26
            | color(self.underline_color) << 52
            | u128::from(self.attrs.to_bits()) << 78
    }
}

/// 样式表的哈希：键就是一个整数，折叠乘法一次就够（标准库的 SipHash 在每次换颜色时都看得出来）。
/// 种子是随机的：程序没法凑出一堆撞在一起的颜色。
#[derive(Clone, Debug)]
struct KeyHash(u64, u64);

impl KeyHash {
    fn new() -> KeyHash {
        let seed = RandomState::new();
        KeyHash(seed.hash_one(0), seed.hash_one(1) | 1)
    }
}

impl BuildHasher for KeyHash {
    type Hasher = KeyHasher;

    fn build_hasher(&self) -> KeyHasher {
        KeyHasher {
            seed: (self.0, self.1),
            hash: 0,
        }
    }
}

struct KeyHasher {
    seed: (u64, u64),
    hash: u64,
}

impl Hasher for KeyHasher {
    fn finish(&self) -> u64 {
        self.hash
    }

    fn write_u128(&mut self, key: u128) {
        let fold = |a: u64, b: u64| {
            let m = u128::from(a) * u128::from(b);
            m as u64 ^ (m >> 64) as u64
        };
        let mixed = fold(key as u64 ^ self.seed.0, self.seed.1);
        self.hash = fold(mixed ^ (key >> 64) as u64, self.seed.1);
    }

    fn write(&mut self, _: &[u8]) {
        unreachable!("the only key type is u128");
    }
}

/// 一块网格的样式表与簇池。
#[derive(Clone, Debug)]
pub(crate) struct Tables {
    /// 下标是编号；0 号是默认样式。空着的条目在 `free_styles` 里。
    styles: Vec<Style>,
    index: HashMap<u128, u32, KeyHash>,
    free_styles: Vec<u32>,
    clusters: Vec<CellText>,
    free_clusters: Vec<u32>,
    /// 用着的条目（样式加簇）到了这么多就该扫了。
    sweep_at: usize,
    /// 最近用过的画笔：一串字都是同一支。
    last: (Pen, PenBits),
}

const DEFAULT_STYLE: Style = Style {
    fg: Color::Default,
    bg: Color::Default,
    underline_color: Color::Default,
    attrs: Attrs::NONE,
};

impl Tables {
    pub fn new(cells: usize) -> Tables {
        let mut index = HashMap::with_hasher(KeyHash::new());
        index.insert(DEFAULT_STYLE.key(), 0);
        Tables {
            styles: vec![DEFAULT_STYLE],
            index,
            free_styles: Vec::new(),
            clusters: Vec::new(),
            free_clusters: Vec::new(),
            sweep_at: sweep_at(0, cells),
            last: (Pen::DEFAULT, PenBits(0)),
        }
    }

    /// 用着的（或者还没扫出来没人用的）条目数，不算默认样式。
    pub fn len(&self) -> usize {
        self.index.len() - 1 + self.clusters.len() - self.free_clusters.len()
    }

    /// 不算默认样式。
    #[cfg(test)]
    pub fn style_count(&self) -> usize {
        self.index.len() - 1
    }

    pub fn wants_sweep(&self) -> bool {
        self.len() >= self.sweep_at
    }

    /// 上次用的还是这支画笔。
    #[inline]
    pub fn cached(&self, pen: Pen) -> Option<PenBits> {
        (self.last.0 == pen).then_some(self.last.1)
    }

    pub fn pen_bits(&mut self, pen: Pen) -> PenBits {
        if let Some(bits) = self.cached(pen) {
            return bits;
        }
        let style = Style {
            fg: pen.fg,
            bg: pen.bg,
            underline_color: pen.underline_color,
            attrs: pen.attrs.visible(),
        };
        let key = style.key();
        let n = match self.index.get(&key) {
            Some(n) => *n,
            None => {
                let n = store(&mut self.styles, &mut self.free_styles, style);
                self.index.insert(key, n);
                n
            }
        };
        let protected = if pen.attrs.has(Attrs::PROTECTED) {
            PROTECTED
        } else {
            0
        };
        let bits = PenBits(u64::from(n) << STYLE | u64::from(pen.link) << LINK | protected);
        self.last = (pen, bits);
        bits
    }

    pub fn pen(&self, bits: PenBits) -> Pen {
        let cell = Cell(bits.0);
        let style = self.styles[cell.style() as usize];
        let mut attrs = style.attrs;
        attrs.set(Attrs::PROTECTED, cell.protected());
        Pen {
            fg: style.fg,
            bg: style.bg,
            underline_color: style.underline_color,
            attrs,
            link: cell.link(),
        }
    }

    pub fn text(&self, cell: Cell) -> CellText {
        match (cell.cluster(), cell.char()) {
            (Some(n), _) => self.clusters[n as usize],
            (None, Some(c)) => CellText::from_char(c),
            (None, None) => CellText::EMPTY,
        }
    }

    /// 把这一格的文字接到 `out` 后面，返回接了几个字节。
    pub fn push_text(&self, cell: Cell, out: &mut String) -> usize {
        let before = out.len();
        match cell.char() {
            Some(c) => out.push(c),
            None => out.push_str(self.text(cell).as_str()),
        }
        out.len() - before
    }

    /// 在这一格的字素簇后面加一个码点；太长时返回 None。总是写一个新条目：别的格子可能指着同一条。
    pub fn append(&mut self, cell: Cell, c: char) -> Option<Cell> {
        let mut text = self.text(cell);
        if !text.push(c) {
            return None;
        }
        let n = store(&mut self.clusters, &mut self.free_clusters, text);
        Some(cell.with_cluster(n))
    }

    pub fn full(&self, cell: Cell) -> FullCell {
        FullCell {
            text: self.text(cell),
            pen: self.pen(cell.pen()),
            width: cell.width(),
        }
    }

    pub fn pack(&mut self, cell: &FullCell) -> Cell {
        let pen = self.pen_bits(cell.pen);
        let mut chars = cell.text.as_str().chars();
        let first = match cell.width {
            CellWidth::WideTail => return Cell::tail(pen),
            _ => chars.next().unwrap_or(' '),
        };
        let packed = Cell::new(first, pen, cell.width);
        if chars.next().is_none() {
            return packed;
        }
        let n = store(&mut self.clusters, &mut self.free_clusters, cell.text);
        packed.with_cluster(n)
    }

    /// 只留下 `live` 这些格子用着的条目。
    pub fn sweep<'a>(&mut self, live: impl Iterator<Item = &'a Cell>) {
        let mut styles = vec![false; self.styles.len()];
        let mut clusters = vec![false; self.clusters.len()];
        styles[0] = true;
        let mut cells = 0;
        for cell in live {
            cells += 1;
            styles[cell.style() as usize] = true;
            if let Some(n) = cell.cluster() {
                clusters[n as usize] = true;
            }
        }
        self.index.retain(|_, n| styles[*n as usize]);
        let unused = |used: Vec<bool>| {
            (0..)
                .zip(used)
                .filter(|(_, u)| !u)
                .map(|(n, _)| n)
                .collect()
        };
        self.free_styles = unused(styles);
        self.free_clusters = unused(clusters);
        self.last = (Pen::DEFAULT, PenBits(0));
        self.sweep_at = sweep_at(self.len(), cells);
    }
}

/// 扫一遍的代价是整屏的格子数：至少攒够格子数的 1/16、并且比现在用着的多一倍，才值得再扫。
fn sweep_at(live: usize, cells: usize) -> usize {
    2 * live + (cells / 16).max(256)
}

fn store<T>(entries: &mut Vec<T>, free: &mut Vec<u32>, value: T) -> u32 {
    match free.pop() {
        Some(n) => {
            entries[n as usize] = value;
            n
        }
        None => {
            entries.push(value);
            (entries.len() - 1) as u32
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Underline;

    #[test]
    fn a_cell_is_eight_bytes_and_every_field_round_trips() {
        assert_eq!(size_of::<Cell>(), 8);
        let mut t = Tables::new(0);
        assert_eq!(t.pack(&FullCell::BLANK), Cell::BLANK);
        let mut attrs = Attrs::NONE;
        attrs.set(Attrs::PROTECTED | Attrs::OVERLINE, true);
        attrs.underline = Underline::Dashed;
        let pens = [
            Pen::DEFAULT,
            Pen {
                link: 4095,
                ..Pen::DEFAULT
            },
            Pen {
                fg: Color::Rgb(255, 255, 255),
                bg: Color::Indexed(255),
                underline_color: Color::Rgb(0, 0, 1),
                attrs,
                link: 1,
            },
        ];
        for pen in pens {
            for c in ['\0', ' ', '中', char::MAX] {
                for width in [CellWidth::Narrow, CellWidth::WideHead] {
                    let cell = FullCell {
                        text: CellText::from_char(c),
                        pen,
                        width,
                    };
                    let packed = t.pack(&cell);
                    assert_eq!(t.full(packed), cell);
                    // 加成一个簇：别的字段不变，原来那一格也不变。
                    let more = t.append(packed, char::MAX).unwrap();
                    assert_eq!((more.width(), more.pen()), (width, packed.pen()));
                    assert_eq!(t.text(more).as_str(), format!("{c}{}", char::MAX));
                    assert_eq!(t.full(packed), cell);
                }
            }
            let tail = t.pen_bits(pen);
            assert_eq!(t.full(Cell::tail(tail)).text, CellText::EMPTY);
        }
        // 样式编号的最高位。
        let top = PenBits(u64::from((1u32 << 24) - 1) << STYLE);
        assert_eq!(Cell::blank(top).style(), (1 << 24) - 1);
        assert_eq!(
            (Cell::blank(top).link(), Cell::blank(top).char()),
            (0, Some(' '))
        );
    }

    #[test]
    fn different_styles_have_different_keys() {
        let colors = [
            Color::Default,
            Color::Indexed(0),
            Color::Indexed(255),
            Color::Rgb(0, 0, 0),
            Color::Rgb(255, 255, 255),
        ];
        let mut seen = std::collections::HashSet::new();
        for fg in colors {
            for bg in colors {
                for underline_color in colors {
                    for (bit, underline) in [(0, Underline::Dashed), (1, Underline::None)] {
                        for flag in [Attrs::BOLD, Attrs::OVERLINE] {
                            let mut attrs = Attrs::NONE;
                            attrs.set(flag, bit == 1);
                            attrs.underline = underline;
                            seen.insert(
                                (Style {
                                    fg,
                                    bg,
                                    underline_color,
                                    attrs,
                                })
                                .key(),
                            );
                        }
                    }
                }
            }
        }
        // 每种颜色组合三种属性：虚线、粗体、上划线。
        assert_eq!(seen.len(), 125 * 3);
    }

    #[test]
    fn sweeping_frees_what_nobody_uses() {
        let mut t = Tables::new(0);
        let color = |i: u8| Pen {
            fg: Color::Indexed(i),
            ..Pen::DEFAULT
        };
        let cells: Vec<Cell> = (0..200)
            .map(|i| {
                let pen = t.pen_bits(color(i));
                t.append(Cell::new('e', pen, CellWidth::Narrow), '\u{301}')
                    .unwrap()
            })
            .collect();
        assert_eq!(t.len(), 400);
        assert!(t.wants_sweep());
        let live = [cells[3], cells[150]];
        t.sweep(live.iter());
        assert_eq!(t.len(), 4);
        assert!(!t.wants_sweep());
        for (cell, i) in live.iter().zip([3, 150]) {
            assert_eq!(t.full(*cell).pen, color(i));
            assert_eq!(t.full(*cell).text.as_str(), "e\u{301}");
        }
        // 空出来的编号再用；还活着的样式仍是原来的编号。
        assert_eq!(t.pen_bits(color(3)), live[0].pen());
        for i in 0..100 {
            t.pen_bits(color(i));
        }
        assert!(t.styles.len() <= 201);
    }
}
