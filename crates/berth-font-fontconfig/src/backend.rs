//! fontconfig + FreeType 后端（最小实现）：fontconfig 做发现与回退，FreeType 出灰度位图。
//!
//! FreeType 的 `Face` 是 `!Send`：整个后端只在 UI 线程上用。

use std::collections::HashMap;
use std::ffi::{CStr, CString};

use berth_render::font::{
    FaceIn, FontBackend, FontError, FontFile, FontId, FontMetrics, FontQuery, FontStyle,
    GlyphFormat, GlyphId, RasterGlyph,
};
use fontconfig::{
    CharSet, FC_AUTOHINT, FC_CHARSET, FC_FAMILY, FC_HINT_NONE, FC_HINT_SLIGHT, FC_HINT_STYLE,
    FC_HINTING, FC_LANG, FC_PIXEL_SIZE, FC_SLANT, FC_SLANT_ITALIC, FC_SLANT_ROMAN, FC_WEIGHT,
    FC_WEIGHT_BOLD, FC_WEIGHT_REGULAR, Fontconfig, Pattern, UnicodeCoverage,
};
use fontconfig_sys as fcs;
use freetype::bitmap::PixelMode;
use freetype::face::LoadFlag;
use freetype::{Face as FtFace, Library};

pub const DEFAULT_FAMILIES: &[&str] = &["monospace"];

/// fontconfig 选出的一个字体文件，加上它的 hinting 设置。
#[derive(Clone)]
struct Desc {
    path: String,
    index: i32,
    load: LoadFlag,
}

struct Face {
    desc: Desc,
    face: FtFace,
    size_px: f32,
    family: CString,
}

pub struct FontconfigFonts {
    fc: Fontconfig,
    lib: Library,
    faces: Vec<Face>,
    /// 已打开的 face，按（文件、索引、字号、家族）复用：不同的字常落到同一个回退字体文件。
    opened: HashMap<(String, i32, u32, CString), FontId>,
    styled: HashMap<(FontId, FontStyle), FontId>,
    fallbacks: HashMap<(FontId, char), Option<FontId>>,
}

fn get_bool(p: &Pattern, key: &CStr) -> Option<bool> {
    let mut v: fcs::FcBool = 0;
    // SAFETY: 模式有效，输出指向本地变量。
    let r = unsafe { fcs::FcPatternGetBool(p.as_ptr() as *mut _, key.as_ptr(), 0, &mut v) };
    (r == fcs::FcResultMatch).then_some(v != 0)
}

/// fontconfig 的渲染设置 → FreeType 的 load flags（输出总是 8 位灰度）。
fn load_flags(p: &Pattern) -> LoadFlag {
    // NO_BITMAP：P0a 只出灰度，内嵌点阵（文泉驿等在点阵字号上给 1 位位图）一律用轮廓重新光栅化。
    let mut f = LoadFlag::RENDER | LoadFlag::NO_BITMAP;
    if get_bool(p, FC_HINTING) == Some(false) {
        f |= LoadFlag::NO_HINTING;
    }
    match p.get_int(FC_HINT_STYLE).ok() {
        Some(FC_HINT_NONE) => f |= LoadFlag::NO_HINTING,
        Some(FC_HINT_SLIGHT) => f |= LoadFlag::TARGET_LIGHT,
        _ => f |= LoadFlag::TARGET_NORMAL,
    }
    if get_bool(p, FC_AUTOHINT) == Some(true) {
        f |= LoadFlag::FORCE_AUTOHINT;
    }
    f
}

fn ft_err(e: freetype::Error) -> FontError {
    FontError::Raster(e.to_string())
}

/// 26.6 定点 → 像素。
fn px(v: freetype::ffi::FT_Pos) -> f32 {
    v as f32 / 64.0
}

impl FontconfigFonts {
    pub fn new() -> Result<FontconfigFonts, FontError> {
        let fc = Fontconfig::new().ok_or_else(|| FontError::NotFound("fontconfig".into()))?;
        let lib = Library::init().map_err(ft_err)?;
        Ok(FontconfigFonts {
            fc,
            lib,
            faces: Vec::new(),
            opened: HashMap::new(),
            styled: HashMap::new(),
            fallbacks: HashMap::new(),
        })
    }

    fn face(&self, id: FontId) -> &Face {
        &self.faces[(id.0 - 1) as usize]
    }

