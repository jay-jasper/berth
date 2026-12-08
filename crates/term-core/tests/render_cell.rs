use term_core::{CellWidth, Color, RenderCell};

#[test]
fn render_cell_new_round_trips_accessors() {
    let c = RenderCell::new(
        "中",
        Color::Indexed(1),
        Color::Rgb(1, 2, 3),
        true,
        false,
        CellWidth::WideHead,
    );
    assert_eq!(
        (c.text(), c.fg(), c.bg(), c.bold(), c.inverse(), c.width()),
        (
            "中",
            Color::Indexed(1),
            Color::Rgb(1, 2, 3),
            true,
            false,
            CellWidth::WideHead
        )
    );
    let blank = RenderCell::new(
        "",
        Color::Default,
        Color::Default,
        false,
        false,
        CellWidth::Narrow,
    );
    assert_eq!(blank.text(), " ");
    let tail = RenderCell::new(
        "",
        Color::Default,
        Color::Default,
        false,
        false,
        CellWidth::WideTail,
    );
    assert_eq!(tail.text(), "");
}
