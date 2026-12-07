use berth_render::font::{CellMetrics, GlyphFormat};
use berth_render::sprite::sprite;

const CELL: CellMetrics = CellMetrics {
    width: 10,
    height: 20,
    baseline: 15,
};

fn at(g: &berth_render::font::RasterGlyph, x: u32, y: u32) -> u8 {
    g.pixels[(y * g.width + x) as usize]
}

#[test]
fn sprites_cover_the_whole_cell_at_its_origin() {
    let g = sprite('─', CELL).unwrap();
    assert_eq!(
        (g.width, g.height, g.left, g.top, g.format),
        (10, 20, 0, 15, GlyphFormat::Gray)
    );
}

#[test]
fn light_horizontal_spans_the_full_width_through_the_middle() {
    let g = sprite('─', CELL).unwrap();
    for x in 0..10 {
        assert_eq!(at(&g, x, 10), 255, "x={x}");
    }
    assert_eq!(at(&g, 5, 0), 0);
    assert_eq!(at(&g, 5, 19), 0);
}

#[test]
fn light_vertical_spans_the_full_height_through_the_middle() {
    let g = sprite('│', CELL).unwrap();
    for y in 0..20 {
        assert_eq!(at(&g, 5, y), 255, "y={y}");
    }
    assert_eq!(at(&g, 0, 10), 0);
}

#[test]
fn heavy_is_thicker_than_light() {
    let ink = |c| {
        sprite(c, CELL)
            .unwrap()
            .pixels
            .iter()
            .filter(|&&p| p == 255)
            .count()
    };
    assert!(ink('━') > ink('─'));
    assert!(ink('┃') > ink('│'));
}

#[test]
fn corner_has_only_the_arms_it_names() {
    let g = sprite('┌', CELL).unwrap();
    assert_eq!(at(&g, 9, 10), 255, "right arm");
    assert_eq!(at(&g, 5, 19), 255, "down arm");
    assert_eq!(at(&g, 0, 10), 0, "no left arm");
    assert_eq!(at(&g, 5, 0), 0, "no up arm");
}

#[test]
fn cross_has_all_four_arms() {
    let g = sprite('┼', CELL).unwrap();
    for (x, y) in [(0, 10), (9, 10), (5, 0), (5, 19)] {
        assert_eq!(at(&g, x, y), 255, "({x},{y})");
    }
}

#[test]
fn rounded_corners_are_drawn_as_square_ones() {
    assert_eq!(sprite('╭', CELL), sprite('┌', CELL));
}

#[test]
fn blocks() {
    assert!(sprite('█', CELL).unwrap().pixels.iter().all(|&p| p == 255));
    let upper = sprite('▀', CELL).unwrap();
    assert_eq!(at(&upper, 3, 0), 255);
    assert_eq!(at(&upper, 3, 9), 255);
    assert_eq!(at(&upper, 3, 10), 0);
    let lower = sprite('▄', CELL).unwrap();
    assert_eq!(at(&lower, 3, 9), 0);
    assert_eq!(at(&lower, 3, 10), 255);
    let left = sprite('▌', CELL).unwrap();
    assert_eq!(at(&left, 4, 7), 255);
    assert_eq!(at(&left, 5, 7), 0);
    let right = sprite('▐', CELL).unwrap();
    assert_eq!(at(&right, 4, 7), 0);
    assert_eq!(at(&right, 5, 7), 255);
}

#[test]
fn other_characters_are_left_to_the_font() {
    assert_eq!(sprite('A', CELL), None);
    assert_eq!(sprite('═', CELL), None);
}
