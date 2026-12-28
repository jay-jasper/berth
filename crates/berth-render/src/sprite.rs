//! box drawing 与块元素的 CPU sprite（docs/05 第 5 节的首版方案）：按格子尺寸程序化画出，
//! 相邻格子的笔画首尾相接。P0a 只覆盖常用的细 / 粗直线、角、T 形、十字与五种块元素，
//! 其余交给字体。

use crate::font::{CellMetrics, GlyphFormat, RasterGlyph};

/// 四个方向的粗细：0 无、1 细、2 粗。
#[derive(Clone, Copy)]
struct Arms {
    left: u8,
    right: u8,
    up: u8,
    down: u8,
}

const fn arms(left: u8, right: u8, up: u8, down: u8) -> Arms {
    Arms {
        left,
        right,
        up,
        down,
    }
}

fn line_arms(c: char) -> Option<Arms> {
    Some(match c {
        '─' => arms(1, 1, 0, 0),
        '━' => arms(2, 2, 0, 0),
        '│' => arms(0, 0, 1, 1),
        '┃' => arms(0, 0, 2, 2),
        '┌' | '╭' => arms(0, 1, 0, 1),
        '┐' | '╮' => arms(1, 0, 0, 1),
        '└' | '╰' => arms(0, 1, 1, 0),
        '┘' | '╯' => arms(1, 0, 1, 0),
        '├' => arms(0, 1, 1, 1),
        '┤' => arms(1, 0, 1, 1),
        '┬' => arms(1, 1, 0, 1),
        '┴' => arms(1, 1, 1, 0),
        '┼' => arms(1, 1, 1, 1),
        '┏' => arms(0, 2, 0, 2),
        '┓' => arms(2, 0, 0, 2),
        '┗' => arms(0, 2, 2, 0),
        '┛' => arms(2, 0, 2, 0),
        '┣' => arms(0, 2, 2, 2),
        '┫' => arms(2, 0, 2, 2),
        '┳' => arms(2, 2, 0, 2),
        '┻' => arms(2, 2, 2, 0),
        '╋' => arms(2, 2, 2, 2),
        _ => return None,
    })
}

struct Canvas {
    w: u32,
    h: u32,
    px: Vec<u8>,
}

impl Canvas {
    fn fill(&mut self, x0: u32, x1: u32, y0: u32, y1: u32) {
        for y in y0..y1.min(self.h) {
            for x in x0..x1.min(self.w) {
                self.px[(y * self.w + x) as usize] = 255;
            }
        }
    }
}

/// 以 `center` 为中心、厚度 `t` 的带：`[start, start + t)`。
fn band(center: u32, t: u32) -> (u32, u32) {
    let start = center.saturating_sub(t / 2);
    (start, start + t)
}

fn draw_lines(cv: &mut Canvas, a: Arms, light: u32) {
    let thick = |weight: u8| u32::from(weight) * light;
    let horizontal = thick(a.left.max(a.right));
    let vertical = thick(a.up.max(a.down));
    // 横臂延伸到竖带的另一边（没有竖带时用自己的厚度），两向在中心相接。
    let (vx0, vx1) = band(cv.w / 2, if vertical > 0 { vertical } else { horizontal });
    let (hy0, hy1) = band(cv.h / 2, if horizontal > 0 { horizontal } else { vertical });
    if a.left > 0 {
        let (y0, y1) = band(cv.h / 2, thick(a.left));
        cv.fill(0, vx1, y0, y1);
    }
    if a.right > 0 {
        let (y0, y1) = band(cv.h / 2, thick(a.right));
        cv.fill(vx0, cv.w, y0, y1);
    }
    if a.up > 0 {
        let (x0, x1) = band(cv.w / 2, thick(a.up));
        cv.fill(x0, x1, 0, hy1);
    }
    if a.down > 0 {
        let (x0, x1) = band(cv.w / 2, thick(a.down));
        cv.fill(x0, x1, hy0, cv.h);
    }
}

/// 覆盖整格的灰度位图（放在格子原点）；不认识的字符返回 None，交给字体。
pub fn sprite(c: char, cell: CellMetrics) -> Option<RasterGlyph> {
    let arms = line_arms(c);
    if arms.is_none() && !matches!(c, '█' | '▀' | '▄' | '▌' | '▐') {
        return None;
    }
    let (w, h) = (cell.width, cell.height);
    let mut cv = Canvas {
        w,
        h,
        px: vec![0; (w * h) as usize],
    };
    if let Some(a) = arms {
        let light = ((w as f32 / 8.0).round() as u32).max(1);
        draw_lines(&mut cv, a, light);
    } else {
        match c {
            '█' => cv.fill(0, w, 0, h),
            '▀' => cv.fill(0, w, 0, h / 2),
            '▄' => cv.fill(0, w, h / 2, h),
            '▌' => cv.fill(0, w / 2, 0, h),
            '▐' => cv.fill(w / 2, w, 0, h),
            _ => unreachable!(),
        }
    }
    Some(RasterGlyph {
        width: w,
        height: h,
        left: 0,
        top: cell.baseline as i32,
        format: GlyphFormat::Gray,
        pixels: cv.px,
    })
}
