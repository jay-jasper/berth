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
