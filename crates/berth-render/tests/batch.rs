use berth_render::batch::{
    GlyphLookup, Instance, KIND_COLOR, KIND_GRAY, KIND_SOLID, PlacedGlyph, build_instances,
};
use berth_render::font::{CellMetrics, FontStyle};
use berth_render::palette::Theme;
use term_core::{TermEngine, Terminal};

const CELL: CellMetrics = CellMetrics {
    width: 8,
    height: 16,
    baseline: 12,
};

/// 每个非空格的字形都是 6×10、left 1、top 10；'X' 视为找不到；'E' 是彩色。
#[derive(Default)]
struct Fake {
    calls: Vec<(String, FontStyle)>,
}

impl GlyphLookup for Fake {
    fn lookup(&mut self, text: &str, style: FontStyle) -> Option<PlacedGlyph> {
        self.calls.push((text.to_owned(), style));
        if text == "X" {
            return None;
        }
        Some(PlacedGlyph {
            uv: [0.0, 0.0, 6.0, 10.0],
            left: 1,
            top: 10,
            width: 6,
            height: 10,
            color: text == "E",
        })
    }
}

fn grid(bytes: &[u8], cols: u16, rows: u16) -> term_core::RenderGrid {
    let mut t = Terminal::new(cols, rows);
    let mut ev = Vec::new();
    t.feed(bytes, &mut ev);
    t.snapshot()
}

fn build(g: &term_core::RenderGrid) -> (Vec<Instance>, Fake) {
    let mut fake = Fake::default();
    let mut out = Vec::new();
    build_instances(g, CELL, &Theme::default(), &mut fake, &mut out);
    (out, fake)
}

fn no_cursor(mut g: term_core::RenderGrid) -> term_core::RenderGrid {
    g.cursor = None;
    g
}

#[test]
fn default_background_cells_produce_no_background_instances() {
    let (out, _) = build(&no_cursor(grid(b"A", 4, 1)));
    assert!(out.iter().all(|i| i.kind != KIND_SOLID));
}

#[test]
fn glyph_sits_on_the_baseline_in_the_foreground_color() {
    let (out, fake) = build(&no_cursor(grid(b"\x1b[31mA", 4, 2)));
    assert_eq!(fake.calls, vec![("A".to_owned(), FontStyle::Regular)]);
    assert_eq!(out.len(), 1);
    let g = out[0];
    assert_eq!(g.kind, KIND_GRAY);
    assert_eq!(g.rect, [1.0, 2.0, 6.0, 10.0]);
    assert_eq!(g.color, Theme::default().ansi[1]);
}

#[test]
fn colored_background_becomes_a_solid_rect() {
    let (out, _) = build(&no_cursor(grid(b" \x1b[44m \x1b[0m", 4, 1)));
    let bg: Vec<_> = out.iter().filter(|i| i.kind == KIND_SOLID).collect();
    assert_eq!(bg.len(), 1);
    assert_eq!(bg[0].rect, [8.0, 0.0, 8.0, 16.0]);
    assert_eq!(bg[0].color, Theme::default().ansi[4]);
}

#[test]
fn inverse_swaps_colors() {
    let (out, _) = build(&no_cursor(grid(b"\x1b[7mA", 4, 1)));
    let t = Theme::default();
    assert_eq!(out[0].kind, KIND_SOLID);
    assert_eq!(out[0].color, t.fg);
    assert_eq!(out[1].kind, KIND_GRAY);
    assert_eq!(out[1].color, t.bg);
}

#[test]
fn wide_char_background_spans_two_cells_and_tail_is_skipped() {
    let (out, fake) = build(&no_cursor(grid("\x1b[42m中".as_bytes(), 4, 1)));
    let bg: Vec<_> = out.iter().filter(|i| i.kind == KIND_SOLID).collect();
    assert_eq!(bg.len(), 1);
    assert_eq!(bg[0].rect, [0.0, 0.0, 16.0, 16.0]);
    assert_eq!(fake.calls.len(), 1);
}

#[test]
fn bold_asks_for_the_bold_style() {
    let (_, fake) = build(&no_cursor(grid(b"\x1b[1mA", 4, 1)));
    assert_eq!(fake.calls, vec![("A".to_owned(), FontStyle::Bold)]);
}

