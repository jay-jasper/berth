//! 窗口骨架（界面改版 spec §5.3）：标题栏样式、窗口背景（纯色 / 渐变加光晕 / 图片）。

use nsh_core::desktop::{TitleBarOptions, TitleBarStyle};
use nsh_core::prelude::*;

use super::appearance::look;
use berth_theme::form::TitleBar;
use berth_theme::model::{Backdrop, Fit};

/// 打开窗口时用的标题栏：融合、紧凑都隐藏系统的（系统的窗口按钮留着）。
pub(super) fn window_attributes(title_bar: TitleBar) -> nsh_core::desktop::WindowAttributes {
    let mut a = nsh_core::desktop::WindowAttributes::default();
    if title_bar != TitleBar::System {
        let mut t = TitleBarOptions::default();
        t.style = TitleBarStyle::Hidden;
        let h = if title_bar == TitleBar::Compact {
            28.0
        } else {
            super::appearance::metrics().title_area
        };
        t.height = Some(px(h));
        // macOS：侧栏在左时红绿灯自己画（`lights`，在侧栏标题行里），悬停才显示（窗口布局改版 spec §1）。
        // 侧栏在右：照旧用系统的，离左边 18 pt、上下居中（按钮约 14 pt 高）。
        if cfg!(target_os = "macos") {
            if look().form.sidebar_side == berth_theme::form::SidebarSide::Left {
                t.controls = nsh_core::desktop::TitleBarControls::App;
            } else {
                t.controls_offset = Some(nsh_core::geometry::point(
                    px(18.0),
                    px(((h - 14.0) / 2.0).round()),
                ));
            }
        }
        a.title_bar = Some(t);
    }
    // 平铺的造型：窗口底下垫系统的侧栏材质（macOS 的毛玻璃），侧栏半透明地透出来。
    // 窗口半透明：系统不画窗口底色，桌面从各面板（与终端）的半透明底色里透出来。
    if look().form.window_opacity < 1.0 {
        a.transparent = Some(true);
    }
    // macOS：侧栏的毛玻璃；Windows 11：整个窗口用 Mica（系统自带的设置、资源管理器也是这样），侧栏半透明地透出来。
    if super::appearance::material() {
        a.backdrop = Some(if cfg!(windows) {
            nsh_core::desktop::Backdrop::Window
        } else {
            nsh_core::desktop::Backdrop::Sidebar
        });
    }
    a
}

/// 设置窗口：也隐藏系统标题栏（标题区和内容一个颜色，不要一条白的系统标题栏），不透出材质。
pub(super) fn prefs_attributes() -> nsh_core::desktop::WindowAttributes {
    let mut a = nsh_core::desktop::WindowAttributes::default();
    let mut t = TitleBarOptions::default();
    t.style = TitleBarStyle::Hidden;
    t.height = Some(px(super::appearance::metrics().title_area));
    a.title_bar = Some(t);
    a
}

fn rgba_of(c: berth_theme::Rgba) -> Rgba {
    nsh_core::color::rgba((c.u32() << 8) | u32::from(c.a))
}

