//! 在屏幕与历史里找文字（S5c 计划 3）。历史的文字是一行一行连着存的，直接在上面找，不展开格子。

use std::ops::Range;

use crate::engine::RenderCell;
use crate::history::RowMeta;

/// 折行的逻辑行最多拼多少行：再长的在那里断开，横跨断口的找不到。
pub(crate) const MAX_JOIN: u64 = 1000;
/// 要找的文字最多多少字节：很长、自己重复的文字在很长的重复内容里找起来太慢，会占住 daemon。
pub const MAX_NEEDLE: usize = 256;

/// 要找的文字。
#[derive(Clone, Debug)]
pub struct Needle {
    text: String,
    kind: Kind,
    /// 看过多少字节（只有别人给的办法才记）：一行里命中很多时，每一处都要从那里重新看到行尾，
    /// 花的力气是行长的平方，不能只按行长算。
    work: std::cell::Cell<usize>,
}

#[derive(Clone, Debug)]
enum Kind {
    /// 原样找（区分大小写，或者没有大小写可言）。
    Exact,
    /// 全是 ASCII，不分大小写。
    Ascii,
    /// 不分大小写，逐字折成小写比。
    Folded(Vec<char>),
    Custom(Custom),
}

#[derive(Clone)]
struct Custom(FindFn);

type FindFn = std::sync::Arc<dyn Fn(&str, usize) -> Option<Range<usize>> + Send + Sync>;

impl std::fmt::Debug for Custom {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Custom")
    }
}

fn fold(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    c.to_lowercase().next().unwrap_or(c)
}

impl Needle {
    /// 空的、太长的没法找：返回 None。
    pub fn new(text: &str, match_case: bool) -> Option<Needle> {
        if text.is_empty() || text.len() > MAX_NEEDLE {
            return None;
        }
        let cased = |c: char| fold(c) != c || c.to_uppercase().next() != Some(c);
        let kind = if match_case || !text.chars().any(cased) {
            Kind::Exact
        } else if text.is_ascii() {
            Kind::Ascii
        } else {
            Kind::Folded(text.chars().map(fold).collect())
        };
        Some(Needle {
            text: text.to_string(),
            kind,
            work: Default::default(),
        })
    }

    /// 用别的办法找（正则由调用方提供：本 crate 不依赖任何 crate）。`find(文字, 从哪个字节起)` 给出第一处；
    /// 空的匹配会跳过。
    pub fn custom(
        find: impl Fn(&str, usize) -> Option<Range<usize>> + Send + Sync + 'static,
    ) -> Needle {
        Needle {
            text: String::new(),
            kind: Kind::Custom(Custom(std::sync::Arc::new(find))),
            work: Default::default(),
        }
    }

    /// 一批该花多少力气（字节），别占住 daemon。
    pub(crate) fn batch(&self) -> usize {
        match self.kind {
            Kind::Custom(_) => 2 << 20,
            _ => 1 << 20,
        }
    }

    /// 找完 `len` 字节的一段花了多少力气。
    pub(crate) fn spent(&self, len: usize) -> usize {
        match self.kind {
            Kind::Custom(_) => self.work.take(),
            _ => len,
        }
    }

    /// 折行的逻辑行最多拼多少行。力气是长度平方的，拼得短得多：约 4000 格。
    pub(crate) fn max_join(&self, cols: u16) -> u64 {
        match self.kind {
            Kind::Custom(_) => (4000 / u64::from(cols.max(1))).clamp(1, MAX_JOIN),
            _ => MAX_JOIN,
        }
    }

    /// `hay` 里从 `from` 起的第一处（字节范围）。
    fn next(&self, hay: &str, from: usize) -> Option<Range<usize>> {
        let rest = hay.get(from..)?;
        match &self.kind {
            Kind::Exact => {
                // 每行都很短：`str::find` 每次要先备表，反而慢。UTF-8 按字节比不会错位。
                let (hay, text) = (rest.as_bytes(), self.text.as_bytes());
                let last = hay.len().checked_sub(text.len())?;
                let at =
                    (0..=last).find(|i| hay[*i] == text[0] && hay[*i..*i + text.len()] == *text)?;
                Some(from + at..from + at + text.len())
            }
            Kind::Ascii => {
                // ASCII 字节不会出现在多字节字符中间，按字节比就行。
                let (hay, text) = (rest.as_bytes(), self.text.as_bytes());
                let (low, up) = (text[0].to_ascii_lowercase(), text[0].to_ascii_uppercase());
                let last = hay.len().checked_sub(text.len())?;
                let at = (0..=last).find(|i| {
                    (hay[*i] == low || hay[*i] == up)
                        && hay[*i..*i + text.len()].eq_ignore_ascii_case(text)
                })?;
                Some(from + at..from + at + text.len())
            }
            Kind::Custom(find) => {
                let mut from = from;
                loop {
                    self.work
                        .set(self.work.get() + hay.len() - from.min(hay.len()));
                    let m = (find.0)(hay, from)?;
                    if !m.is_empty() {
                        return Some(m);
                    }
                    // 空的匹配（`a*`）不算，从下一个字接着找。
                    from = m.end + hay[m.end..].chars().next()?.len_utf8();
                }
            }
            Kind::Folded(chars) => rest.char_indices().find_map(|(at, _)| {
                let mut it = rest[at..].chars();
                let mut len = 0;
                for want in chars {
                    let c = it.next().filter(|c| fold(*c) == *want)?;
                    len += c.len_utf8();
                }
                Some(from + at..from + at + len)
            }),
        }
    }
}

