#![cfg(target_os = "macos")]

use berth_font_coretext::{CoreTextFonts, DEFAULT_FAMILIES};
use berth_render::font::{FontBackend, FontQuery, FontStyle, GlyphFormat, GlyphId};

fn query(px: f32) -> FontQuery {
    FontQuery {
        families: DEFAULT_FAMILIES.iter().map(|s| s.to_string()).collect(),
        size_px: px,
    }
}

#[test]
fn resolves_a_monospace_font_with_sane_metrics() {
    let mut f = CoreTextFonts::new();
    let id = f.resolve(&query(28.0)).unwrap();
    let cell = f.metrics(id).cell();
    assert!((14..=20).contains(&cell.width), "{cell:?}");
    assert!((28..=40).contains(&cell.height), "{cell:?}");
    assert!(cell.baseline > 0 && cell.baseline < cell.height);
}

#[test]
fn unknown_families_fall_through_to_the_next() {
    let mut f = CoreTextFonts::new();
    let q = FontQuery {
        families: vec!["No Such Font 123".into(), "Menlo".into()],
        size_px: 16.0,
    };
    assert!(f.resolve(&q).is_ok());
    let none = FontQuery {
        families: vec!["No Such Font 123".into()],
        size_px: 16.0,
    };
    assert!(f.resolve(&none).is_err());
}

#[test]
fn ascii_glyph_rasterizes_to_gray_coverage() {
    let mut f = CoreTextFonts::new();
    let id = f.resolve(&query(28.0)).unwrap();
    let g = f.glyph_index(id, 'A').unwrap();
    let r = f.rasterize(GlyphId { font: id, index: g }).unwrap();
    assert_eq!(r.format, GlyphFormat::Gray);
    assert_eq!(r.pixels.len(), (r.width * r.height) as usize);
    assert!(r.pixels.iter().filter(|&&p| p > 128).count() > 50);
    assert!(r.top > 0 && r.top <= 30);
}

#[test]
fn bold_is_a_different_font() {
    let mut f = CoreTextFonts::new();
    let id = f.resolve(&query(28.0)).unwrap();
    assert_ne!(f.styled(id, FontStyle::Bold), id);
    assert_eq!(f.styled(id, FontStyle::Regular), id);
}

#[test]
fn cjk_falls_back_to_a_font_that_has_it() {
    let mut f = CoreTextFonts::new();
    let id = f.resolve(&query(28.0)).unwrap();
    assert_eq!(f.glyph_index(id, '中'), None);
    let fb = f.fallback_for(id, '中').expect("CJK fallback");
    let g = f.glyph_index(fb, '中').expect("fallback covers it");
    let r = f.rasterize(GlyphId { font: fb, index: g }).unwrap();
    assert_eq!(r.format, GlyphFormat::Gray);
    assert!(r.width > 16);
}

#[test]
fn emoji_falls_back_to_a_color_font() {
    let mut f = CoreTextFonts::new();
    let id = f.resolve(&query(28.0)).unwrap();
    let fb = f.fallback_for(id, '😀').expect("emoji fallback");
    let g = f.glyph_index(fb, '😀').unwrap();
    let r = f.rasterize(GlyphId { font: fb, index: g }).unwrap();
    assert_eq!(r.format, GlyphFormat::Color);
    assert_eq!(r.pixels.len(), (r.width * r.height * 4) as usize);
    assert!(r.pixels.chunks(4).any(|p| p[3] == 255));
}

#[test]
fn private_use_char_has_no_fallback() {
    let mut f = CoreTextFonts::new();
    let id = f.resolve(&query(16.0)).unwrap();
    assert_eq!(f.fallback_for(id, '\u{10FFFD}'), None);
}

#[test]
fn resolving_the_same_size_again_reuses_the_faces() {
    let mut f = CoreTextFonts::new();
    let small = f.resolve(&query(16.0)).unwrap();
    let bold = f.styled(small, FontStyle::Bold);
    let big = f.resolve(&query(32.0)).unwrap();
    assert_ne!(small, big);
    // 缩放来回换：不再每次开新的字体。
    assert_eq!(f.resolve(&query(16.0)).unwrap(), small);
    assert_eq!(f.styled(small, FontStyle::Bold), bold);
    // 回退到同一个字体的两个字共用一个编号。
    let a = f.fallback_for(small, '中').unwrap();
    let b = f.fallback_for(small, '文').unwrap();
    assert_eq!(a, b);
}
