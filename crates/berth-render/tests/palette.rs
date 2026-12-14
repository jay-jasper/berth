use berth_render::palette::{Theme, resolve};
use term_core::Color;

#[test]
fn defaults_resolve_to_theme_fg_and_bg() {
    let t = Theme::default();
    assert_eq!(resolve(&t, Color::Default, true), t.fg);
    assert_eq!(resolve(&t, Color::Default, false), t.bg);
}

#[test]
fn first_sixteen_come_from_the_theme() {
    let t = Theme::default();
    for i in 0..16u8 {
        assert_eq!(resolve(&t, Color::Indexed(i), true), t.ansi[i as usize]);
    }
}

#[test]
fn xterm_color_cube_and_gray_ramp() {
    let t = Theme::default();
    assert_eq!(resolve(&t, Color::Indexed(16), true), [0, 0, 0, 255]);
    assert_eq!(resolve(&t, Color::Indexed(21), true), [0, 0, 255, 255]);
    assert_eq!(resolve(&t, Color::Indexed(196), true), [255, 0, 0, 255]);
    assert_eq!(resolve(&t, Color::Indexed(110), true), [135, 175, 215, 255]);
    assert_eq!(resolve(&t, Color::Indexed(232), true), [8, 8, 8, 255]);
    assert_eq!(resolve(&t, Color::Indexed(255), true), [238, 238, 238, 255]);
}

#[test]
fn rgb_passes_through() {
    let t = Theme::default();
    assert_eq!(resolve(&t, Color::Rgb(1, 2, 3), false), [1, 2, 3, 255]);
}

#[test]
fn program_colors_lie_over_the_theme() {
    let base = Theme::default();
    let t = base.overridden(
        Some(0x010203),
        None,
        Some(0x0a0b0c),
        [
            (1, 0x112233),
            (200, 0x445566),
            (200, 0x778899),
            (300, 0xffffff),
        ],
    );
    assert_eq!(resolve(&t, Color::Default, true), [1, 2, 3, 255]);
    assert_eq!(resolve(&t, Color::Default, false), base.bg);
    assert_eq!(t.cursor, [0x0a, 0x0b, 0x0c, 255]);
    assert_eq!(
        resolve(&t, Color::Indexed(1), true),
        [0x11, 0x22, 0x33, 255]
    );
    // 同一项设两次：后一次算数。没改过的还是公式算的。越界的编号不理。
    assert_eq!(
        resolve(&t, Color::Indexed(200), true),
        [0x77, 0x88, 0x99, 255]
    );
    assert_eq!(t.extra.len(), 1);
    assert_eq!(
        resolve(&t, Color::Indexed(201), true),
        resolve(&base, Color::Indexed(201), true)
    );
    // 什么都没改：和原来的主题一样。
    assert_eq!(base.overridden(None, None, None, []), base);
}
