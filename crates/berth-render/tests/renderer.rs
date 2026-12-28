use std::collections::HashSet;
use std::rc::Rc;

use berth_render::batch::Decor;
use berth_render::font::CellMetrics;
use berth_render::gpu::{GpuContext, GpuOptions};
use berth_render::images::{DecodedImage, ImageTextures};
use berth_render::palette::Theme;
use berth_render::readback::{CpuFrame, OFFSCREEN_FORMAT, Readback};
use berth_render::renderer::{Renderer, RendererConfig};
use berth_render::sink::FrameTarget;
use berth_render::testing::TestFont;
use term_core::graphics::ImagePlacement;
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
        (12, 20),
    );
    // 同一网格画进 Rgba8UnormSrgb 纹理再读回。
    // 比网格大一圈：边上露出清屏色。
    let size = (12, 20);
    let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 12,
            height: 20,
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
    assert_eq!(linear.pixel(10, 18), Theme::default().bg, "clear colour");
    for (x, y) in [(0, 0), (3, 6), (10, 18)] {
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
        ..Decor::default()
    };
    let f = draw_decor(&gpu, &mut r, b"A", reversed, false);
    assert_eq!(f.pixel(0, 0), t.fg, "background is the old foreground");
    assert_eq!(f.pixel(3, 6), t.bg, "glyph is the old background");
    assert_eq!(f.pixel(12, 6), t.fg, "empty cells too");
    // 竖线光标：最左边两列；字还是前景色。
    let bar = Decor {
        cursor: CursorShape::Bar,
        reverse_video: false,
        ..Decor::default()
    };
    let f = draw_decor(&gpu, &mut r, b"A\x1b[H", bar, true);
    assert_eq!(f.pixel(0, 0), t.cursor);
    assert_eq!(f.pixel(1, 15), t.cursor);
    assert_eq!(f.pixel(2, 0), t.bg);
    assert_eq!(f.pixel(3, 6), t.fg);
}

#[test]
fn a_bookmark_bar_sits_beside_the_others() {
    use berth_render::batch::Decor;
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    let t = Theme::default();
    let decor = Decor {
        failed: vec![0],
        current: Some(0),
        bookmarks: vec![0],
        ..Decor::default()
    };
    let f = draw_decor(&gpu, &mut r, b"  A", decor, false);
    assert_eq!(f.pixel(0, 0), t.ansi[9]);
    assert_eq!(f.pixel(2, 0), t.cursor);
    assert_eq!(f.pixel(4, 0), t.ansi[12]);
    assert_eq!(f.pixel(7, 0), t.bg);
}

/// 分屏里没有焦点的一栏：文字往背景靠，背景不变。
#[test]
fn a_dimmed_frame_fades_towards_the_background() {
    use berth_render::batch::Decor;
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    let t = Theme::default();
    let dimmed = Decor {
        dimmed: true,
        ..Decor::default()
    };
    let f = draw_decor(&gpu, &mut r, b"A", dimmed, false);
    assert_eq!(f.pixel(12, 6), t.bg);
    let (got, fg, bg) = (f.pixel(3, 6)[0], t.fg[0], t.bg[0]);
    assert!(
        got < fg - 20 && got > bg + 60,
        "{got} between {bg} and {fg}"
    );
}

// ---- 终端图片（S4c 计划 3） ----

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const MIB: u64 = 1 << 20;

fn image(width: u32, height: u32, pixels: &[[u8; 4]]) -> DecodedImage {
    DecodedImage {
        width,
        height,
        source: (width, height),
        rgba: pixels.concat(),
    }
}

/// 一格 8×16：从 (col, row) 起画 `w`×`h` 格，用整张 `source` 大小的图。
fn place(
    handle: u64,
    at: (u16, i32),
    (w, h): (f32, f32),
    source: (u32, u32),
    z: i32,
) -> ImagePlacement {
    ImagePlacement {
        handle,
        col: at.0,
        row: at.1,
        x: 0.0,
        y: 0.0,
        width: w,
        height: h,
        source: [0, 0, source.0, source.1],
        z,
    }
}

