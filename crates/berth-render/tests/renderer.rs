use std::rc::Rc;

use berth_render::font::CellMetrics;
use berth_render::gpu::{GpuContext, GpuOptions};
use berth_render::palette::Theme;
use berth_render::readback::{CpuFrame, OFFSCREEN_FORMAT, Readback};
use berth_render::renderer::{Renderer, RendererConfig};
use berth_render::sink::FrameTarget;
use berth_render::testing::TestFont;
use term_core::{TermEngine, Terminal};

fn gpu() -> Option<Rc<GpuContext>> {
    match GpuContext::new(&GpuOptions::platform_default()) {
        Ok(g) => Some(Rc::new(g)),
        Err(e) if std::env::var_os("BERTH_ALLOW_NO_GPU").is_some() => {
            eprintln!("SKIP: {e}");
            None
        }
        Err(e) => panic!("{e}"),
    }
}

fn config(atlas_size: u32) -> RendererConfig {
    RendererConfig {
        atlas_size,
        ..RendererConfig::with_families(vec!["Test Mono".into()])
    }
}

/// 字号 16 px（14 pt × 8/7 不好算，所以测试直接用 size_pt 16、scale 1）。
fn renderer(gpu: &Rc<GpuContext>, atlas_size: u32) -> Renderer {
    let cfg = RendererConfig {
        size_pt: 16.0,
        ..config(atlas_size)
    };
    Renderer::new(gpu.clone(), Box::new(TestFont::new()), cfg, 1.0).unwrap()
}

fn draw(
    gpu: &Rc<GpuContext>,
    r: &mut Renderer,
    bytes: &[u8],
    cols: u16,
    rows: u16,
    size: (u32, u32),
) -> CpuFrame {
    let mut t = Terminal::new(cols, rows);
    let mut ev = Vec::new();
    t.feed(bytes, &mut ev);
    let mut grid = t.snapshot();
    grid.cursor = None;
    let mut rb = Readback::new(gpu, size);
    let target = FrameTarget::offscreen(rb.view().clone(), size, OFFSCREEN_FORMAT);
    let cmd = r.render(&grid, &target);
    gpu.queue.submit([cmd]);
    let enc = gpu.device.create_command_encoder(&Default::default());
    rb.read_blocking(gpu, enc)
}

#[test]
fn cell_metrics_come_from_the_font() {
    let Some(gpu) = gpu() else { return };
    let r = renderer(&gpu, 1024);
    assert_eq!(
        r.cell(),
        CellMetrics {
            width: 8,
            height: 16,
            baseline: 12
        }
    );
}

#[test]
fn grid_size_floors_and_is_at_least_one() {
    let Some(gpu) = gpu() else { return };
    let r = renderer(&gpu, 1024);
    assert_eq!(r.grid_size((7, 15)), (1, 1));
    assert_eq!(r.grid_size((8 * 10 + 5, 16 * 3 + 15)), (10, 3));
}

#[test]
fn glyph_pixels_are_foreground_and_the_rest_is_background() {
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    let t = Theme::default();
    let f = draw(&gpu, &mut r, b"\x1b[31mA", 2, 1, (16, 16));
    // TestFont 的 'A'：6×10、left 1、top 10，基线 12 → 覆盖 x 1..7、y 2..12。
    assert_eq!(f.pixel(1, 2), t.ansi[1]);
    assert_eq!(f.pixel(6, 11), t.ansi[1]);
    assert_eq!(f.pixel(0, 2), t.bg);
    assert_eq!(f.pixel(7, 2), t.bg);
    assert_eq!(f.pixel(3, 12), t.bg);
    assert_eq!(f.pixel(12, 8), t.bg, "second cell is empty");
}

#[test]
fn background_color_fills_its_cell() {
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    let t = Theme::default();
    let f = draw(&gpu, &mut r, b" \x1b[44m \x1b[0m", 3, 1, (24, 16));
    assert_eq!(f.pixel(8, 0), t.ansi[4]);
    assert_eq!(f.pixel(15, 15), t.ansi[4]);
    assert_eq!(f.pixel(7, 0), t.bg);
    assert_eq!(f.pixel(16, 0), t.bg);
}

#[test]
fn wide_cjk_glyph_comes_from_the_fallback_font() {
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    let t = Theme::default();
    let f = draw(&gpu, &mut r, "中".as_bytes(), 2, 1, (16, 16));
    // '中'：14×12、left 1、top 11 → x 1..15、y 1..13。
    assert_eq!(f.pixel(1, 1), t.fg);
    assert_eq!(f.pixel(14, 12), t.fg);
    assert_eq!(f.pixel(15, 1), t.bg);
}