#[test]
fn spaces_are_not_looked_up() {
    let (out, fake) = build(&no_cursor(grid(b"  ", 4, 1)));
    assert!(out.is_empty());
    assert!(fake.calls.is_empty());
}

#[test]
fn missing_glyph_draws_background_only() {
    let (out, fake) = build(&no_cursor(grid(b"\x1b[41mX", 4, 1)));
    assert_eq!(fake.calls.len(), 1);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].kind, KIND_SOLID);
}

#[test]
fn color_glyph_uses_the_color_kind() {
    let (out, _) = build(&no_cursor(grid(b"E", 4, 1)));
    assert_eq!(out[0].kind, KIND_COLOR);
}

#[test]
fn cursor_cell_gets_a_cursor_block_and_background_colored_glyph() {
    let mut g = grid(b"AB", 4, 1);
    g.cursor = Some((1, 0));
    let (out, _) = build(&g);
    let t = Theme::default();
    let solids: Vec<_> = out.iter().filter(|i| i.kind == KIND_SOLID).collect();
    assert_eq!(solids.len(), 1);
    assert_eq!(solids[0].rect, [8.0, 0.0, 8.0, 16.0]);
    assert_eq!(solids[0].color, t.cursor);
    let glyphs: Vec<_> = out.iter().filter(|i| i.kind == KIND_GRAY).collect();
    assert_eq!(glyphs[0].color, t.fg);
    assert_eq!(glyphs[1].color, t.bg);
}

#[test]
fn all_backgrounds_come_before_all_glyphs() {
    let (out, _) = build(&no_cursor(grid(b"\x1b[41mA\x1b[42mB", 4, 1)));
    let kinds: Vec<u32> = out.iter().map(|i| i.kind).collect();
    assert_eq!(kinds, vec![KIND_SOLID, KIND_SOLID, KIND_GRAY, KIND_GRAY]);
}

use berth_render::batch::{PreeditOverlay, build_instances_with};

fn with_overlay(g: &term_core::RenderGrid, o: &PreeditOverlay) -> Vec<Instance> {
    let mut fake = Fake::default();
    let mut out = Vec::new();
    build_instances_with(g, CELL, &Theme::default(), &mut fake, Some(o), &mut out);
    out
}

#[test]
fn preedit_draws_after_the_grid_and_hides_the_cursor_block() {
    let mut g = grid(b"ab", 6, 1);
    g.cursor = Some((2, 0));
    let out = with_overlay(
        &g,
        &PreeditOverlay {
            x: 2,
            y: 0,
            text: "ni".into(),
        },
    );
    let t = Theme::default();
    assert!(
        !out.iter()
            .any(|i| i.kind == KIND_SOLID && i.color == t.cursor),
        "grid cursor block"
    );
    let tail = &out[out.len() - 4..];
    assert_eq!(tail[0].kind, KIND_SOLID);
    assert_eq!(tail[0].rect, [16.0, 0.0, 8.0, 16.0]);
    assert_eq!(tail[1].kind, KIND_SOLID);
    assert_eq!(tail[1].rect, [24.0, 0.0, 8.0, 16.0]);
    assert_eq!(tail[2].kind, KIND_GRAY);
    assert_eq!(tail[3].kind, KIND_GRAY);
}

#[test]
fn wide_preedit_chars_take_two_cells() {
    let g = grid(b"", 6, 1);
    let out = with_overlay(
        &g,
        &PreeditOverlay {
            x: 0,
            y: 0,
            text: "中a".into(),
        },
    );
    let solids: Vec<_> = out.iter().filter(|i| i.kind == KIND_SOLID).collect();
    assert_eq!(solids[0].rect, [0.0, 0.0, 16.0, 16.0]);
    assert_eq!(solids[1].rect, [16.0, 0.0, 8.0, 16.0]);
}

#[test]
fn preedit_is_clipped_at_the_right_edge() {
    let g = grid(b"", 4, 1);
    let out = with_overlay(
        &g,
        &PreeditOverlay {
            x: 3,
            y: 0,
            text: "x中y".into(),
        },
    );
    // 只有 'x' 放得下（第 3 列）；'中' 要两格、放不下，于是它与之后的都不画。
    let solids: Vec<_> = out.iter().filter(|i| i.kind == KIND_SOLID).collect();
    assert_eq!(solids.len(), 1);
    assert_eq!(solids[0].rect, [24.0, 0.0, 8.0, 16.0]);
}
