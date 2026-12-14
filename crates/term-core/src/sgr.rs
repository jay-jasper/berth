//! SGR（`CSI … m`）：把参数应用到画笔上，以及反过来把画笔写成参数（XTREPORTSGR 的应答）。

use std::fmt::Write as _;

use crate::grid::{Attrs, Color, Pen, Underline};
use crate::parser::Params;

fn channel(v: u16) -> u8 {
    v.min(255) as u8
}

/// `38:5:n`、`38:2:r:g:b`、`38:2:<色彩空间>:r:g:b` 里主参数之后的部分。
fn colon_color(sub: &[u16]) -> Option<Color> {
    match *sub {
        [5, n, ..] => Some(Color::Indexed(channel(n))),
        [2, r, g, b] | [2, _, r, g, b, ..] => Some(Color::Rgb(channel(r), channel(g), channel(b))),
        _ => None,
    }
}

/// `38;5;n` 与 `38;2;r;g;b`：从后续的组里取参数。类型不认识时只吃掉类型那一组，
/// 参数不全时吃到序列结束；取走的参数不会再被当成别的 SGR。
fn semicolon_color<'a>(groups: &mut impl Iterator<Item = &'a [u16]>) -> Option<Color> {
    let mut single = || match groups.next() {
        Some(&[v]) => Some(v),
        _ => None,
    };
    match single()? {
        5 => Some(Color::Indexed(channel(single()?))),
        2 => {
            let (r, g, b) = (single()?, single()?, single()?);
            Some(Color::Rgb(channel(r), channel(g), channel(b)))
        }
        _ => None,
    }
}

fn set_color(pen: &mut Pen, selector: u16, color: Color) {
    match selector {
        38 => pen.fg = color,
        48 => pen.bg = color,
        _ => pen.underline_color = color,
    }
}

/// SGR 0：图形属性全部复位。保护属性不是图形属性，留着。
fn reset(pen: &mut Pen) {
    let protected = pen.attrs.has(Attrs::PROTECTED);
    *pen = Pen::DEFAULT;
    pen.attrs.set(Attrs::PROTECTED, protected);
}

/// `4:x` 的下划线样式（Kitty 的扩展，现在各家都认）；不认识的样式号当普通下划线。
fn underline_style(n: u16) -> Underline {
    match n {
        0 => Underline::None,
        2 => Underline::Double,
        3 => Underline::Curly,
        4 => Underline::Dotted,
        5 => Underline::Dashed,
        _ => Underline::Single,
    }
}

/// 把一条 SGR 的参数应用到画笔上。不认识的参数跳过，不影响前后的。
pub(crate) fn apply(pen: &mut Pen, params: &Params) {
    if params.is_empty() {
        reset(pen);
        return;
    }
    let mut groups = params.groups();
    while let Some(group) = groups.next() {
        let p = group[0];
        if group.len() > 1 {
            // 冒号写法：整组一起解释；不认识的组整组忽略。
            match p {
                4 => pen.attrs.underline = underline_style(group[1]),
                38 | 48 | 58 => {
                    if let Some(color) = colon_color(&group[1..]) {
                        set_color(pen, p, color);
                    }
                }
                _ => {}
            }
            continue;
        }
        let a = &mut pen.attrs;
        match p {
            0 => reset(pen),
            1 => a.set(Attrs::BOLD, true),
            2 => a.set(Attrs::FAINT, true),
            3 => a.set(Attrs::ITALIC, true),
            4 => a.underline = Underline::Single,
            // 快闪（6）和慢闪画成一样的。
            5 | 6 => a.set(Attrs::BLINK, true),
            7 => a.set(Attrs::INVERSE, true),
            8 => a.set(Attrs::HIDDEN, true),
            9 => a.set(Attrs::STRIKE, true),
            21 => a.underline = Underline::Double,
            22 => {
                a.set(Attrs::BOLD, false);
                a.set(Attrs::FAINT, false);
            }
            23 => a.set(Attrs::ITALIC, false),
            24 => a.underline = Underline::None,
            25 => a.set(Attrs::BLINK, false),
            27 => a.set(Attrs::INVERSE, false),
            28 => a.set(Attrs::HIDDEN, false),
            29 => a.set(Attrs::STRIKE, false),
            53 => a.set(Attrs::OVERLINE, true),
            55 => a.set(Attrs::OVERLINE, false),
            30..=37 => pen.fg = Color::Indexed((p - 30) as u8),
            39 => pen.fg = Color::Default,
            40..=47 => pen.bg = Color::Indexed((p - 40) as u8),
            49 => pen.bg = Color::Default,
            59 => pen.underline_color = Color::Default,
            90..=97 => pen.fg = Color::Indexed((p - 90 + 8) as u8),
            100..=107 => pen.bg = Color::Indexed((p - 100 + 8) as u8),
            // 分号写法：38 / 48 / 58 吃掉后面属于自己的参数。
            38 | 48 | 58 => {
                if let Some(color) = semicolon_color(&mut groups) {
                    set_color(pen, p, color);
                }
            }
            _ => {}
        }
    }
}

