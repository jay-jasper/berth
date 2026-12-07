use berth_render::font::{
    CellMetrics, FontBackend, FontMetrics, FontQuery, FontStyle, GlyphFormat, GlyphId,
};
use berth_render::testing::TestFont;

fn query(px: f32) -> FontQuery {
    FontQuery {
        families: vec!["Test Mono".into()],
        size_px: px,
    }
}

#[test]
fn cell_rounds_up_and_puts_baseline_at_ceil_ascent() {
    let m = FontMetrics {
        ascent: 25.99,
        descent: 6.6,
        leading: 0.0,
        advance: 16.86,
    };
    assert_eq!(
        m.cell(),
        CellMetrics {
            width: 17,
            height: 33,
            baseline: 26
        }
    );
    let tiny = FontMetrics {
        ascent: 0.0,
        descent: 0.0,
        leading: 0.0,
        advance: 0.0,
    };
    assert_eq!(
        tiny.cell(),
        CellMetrics {
            width: 1,
            height: 1,
            baseline: 0
        }
    );
}

#[test]
fn test_font_scales_with_size() {
    let mut f = TestFont::new();
    let a = f.resolve(&query(16.0)).unwrap();
    let b = f.resolve(&query(32.0)).unwrap();
    assert_eq!(
        f.metrics(a).cell(),
        CellMetrics {
            width: 8,
            height: 16,
            baseline: 12
        }
    );
    assert_eq!(
        f.metrics(b).cell(),
        CellMetrics {
            width: 16,
            height: 32,
            baseline: 24
        }
    );
}

#[test]
fn test_font_unknown_family_is_not_found() {
    let mut f = TestFont::new();
    assert!(
        f.resolve(&FontQuery {
            families: vec!["Nope".into()],
            size_px: 16.0
        })
        .is_err()
    );
}

#[test]
fn test_font_covers_ascii_and_falls_back_for_cjk_and_emoji() {
    let mut f = TestFont::new();
    let base = f.resolve(&query(16.0)).unwrap();
    assert!(f.glyph_index(base, 'A').is_some());
    assert_eq!(f.glyph_index(base, '中'), None);
    let cjk = f.fallback_for(base, '中').expect("cjk fallback");
    assert_ne!(cjk, base);
    assert!(f.glyph_index(cjk, '中').is_some());
    let emoji = f.fallback_for(base, '😀').expect("emoji fallback");
    assert!(f.glyph_index(emoji, '😀').is_some());
    assert_eq!(f.fallback_for(base, '\u{E000}'), None);
}

#[test]
fn test_font_rasterizes_predictable_rectangles() {
    let mut f = TestFont::new();
    let base = f.resolve(&query(16.0)).unwrap();
    let a = f.glyph_index(base, 'A').unwrap();
    let g = f
        .rasterize(GlyphId {
            font: base,
            index: a,
        })
        .unwrap();
    assert_eq!(
        (g.width, g.height, g.left, g.top, g.format),
        (6, 10, 1, 10, GlyphFormat::Gray)
    );
    assert!(g.pixels.iter().all(|&p| p == 255));
    let bold = f.styled(base, FontStyle::Bold);
    let bold_a = f.glyph_index(bold, 'A').unwrap();
    let gb = f
        .rasterize(GlyphId {
            font: bold,
            index: bold_a,
        })
        .unwrap();
    assert_eq!((gb.width, gb.height), (8, 10));
    let emoji = f.fallback_for(base, '😀').unwrap();
    let smile = f.glyph_index(emoji, '😀').unwrap();
    let ge = f
        .rasterize(GlyphId {
            font: emoji,
            index: smile,
        })
        .unwrap();
    assert_eq!(
        (ge.width, ge.height, ge.format),
        (14, 12, GlyphFormat::Color)
    );
    assert_eq!(&ge.pixels[..4], &[200, 0, 0, 255]);
}
