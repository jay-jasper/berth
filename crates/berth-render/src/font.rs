//! 字体后端接口（docs/05 第 4 节的 P0a 子集）：发现、回退、度量、光栅化。每个平台一个实现。

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FontId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FontStyle {
    Regular,
    Bold,
    Italic,
    BoldItalic,
}

impl FontStyle {
    pub fn new(bold: bool, italic: bool) -> FontStyle {
        match (bold, italic) {
            (false, false) => FontStyle::Regular,
            (true, false) => FontStyle::Bold,
            (false, true) => FontStyle::Italic,
            (true, true) => FontStyle::BoldItalic,
        }
    }

    pub fn bold(self) -> bool {
        matches!(self, FontStyle::Bold | FontStyle::BoldItalic)
    }

    pub fn italic(self) -> bool {
        matches!(self, FontStyle::Italic | FontStyle::BoldItalic)
    }
}

/// 一个字体在哪个文件里（塑形要直接读它的表）。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FontFile {
    pub path: std::path::PathBuf,
    pub face: FaceIn,
}

/// 是文件里的哪一个（`.ttc` 里有好几个）。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FaceIn {
    Index(u32),
    PostScript(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct FontQuery {
    pub families: Vec<String>,
    /// 已乘过显示缩放的像素字号。
    pub size_px: f32,
}

/// 像素单位；descent 为正，从基线向下。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontMetrics {
    pub ascent: f32,
    pub descent: f32,
    pub leading: f32,
    pub advance: f32,
}

/// 终端格子的像素尺寸；`baseline` 是格子顶边到基线的距离。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellMetrics {
    pub width: u32,
    pub height: u32,
    pub baseline: u32,
}

impl FontMetrics {
    pub fn cell(&self) -> CellMetrics {
        CellMetrics {
            width: (self.advance.ceil() as u32).max(1),
            height: ((self.ascent + self.descent + self.leading).ceil() as u32).max(1),
            baseline: self.ascent.ceil().max(0.0) as u32,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GlyphId {
    pub font: FontId,
    pub index: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlyphFormat {
    /// 每像素 1 字节覆盖率。
    Gray,
    /// 每像素 RGBA8（预乘、sRGB 编码）。
    Color,
}

/// `left`：位图左缘相对笔位置的水平偏移；`top`：基线到位图顶行的距离（向上为正）；行从上到下。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RasterGlyph {
    pub width: u32,
    pub height: u32,
    pub left: i32,
    pub top: i32,
    pub format: GlyphFormat,
    pub pixels: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
pub enum FontError {
    #[error("no font found for {0}")]
    NotFound(String),
    #[error("rasterize: {0}")]
    Raster(String),
}

pub trait FontBackend {
    /// 主字体（常规体）：按 `families` 依次找第一个存在的；`size_px` 已乘过显示缩放。
    fn resolve(&mut self, query: &FontQuery) -> Result<FontId, FontError>;
    /// 同一字号的粗体、斜体、粗斜体；没有的返回 `base` 自己（斜体由渲染器把正体切斜）。
    fn styled(&mut self, base: FontId, style: FontStyle) -> FontId;
    fn metrics(&self, font: FontId) -> FontMetrics;
    /// 0 号字形（.notdef）视为没有，返回 None。
    fn glyph_index(&mut self, font: FontId, c: char) -> Option<u32>;
    /// 同字号、包含 `c` 的回退字体；返回的字体保证 `glyph_index(.., c)` 为 Some。
    fn fallback_for(&mut self, base: FontId, c: char) -> Option<FontId>;
    /// 这个字体在哪个文件里；说不出来的没有塑形，多个码点的一格只画第一个。
    fn file(&self, _font: FontId) -> Option<FontFile> {
        None
    }
    fn rasterize(&mut self, glyph: GlyphId) -> Result<RasterGlyph, FontError>;
}

/// 行高倍数（界面改版 spec §5.4）：格子变高，字在里面上下居中。
pub fn with_line_height(cell: CellMetrics, line_height: f32) -> CellMetrics {
    if line_height.is_nan() || line_height <= 1.0 {
        return cell;
    }
    let height = ((cell.height as f32) * line_height.min(3.0)).round() as u32;
    let extra = height - cell.height;
    CellMetrics {
        height,
        baseline: cell.baseline + extra / 2,
        ..cell
    }
}

#[cfg(test)]
mod line_height_tests {
    use super::*;

    #[test]
    fn line_height_keeps_the_text_centered() {
        let c = CellMetrics {
            width: 9,
            height: 20,
            baseline: 15,
        };
        assert_eq!(with_line_height(c, 1.0), c);
        let tall = with_line_height(c, 1.5);
        assert_eq!((tall.width, tall.height, tall.baseline), (9, 30, 20));
        // 不会比原来矮。
        assert_eq!(with_line_height(c, 0.5), c);
    }
}