/// 4×2 格（32×32 像素）。
fn draw_images(
    gpu: &Rc<GpuContext>,
    bytes: &[u8],
    textures: &mut ImageTextures,
    placements: &[ImagePlacement],
) -> CpuFrame {
    let mut r = renderer(gpu, 1024);
    let mut t = Terminal::new(4, 2);
    t.feed(bytes, &mut Vec::new());
    let mut grid = t.snapshot();
    grid.cursor = None;
    let size = (40, 40);
    let mut rb = Readback::new(gpu, size);
    let target = FrameTarget::offscreen(rb.view().clone(), size, OFFSCREEN_FORMAT);
    let images = Some((textures, placements));
    let cmd = r.render_images(&grid, None, Decor::default(), images, &target);
    gpu.queue.submit([cmd]);
    let enc = gpu.device.create_command_encoder(&Default::default());
    rb.read_blocking(gpu, enc)
}

#[test]
fn images_are_drawn_in_three_layers() {
    let Some(gpu) = gpu() else { return };
    let mut textures = ImageTextures::new(MIB);
    let none = HashSet::new();
    textures.insert(&gpu, 1, Some(&image(1, 1, &[RED])), &none);
    let t = Theme::default();
    // 第一格：有背景的字；第二格：没有背景的字。图盖住前三格。
    let text = b"\x1b[37;44mA\x1b[0;37mA";
    let mut at = |z| {
        draw_images(
            &gpu,
            text,
            &mut textures,
            &[place(1, (0, 0), (3.0, 1.0), (1, 1), z)],
        )
    };
    // 字形占 x 1..7、y 2..12。
    let top = at(0);
    for x in [0, 3, 11, 20] {
        assert_eq!(top.pixel(x, 5), RED);
    }
    let below_text = at(-1);
    assert_eq!(below_text.pixel(0, 5), RED);
    assert_eq!(below_text.pixel(3, 5), t.ansi[7]);
    let below_background = at(i32::MIN / 2 - 1);
    assert_eq!(below_background.pixel(0, 5), t.ansi[4]);
    assert_eq!(below_background.pixel(8, 5), RED);
    assert_eq!(below_background.pixel(11, 5), t.ansi[7]);
    // 分界上的那个还在背景上面。
    assert_eq!(at(i32::MIN / 2).pixel(0, 5), RED);
}

#[test]
fn images_are_clipped_cropped_and_stacked() {
    let Some(gpu) = gpu() else { return };
    let mut textures = ImageTextures::new(MIB);
    let none = HashSet::new();
    // 上红下绿，8×32，正好一格宽、两行高。
    let pixels: Vec<_> = (0..8 * 32)
        .map(|i| if i < 8 * 16 { RED } else { GREEN })
        .collect();
    textures.insert(&gpu, 1, Some(&image(8, 32, &pixels)), &none);
    textures.insert(&gpu, 2, Some(&image(1, 1, &[BLUE])), &none);
    let bg = Theme::default().bg;
    let mut crop = place(1, (2, 0), (1.0, 1.0), (8, 32), 0);
    crop.source = [0, 16, 8, 16];
    let f = draw_images(
        &gpu,
        b"",
        &mut textures,
        &[
            // 上半截滚出去了：看见的是绿的。
            place(1, (0, -1), (1.0, 2.0), (8, 32), 0),
            // 只画下半张。
            crop,
            // 超出网格右边与底边的不画到网格外面；盖在先画的上面。
            place(2, (3, 1), (9.0, 9.0), (1, 1), 0),
            place(1, (3, 1), (0.5, 1.0), (8, 32), 0),
            // 还没取到的、完全在外面的：不画。
            place(9, (1, 0), (1.0, 1.0), (1, 1), 0),
            place(2, (1, -5), (1.0, 1.0), (1, 1), 0),
        ],
    );
    assert_eq!(
        (f.pixel(0, 0), f.pixel(7, 15), f.pixel(0, 16)),
        (GREEN, GREEN, bg)
    );
    assert_eq!((f.pixel(16, 0), f.pixel(23, 15)), (GREEN, GREEN));
    assert_eq!((f.pixel(24, 16), f.pixel(28, 31)), (RED, BLUE));
    assert_eq!(
        (f.pixel(32, 20), f.pixel(28, 32), f.pixel(10, 5)),
        (bg, bg, bg)
    );
}