/// 浮起造型时窗口底下那一层：纯色是 `bg.window`；渐变按主题的角度与颜色（最多取头、中、尾三个），
/// 每个光晕一层径向渐变；图片铺满（模糊 nsh 没有就不做）。
pub(super) fn backdrop_layers() -> Vec<AnyElement> {
    let a = look();
    let mut out = Vec::new();
    // 窗口半透明：底下不铺渐变、图片（不然实色的一层把桌面挡住）。
    if a.form.window_opacity < 1.0 {
        return out;
    }
    match &a.backdrop {
        Backdrop::Solid => {}
        Backdrop::Gradient {
            angle,
            stops,
            glows,
        } => {
            if let (Some(first), Some(last)) = (stops.first(), stops.last()) {
                let mut g = view()
                    .absolute()
                    .top(px(0.0))
                    .left(px(0.0))
                    .right(px(0.0))
                    .bottom(px(0.0))
                    .bg_linear(deg(*angle))
                    .gradient_from(rgba_of(*first))
                    .gradient_to(rgba_of(*last));
                if stops.len() > 2 {
                    g = g.gradient_via(rgba_of(stops[stops.len() / 2]));
                }
                out.push(g.into_element());
            }
            for glow in glows.iter().take(4) {
                let r = glow.radius.clamp(0.05, 1.5);
                out.push(
                    view()
                        .absolute()
                        .left(relative(glow.x - r))
                        .top(relative(glow.y - r))
                        .w(relative(2.0 * r))
                        .h(relative(2.0 * r))
                        .bg_radial()
                        .gradient_from(rgba_of(glow.color))
                        .gradient_to(rgba_of(glow.color.with_alpha(0)))
                        .into_element(),
                );
            }
        }
        Backdrop::Image {
            path,
            fit: Fit::Tile,
            opacity,
            ..
        } if a.tile.is_some() => {
            // nsh 没有平铺：从左上角起排一格一格的原尺寸图，外面裁掉。
            let (w, h, cols, rows) = tile_grid(a.tile.unwrap_or((1, 1)));
            let path = path.display().to_string();
            let tiles = (0..cols * rows).map(|_| {
                image(path.clone())
                    .w(px(w))
                    .h(px(h))
                    .flex_shrink_0()
                    .object_fit(nsh_core::ResizeMode::Stretch)
                    .into_element()
            });
            out.push(
                view()
                    .absolute()
                    .top(px(0.0))
                    .left(px(0.0))
                    .right(px(0.0))
                    .bottom(px(0.0))
                    .overflow_hidden()
                    .opacity(opacity.clamp(0.0, 1.0))
                    .child(
                        view()
                            .absolute()
                            .top(px(0.0))
                            .left(px(0.0))
                            .w(px(w * cols as f32))
                            .flex_row()
                            .flex_wrap()
                            .children(tiles.collect::<Vec<_>>()),
                    )
                    .into_element(),
            );
        }
        Backdrop::Image {
            path, fit, opacity, ..
        } => {
            let mode = match fit {
                Fit::Fill => nsh_core::ResizeMode::Cover,
                Fit::Fit => nsh_core::ResizeMode::Contain,
                // 读不出尺寸的平铺图：按原尺寸居中。
                Fit::Tile => nsh_core::ResizeMode::Center,
            };
            out.push(
                // 原样交给 nsh（它认绝对路径）：拼成 file:// 会把 #、?、% 当成地址的一部分。
                image(path.display().to_string())
                    .absolute()
                    .top(px(0.0))
                    .left(px(0.0))
                    .right(px(0.0))
                    .bottom(px(0.0))
                    .object_fit(mode)
                    .opacity(opacity.clamp(0.0, 1.0))
                    .into_element(),
            );
        }
    }
    out
}

/// 平铺：一格多大（逻辑像素）、几列几行，盖住最大的屏幕（7680×4320）。很小的图放大，份数不超过 4096。
fn tile_grid((w, h): (u32, u32)) -> (f32, f32, usize, usize) {
    const SCREEN: (f32, f32) = (7680.0, 4320.0);
    const MAX: f32 = 4096.0;
    let (w, h) = (w.max(1) as f32, h.max(1) as f32);
    let copies = |k: f32| (SCREEN.0 / (w * k)).ceil() * (SCREEN.1 / (h * k)).ceil();
    let mut k = (copies(1.0) / MAX).sqrt().max(1.0).floor();
    while copies(k) > MAX {
        k += 1.0;
    }
    let (w, h) = (w * k, h * k);
    (
        w,
        h,
        (SCREEN.0 / w).ceil() as usize,
        (SCREEN.1 / h).ceil() as usize,
    )
}

#[cfg(test)]
mod tests {
    use super::tile_grid;

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_hides_system_controls() {
        use berth_theme::form::TitleBar;
        use nsh_core::desktop::TitleBarControls;
        let a = super::window_attributes(TitleBar::Unified);
        assert_eq!(a.title_bar.map(|t| t.controls), Some(TitleBarControls::App));
        assert!(
            super::window_attributes(TitleBar::System)
                .title_bar
                .is_none()
        );
    }

    #[test]
    fn tiles_cover_the_largest_screen_without_too_many_copies() {
        // 普通的图：原尺寸，盖住 7680×4320。
        let (w, h, cols, rows) = tile_grid((512, 256));
        assert_eq!((w, h), (512.0, 256.0));
        assert!(cols as f32 * w >= 7680.0 && rows as f32 * h >= 4320.0);
        // 很小的图：放大到份数不超过上限，照样盖满。
        let (w, h, cols, rows) = tile_grid((2, 2));
        assert!(cols * rows <= 4096, "{cols}x{rows}");
        assert!(cols as f32 * w >= 7680.0 && rows as f32 * h >= 4320.0);
        assert!((w / h - 1.0).abs() < 1e-3, "keeps the shape");
    }
}