    fn matched(&self, family: &CStr, style: FontStyle, size_px: f32) -> Option<Desc> {
        let mut pat = Pattern::new(&self.fc).ok()?;
        pat.add_string(FC_FAMILY, family).ok()?;
        let weight = match style.bold() {
            true => FC_WEIGHT_BOLD,
            false => FC_WEIGHT_REGULAR,
        };
        let slant = match style.italic() {
            true => FC_SLANT_ITALIC,
            false => FC_SLANT_ROMAN,
        };
        pat.add_integer(FC_WEIGHT, weight).ok()?;
        pat.add_integer(FC_SLANT, slant).ok()?;
        // SAFETY: 模式有效；键是静态 C 字符串。
        unsafe {
            fcs::FcPatternAddDouble(pat.as_mut_ptr(), FC_PIXEL_SIZE.as_ptr(), f64::from(size_px))
        };
        let m = pat.font_match().ok()?;
        // 要斜体却没有：fontconfig 给的是最接近的正体。
        if style.italic() && m.get_int(FC_SLANT).ok() == Some(FC_SLANT_ROMAN) {
            return None;
        }
        Some(Desc {
            path: m.filename().ok()?.to_owned(),
            index: m.face_index().unwrap_or(0),
            load: load_flags(&m),
        })
    }

    fn open(&mut self, desc: Desc, family: CString, size_px: f32) -> Option<FontId> {
        let key = (
            desc.path.clone(),
            desc.index,
            size_px.to_bits(),
            family.clone(),
        );
        if let Some(id) = self.opened.get(&key) {
            return Some(*id);
        }
        let face = self.lib.new_face(&desc.path, desc.index as isize).ok()?;
        face.set_pixel_sizes(0, size_px.round().max(1.0) as u32)
            .ok()?;
        self.faces.push(Face {
            desc,
            face,
            size_px,
            family,
        });
        let id = FontId(self.faces.len() as u32);
        self.opened.insert(key, id);
        Some(id)
    }

    /// 按字符集排序后逐个候选：核对真的含该字（排序结果不保证覆盖），再取 hinting 设置。
    fn covering(&self, family: &CStr, c: char) -> Option<Desc> {
        let mut pat = Pattern::new(&self.fc).ok()?;
        pat.add_string(FC_FAMILY, family).ok()?;
        // 不指定语言时「中」会落到韩文字体上。
        pat.add_string(FC_LANG, c"zh-cn").ok()?;
        let mut charset = CharSet::new(&self.fc).ok()?;
        charset.add_char(c).ok()?;
        pat.add_charset(charset).ok()?;
        let set = pat.sort_fonts(UnicodeCoverage::Trim).ok()?;
        for cand in set.iter() {
            let mut csp: *mut fcs::FcCharSet = std::ptr::null_mut();
            // SAFETY: 候选模式有效；输出指向本地变量。
            let has = unsafe {
                fcs::FcPatternGetCharSet(cand.as_ptr() as *mut _, FC_CHARSET.as_ptr(), 0, &mut csp)
                    == fcs::FcResultMatch
                    && fcs::FcCharSetHasChar(csp, c as u32) != 0
            };
            // `LastResort` 给任何码点都画占位方框（macOS 上的 fontconfig 会扫到它），不算回退。
            let placeholder = cand.filename().is_ok_and(|f| f.contains("LastResort"));
            if !has || placeholder {
                continue;
            }
            // 排序结果没有 hinting 键：FcFontRenderPrepare 返回引用计数为 1 的新模式，
            // from_pattern 再加一次引用，所以随后 Destroy 一次。
            // SAFETY: 两个模式都有效。
            let prepared = unsafe {
                let r = fcs::FcFontRenderPrepare(
                    std::ptr::null_mut(),
                    pat.as_mut_ptr(),
                    cand.as_ptr() as *mut _,
                );
                let p = Pattern::from_pattern(&self.fc, r);
                fcs::FcPatternDestroy(r);
                p
            };
            return Some(Desc {
                path: cand.filename().ok()?.to_owned(),
                index: cand.face_index().unwrap_or(0),
                load: load_flags(&prepared),
            });
        }
        None
    }
}