/// 一种颜色写成 SGR 参数。`base` 是 30（前景）、40（背景）；下划线颜色没有 16 色的短写法，用 `None`。
fn color_param(out: &mut String, color: Color, base: Option<u16>, extended: u16) {
    match (color, base) {
        (Color::Default, _) => {}
        (Color::Indexed(n), Some(base)) if n < 8 => {
            let _ = write!(out, ";{}", base + u16::from(n));
        }
        (Color::Indexed(n), Some(base)) if n < 16 => {
            let _ = write!(out, ";{}", base + 60 + u16::from(n) - 8);
        }
        (Color::Indexed(n), _) => {
            let _ = write!(out, ";{extended}:5:{n}");
        }
        // 真彩带着空的色彩空间位（ITU T.416 的写法；xterm 的应答也是这样）。
        (Color::Rgb(r, g, b), _) => {
            let _ = write!(out, ";{extended}:2::{r}:{g}:{b}");
        }
    }
}

/// 一支画笔写成 SGR 的参数串：以 `0` 开头（先复位），后面只列不在默认值上的。
/// XTREPORTSGR 的应答与 attach 的重画都用它，所以这里写出来的每一种写法 `apply` 都认得。
pub(crate) fn params_of(pen: &Pen) -> String {
    let mut out = String::from("0");
    let a = pen.attrs;
    for (flag, code) in [(Attrs::BOLD, 1), (Attrs::FAINT, 2), (Attrs::ITALIC, 3)] {
        if a.has(flag) {
            let _ = write!(out, ";{code}");
        }
    }
    match a.underline {
        Underline::None | Underline::Double => {}
        Underline::Single => out.push_str(";4"),
        Underline::Curly => out.push_str(";4:3"),
        Underline::Dotted => out.push_str(";4:4"),
        Underline::Dashed => out.push_str(";4:5"),
    }
    for (flag, code) in [
        (Attrs::BLINK, 5),
        (Attrs::INVERSE, 7),
        (Attrs::HIDDEN, 8),
        (Attrs::STRIKE, 9),
    ] {
        if a.has(flag) {
            let _ = write!(out, ";{code}");
        }
    }
    if a.underline == Underline::Double {
        out.push_str(";21");
    }
    if a.has(Attrs::OVERLINE) {
        out.push_str(";53");
    }
    color_param(&mut out, pen.fg, Some(30), 38);
    color_param(&mut out, pen.bg, Some(40), 48);
    color_param(&mut out, pen.underline_color, None, 58);
    out
}

/// 几支画笔共有的属性（XTREPORTSGR 报的是一个矩形里所有格子都有的那些）。一支都没有时是默认画笔。
pub(crate) fn common<'a>(pens: impl Iterator<Item = &'a Pen>) -> Pen {
    let mut all: Option<Pen> = None;
    for pen in pens {
        let Some(acc) = all.as_mut() else {
            all = Some(*pen);
            continue;
        };
        acc.attrs = acc.attrs.intersect(pen.attrs);
        if acc.fg != pen.fg {
            acc.fg = Color::Default;
        }
        if acc.bg != pen.bg {
            acc.bg = Color::Default;
        }
        if acc.underline_color != pen.underline_color {
            acc.underline_color = Color::Default;
        }
    }
    let mut pen = all.unwrap_or(Pen::DEFAULT);
    // 保护属性不是图形属性，不报。
    pen.attrs.set(Attrs::PROTECTED, false);
    pen
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::{Parser, Perform};

    /// 把一串 SGR 参数过一遍解析器，应用到默认画笔上。
    fn pen_of(params: &str) -> Pen {
        struct P(Pen);
        impl Perform for P {
            fn print(&mut self, _: char) {}
            fn execute(&mut self, _: u8) {}
            fn csi_dispatch(&mut self, params: &Params, _: Option<u8>, _: &[u8], _: u8) {
                apply(&mut self.0, params);
            }
            fn esc_dispatch(&mut self, _: &[u8], _: u8) {}
            fn osc_dispatch(&mut self, _: &[u8]) {}
            fn dcs_dispatch(&mut self, _: &Params, _: Option<u8>, _: &[u8], _: u8, _: &[u8]) {}
            fn apc_dispatch(&mut self, _: &[u8]) {}
        }
        let mut p = P(Pen::DEFAULT);
        Parser::new().feed(&mut p, format!("\x1b[{params}m").as_bytes());
        p.0
    }

    #[test]
    fn what_we_write_we_can_read_back() {
        // 每一种属性、每一种颜色写法：写成参数再解析回来，画笔不变。
        for params in [
            "0",
            "0;1;2;3;4;5;7;8;9;53",
            "0;21",
            "0;4:3",
            "0;4:4;58:5:200",
            "0;4:5;58:2::1:2:3",
            "0;31;42",
            "0;97;100",
            "0;38:5:16;48:5:255",
            "0;38:2::10:20:30;48:2::0:0:0",
        ] {
            let pen = pen_of(params);
            assert_eq!(params_of(&pen), params);
            assert_eq!(pen_of(&params_of(&pen)), pen);
        }
    }

    #[test]
    fn common_attributes() {
        let (a, b) = (pen_of("1;3;31;4"), pen_of("1;31;21"));
        assert_eq!(params_of(&common([a, b].iter())), "0;1;31");
        assert_eq!(params_of(&common([a].iter())), "0;1;3;4;31");
        assert_eq!(params_of(&common(std::iter::empty())), "0");
    }
}