#[test]
fn color_emoji_keeps_its_own_color() {
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    let f = draw(&gpu, &mut r, "😀".as_bytes(), 2, 1, (16, 16));
    assert_eq!(f.pixel(5, 5), [200, 0, 0, 255]);
}

#[test]
fn box_drawing_comes_from_sprites() {
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    let t = Theme::default();
    let f = draw(&gpu, &mut r, "──".as_bytes(), 2, 1, (16, 16));
    for x in 0..16 {
        assert_eq!(f.pixel(x, 8), t.fg, "x={x}: no gap between cells");
    }
}

#[test]
fn unknown_char_renders_nothing() {
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    let t = Theme::default();
    let f = draw(&gpu, &mut r, "\u{E000}".as_bytes(), 1, 1, (8, 16));
    for y in 0..16 {
        for x in 0..8 {
            assert_eq!(f.pixel(x, y), t.bg);
        }
    }
}

#[test]
fn partial_cells_are_background() {
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    let t = Theme::default();
    let f = draw(&gpu, &mut r, b"\x1b[41m\x1b[2J", 1, 1, (13, 21));
    assert_eq!(f.pixel(0, 0), t.ansi[1]);
    assert_eq!(f.pixel(10, 5), t.bg);
    assert_eq!(f.pixel(3, 18), t.bg);
}

#[test]
fn atlas_overflow_rebuilds_and_still_draws() {
    let Some(gpu) = gpu() else { return };
    // 64×64 的灰度图集放得下 45 个 6×10 的字形（每个连间隙占 7×11）。两帧各用 30 个不同的字形：
    // 第二帧中途图集写满，必须清空重建，第二帧照样完整。
    let mut r = renderer(&gpu, 64);
    let t = Theme::default();
    for range in ['!'..='>', '?'..='\\'] {
        let text: String = range.collect();
        assert_eq!(text.chars().count(), 30);
        let f = draw(&gpu, &mut r, text.as_bytes(), 30, 1, (240, 16));
        for i in 0..30u32 {
            assert_eq!(f.pixel(i * 8 + 3, 6), t.fg, "glyph {i} of {text}");
        }
    }
}

#[test]
fn scale_change_rescales_cells() {
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    r.set_scale(2.0).unwrap();
    assert_eq!(
        r.cell(),
        CellMetrics {
            width: 16,
            height: 32,
            baseline: 24
        }
    );
    r.set_scale(1.0).unwrap();
    assert_eq!(
        r.cell(),
        CellMetrics {
            width: 8,
            height: 16,
            baseline: 12
        }
    );
}

#[test]
fn srgb_target_matches_linear_target() {
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    let linear = draw(
        &gpu,
        &mut r,
        b"\x1b[38;2;200;100;50m\x1b[48;2;10;120;240mA",
        1,
        1,
        (8, 16),
    );
    // 同一网格画进 Rgba8UnormSrgb 纹理再读回。
    let size = (8, 16);
    let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 8,
            height: 16,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = tex.create_view(&Default::default());
    let mut t = Terminal::new(1, 1);
    let mut ev = Vec::new();
    t.feed(b"\x1b[38;2;200;100;50m\x1b[48;2;10;120;240mA", &mut ev);
    let mut grid = t.snapshot();
    grid.cursor = None;
    let target = FrameTarget::offscreen(view, size, wgpu::TextureFormat::Rgba8UnormSrgb);
    gpu.queue.submit([r.render(&grid, &target)]);
    let srgb = berth_render::readback::read_texture(&gpu, &tex, size);
    for (x, y) in [(0, 0), (3, 6)] {
        let (a, b) = (linear.pixel(x, y), srgb.pixel(x, y));
        for c in 0..4 {
            assert!(a[c].abs_diff(b[c]) <= 1, "({x},{y}) {a:?} vs {b:?}");
        }
    }
}

#[test]
fn atlas_grows_when_one_frame_does_not_fit() {
    let Some(gpu) = gpu() else { return };
    // 32×32 只放得下 8 个 6×10 的字形；一帧要 30 个不同字形：清空也装不下，必须扩容。
    let mut r = renderer(&gpu, 32);
    let t = Theme::default();
    let text: String = ('!'..='>').collect();
    for _ in 0..2 {
        let f = draw(&gpu, &mut r, text.as_bytes(), 30, 1, (240, 16));
        for i in 0..30u32 {
            assert_eq!(f.pixel(i * 8 + 3, 6), t.fg, "glyph {i}");
        }
    }
}

