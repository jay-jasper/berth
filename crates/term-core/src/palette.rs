//! 颜色表：程序经 OSC 4 / 10 / 11 / 12 改过的调色板项与前景、背景、光标色，以及没改过时的默认值。
//! 默认的前景 / 背景 / 光标色由宿主给（主题里用户实际看到的颜色）；调色板的默认值是 xterm 的 256 色表。

pub type Rgb = (u8, u8, u8);

/// xterm 默认的 16 个 ANSI 颜色。
const ANSI: [Rgb; 16] = [
    (0x00, 0x00, 0x00),
    (0xcd, 0x00, 0x00),
    (0x00, 0xcd, 0x00),
    (0xcd, 0xcd, 0x00),
    (0x00, 0x00, 0xee),
    (0xcd, 0x00, 0xcd),
    (0x00, 0xcd, 0xcd),
    (0xe5, 0xe5, 0xe5),
    (0x7f, 0x7f, 0x7f),
    (0xff, 0x00, 0x00),
    (0x00, 0xff, 0x00),
    (0xff, 0xff, 0x00),
    (0x5c, 0x5c, 0xff),
    (0xff, 0x00, 0xff),
    (0x00, 0xff, 0xff),
    (0xff, 0xff, 0xff),
];

/// 256 色表里第 n 项的默认值：16 个 ANSI 色、6×6×6 的色块、24 级灰。
fn default_indexed(n: u8) -> Rgb {
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    match n {
        0..=15 => ANSI[usize::from(n)],
        16..=231 => {
            let i = n - 16;
            (
                LEVELS[usize::from(i / 36)],
                LEVELS[usize::from(i / 6 % 6)],
                LEVELS[usize::from(i % 6)],
            )
        }
        _ => {
            let level = 8 + 10 * (n - 232);
            (level, level, level)
        }
    }
}

/// 前景、背景、光标色（OSC 10 / 11 / 12）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Dynamic {
    Foreground,
    Background,
    Cursor,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Palette {
    indexed: Vec<Option<Rgb>>,
    dynamic: [Option<Rgb>; 3],
    defaults: [Rgb; 3],
}

impl Default for Palette {
    fn default() -> Palette {
        // 宿主没说过时：黑底浅字，光标跟前景。
        let fg = (0xe5, 0xe5, 0xe5);
        Palette {
            indexed: vec![None; 256],
            dynamic: [None; 3],
            defaults: [fg, (0, 0, 0), fg],
        }
    }
}

impl Palette {
    /// 程序改过的调色板项；没改过是 `None`（渲染器用主题里的颜色）。
    pub fn indexed(&self, n: u8) -> Option<Rgb> {
        self.indexed[usize::from(n)]
    }

    /// 程序改过的前景色。
    pub fn foreground(&self) -> Option<Rgb> {
        self.dynamic[Dynamic::Foreground as usize]
    }

    /// 程序改过的背景色。
    pub fn background(&self) -> Option<Rgb> {
        self.dynamic[Dynamic::Background as usize]
    }

    /// 程序改过的光标色。
    pub fn cursor(&self) -> Option<Rgb> {
        self.dynamic[Dynamic::Cursor as usize]
    }

    /// 宿主告诉内核主题里的默认前景、背景、光标色（程序查询时答的就是它们）。
    pub(crate) fn set_defaults(&mut self, fg: Rgb, bg: Rgb, cursor: Rgb) {
        self.defaults = [fg, bg, cursor];
    }

    /// 程序改过的都还原；宿主给的默认色留着。
    pub(crate) fn reset(&mut self) {
        self.indexed.iter_mut().for_each(|c| *c = None);
        self.dynamic = [None; 3];
    }

    pub(crate) fn set_indexed(&mut self, n: u8, color: Option<Rgb>) {
        self.indexed[usize::from(n)] = color;
    }

    pub(crate) fn reset_indexed(&mut self) {
        self.indexed.iter_mut().for_each(|c| *c = None);
    }

    pub(crate) fn set_dynamic(&mut self, which: Dynamic, color: Option<Rgb>) {
        self.dynamic[which as usize] = color;
    }

