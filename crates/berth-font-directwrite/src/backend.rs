//! DirectWrite 后端（最小实现）：按家族名发现、固定清单回退、设计单位度量、灰度光栅化。
//!
//! 未在 Windows 上运行，以 CI 为准；调用路径已对 windows 0.62 做过类型检查。

use std::collections::HashMap;
use std::mem::ManuallyDrop;

use berth_render::font::{
    FaceIn, FontBackend, FontError, FontFile, FontId, FontMetrics, FontQuery, FontStyle,
    GlyphFormat, GlyphId, RasterGlyph,
};
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::{BOOL, HSTRING, Interface};

pub const DEFAULT_FAMILIES: &[&str] = &["Cascadia Mono", "Consolas"];

/// P0a 的回退：按顺序找第一个含该字的字体（不实现 `MapCharacters`，见计划 3 Task 7）。
pub const FALLBACK_FAMILIES: &[&str] = &[
    "Microsoft YaHei",
    "SimSun",
    "MS Gothic",
    "Malgun Gothic",
    "Segoe UI Symbol",
    "Segoe UI Emoji",
];

struct Face {
    /// 在系统字体集里的序号（和 `family` 一起由 `family()` 给出）。
    index: u32,
    family: IDWriteFontFamily,
    face: IDWriteFontFace,
    size_px: f32,
}

pub struct DirectWriteFonts {
    factory: IDWriteFactory2,
    collection: IDWriteFontCollection,
    faces: Vec<Face>,
    styled: HashMap<(FontId, FontStyle), FontId>,
    fallbacks: HashMap<(FontId, char), Option<FontId>>,
    /// 按（家族序号、样式、字号）认已经开过的字体：换缩放时不再开新的（编号从不释放）。
    opened: HashMap<(u32, FontStyle, u32), FontId>,
}

fn err(e: windows::core::Error) -> FontError {
    FontError::Raster(e.to_string())
}

impl DirectWriteFonts {
    pub fn new() -> Result<DirectWriteFonts, FontError> {
        // SAFETY: DWriteCreateFactory 是普通的 DLL 导出，不需要 COM 初始化。
        unsafe {
            let factory: IDWriteFactory2 =
                DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).map_err(err)?;
            let base: IDWriteFactory = factory.cast().map_err(err)?;
            let mut collection = None;
            base.GetSystemFontCollection(&mut collection, false)
                .map_err(err)?;
            let collection =
                collection.ok_or_else(|| FontError::NotFound("system font collection".into()))?;
            Ok(DirectWriteFonts {
                factory,
                collection,
                faces: Vec::new(),
                styled: HashMap::new(),
                fallbacks: HashMap::new(),
                opened: HashMap::new(),
            })
        }
    }

    fn face(&self, id: FontId) -> &Face {
        &self.faces[(id.0 - 1) as usize]
    }

    fn family(&self, name: &str) -> Option<(u32, IDWriteFontFamily)> {
        let (mut index, mut exists) = (0u32, BOOL(0));
        // SAFETY: 输出参数指向本地变量；找不到不是错误，看 `exists`。
        unsafe {
            self.collection
                .FindFamilyName(&HSTRING::from(name), &mut index, &mut exists)
                .ok()?;
            if !exists.as_bool() {
                return None;
            }
            Some((index, self.collection.GetFontFamily(index).ok()?))
        }
    }

    fn open(
        &mut self,
        (index, family): (u32, IDWriteFontFamily),
        style: FontStyle,
        size_px: f32,
    ) -> Option<FontId> {
        let key = (index, style, size_px.to_bits());
        if let Some(id) = self.opened.get(&key) {
            return Some(*id);
        }
        let weight = match style.bold() {
            true => DWRITE_FONT_WEIGHT_BOLD,
            false => DWRITE_FONT_WEIGHT_REGULAR,
        };
        let slant = match style.italic() {
            true => DWRITE_FONT_STYLE_ITALIC,
            false => DWRITE_FONT_STYLE_NORMAL,
        };
        // SAFETY: COM 调用，参数都是常量。
        let face = unsafe {
            let font = family
                .GetFirstMatchingFont(weight, DWRITE_FONT_STRETCH_NORMAL, slant)
                .ok()?;
            font.CreateFontFace().ok()?
        };
        self.faces.push(Face {
            index,
            family,
            face,
            size_px,
        });
        let id = FontId(self.faces.len() as u32);
        self.opened.insert(key, id);
        Some(id)
    }
}

fn glyph_of(face: &IDWriteFontFace, c: char) -> Option<u16> {
    let (cp, mut gid) = (c as u32, 0u16);
    // SAFETY: 一个码点、一个输出。
    unsafe { face.GetGlyphIndices(&cp, 1, &mut gid).ok()? };
    (gid != 0).then_some(gid)
}

impl FontBackend for DirectWriteFonts {
    fn resolve(&mut self, query: &FontQuery) -> Result<FontId, FontError> {
        for name in &query.families {
            if let Some(family) = self.family(name)
                && let Some(id) = self.open(family, FontStyle::Regular, query.size_px)
            {
                return Ok(id);
            }
        }
        Err(FontError::NotFound(query.families.join(", ")))
    }

    fn styled(&mut self, base: FontId, style: FontStyle) -> FontId {
        if style == FontStyle::Regular {
            return base;
        }
        if let Some(id) = self.styled.get(&(base, style)) {
            return *id;
        }
        let (family, size) = {
            let f = self.face(base);
            ((f.index, f.family.clone()), f.size_px)
        };
        // 没有真粗体、真斜体时 DirectWrite 返回带模拟的字体，CreateFontFace 保留模拟。
        let id = self.open(family, style, size).unwrap_or(base);
        self.styled.insert((base, style), id);
        id
    }

