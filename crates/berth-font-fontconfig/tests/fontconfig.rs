#![cfg(target_os = "linux")]

use berth_font_fontconfig::{DEFAULT_FAMILIES, FontconfigFonts};
use berth_render::font::{FontBackend, FontQuery, FontStyle, GlyphFormat, GlyphId};

fn query(px: f32) -> FontQuery {
    FontQuery {
        families: DEFAULT_FAMILIES.iter().map(|s| s.to_string()).collect(),
        size_px: px,
    }
}

#[test]
fn resolves_a_monospace_font_with_sane_metrics() {
    let mut f = FontconfigFonts::new().unwrap();
    let id = f.resolve(&query(16.0)).unwrap();
    let cell = f.metrics(id).cell();
    assert!((6..=12).contains(&cell.width), "{cell:?}");
    assert!((14..=24).contains(&cell.height), "{cell:?}");
    assert!(cell.baseline > 0 && cell.baseline < cell.height);
}

#[test]
fn unknown_families_fall_through_to_the_next() {
    // fontconfig 对任何名字都会给出最接近的字体，所以只断言能解析。
    let mut f = FontconfigFonts::new().unwrap();
    let q = FontQuery {
        families: vec!["No Such Font 123".into(), "monospace".into()],
        size_px: 16.0,
    };
    assert!(f.resolve(&q).is_ok());
}

#[test]
fn ascii_glyph_rasterizes_to_gray_coverage() {
    let mut f = FontconfigFonts::new().unwrap();
    let id = f.resolve(&query(16.0)).unwrap();
    let g = f.glyph_index(id, 'A').unwrap();
    let r = f.rasterize(GlyphId { font: id, index: g }).unwrap();
    assert_eq!(r.format, GlyphFormat::Gray);
    assert_eq!(r.pixels.len(), (r.width * r.height) as usize);
    assert!(r.pixels.iter().filter(|&&p| p > 128).count() > 10);
    assert!(r.top > 0 && r.top <= 16);
}

#[test]
fn regular_style_is_the_base_font() {
    let mut f = FontconfigFonts::new().unwrap();
    let id = f.resolve(&query(16.0)).unwrap();
    assert_eq!(f.styled(id, FontStyle::Regular), id);
    let bold = f.styled(id, FontStyle::Bold);
    assert!(f.glyph_index(bold, 'A').is_some());
}

#[test]
fn cjk_falls_back_to_a_font_that_has_it() {
    let mut f = FontconfigFonts::new().unwrap();
    let id = f.resolve(&query(16.0)).unwrap();
    let fb = if f.glyph_index(id, '中').is_some() {
        id
    } else {
        f.fallback_for(id, '中').expect("CJK fallback")
    };
    let g = f.glyph_index(fb, '中').expect("fallback covers it");
    let r = f.rasterize(GlyphId { font: fb, index: g }).unwrap();
    assert_eq!(r.format, GlyphFormat::Gray);
    assert!(r.width > 8);
}

#[test]
fn private_use_char_has_no_fallback() {
    let mut f = FontconfigFonts::new().unwrap();
    let id = f.resolve(&query(16.0)).unwrap();
    assert_eq!(f.fallback_for(id, '\u{10FFFD}'), None);
}

#[test]
fn fallback_faces_are_shared_between_characters() {
    // 同一个回退字体文件只打开一次（每个字都新开 FT_Face 会让内存与首帧耗时暴涨）。
    let mut f = FontconfigFonts::new().unwrap();
    let id = f.resolve(&query(16.0)).unwrap();
    let a = f.fallback_for(id, '中').expect("CJK fallback");
    let b = f.fallback_for(id, '文').expect("CJK fallback");
    assert_eq!(a, b);
}

#[test]
fn cjk_renders_at_every_small_size() {
    // 带内嵌点阵的 CJK 字体（文泉驿正黑）在点阵字号上会给出 1 位位图；必须照样画出来。
    let mut f = FontconfigFonts::new().unwrap();
    for px in 10..=20 {
        let id = f.resolve(&query(px as f32)).unwrap();
        let fb = f.fallback_for(id, '中').expect("CJK fallback");
        let g = f.glyph_index(fb, '中').unwrap();
        let r = f
            .rasterize(GlyphId { font: fb, index: g })
            .unwrap_or_else(|e| panic!("{px}px: {e}"));
        assert_eq!(r.format, GlyphFormat::Gray);
        assert!(r.pixels.iter().any(|&p| p > 0), "{px}px: empty glyph");
    }
}
