//! CoreText 后端：发现（按家族名）、回退（`CTFontCreateForString`，覆盖 CJK 与彩色 emoji）、
//! 度量与光栅化（灰度覆盖率；Apple Color Emoji 走 RGBA）。

use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::NonNull;

use berth_render::font::{
    FaceIn, FontBackend, FontError, FontFile, FontId, FontMetrics, FontQuery, FontStyle,
    GlyphFormat, GlyphId, RasterGlyph,
};
use objc2_core_foundation::{
    CFRange, CFRetained, CFString, CFURL, CGFloat, CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{CGBitmapContextCreate, CGColorSpace, CGContext, CGImageAlphaInfo};
use objc2_core_text::{CTFont, CTFontOrientation, CTFontSymbolicTraits, kCTFontURLAttribute};

/// 依次尝试；SF Mono 只在装了 Xcode / 开发者字体时存在，Menlo 是系统自带的。
pub const DEFAULT_FAMILIES: &[&str] = &["SF Mono", "Menlo"];

struct Face {
    font: CFRetained<CTFont>,
    size_px: CGFloat,
    family: String,
}

#[derive(Default)]
pub struct CoreTextFonts {
    faces: Vec<Face>,
    styled: HashMap<(FontId, FontStyle), FontId>,
    fallbacks: HashMap<(FontId, char), Option<FontId>>,
    /// 按（PostScript 名、字号）认已经开过的字体：换缩放、回退到同一字体时不再开新的（编号从不释放）。
    opened: HashMap<(String, u64), FontId>,
}

impl CoreTextFonts {
    pub fn new() -> CoreTextFonts {
        CoreTextFonts::default()
    }

    fn face(&self, id: FontId) -> &Face {
        &self.faces[(id.0 - 1) as usize]
    }

    fn push(&mut self, font: CFRetained<CTFont>, size_px: CGFloat) -> FontId {
        // SAFETY: CTFont 是有效对象。
        let key = (
            unsafe { font.post_script_name() }.to_string(),
            size_px.to_bits(),
        );
        if let Some(id) = self.opened.get(&key) {
            return *id;
        }
        // SAFETY: CTFont 是有效对象。
        let family = unsafe { font.family_name() }.to_string();
        self.faces.push(Face {
            font,
            size_px,
            family,
        });
        let id = FontId(self.faces.len() as u32);
        self.opened.insert(key, id);
        id
    }
}

fn glyph_of(font: &CTFont, c: char) -> Option<u16> {
    let mut units = [0u16; 2];
    let encoded = c.encode_utf16(&mut units);
    let mut glyphs = [0u16; 2];
    // SAFETY: 两个缓冲都至少有 `encoded.len()` 个元素。
    let ok = unsafe {
        font.glyphs_for_characters(
            NonNull::new(encoded.as_mut_ptr())?,
            NonNull::new(glyphs.as_mut_ptr())?,
            encoded.len() as isize,
        )
    };
    (ok && glyphs[0] != 0).then_some(glyphs[0])
}

impl FontBackend for CoreTextFonts {
    fn resolve(&mut self, query: &FontQuery) -> Result<FontId, FontError> {
        let size = CGFloat::from(query.size_px);
        for family in &query.families {
            let name = CFString::from_str(family);
            // SAFETY: 名字是有效的 CFString，矩阵为空。
            let font = unsafe { CTFont::with_name(&name, size, std::ptr::null()) };
            // 找不到的名字 CoreText 会给一个替代字体（通常是 Helvetica），所以要核对家族名。
            // SAFETY: CTFont 是有效对象。
            let got = unsafe { font.family_name() }.to_string();
            if got.eq_ignore_ascii_case(family) {
                return Ok(self.push(font, size));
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
        let face = self.face(base);
        let size = face.size_px;
        let mut want = CTFontSymbolicTraits::empty();
        want.set(CTFontSymbolicTraits::TraitBold, style.bold());
        want.set(CTFontSymbolicTraits::TraitItalic, style.italic());
        // SAFETY: CTFont 是有效对象，矩阵为空。
        let styled = unsafe {
            face.font
                .copy_with_symbolic_traits(size, std::ptr::null(), want, want)
        };
        // 家族里没有的，有时给的是没有这个特征的字体。
        // SAFETY: CTFont 是有效对象。
        let styled = styled.filter(|f| unsafe { f.symbolic_traits() }.contains(want));
        let id = match styled {
            Some(font) => self.push(font, size),
            None => base,
        };
        self.styled.insert((base, style), id);
        id
    }

    fn metrics(&self, font: FontId) -> FontMetrics {
        let f = &self.face(font).font;
        let mut advance = CGSize {
            width: 0.0,
            height: 0.0,
        };
        if let Some(mut m) = glyph_of(f, 'M') {
            // SAFETY: 一个字形、一个输出。
            unsafe {
                f.advances_for_glyphs(
                    CTFontOrientation::Horizontal,
                    NonNull::from(&mut m),
                    &mut advance,
                    1,
                )
            };
        }
        // SAFETY: CTFont 是有效对象。
        let (ascent, descent, leading) = unsafe { (f.ascent(), f.descent(), f.leading()) };
        FontMetrics {
            ascent: ascent as f32,
            descent: descent as f32,
            leading: leading as f32,
            advance: advance.width as f32,
        }
    }

    fn glyph_index(&mut self, font: FontId, c: char) -> Option<u32> {
        glyph_of(&self.face(font).font, c).map(u32::from)
    }

    fn fallback_for(&mut self, base: FontId, c: char) -> Option<FontId> {
        if let Some(hit) = self.fallbacks.get(&(base, c)) {
            return *hit;
        }
        let face = self.face(base);
        let size = face.size_px;
        let string = CFString::from_str(&c.to_string());
        let range = CFRange {
            location: 0,
            length: c.len_utf16() as isize,
        };
        // SAFETY: 字符串与范围有效。
        let font = unsafe { face.font.for_string(&string, range) };
        // SAFETY: CTFont 是有效对象。
        let family = unsafe { font.family_name() }.to_string();
        // 返回的字体可能就是 base 自己、并不包含这个字，或者是只画占位方框的 `.LastResort`。
        let real = family != face.family && !family.contains("LastResort");
        let found = (real && glyph_of(&font, c).is_some()).then(|| self.push(font, size));
        self.fallbacks.insert((base, c), found);
        found
    }

    fn file(&self, font: FontId) -> Option<FontFile> {
        let font = &self.face(font).font;
        // SAFETY: CTFont 是有效对象；这个属性的值是 CFURL，类型不对时 downcast 给 None。
        let (url, name) = unsafe {
            let url = font.attribute(kCTFontURLAttribute)?;
            (url.downcast::<CFURL>().ok()?, font.post_script_name())
        };
        Some(FontFile {
            path: url.to_file_path()?,
            face: FaceIn::PostScript(name.to_string()),
        })
    }

    fn rasterize(&mut self, glyph: GlyphId) -> Result<RasterGlyph, FontError> {
        let face = self.face(glyph.font);
        let font = &face.font;
        let color = face.family.contains("Emoji");
        let mut g = u16::try_from(glyph.index)
            .map_err(|_| FontError::Raster(format!("glyph index {}", glyph.index)))?;
        // SAFETY: 一个字形；不需要逐个矩形输出。
        let rect: CGRect = unsafe {
            font.bounding_rects_for_glyphs(
                CTFontOrientation::Horizontal,
                NonNull::from(&mut g),
                std::ptr::null_mut(),
                1,
            )
        };
        let left = (rect.origin.x - 1.0).floor();
        let bottom = (rect.origin.y - 1.0).floor();
        let width = ((rect.origin.x + rect.size.width + 1.0).ceil() - left).max(1.0) as usize;
        let height = ((rect.origin.y + rect.size.height + 1.0).ceil() - bottom).max(1.0) as usize;
        let (bpp, space, info) = if color {
            (
                4,
                CGColorSpace::new_device_rgb(),
                CGImageAlphaInfo::PremultipliedLast.0,
            )
        } else {
            (1, CGColorSpace::new_device_gray(), CGImageAlphaInfo::None.0)
        };
        let mut pixels = vec![0u8; width * height * bpp];
        // SAFETY: 缓冲大小 = 行字节 × 高度，在上下文的生命周期内一直有效。
        let ctx = unsafe {
            CGBitmapContextCreate(
                pixels.as_mut_ptr() as *mut c_void,
                width,
                height,
                8,
                width * bpp,
                space.as_deref(),
                info,
            )
        }
        .ok_or_else(|| FontError::Raster("CGBitmapContextCreate".into()))?;
        CGContext::set_should_antialias(Some(&ctx), true);
        CGContext::set_allows_font_smoothing(Some(&ctx), false);
        CGContext::set_should_smooth_fonts(Some(&ctx), false);
        CGContext::set_gray_fill_color(Some(&ctx), 1.0, 1.0);
        let mut origin = CGPoint {
            x: -left,
            y: -bottom,
        };
        // SAFETY: 一个字形、一个位置，上下文有效。
        unsafe { font.draw_glyphs(NonNull::from(&mut g), NonNull::from(&mut origin), 1, &ctx) };
        drop(ctx);
        Ok(RasterGlyph {
            width: width as u32,
            height: height as u32,
            left: left as i32,
            top: (bottom + height as CGFloat) as i32,
            format: if color {
                GlyphFormat::Color
            } else {
                GlyphFormat::Gray
            },
            pixels,
        })
    }
}