    fn metrics(&self, font: FontId) -> FontMetrics {
        let f = self.face(font);
        let mut m = DWRITE_FONT_METRICS::default();
        // SAFETY: 输出参数指向本地变量。
        unsafe { f.face.GetMetrics(&mut m) };
        let s = f.size_px / f32::from(m.designUnitsPerEm.max(1));
        let mut advance = 0.0;
        if let Some(gid) = glyph_of(&f.face, 'M') {
            let mut gm = DWRITE_GLYPH_METRICS::default();
            // SAFETY: 一个字形、一个输出。
            if unsafe { f.face.GetDesignGlyphMetrics(&gid, 1, &mut gm, false) }.is_ok() {
                advance = gm.advanceWidth as f32 * s;
            }
        }
        FontMetrics {
            ascent: f32::from(m.ascent) * s,
            descent: f32::from(m.descent) * s,
            leading: (f32::from(m.lineGap) * s).max(0.0),
            advance,
        }
    }

    fn glyph_index(&mut self, font: FontId, c: char) -> Option<u32> {
        glyph_of(&self.face(font).face, c).map(u32::from)
    }

    fn fallback_for(&mut self, base: FontId, c: char) -> Option<FontId> {
        if let Some(hit) = self.fallbacks.get(&(base, c)) {
            return *hit;
        }
        let size = self.face(base).size_px;
        let mut found = None;
        for name in FALLBACK_FAMILIES {
            let Some((index, family)) = self.family(name) else {
                continue;
            };
            // SAFETY: COM 调用，参数都是常量。
            let has = unsafe {
                family
                    .GetFirstMatchingFont(
                        DWRITE_FONT_WEIGHT_REGULAR,
                        DWRITE_FONT_STRETCH_NORMAL,
                        DWRITE_FONT_STYLE_NORMAL,
                    )
                    .and_then(|font| font.HasCharacter(c as u32))
                    .is_ok_and(|b| b.as_bool())
            };
            if has {
                found = self.open((index, family), FontStyle::Regular, size);
                if found.is_some() {
                    break;
                }
            }
        }
        self.fallbacks.insert((base, c), found);
        found
    }

    fn file(&self, font: FontId) -> Option<FontFile> {
        let face = &self.face(font).face;
        // SAFETY: COM 调用；键的指针在 `file` 活着时有效，路径缓冲按它说的长度给。
        unsafe {
            let (mut count, mut file) = (1u32, None);
            face.GetFiles(&mut count, Some(&mut file)).ok()?;
            let file: IDWriteFontFile = file?;
            let (mut key, mut size) = (std::ptr::null_mut(), 0u32);
            file.GetReferenceKey(&mut key, &mut size).ok()?;
            let loader: IDWriteLocalFontFileLoader = file.GetLoader().ok()?.cast().ok()?;
            let len = loader.GetFilePathLengthFromKey(key, size).ok()?;
            let mut path = vec![0u16; len as usize + 1];
            loader.GetFilePathFromKey(key, size, &mut path).ok()?;
            path.truncate(len as usize);
            Some(FontFile {
                path: String::from_utf16(&path).ok()?.into(),
                face: FaceIn::Index(face.GetIndex()),
            })
        }
    }

    fn rasterize(&mut self, glyph: GlyphId) -> Result<RasterGlyph, FontError> {
        let f = self.face(glyph.font);
        let gid = u16::try_from(glyph.index)
            .map_err(|_| FontError::Raster(format!("glyph index {}", glyph.index)))?;
        let (advance, offset) = (0.0f32, DWRITE_GLYPH_OFFSET::default());
        let run = DWRITE_GLYPH_RUN {
            fontFace: ManuallyDrop::new(Some(f.face.clone())),
            fontEmSize: f.size_px,
            glyphCount: 1,
            glyphIndices: &gid,
            glyphAdvances: &advance,
            glyphOffsets: &offset,
            isSideways: BOOL(0),
            bidiLevel: 0,
        };
        // SAFETY: run 的指针指向本地变量，调用期间有效。
        let analysis = unsafe {
            self.factory.CreateGlyphRunAnalysis(
                &run,
                None,
                DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
                DWRITE_MEASURING_MODE_NATURAL,
                DWRITE_GRID_FIT_MODE_DEFAULT,
                DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE,
                0.0,
                0.0,
            )
        };
        // 释放 run 里克隆的 face 引用，否则泄漏。
        drop(ManuallyDrop::into_inner(run.fontFace));
        let analysis = analysis.map_err(err)?;
        // SAFETY: COM 调用。
        let rect =
            unsafe { analysis.GetAlphaTextureBounds(DWRITE_TEXTURE_ALIASED_1x1) }.map_err(err)?;
        let width = (rect.right - rect.left).max(0) as u32;
        let height = (rect.bottom - rect.top).max(0) as u32;
        let mut pixels = vec![0u8; (width * height) as usize];
        if width > 0 && height > 0 {
            // SAFETY: 缓冲正好是 width × height 字节（ALIASED_1x1 每像素 1 字节）。
            unsafe { analysis.CreateAlphaTexture(DWRITE_TEXTURE_ALIASED_1x1, &rect, &mut pixels) }
                .map_err(err)?;
        }
        Ok(RasterGlyph {
            width,
            height,
            left: rect.left,
            top: -rect.top,
            format: GlyphFormat::Gray,
            pixels,
        })
    }
}
