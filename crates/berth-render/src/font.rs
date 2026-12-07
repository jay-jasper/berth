//! 字体后端接口（docs/05 第 4 节的 P0a 子集）：发现、回退、度量、光栅化。每个平台一个实现。

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FontId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FontStyle {
    Regular,
    Bold,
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
    /// 同一字号的粗体；没有粗体时返回 `base` 自己。
    fn styled(&mut self, base: FontId, style: FontStyle) -> FontId;
    fn metrics(&self, font: FontId) -> FontMetrics;
    /// 0 号字形（.notdef）视为没有，返回 None。
    fn glyph_index(&mut self, font: FontId, c: char) -> Option<u32>;
    /// 同字号、包含 `c` 的回退字体；返回的字体保证 `glyph_index(.., c)` 为 Some。
    fn fallback_for(&mut self, base: FontId, c: char) -> Option<FontId>;
    fn rasterize(&mut self, glyph: GlyphId) -> Result<RasterGlyph, FontError>;
}