#[test]
fn the_texture_budget_evicts_only_what_is_out_of_sight() {
    let Some(gpu) = gpu() else { return };
    // 放得下两张 4×4（连同 mipmap：64 + 16 + 4 字节）。
    let mut textures = ImageTextures::new(2 * 84);
    let img = image(4, 4, &[RED; 16]);
    let visible = HashSet::from([1, 3]);
    textures.insert(&gpu, 1, Some(&img), &visible);
    textures.insert(&gpu, 2, Some(&img), &visible);
    textures.insert(&gpu, 3, Some(&img), &visible);
    assert!(textures.drawable(1) && !textures.contains(2) && textures.drawable(3));
    // 看得见的已经占满：新来的、解不开的都画成占位。
    let visible = HashSet::from([1, 3, 4]);
    textures.insert(&gpu, 4, Some(&img), &visible);
    textures.insert(&gpu, 5, None, &visible);
    assert!(textures.contains(4) && !textures.drawable(4));
    let cell = |h, col| place(h, (col, 0), (1.0, 1.0), (4, 4), 0);
    let f = draw_images(
        &gpu,
        b"",
        &mut textures,
        &[cell(1, 0), cell(4, 1), cell(5, 2)],
    );
    assert_eq!(f.pixel(4, 4), RED);
    assert_eq!(
        (f.pixel(8, 0), f.pixel(12, 8)),
        (f.pixel(16, 0), f.pixel(20, 8))
    );
    assert_ne!(f.pixel(8, 0), f.pixel(12, 8), "a framed box");
    // 还是放不下就留着；别的图没了、放得下了就重新取。
    textures.forget_full(&visible);
    assert!(textures.contains(4));
    textures.forget_full(&HashSet::from([1, 4]));
    assert!(!textures.contains(4));
    textures.insert(&gpu, 4, Some(&img), &visible);
    // 看不见之后忘掉，下次再取；解不开的不再取。
    textures.forget_full(&HashSet::from([1]));
    assert!(!textures.contains(4) && textures.contains(5));
    textures.clear();
    assert!(!textures.contains(1));
}

#[test]
fn enlarged_crops_do_not_bleed() {
    let Some(gpu) = gpu() else { return };
    let mut textures = ImageTextures::new(MIB);
    let img = image(2, 1, &[RED, GREEN]);
    textures.insert(&gpu, 1, Some(&img), &HashSet::new());
    let mut p = place(1, (0, 0), (2.0, 1.0), (2, 1), 0);
    p.source = [0, 0, 1, 1];
    let f = draw_images(&gpu, b"", &mut textures, &[p]);
    assert_eq!((f.pixel(0, 5), f.pixel(15, 5)), (RED, RED));
}

#[test]
fn the_selection_changes_the_background_and_keeps_the_text() {
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    let t = Theme::default();
    let decor = Decor {
        selection: vec![[0, 1, 2]],
        ..Decor::default()
    };
    let f = draw_decor(&gpu, &mut r, b"\x1b[31;44mAA", decor, false);
    // 字形占 x 1..7、y 2..12；第二格选中。
    assert_eq!((f.pixel(0, 0), f.pixel(8, 0)), (t.ansi[4], t.selection));
    assert_eq!((f.pixel(11, 5), f.pixel(15, 15)), (t.ansi[1], t.selection));
}

#[test]
fn links_under_the_mouse_are_underlined() {
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    let t = Theme::default();
    let decor = Decor {
        link: vec![[0, 1, 2]],
        ..Decor::default()
    };
    let f = draw_decor(&gpu, &mut r, b"\x1b[31m  ", decor, false);
    // 基线 12，线粗 1：画在 y 13。
    assert_eq!((f.pixel(3, 13), f.pixel(11, 13)), (t.bg, t.ansi[1]));
}