impl FontBackend for FontconfigFonts {
    fn resolve(&mut self, query: &FontQuery) -> Result<FontId, FontError> {
        for name in &query.families {
            let Ok(family) = CString::new(name.as_str()) else {
                continue;
            };
            if let Some(desc) = self.matched(&family, FontStyle::Regular, query.size_px)
                && let Some(id) = self.open(desc, family, query.size_px)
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
        let (family, size, own) = {
            let f = self.face(base);
            (
                f.family.clone(),
                f.size_px,
                (f.desc.path.clone(), f.desc.index),
            )
        };
        let id = match self.matched(&family, style, size) {
            // 同一个字体说明没有这个样式（不合成加粗）。
            Some(desc) if (&desc.path, desc.index) != (&own.0, own.1) => {
                self.open(desc, family, size).unwrap_or(base)
            }
            _ => base,
        };
        self.styled.insert((base, style), id);
        id
    }

    fn metrics(&self, font: FontId) -> FontMetrics {
        let f = &self.face(font).face;
        let Some(m) = f.size_metrics() else {
            return FontMetrics {
                ascent: 0.0,
                descent: 0.0,
                leading: 0.0,
                advance: 0.0,
            };
        };
        let ascent = px(m.ascender);
        let descent = -px(m.descender);
        let leading = (px(m.height) - ascent - descent).max(0.0);
        let advance = match f.load_char('M' as usize, LoadFlag::DEFAULT) {
            Ok(()) => px(f.glyph().advance().x),
            Err(_) => px(m.max_advance),
        };
        FontMetrics {
            ascent,
            descent,
            leading,
            advance,
        }
    }

    fn glyph_index(&mut self, font: FontId, c: char) -> Option<u32> {
        self.face(font).face.get_char_index(c as usize)
    }

    fn fallback_for(&mut self, base: FontId, c: char) -> Option<FontId> {
        if let Some(hit) = self.fallbacks.get(&(base, c)) {
            return *hit;
        }
        let (family, size) = {
            let f = self.face(base);
            (f.family.clone(), f.size_px)
        };
        let found = self
            .covering(&family, c)
            .and_then(|desc| self.open(desc, family, size))
            .filter(|&id| self.face(id).face.get_char_index(c as usize).is_some());
        self.fallbacks.insert((base, c), found);
        found
    }

    fn file(&self, font: FontId) -> Option<FontFile> {
        let desc = &self.face(font).desc;
        Some(FontFile {
            path: desc.path.clone().into(),
            // 低 16 位是第几个字体，高位是可变字体的实例。
            face: FaceIn::Index(desc.index as u32 & 0xFFFF),
        })
    }

    fn rasterize(&mut self, glyph: GlyphId) -> Result<RasterGlyph, FontError> {
        let f = self.face(glyph.font);
        f.face
            .load_glyph(glyph.index, f.desc.load)
            .map_err(ft_err)?;
        let slot = f.face.glyph();
        let bitmap = slot.bitmap();
        let mono = match bitmap.pixel_mode().map_err(ft_err)? {
            PixelMode::Gray => false,
            // 只有点阵、没有轮廓的字体即使带了 NO_BITMAP 也会给 1 位位图：展开成 0 / 255。
            PixelMode::Mono => true,
            _ => return Err(FontError::Raster("non-gray glyph".into())),
        };
        let (width, rows, pitch) = (
            bitmap.width() as usize,
            bitmap.rows() as usize,
            bitmap.pitch(),
        );
        // 槽位会被下一次 load_glyph 覆盖：立即复制。pitch 为负时内存末行是顶行。
        let buffer = bitmap.buffer();
        let stride = pitch.unsigned_abs() as usize;
        let mut pixels = vec![0u8; width * rows];
        for y in 0..rows {
            let src = &buffer[if pitch >= 0 { y } else { rows - 1 - y } * stride..];
            let dst = &mut pixels[y * width..][..width];
            if mono {
                for (x, d) in dst.iter_mut().enumerate() {
                    *d = if src[x / 8] & (0x80 >> (x % 8)) != 0 {
                        255
                    } else {
                        0
                    };
                }
            } else {
                dst.copy_from_slice(&src[..width]);
            }
        }
        Ok(RasterGlyph {
            width: width as u32,
            height: rows as u32,
            left: slot.bitmap_left(),
            top: slot.bitmap_top(),
            format: GlyphFormat::Gray,
            pixels,
        })
    }
}
