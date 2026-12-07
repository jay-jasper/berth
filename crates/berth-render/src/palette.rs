//! 主题与颜色解析：term-core 的 `Color` → sRGB 的 `[u8; 4]`。

use term_core::Color;

pub type Rgba8 = [u8; 4];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Theme {
    pub fg: Rgba8,
    pub bg: Rgba8,
    pub cursor: Rgba8,
    pub ansi: [Rgba8; 16],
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
        }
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
        Color::Indexed(n @ 16..=231) => {
            let i = n - 16;
            let level = |v: u8| if v == 0 { 0 } else { 55 + 40 * v };
            [level(i / 36), level((i / 6) % 6), level(i % 6), 255]
        }
        Color::Indexed(n) => {
            let v = 8 + 10 * (n - 232);
            [v, v, v, 255]
        }
        Color::Rgb(r, g, b) => [r, g, b, 255],
    }
}