#[test]
fn the_font_size_can_change_and_a_bad_font_changes_nothing() {
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    let family = vec!["Test Mono".to_string()];
    let before = r.cell();
    r.set_font(&family, 32.0).unwrap();
    assert_eq!(
        (r.cell().width, r.cell().height),
        (before.width * 2, before.height * 2)
    );
    assert!(r.set_font(&["nope".to_string()], 16.0).is_err());
    assert_eq!(r.cell().width, before.width * 2);
    // 换回来之后照常画（图集里旧字号的字形没有留下）。
    r.set_font(&family, 16.0).unwrap();
    let f = draw(&gpu, &mut r, b"\x1b[31mA", 2, 1, (16, 16));
    assert_eq!(f.pixel(1, 2), Theme::default().ansi[1]);
}

#[test]
fn failed_commands_get_a_red_bar() {
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    let t = Theme::default();
    let decor = Decor {
        failed: vec![0, 9],
        ..Decor::default()
    };
    let f = draw_decor(&gpu, &mut r, b"  ", decor, false);
    assert_eq!((f.pixel(0, 0), f.pixel(1, 15)), (t.ansi[9], t.ansi[9]));
    assert_eq!(f.pixel(2, 5), t.bg);
}

#[test]
fn the_current_command_gets_a_bar_beside_the_red_one() {
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    let t = Theme::default();
    let decor = Decor {
        failed: vec![0],
        current: Some(0),
        ..Decor::default()
    };
    let f = draw_decor(&gpu, &mut r, b"  ", decor, false);
    assert_eq!((f.pixel(1, 5), f.pixel(3, 5)), (t.ansi[9], t.cursor));
    assert_eq!(f.pixel(4, 5), t.bg);
}

#[test]
fn search_hits_are_highlighted_and_the_current_one_stands_out() {
    let Some(gpu) = gpu() else { return };
    let mut r = renderer(&gpu, 1024);
    let t = Theme::default();
    let decor = Decor {
        found: vec![[0, 0, 1]],
        found_now: vec![[0, 1, 2]],
        ..Decor::default()
    };
    let f = draw_decor(&gpu, &mut r, b"  ", decor, false);
    let at = |x: u32| f.pixel(x * 8 + 4, 5);
    assert_eq!([at(0), at(1)], [t.selection, t.fg]);
}

/// 大幅缩小的图用 mipmap：每三行一行白的条纹缩成三分之一，看到的是灰的，不是只采到黑行。
#[test]
fn shrunk_images_are_filtered_not_aliased() {
    let Some(gpu) = gpu() else { return };
    let mut textures = ImageTextures::new(MIB);
    let none = HashSet::new();
    const WHITE: [u8; 4] = [255, 255, 255, 255];
    const BLACK: [u8; 4] = [0, 0, 0, 255];
    let pixels: Vec<_> = (0..24 * 48)
        .map(|i| if (i / 24) % 3 == 0 { WHITE } else { BLACK })
        .collect();
    textures.insert(&gpu, 1, Some(&image(24, 48, &pixels)), &none);
    // 一格（8×16）画 24×48：横竖都缩成三分之一。
    let f = draw_images(
        &gpu,
        b"",
        &mut textures,
        &[place(1, (0, 0), (1.0, 1.0), (24, 48), 0)],
    );
    let red = f.pixel(4, 8)[0];
    assert!((40..=200).contains(&red), "got {red}");
}

/// 包一层测试字体：数各个方法被调用了几次，可以让 `resolve` 失败。
#[derive(Default)]
struct Calls {
    resolve: usize,
    rasterize: usize,
    fail_resolve: bool,
    bold: Vec<berth_render::font::FontId>,
    fallback_bases: Vec<berth_render::font::FontId>,
}

struct Spy {
    inner: TestFont,
    calls: Rc<std::cell::RefCell<Calls>>,
}

