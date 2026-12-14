//! 文本快照（S4a 规格 6.1）：一个检查点上屏幕的样子，人能读、差异能定位到行列与属性。
//! 回放（term-core）与对照（别的内核）都产出这一种文本，逐字比对。
//!
//! ```text
//! # checkpoint 3 t=1250ms 80x24 cursor=12,5 hidden alt modes=app-cursor,paste,mouse=any
//! |第 1 行的文字（行尾空白去掉）|
//! |…|
//! @ 0: 0-4 fg=1 bold; 5-9 bg=#102030 inverse
//! ```
//!
//! 表头：光标的位置总是写（隐藏时后面跟 `hidden`——程序把光标藏起来再移动是常事，位置错了一样是错）；
//! `alt` 是备用屏；`modes=` 列出不在默认值上的终端模式（见 [`Head::modes`]）。默认状态的表头就是
//! `cursor=x,y`，后面什么都没有。
//!
//! 只有带非默认属性的行才有 `@` 行；列区间是闭区间。属性按固定顺序写，默认值不写——以后内核多了属性
//! （下划线样式、超链接……）或模式，接在后面就行，已有的快照只在真的用到它们的地方变。

use std::fmt::Write as _;

use crate::Record;
use crate::{DIR_INPUT, DIR_OUTPUT, DIR_RESIZE};

/// 颜色（与具体内核无关）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Col {
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

/// 一个单元格的画法。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Paint {
    pub fg: Col,
    pub bg: Col,
    pub bold: bool,
    pub inverse: bool,
    pub faint: bool,
    pub italic: bool,
    pub blink: bool,
    pub hidden: bool,
    pub strike: bool,
    pub overline: bool,
    pub underline: Line,
    /// 下划线的颜色；默认 = 跟前景色。
    pub underline_color: Col,
}

/// 下划线的样式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Line {
    #[default]
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

impl Paint {
    pub const DEFAULT: Paint = Paint {
        fg: Col::Default,
        bg: Col::Default,
        bold: false,
        inverse: false,
        faint: false,
        italic: false,
        blink: false,
        hidden: false,
        strike: false,
        overline: false,
        underline: Line::None,
        underline_color: Col::Default,
    };

    /// `fg=1 bg=#102030 bold inverse italic ul=curly ulc=9`；全是默认值时为空串。
    /// 词的顺序是固定的，新的属性只往后加——已有的快照只在真的用到新属性的地方变。
    pub fn text(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        let col = |name: &str, c: Col| match c {
            Col::Default => None,
            Col::Indexed(n) => Some(format!("{name}={n}")),
            Col::Rgb(r, g, b) => Some(format!("{name}=#{r:02x}{g:02x}{b:02x}")),
        };
        parts.extend(col("fg", self.fg));
        parts.extend(col("bg", self.bg));
        if self.bold {
            parts.push("bold".into());
        }
        for (on, word) in [
            (self.inverse, "inverse"),
            (self.faint, "faint"),
            (self.italic, "italic"),
            (self.blink, "blink"),
            (self.hidden, "hidden"),
            (self.strike, "strike"),
            (self.overline, "overline"),
        ] {
            if on {
                parts.push(word.into());
            }
        }
        match self.underline {
            Line::None => {}
            Line::Single => parts.push("ul=single".into()),
            Line::Double => parts.push("ul=double".into()),
            Line::Curly => parts.push("ul=curly".into()),
            Line::Dotted => parts.push("ul=dotted".into()),
            Line::Dashed => parts.push("ul=dashed".into()),
        }
        parts.extend(col("ulc", self.underline_color));
        parts.join(" ")
    }
}

/// 屏幕之外的状态：光标与模式。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Head {
    /// 光标（列, 行），不管看不看得见。
    pub cursor: (u16, u16),
    pub cursor_hidden: bool,
    pub alt: bool,
    /// 不在默认值上的模式，一个词一个：`app-cursor`、`paste`、`mouse=normal|button|any`、
    /// `mouse-enc=sgr|urxvt`、`focus`、`kitty=N`、`mok=N`……顺序由产出它的一方固定（同一个内核总是同一个顺序；
    /// 两个内核比对时用同一张词表、同一个顺序）。同步输出（2026）是一帧之内的瞬时状态，不写。
    pub modes: Vec<String>,
}

/// 快照里的一格。
pub struct CellView {
    /// 这一格的文字；空 = 空格。宽字符的尾格 `skip = true`。
    pub text: String,
    /// 宽字符的后半格：不出现在文字里。
    pub skip: bool,
    pub paint: Paint,
}