    /// 查询时答的颜色：程序改过的，否则默认的。
    pub(crate) fn resolve_indexed(&self, n: u8) -> Rgb {
        self.indexed(n).unwrap_or_else(|| default_indexed(n))
    }

    pub(crate) fn resolve_dynamic(&self, which: Dynamic) -> Rgb {
        self.dynamic[which as usize].unwrap_or(self.defaults[which as usize])
    }
}

/// 把一段十六进制（1–4 位）读成数；别的长度、别的字符不认。
fn hex(text: &str) -> Option<(u32, u32)> {
    // 只认十六进制数字（`from_str_radix` 还会放过前面的 `+`）。
    if !(1..=4).contains(&text.len()) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let value = u32::from_str_radix(text, 16).ok()?;
    Some((value, text.len() as u32))
}

/// 程序写的颜色（X11 的写法）→ 每通道 8 位。认两种：
///
/// - `rgb:R/G/B`，每个通道 1–4 位十六进制，按比例放大（`f` = `ff` = `ffff`）；
/// - `#RGB`、`#RRGGBB`、`#RRRGGGBBB`、`#RRRRGGGGBBBB`，高位对齐（`#f00` 的红是 `f000`）。
///
/// 颜色名（要一张几百项的表）与设备无关的色彩空间（`rgbi:`、`CIEXYZ:`……）不认。
pub(crate) fn parse_color(spec: &str) -> Option<Rgb> {
    // 都落到 16 位，再取高 8 位（xterm 每个通道存 8 位）。
    let to8 = |v16: u32| (v16 >> 8) as u8;
    if let Some(rest) = spec.strip_prefix('#') {
        let n = rest.len() / 3;
        if n == 0 || rest.len() != n * 3 || !rest.is_ascii() {
            return None;
        }
        let part = |i: usize| -> Option<u8> {
            let (value, digits) = hex(&rest[i * n..(i + 1) * n])?;
            Some(to8(value << (16 - 4 * digits)))
        };
        return Some((part(0)?, part(1)?, part(2)?));
    }
    let (scheme, rest) = spec.split_once(':')?;
    if !scheme.eq_ignore_ascii_case("rgb") {
        return None;
    }
    let mut parts = rest.split('/');
    let mut next = || -> Option<u8> {
        let (value, digits) = hex(parts.next()?)?;
        let max = (1u32 << (4 * digits)) - 1;
        Some(to8(value * 0xFFFF / max))
    };
    let color = (next()?, next()?, next()?);
    parts.next().is_none().then_some(color)
}

/// 应答里颜色的写法：`rgb:rrrr/gggg/bbbb`（8 位的值写两遍，xterm 的习惯）。
pub(crate) fn format_color((r, g, b): Rgb) -> String {
    format!("rgb:{r:02x}{r:02x}/{g:02x}{g:02x}/{b:02x}{b:02x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colour_spec_forms() {
        assert_eq!(parse_color("rgb:ff/80/00"), Some((0xff, 0x80, 0x00)));
        assert_eq!(parse_color("rgb:f/8/0"), Some((0xff, 0x88, 0x00)));
        assert_eq!(parse_color("rgb:ffff/8080/0000"), Some((0xff, 0x80, 0x00)));
        assert_eq!(parse_color("#f80"), Some((0xf0, 0x80, 0x00)));
        assert_eq!(parse_color("#ff8000"), Some((0xff, 0x80, 0x00)));
        for bad in [
            "",
            "#",
            "#ff",
            "#ffff",
            "#fffffffffffff",
            "rgb:",
            "rgb:1/2",
            "rgb:1/2/3/4",
            "rgb:12345/0/0",
            "rgb:/0/0",
            "rgb:+1/0/0",
            "red",
            "rgbi:1/1/1",
            "#ééé",
        ] {
            assert_eq!(parse_color(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn default_table_corners() {
        assert_eq!(default_indexed(16), (0, 0, 0));
        assert_eq!(default_indexed(21), (0, 0, 255));
        assert_eq!(default_indexed(231), (255, 255, 255));
        assert_eq!(default_indexed(232), (8, 8, 8));
        assert_eq!(default_indexed(255), (238, 238, 238));
    }
}