#[test]
fn preedit_overlay_reaches_the_pixels() {
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    let mut t = Terminal::new(2, 1);
    let mut ev = Vec::new();
    t.feed(b"", &mut ev);
    let grid = t.snapshot();
    let size = (16, 16);
    let mut rb = Readback::new(&gpu, size);
    let target = FrameTarget::offscreen(rb.view().clone(), size, OFFSCREEN_FORMAT);
    let overlay = berth_render::batch::PreeditOverlay {
        x: 0,
        y: 0,
        text: "A".into(),
    };
    gpu.queue
        .submit([r.render_with(&grid, Some(&overlay), &target)]);
    let f = rb.read_blocking(&gpu, gpu.device.create_command_encoder(&Default::default()));
    let theme = Theme::default();
    assert_eq!(f.pixel(3, 6), theme.fg, "glyph");
    assert_ne!(f.pixel(0, 0), theme.bg, "overlay background");
    assert_eq!(f.pixel(12, 8), theme.bg, "second cell untouched");
}

// ---- S4a：新属性经着色器画出来 ----

fn draw_decor(
    gpu: &Rc<GpuContext>,
    r: &mut Renderer,
    bytes: &[u8],
    decor: berth_render::batch::Decor,
    keep_cursor: bool,
) -> CpuFrame {
    let size = (16, 16);
    let mut t = Terminal::new(2, 1);
    t.feed(bytes, &mut Vec::new());
    let mut grid = t.snapshot();
    if !keep_cursor {
        grid.cursor = None;
    }
    let mut rb = Readback::new(gpu, size);
    let target = FrameTarget::offscreen(rb.view().clone(), size, OFFSCREEN_FORMAT);
    gpu.queue
        .submit([r.render_decor(&grid, None, decor, &target)]);
    let enc = gpu.device.create_command_encoder(&Default::default());
    rb.read_blocking(gpu, enc)
}

#[test]
fn italic_shears_the_glyph_and_lines_are_drawn() {
    use berth_render::batch::Decor;
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    let t = Theme::default();
    let plain = draw_decor(&gpu, &mut r, b"A", Decor::default(), false);
    let italic = draw_decor(&gpu, &mut r, b"\x1b[3mA", Decor::default(), false);
    // 测试字体的字形是 6×10 的实心块（左 1、顶在基线上 10）：第 2–11 行、第 1–6 列。
    // 斜体：上边往右挪、下边往左挪，中间不动。
    assert_eq!(plain.pixel(1, 2), t.fg);
    assert_eq!(italic.pixel(1, 2), t.bg, "top-left corner moved right");
    assert_eq!(
        italic.pixel(7, 2),
        t.fg,
        "top edge reaches past the plain glyph"
    );
    assert_eq!(italic.pixel(6, 11), t.bg, "bottom-right corner moved left");
    assert_eq!(italic.pixel(3, 6), t.fg);
    // 下划线在第 13 行、上划线在第 0 行，整格宽；第二格没有。
    let lines = draw_decor(&gpu, &mut r, b"\x1b[4;53m \x1b[0m", Decor::default(), false);
    for x in 0..8 {
        assert_eq!(lines.pixel(x, 13), t.fg, "underline at {x}");
        assert_eq!(lines.pixel(x, 0), t.fg, "overline at {x}");
    }
    assert_eq!(lines.pixel(8, 13), t.bg);
    assert_eq!(lines.pixel(3, 6), t.bg);
}

#[test]
fn reverse_video_and_cursor_shapes_reach_the_screen() {
    use berth_render::batch::Decor;
    use term_core::CursorShape;
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    let t = Theme::default();
    let reversed = Decor {
        cursor: CursorShape::Block,
        reverse_video: true,
    };
    let f = draw_decor(&gpu, &mut r, b"A", reversed, false);
    assert_eq!(f.pixel(0, 0), t.fg, "background is the old foreground");
    assert_eq!(f.pixel(3, 6), t.bg, "glyph is the old background");
    assert_eq!(f.pixel(12, 6), t.fg, "empty cells too");
    // 竖线光标：最左边两列；字还是前景色。
    let bar = Decor {
        cursor: CursorShape::Bar,
        reverse_video: false,
    };
    let f = draw_decor(&gpu, &mut r, b"A\x1b[H", bar, true);
    assert_eq!(f.pixel(0, 0), t.cursor);
    assert_eq!(f.pixel(1, 15), t.cursor);
    assert_eq!(f.pixel(2, 0), t.bg);
    assert_eq!(f.pixel(3, 6), t.fg);
}