/// 一个检查点上的屏幕。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snap {
    pub index: usize,
    pub t_ms: u32,
    pub cols: u16,
    pub rows: u16,
    pub head: Head,
    /// 每行的文字（行尾空白已去掉）。
    pub lines: Vec<String>,
    /// (行号, 属性区间的文字)，只有带非默认属性的行。
    pub attrs: Vec<(u16, String)>,
}

impl Snap {
    /// 逐格读出一个快照。`cell(x, y)` 给出第 y 行第 x 列。
    pub fn build(
        index: usize,
        t_ms: u32,
        (cols, rows): (u16, u16),
        head: Head,
        mut cell: impl FnMut(u16, u16) -> CellView,
    ) -> Snap {
        let mut lines = Vec::with_capacity(rows as usize);
        let mut attrs = Vec::new();
        for y in 0..rows {
            let mut line = String::new();
            // 属性相同的连续列合并成一个区间。
            let mut runs: Vec<(u16, u16, String)> = Vec::new();
            for x in 0..cols {
                let c = cell(x, y);
                if !c.skip {
                    line.push_str(if c.text.is_empty() { " " } else { &c.text });
                }
                let a = c.paint.text();
                if a.is_empty() {
                    continue;
                }
                match runs.last_mut() {
                    Some((_, end, text)) if *end + 1 == x && *text == a => *end = x,
                    _ => runs.push((x, x, a)),
                }
            }
            let trimmed = line.trim_end_matches(' ').len();
            line.truncate(trimmed);
            lines.push(line);
            if !runs.is_empty() {
                let text = runs
                    .iter()
                    .map(|(a, b, t)| format!("{a}-{b} {t}"))
                    .collect::<Vec<_>>()
                    .join("; ");
                attrs.push((y, text));
            }
        }
        Snap {
            index,
            t_ms,
            cols,
            rows,
            head,
            lines,
            attrs,
        }
    }

    fn write(&self, out: &mut String) {
        let _ = write!(
            out,
            "# checkpoint {} t={}ms {}x{}",
            self.index, self.t_ms, self.cols, self.rows
        );
        let (x, y) = self.head.cursor;
        let _ = write!(out, " cursor={x},{y}");
        if self.head.cursor_hidden {
            out.push_str(" hidden");
        }
        if self.head.alt {
            out.push_str(" alt");
        }
        if !self.head.modes.is_empty() {
            let _ = write!(out, " modes={}", self.head.modes.join(","));
        }
        out.push('\n');
        for line in &self.lines {
            let _ = writeln!(out, "|{line}|");
        }
        for (y, text) in &self.attrs {
            let _ = writeln!(out, "@ {y}: {text}");
        }
    }
}

/// 全部检查点的文本：段之间空一行。
pub fn to_text(snaps: &[Snap]) -> String {
    let mut out = String::new();
    for (i, s) in snaps.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        s.write(&mut out);
    }
    out
}

/// 被回放的一方：term-core，或对照用的别的内核。
pub trait Sink {
    fn output(&mut self, bytes: &[u8]);
    fn resize(&mut self, cols: u16, rows: u16);
    fn snap(&mut self, index: usize, t_ms: u32) -> Snap;
}

/// resize 记录的正文：列、行各一个小端 u16。
pub fn resize_of(bytes: &[u8]) -> Option<(u16, u16)> {
    match bytes {
        [a, b, c, d] => Some((u16::from_le_bytes([*a, *b]), u16::from_le_bytes([*c, *d]))),
        _ => None,
    }
}

/// 把一段录制喂给 `sink`，在检查点上取快照：每条用户输入或 resize 之前（之前要有过新的输出），以及结尾。
/// 回放与对照都走这一个函数，保证比的是同一组时刻。
pub fn drive(records: &[Record], sink: &mut dyn Sink) -> Vec<Snap> {
    let mut snaps = Vec::new();
    let mut fresh = false; // 上一个检查点之后有过输出
    let mut last_t = 0;
    for r in records {
        last_t = r.t_ms;
        match r.dir {
            DIR_OUTPUT => {
                sink.output(&r.bytes);
                fresh = true;
            }
            DIR_INPUT | DIR_RESIZE => {
                if fresh {
                    snaps.push(sink.snap(snaps.len(), r.t_ms));
                    fresh = false;
                }
                if r.dir == DIR_RESIZE
                    && let Some((cols, rows)) = resize_of(&r.bytes)
                {
                    sink.resize(cols, rows);
                    // 改了尺寸的屏幕也是值得看的一个时刻。
                    fresh = true;
                }
            }
            _ => {}
        }
    }
    if fresh || snaps.is_empty() {
        snaps.push(sink.snap(snaps.len(), last_t));
    }
    snaps
}
