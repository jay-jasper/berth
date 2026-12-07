//! 网格 → 实例（纯函数，不需要 GPU 就能测试）。先全部背景矩形（含光标块），再全部字形矩形。

use term_core::width::{is_wide, is_zero_width};
use term_core::{CellWidth, RenderGrid};

use crate::font::{CellMetrics, FontStyle};
use crate::palette::{Theme, resolve};

pub const KIND_SOLID: u32 = 0;
pub const KIND_GRAY: u32 = 1;
pub const KIND_COLOR: u32 = 2;

/// 着色器的实例：像素矩形 (x, y, w, h)、图集纹素矩形 (x0, y0, x1, y1)、sRGB 颜色、种类。
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Instance {
    pub rect: [f32; 4],
    pub uv: [f32; 4],
    pub color: [u8; 4],
    pub kind: u32,
}

/// 已放进图集的字形：纹素矩形与相对笔位置 / 基线的偏移。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlacedGlyph {
    pub uv: [f32; 4],
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub color: bool,
}

pub trait GlyphLookup {
    /// `text` 是一格的字素簇；返回 None 表示这一格不画字形。
    fn lookup(&mut self, text: &str, style: FontStyle) -> Option<PlacedGlyph>;
}

fn solid(x: f32, y: f32, w: f32, h: f32, color: [u8; 4]) -> Instance {
    Instance {
        rect: [x, y, w, h],
        uv: [0.0; 4],
        color,
        kind: KIND_SOLID,
    }
}

/// 画在光标处的输入法预编辑：从 (x, y) 起逐个字符占 1 或 2 格，超出行尾的部分不画。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreeditOverlay {
    pub x: u16,
    pub y: u16,
    pub text: String,
}

/// 预编辑背景：光标色、约 35% 不透明。
const PREEDIT_ALPHA: u8 = 90;

/// 把网格转成实例，追加到 `out`：先全部背景矩形，再全部字形矩形。
pub fn build_instances(
    grid: &RenderGrid,
    cell: CellMetrics,
    theme: &Theme,
    glyphs: &mut dyn GlyphLookup,
    out: &mut Vec<Instance>,
) {
    build_instances_with(grid, cell, theme, glyphs, None, out);
}

/// 同 `build_instances`；有预编辑时不画网格的光标块，预编辑的背景与字形排在最后（盖在上面）。
pub fn build_instances_with(
    grid: &RenderGrid,
    cell: CellMetrics,
    theme: &Theme,
    glyphs: &mut dyn GlyphLookup,
    overlay: Option<&PreeditOverlay>,
    out: &mut Vec<Instance>,
) {
    let (cw, ch) = (cell.width as f32, cell.height as f32);
    let cursor = grid.cursor.filter(|_| overlay.is_none()).map(|(x, y)| {
        let tail = x > 0 && grid.cell(x, y).width() == CellWidth::WideTail;
        (if tail { x - 1 } else { x }, y)
    });
    let mut backgrounds = Vec::new();
    let mut cursor_block = None;
    let mut fronts = Vec::new();
    for y in 0..grid.rows {
        for x in 0..grid.cols {
            let c = grid.cell(x, y);
            if c.width() == CellWidth::WideTail {
                continue;
            }
            let span = if c.width() == CellWidth::WideHead {
                2.0
            } else {
                1.0
            };
            let (mut fg, mut bg) = (resolve(theme, c.fg(), true), resolve(theme, c.bg(), false));
            if c.inverse() {
                std::mem::swap(&mut fg, &mut bg);
            }
            let (px, py) = (f32::from(x) * cw, f32::from(y) * ch);
            if bg != theme.bg {
                backgrounds.push(solid(px, py, cw * span, ch, bg));
            }
            if cursor == Some((x, y)) {
                cursor_block = Some(solid(px, py, cw * span, ch, theme.cursor));
                fg = theme.bg;
            }
            let text = c.text();
            if text.trim_matches(' ').is_empty() {
                continue;
            }
            let style = if c.bold() {
                FontStyle::Bold
            } else {
                FontStyle::Regular
            };
            let Some(g) = glyphs.lookup(text, style) else {
                continue;
            };
            fronts.push(Instance {
                rect: [
                    px + g.left as f32,
                    py + cell.baseline as f32 - g.top as f32,
                    g.width as f32,
                    g.height as f32,
                ],
                uv: g.uv,
                color: fg,
                kind: if g.color { KIND_COLOR } else { KIND_GRAY },
            });
        }
    }
    out.extend(backgrounds);
    out.extend(cursor_block);
    out.extend(fronts);
    if let Some(o) = overlay {
        push_preedit(o, grid.cols, cell, theme, glyphs, out);
    }
}

fn push_preedit(
    o: &PreeditOverlay,
    cols: u16,
    cell: CellMetrics,
    theme: &Theme,
    glyphs: &mut dyn GlyphLookup,
    out: &mut Vec<Instance>,
) {
    let (cw, ch) = (cell.width as f32, cell.height as f32);
    let [r, g, b, _] = theme.cursor;
    let py = f32::from(o.y) * ch;
    let mut x = o.x;
    let mut backgrounds = Vec::new();
    let mut fronts = Vec::new();
    for c in o.text.chars().filter(|c| !is_zero_width(*c)) {
        let span: u16 = if is_wide(c) { 2 } else { 1 };
        if x + span > cols {
            break;
        }
        let px = f32::from(x) * cw;
        backgrounds.push(solid(
            px,
            py,
            cw * f32::from(span),
            ch,
            [r, g, b, PREEDIT_ALPHA],
        ));
        let mut buf = [0u8; 4];
        if let Some(gl) = glyphs.lookup(c.encode_utf8(&mut buf), FontStyle::Regular) {
            fronts.push(Instance {
                rect: [
                    px + gl.left as f32,
                    py + cell.baseline as f32 - gl.top as f32,
                    gl.width as f32,
                    gl.height as f32,
                ],
                uv: gl.uv,
                color: theme.fg,
                kind: if gl.color { KIND_COLOR } else { KIND_GRAY },
            });
        }
        x += span;
    }
    out.extend(backgrounds);
    out.extend(fronts);
}
