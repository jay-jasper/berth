//! 测试字体：尺寸与位图都可预测，供渲染测试做精确的像素断言（不依赖系统字体）。
//!
//! 16 px 时：格子 8×16、基线 12；ASCII 是 6×10 的实心矩形（left 1、top 10），粗体 8×10（left 0）；
//! `中`（CJK 回退字体）是 14×12 的灰度矩形，`😀`（emoji 回退字体）是 14×12 的彩色矩形
//! `[200, 0, 0, 255]`（left 1、top 11）。所有尺寸按 `size_px / 16` 缩放并四舍五入。

use crate::font::{
    FontBackend, FontError, FontId, FontMetrics, FontQuery, FontStyle, GlyphFormat, GlyphId,
    RasterGlyph,
};

pub const FAMILY: &str = "Test Mono";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Regular,
    Bold,
    Cjk,
    Emoji,
}

#[derive(Clone, Copy, Debug)]
struct Face {
    kind: Kind,
    size_px: f32,
    /// 常规体的 id（派生字体指回它）。
    base: FontId,
}

#[derive(Default)]
pub struct TestFont {
    faces: Vec<Face>,
}

impl TestFont {
    pub fn new() -> TestFont {
        TestFont::default()
    }

    fn face(&self, id: FontId) -> Face {
        self.faces[(id.0 - 1) as usize]
    }

    fn find(&self, base: FontId, kind: Kind) -> FontId {
        let i = self
            .faces
            .iter()
            .position(|f| f.base == base && f.kind == kind)
            .expect("derived face registered by resolve");
        FontId(i as u32 + 1)
    }

    fn push(&mut self, kind: Kind, size_px: f32, base: FontId) -> FontId {
        self.faces.push(Face {
            kind,
            size_px,
            base,
        });
        FontId(self.faces.len() as u32)
    }
}

fn scaled(v: u32, size_px: f32) -> u32 {
    (v as f32 * size_px / 16.0).round() as u32
}

impl FontBackend for TestFont {
    fn resolve(&mut self, query: &FontQuery) -> Result<FontId, FontError> {
        if !query.families.iter().any(|f| f == FAMILY) {
            return Err(FontError::NotFound(query.families.join(", ")));
        }
        let base = FontId(self.faces.len() as u32 + 1);
        self.push(Kind::Regular, query.size_px, base);
        for kind in [Kind::Bold, Kind::Cjk, Kind::Emoji] {
            self.push(kind, query.size_px, base);
        }
        Ok(base)
    }

    fn styled(&mut self, base: FontId, style: FontStyle) -> FontId {
        match style {
            // 没有斜体：由渲染器切斜。
            FontStyle::Regular | FontStyle::Italic => base,
            FontStyle::Bold | FontStyle::BoldItalic => self.find(self.face(base).base, Kind::Bold),
        }
    }

    fn metrics(&self, font: FontId) -> FontMetrics {
        let s = self.face(font).size_px;
        FontMetrics {
            ascent: scaled(12, s) as f32,
            descent: scaled(4, s) as f32,
            leading: 0.0,
            advance: scaled(8, s) as f32,
        }
    }

    fn glyph_index(&mut self, font: FontId, c: char) -> Option<u32> {
        match self.face(font).kind {
            Kind::Regular | Kind::Bold => (' '..='~').contains(&c).then_some(c as u32),
            Kind::Cjk => (c == '中').then_some(1),
            Kind::Emoji => (c == '😀').then_some(1),
        }
    }

    fn fallback_for(&mut self, base: FontId, c: char) -> Option<FontId> {
        let root = self.face(base).base;
        match c {
            '中' => Some(self.find(root, Kind::Cjk)),
            '😀' => Some(self.find(root, Kind::Emoji)),
            _ => None,
        }
    }

    fn rasterize(&mut self, glyph: GlyphId) -> Result<RasterGlyph, FontError> {
        let face = self.face(glyph.font);
        let s = face.size_px;
        let (w, h, left, top, format) = match face.kind {
            Kind::Regular if glyph.index == ' ' as u32 => (0, 0, 0, 0, GlyphFormat::Gray),
            Kind::Bold if glyph.index == ' ' as u32 => (0, 0, 0, 0, GlyphFormat::Gray),
            Kind::Regular => (
                scaled(6, s),
                scaled(10, s),
                scaled(1, s),
                scaled(10, s),
                GlyphFormat::Gray,
            ),
            Kind::Bold => (
                scaled(8, s),
                scaled(10, s),
                0,
                scaled(10, s),
                GlyphFormat::Gray,
            ),
            Kind::Cjk => (
                scaled(14, s),
                scaled(12, s),
                scaled(1, s),
                scaled(11, s),
                GlyphFormat::Gray,
            ),
            Kind::Emoji => (
                scaled(14, s),
                scaled(12, s),
                scaled(1, s),
                scaled(11, s),
                GlyphFormat::Color,
            ),
        };
        let pixels = match format {
            GlyphFormat::Gray => vec![255; (w * h) as usize],
            GlyphFormat::Color => [200, 0, 0, 255].repeat((w * h) as usize),
        };
        Ok(RasterGlyph {
            width: w,
            height: h,
            left: left as i32,
            top: top as i32,
            format,
            pixels,
        })
    }
}
