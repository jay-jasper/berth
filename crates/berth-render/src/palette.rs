//! 主题与颜色解析：term-core 的 `Color` → sRGB 的 `[u8; 4]`。

use term_core::Color;

pub type Rgba8 = [u8; 4];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Theme {
    pub fg: Rgba8,
    pub bg: Rgba8,
    pub cursor: Rgba8,
    /// 选区的背景。
    pub selection: Rgba8,
    pub ansi: [Rgba8; 16],
    /// 16–255 号里被改过的（程序用 OSC 4 设的）；没列的按 xterm 的 256 色公式算。
    pub extra: Vec<(u8, Rgba8)>,
    /// 清屏（没有自己底色的格子）的不透明度：窗口半透明时是 0，让下面的面板透出来；平时 255。
    /// 单独放，`bg` 当前景色用时（光标下、反显）不跟着变透明。
    pub clear_alpha: u8,
}

const fn rgb(v: u32) -> Rgba8 {
    [(v >> 16) as u8, (v >> 8) as u8, v as u8, 255]
}

impl Default for Theme {
    fn default() -> Theme {
        Theme {
            fg: rgb(0xd8d8d8),
            bg: rgb(0x1e1e1e),
            cursor: rgb(0xe0a030),
            selection: rgb(0x3a5a8a),
            ansi: [
                rgb(0x000000),
                rgb(0xcd0000),
                rgb(0x00cd00),
                rgb(0xcdcd00),
                rgb(0x0000ee),
                rgb(0xcd00cd),
                rgb(0x00cdcd),
                rgb(0xe5e5e5),
                rgb(0x7f7f7f),
                rgb(0xff0000),
                rgb(0x00ff00),
                rgb(0xffff00),
                rgb(0x5c5cff),
                rgb(0xff00ff),
                rgb(0x00ffff),
                rgb(0xffffff),
            ],
            extra: Vec::new(),
            clear_alpha: 255,
        }
    }
}

impl Theme {
    /// 这个主题盖上程序改过的颜色（`0xRRGGBB`）：前景、背景、光标，以及调色板的若干项
    /// （编号超过 255 的不理）。
    pub fn overridden(
        &self,
        fg: Option<u32>,
        bg: Option<u32>,
        cursor: Option<u32>,
        palette: impl IntoIterator<Item = (u32, u32)>,
    ) -> Theme {
        let mut theme = self.clone();
        theme.fg = fg.map_or(theme.fg, rgb);
        theme.bg = bg.map_or(theme.bg, rgb);
        theme.cursor = cursor.map_or(theme.cursor, rgb);
        for (index, color) in palette {
            let Ok(index) = u8::try_from(index) else {
                continue;
            };
            match theme.ansi.get_mut(usize::from(index)) {
                Some(slot) => *slot = rgb(color),
                None => {
                    theme.extra.retain(|(n, _)| *n != index);
                    theme.extra.push((index, rgb(color)));
                }
            }
        }
        theme
    }
}

/// `fg` 为 true 时 `Color::Default` 解析成前景色，否则成背景色。
pub fn resolve(theme: &Theme, color: Color, fg: bool) -> Rgba8 {
    match color {
        Color::Default => {
            if fg {
                theme.fg
            } else {
                theme.bg
            }
        }
        Color::Indexed(n @ 0..=15) => theme.ansi[n as usize],
        Color::Indexed(n) => match theme.extra.iter().find(|(i, _)| *i == n) {
            Some((_, color)) => *color,
            None if n <= 231 => {
                let i = n - 16;
                let level = |v: u8| if v == 0 { 0 } else { 55 + 40 * v };
                [level(i / 36), level((i / 6) % 6), level(i % 6), 255]
            }
            None => {
                let v = 8 + 10 * (n - 232);
                [v, v, v, 255]
            }
        },
        Color::Rgb(r, g, b) => [r, g, b, 255],
    }
}