impl berth_render::font::FontBackend for Spy {
    fn resolve(
        &mut self,
        query: &berth_render::font::FontQuery,
    ) -> Result<berth_render::font::FontId, berth_render::font::FontError> {
        let mut calls = self.calls.borrow_mut();
        calls.resolve += 1;
        if calls.fail_resolve {
            return Err(berth_render::font::FontError::NotFound("spy".into()));
        }
        self.inner.resolve(query)
    }
    fn styled(
        &mut self,
        base: berth_render::font::FontId,
        style: berth_render::font::FontStyle,
    ) -> berth_render::font::FontId {
        let id = self.inner.styled(base, style);
        if style == berth_render::font::FontStyle::Bold {
            self.calls.borrow_mut().bold.push(id);
        }
        id
    }
    fn metrics(&self, font: berth_render::font::FontId) -> berth_render::font::FontMetrics {
        self.inner.metrics(font)
    }
    fn glyph_index(&mut self, font: berth_render::font::FontId, c: char) -> Option<u32> {
        self.inner.glyph_index(font, c)
    }
    fn fallback_for(
        &mut self,
        base: berth_render::font::FontId,
        c: char,
    ) -> Option<berth_render::font::FontId> {
        self.calls.borrow_mut().fallback_bases.push(base);
        self.inner.fallback_for(base, c)
    }
    fn rasterize(
        &mut self,
        glyph: berth_render::font::GlyphId,
    ) -> Result<berth_render::font::RasterGlyph, berth_render::font::FontError> {
        self.calls.borrow_mut().rasterize += 1;
        self.inner.rasterize(glyph)
    }
}

fn spy_renderer(gpu: &Rc<GpuContext>) -> (Renderer, Rc<std::cell::RefCell<Calls>>) {
    let calls = Rc::new(std::cell::RefCell::new(Calls::default()));
    let spy = Spy {
        inner: TestFont::new(),
        calls: calls.clone(),
    };
    let cfg = RendererConfig {
        size_pt: 16.0,
        ..config(1024)
    };
    let r = Renderer::new(gpu.clone(), Box::new(spy), cfg, 1.0).unwrap();
    (r, calls)
}

#[test]
fn a_glyph_is_rasterized_once_across_frames() {
    let Some(gpu) = gpu() else { return };
    let (mut r, calls) = spy_renderer(&gpu);
    draw(&gpu, &mut r, "A中\x1b[1mA中".as_bytes(), 8, 1, (64, 16));
    let first = calls.borrow().rasterize;
    assert!(first > 0);
    draw(&gpu, &mut r, "A中\x1b[1mA中".as_bytes(), 8, 1, (64, 16));
    assert_eq!(
        calls.borrow().rasterize,
        first,
        "second frame hits the cache"
    );
}

/// 哪个字体都没有的字：找回退字体只找一次（第二帧照缓存，不再每帧问字体库）。
#[test]
fn a_missing_glyph_is_looked_up_once() {
    let Some(gpu) = gpu() else { return };
    let (mut r, calls) = spy_renderer(&gpu);
    draw(&gpu, &mut r, "é".as_bytes(), 2, 1, (16, 16));
    let first = calls.borrow().fallback_bases.len();
    assert!(first > 0, "looked up once");
    draw(&gpu, &mut r, "é".as_bytes(), 2, 1, (16, 16));
    assert_eq!(
        calls.borrow().fallback_bases.len(),
        first,
        "second frame from the cache"
    );
}

#[test]
fn bold_fallback_is_looked_up_from_the_bold_font() {
    let Some(gpu) = gpu() else { return };
    let (mut r, calls) = spy_renderer(&gpu);
    calls.borrow_mut().fallback_bases.clear();
    draw(&gpu, &mut r, "\x1b[1m中".as_bytes(), 2, 1, (16, 16));
    let calls = calls.borrow();
    let bold = *calls.bold.last().unwrap();
    assert!(
        calls.fallback_bases.contains(&bold),
        "{:?} vs bold {bold:?}",
        calls.fallback_bases
    );
}

#[test]
fn a_failed_scale_change_is_not_retried_every_frame() {
    let Some(gpu) = gpu() else { return };
    let (mut r, calls) = spy_renderer(&gpu);
    let before = r.cell();
    calls.borrow_mut().fail_resolve = true;
    assert!(r.set_scale(2.0).is_err());
    let tries = calls.borrow().resolve;
    assert!(r.set_scale(2.0).is_ok(), "same scale again: nothing to do");
    assert_eq!(calls.borrow().resolve, tries);
    assert_eq!(r.cell(), before, "still the old fonts");
    // 字体又能用了：换个缩放照常生效。
    calls.borrow_mut().fail_resolve = false;
    r.set_scale(1.0).unwrap();
    assert_eq!(r.cell(), before);
}