/// 一段逻辑行：拼起来的文字，和每一行从哪个字节开始、各格多长。
#[derive(Debug, Default)]
pub(crate) struct Line {
    text: String,
    /// (绝对行号, 从哪个字节起, 各格的字节数；空 = 每格一个字节)。
    rows: Vec<(u64, usize, Vec<u8>)>,
}

/// 一行里第几个字节是哪一格：`end` 时给那一格（连同宽字符的后半格）的右边。
fn column(lens: &[u8], byte: usize, end: bool) -> u16 {
    if lens.is_empty() {
        return byte as u16;
    }
    let mut at = 0;
    for (x, n) in lens.iter().enumerate() {
        let next = at + usize::from(*n);
        if end && next >= byte {
            let tails = lens[x + 1..].iter().take_while(|n| **n == 0).count();
            return (x + 1 + tails) as u16;
        }
        if !end && next > byte {
            return x as u16;
        }
        at = next;
    }
    lens.len() as u16
}

impl Line {
    pub fn clear(&mut self) {
        self.text.clear();
        self.rows.clear();
    }

    pub fn len(&self) -> usize {
        self.text.len()
    }

    /// 接上历史里的一行。行尾的空白没有存：折到下一行的要补上，文字才接得对。
    pub fn push_stored(&mut self, at: u64, text: &str, lens: &[u8], used: u16, meta: RowMeta) {
        let mut lens = lens.to_vec();
        let from = self.text.len();
        self.text.push_str(text);
        let pad = match meta.wrapped {
            true => usize::from(meta.full.saturating_sub(used)),
            false => 0,
        };
        self.text.extend(std::iter::repeat_n(' ', pad));
        if !lens.is_empty() {
            lens.extend(std::iter::repeat_n(1, pad));
        }
        self.rows.push((at, from, lens));
    }

    /// 接上屏幕上的一行。
    pub fn push_cells(&mut self, at: u64, cells: &[RenderCell], meta: RowMeta) {
        let from = self.text.len();
        let mut lens = Vec::with_capacity(cells.len());
        // 行尾没写过的空白不是内容（历史里也没有存）。
        let cells = &cells[..crate::selection::content(cells, meta).min(cells.len())];
        for c in cells {
            let text = match (c.width(), c.text()) {
                (crate::grid::CellWidth::WideTail, _) => "",
                (_, "") => " ",
                (_, text) => text,
            };
            self.text.push_str(text);
            lens.push(text.len() as u8);
        }
        self.rows.push((at, from, lens));
    }

    /// 这一段里的各处，互不重叠。
    pub fn find(&self, needle: &Needle, out: &mut Vec<Hit>) {
        // 从第 `row` 行起找 `byte` 在哪一行：命中是从前往后的，不用从头找。
        let mut row = 0;
        let mut seek = |byte: usize, end: bool| {
            while self
                .rows
                .get(row + 1)
                .is_some_and(|next| next.1 < byte || (!end && next.1 == byte))
            {
                row += 1;
            }
            let (at, from, lens) = &self.rows[row];
            (*at, column(lens, byte - from, end))
        };
        let mut from = 0;
        while let Some(r) = needle.next(&self.text, from) {
            from = r.end;
            out.push((seek(r.start, false), seek(r.end, true)));
        }
    }
}

/// 一处：从 (绝对行号, 缝) 到 (绝对行号, 缝)。
pub type Hit = ((u64, u16), (u64, u16));

/// 没折行的一行，不拼就找。
pub(crate) fn find_in_row(at: u64, text: &str, lens: &[u8], needle: &Needle, out: &mut Vec<Hit>) {
    let mut from = 0;
    while let Some(r) = needle.next(text, from) {
        from = r.end;
        out.push((
            (at, column(lens, r.start, false)),
            (at, column(lens, r.end, true)),
        ));
    }
}
