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
            slanted: false,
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

// ---- S4a：新属性、光标形状、整屏反显 ----

use berth_render::batch::{Decor, KIND_ITALIC, build_instances_decor};
use term_core::CursorShape;

fn build_decor(g: &term_core::RenderGrid, decor: Decor) -> Vec<Instance> {
    let mut out = Vec::new();
    build_instances_decor(
        g,
        CELL,
        &Theme::default(),
        decor,
        &mut Fake::default(),
        None,
        &mut out,
    );
    out
}

fn solids(out: &[Instance]) -> Vec<[f32; 4]> {
    out.iter()
        .filter(|i| i.kind == KIND_SOLID)
        .map(|i| i.rect)
        .collect()
}

#[test]
fn italic_marks_the_glyph_and_faint_dims_it() {
    let theme = Theme::default();
    let (out, _) = build(&no_cursor(grid(b"\x1b[3mA\x1b[0;2mB", 4, 1)));
    assert_eq!(out[0].kind, KIND_GRAY | KIND_ITALIC);
    assert_eq!(out[1].kind, KIND_GRAY);
    // 淡色：前景与背景的中间。
    let mid = |i: usize| ((u16::from(theme.fg[i]) + u16::from(theme.bg[i])) / 2) as u8;
    assert_eq!(out[1].color, [mid(0), mid(1), mid(2), 255]);
}

#[test]
fn hidden_draws_the_background_but_no_glyph_or_lines() {
    let (out, fake) = build(&no_cursor(grid(b"\x1b[8;4;9;41mA", 4, 1)));
    assert_eq!(solids(&out), [[0.0, 0.0, 8.0, 16.0]]);
    assert_eq!(out.len(), 1);
    assert!(fake.calls.is_empty());
}

#[test]
fn lines_sit_over_the_glyph_at_their_heights() {
    // 16 像素高、基线 12：线粗 1；下划线在 13，删除线在 8，上划线在 0。
    let (out, _) = build(&no_cursor(grid(b"\x1b[4;9;53mA", 4, 1)));
    assert_eq!(out[0].kind, KIND_GRAY);
    assert_eq!(
        solids(&out[1..]),
        [
            [0.0, 13.0, 8.0, 1.0],
            [0.0, 8.0, 8.0, 1.0],
            [0.0, 0.0, 8.0, 1.0]
        ]
    );
    // 线跟前景色；空格也画线。
    assert!(out[1..].iter().all(|i| i.color == Theme::default().fg));
    let (out, _) = build(&no_cursor(grid(b"\x1b[4m \x1b[0m", 4, 1)));
    assert_eq!(solids(&out), [[0.0, 13.0, 8.0, 1.0]]);
}

#[test]
fn underline_styles_and_their_color() {
    let count = |bytes: &[u8]| solids(&build(&no_cursor(grid(bytes, 4, 1))).0).len();
    assert_eq!(count(b"\x1b[4:1mA"), 1);
    assert_eq!(count(b"\x1b[4:2mA"), 2);
    assert_eq!(count(b"\x1b[4:3mA"), 4);
    assert_eq!(count(b"\x1b[4:4mA"), 4); // 8 像素宽：点在 0、2、4、6
    assert_eq!(count(b"\x1b[4:5mA"), 2);
    // 没有一段画到格子外面。
    for style in 1..=5 {
        let bytes = format!("\x1b[4:{style}mA");
        for r in solids(&build(&no_cursor(grid(bytes.as_bytes(), 4, 1))).0) {
            assert!(r[0] >= 0.0 && r[0] + r[2] <= 8.0, "style {style}: {r:?}");
            assert!(r[1] >= 0.0 && r[1] + r[3] <= 16.0, "style {style}: {r:?}");
        }
    }
    // 下划线的颜色单独设：字还是前景色。
    let (out, _) = build(&no_cursor(grid(b"\x1b[4;58;2;1;2;3mA", 4, 1)));
    assert_eq!(out[0].color, Theme::default().fg);
    assert_eq!(out[1].color, [1, 2, 3, 255]);
}

#[test]
fn bar_and_underline_cursors_keep_the_glyph_color() {
    let theme = Theme::default();
    let g = grid(b"A\x1b[H", 4, 1);
    for (shape, rect) in [
        (CursorShape::Bar, [0.0, 0.0, 2.0, 16.0]),
        (CursorShape::Underline, [0.0, 14.0, 8.0, 2.0]),
    ] {
        let out = build_decor(
            &g,
            Decor {
                cursor: shape,
                reverse_video: false,
                ..Decor::default()
            },
        );
        // 字在前、光标在最后，字的颜色不变。
        assert_eq!(out.len(), 2);
        assert_eq!((out[0].kind, out[0].color), (KIND_GRAY, theme.fg));
        assert_eq!((out[1].rect, out[1].color), (rect, theme.cursor));
    }
}

#[test]
fn reverse_video_swaps_the_default_colors_only() {
    let theme = Theme::default();
    let out = build_decor(
        &no_cursor(grid(b"A\x1b[31;44mB", 3, 1)),
        Decor {
            cursor: CursorShape::Block,
            reverse_video: true,
            ..Decor::default()
        },
    );
    // 三格都有背景：默认的两格是原来的前景色，设了颜色的那格不变。
    let bgs: Vec<[u8; 4]> = out
        .iter()
        .filter(|i| i.kind == KIND_SOLID)
        .map(|i| i.color)
        .collect();
    assert_eq!(bgs, [theme.fg, theme.ansi[4], theme.fg]);
    let fgs: Vec<[u8; 4]> = out
        .iter()
        .filter(|i| i.kind == KIND_GRAY)
        .map(|i| i.color)
        .collect();
    assert_eq!(fgs, [theme.bg, theme.ansi[1]]);
}

/// 只占一格的 `❤️`：右边空着才用彩色的，有字就用文字样式。
#[test]
fn a_narrow_emoji_does_not_cover_its_neighbor() {
    let texts = |s: &str| -> Vec<String> {
        let (_, fake) = build(&grid(s.as_bytes(), 6, 1));
        fake.calls.into_iter().map(|(t, _)| t).collect()
    };
    assert_eq!(texts("❤\u{fe0f} a"), ["❤\u{fe0f}", "a"]);
    assert_eq!(texts("❤\u{fe0f}a"), ["❤", "a"]);
    // 键帽、接不上的 ZWJ 也一样。
    assert_eq!(texts("1\u{fe0f}\u{20e3}S"), ["1", "S"]);
    assert_eq!(texts("❤\u{fe0f}\u{200d}a"), ["❤", "a"]);
}

/// 几格合起来问一次；字体不认识这个组合、光标在中间时各画各的。
#[test]
fn flags_are_asked_as_a_whole() {
    #[derive(Default)]
    struct Flags(Vec<String>, bool);
    impl GlyphLookup for Flags {
        fn lookup(&mut self, text: &str, _: FontStyle) -> Option<PlacedGlyph> {
            self.0.push(text.into());
            None
        }
        fn lookup_joined(&mut self, text: &str, style: FontStyle) -> Option<PlacedGlyph> {
            self.0.push(format!("={text}"));
            self.1.then(|| Fake::default().lookup("F", style)).flatten()
        }
    }
    let ask = |known: bool, cursor: Option<(u16, u16)>| {
        let mut g = grid("🇨🇳🇯🇵x".as_bytes(), 12, 1);
        g.cursor = cursor;
        let mut f = Flags(Vec::new(), known);
        let cell = CellMetrics {
            width: 8,
            height: 16,
            baseline: 12,
        };
        build_instances(&g, cell, &Theme::default(), &mut f, &mut Vec::new());
        f.0
    };
    assert_eq!(ask(true, None), ["=🇨🇳", "=🇯🇵", "x"]);
    assert_eq!(ask(false, None), ["=🇨🇳", "🇨", "🇳", "=🇯🇵", "🇯", "🇵", "x"]);
    let inside = grid("🇨🇳".as_bytes(), 12, 1);
    let second = if inside.cell(1, 0).text().is_empty() {
        2
    } else {
        1
    };
    assert_eq!(ask(true, Some((second, 0)))[..2], ["🇨", "🇳"]);
}

/// 藏起来的半面国旗也占着一对：后半面不和下一面拼。
#[test]
fn a_hidden_half_flag_still_pairs() {
    #[derive(Default)]
    struct Asked(Vec<String>);
    impl GlyphLookup for Asked {
        fn lookup(&mut self, _: &str, _: FontStyle) -> Option<PlacedGlyph> {
            None
        }
        fn lookup_joined(&mut self, text: &str, _: FontStyle) -> Option<PlacedGlyph> {
            self.0.push(text.into());
            None
        }
    }
    let g = grid("\x1b[8m🇨\x1b[0m🇳🇯🇵".as_bytes(), 12, 1);
    let mut f = Asked::default();
    build_instances(&g, CELL, &Theme::default(), &mut f, &mut Vec::new());
    assert_eq!(f.0, ["🇯🇵"]);
}

/// 命令块（默认画法，照 Warp）：块之间一条极淡的横线（接着上面输出的不画），失败的整块垫很淡的红底，
/// 选中的一块淡淡的底色；左边不画竖线。
#[test]
fn command_blocks_draw_separators_bars_and_the_current_tint() {
    use berth_render::batch::BlockDecor;
    let theme = Theme::default();
    let g = no_cursor(grid(b"", 4, 4));
    let out = build_decor(
        &g,
        Decor {
            blocks: vec![
                BlockDecor {
                    top: 0,
                    end: 2,
                    continues: true,
                    ..Default::default()
                },
                BlockDecor {
                    top: 2,
                    end: 4,
                    failed: true,
                    current: true,
                    ..Default::default()
                },
            ],
            ..Default::default()
        },
    );
    let rects = solids(&out);
    // 选中的块：从第 2 行到底，整行宽。
    assert!(rects.contains(&[0.0, 32.0, 32.0, 32.0]), "{rects:?}");
    // 块间一条极淡的横线（第 2 行顶上，整行宽、1 像素）。
    assert!(rects.contains(&[0.0, 32.0, 32.0, 1.0]), "{rects:?}");
    assert!(
        !rects.iter().any(|r| r[1] == 0.0 && r[3] == 1.0),
        "{rects:?}"
    );
    // 失败的块：整块很淡的红底。
    let wash = berth_render::batch::toward(theme.bg, theme.ansi[9], 0.08);
    assert!(
        out.iter()
            .any(|i| i.rect == [0.0, 32.0, 32.0, 32.0] && i.color == wash),
        "{rects:?}"
    );
    assert_no_left_bar(&out);
}

/// 「只有线」画法：块之间一条细线（接着上面输出的不画）。
#[test]
fn line_look_draws_separators() {
    use berth_render::batch::{BlockDecor, BlockLook};
    let g = no_cursor(grid(b"", 4, 4));
    let block = |top, end, continues| BlockDecor {
        top,
        end,
        continues,
        look: BlockLook::Line,
        ..Default::default()
    };
    let out = build_decor(
        &g,
        Decor {
            blocks: vec![block(0, 2, true), block(2, 4, false)],
            ..Default::default()
        },
    );
    let rects = solids(&out);
    assert!(rects.contains(&[0.0, 32.0, 32.0, 1.0]), "{rects:?}");
    assert!(
        !rects.iter().any(|r| r[1] == 0.0 && r[3] == 1.0),
        "{rects:?}"
    );
}

/// 左边不画竖线：哪种状态（跑着、失败、悬停、完成、选中）都不画（用户不要块前面的「|」）。
#[test]
fn no_left_bar_in_any_state() {
    use berth_render::batch::BlockDecor;
    let g = no_cursor(grid(b"", 4, 8));
    let b = |top, f: fn(&mut BlockDecor)| {
        let mut d = BlockDecor {
            top,
            end: top + 2,
            exit: Some(0),
            ..Default::default()
        };
        f(&mut d);
        d
    };
    let out = build_decor(
        &g,
        Decor {
            blocks: vec![
                b(0, |d| d.running = true),
                b(2, |d| d.failed = true),
                b(4, |d| d.hovered = true),
                b(6, |d| d.current = true),
            ],
            current: Some(6),
            failed: vec![2],
            ..Default::default()
        },
    );
    assert_no_left_bar(&out);
}

fn assert_no_left_bar(out: &[berth_render::batch::Instance]) {
    assert!(
        !out.iter().any(|i| i.kind & 0xff != 1
            && i.kind & 0xff != 2
            && i.rect[0] == 0.0
            && i.rect[2] <= 4.0
            && i.rect[3] > 1.0),
        "{:?}",
        solids(out)
    );
}

/// 失败的块：提示符那一行最右边画退出码（那几格空着才画）。
#[test]
fn a_failed_block_shows_its_exit_code_at_the_right() {
    use berth_render::batch::BlockDecor;
    let block = |exit| BlockDecor {
        top: 0,
        end: 2,
        failed: true,
        exit: Some(exit),
        ..Default::default()
    };
    let glyphs_at_right = |g: &term_core::RenderGrid| {
        build_decor(
            g,
            Decor {
                blocks: vec![block(2)],
                ..Default::default()
            },
        )
        .iter()
        .filter(|i| i.kind != KIND_SOLID && i.rect[0] >= 8.0 * 8.0)
        .count()
    };
    // "✕ 2" 三个字（空格不画）：画在第 8–10 列。
    assert_eq!(glyphs_at_right(&no_cursor(grid(b"$ x", 12, 2))), 2);
    // 右边有字（比如右边的提示符）：不画退出码，只有那两个字自己。
    assert_eq!(glyphs_at_right(&no_cursor(grid(b"$ x       ok", 12, 2))), 2);
}

/// 用时的写法；成功的一秒以上才写。
#[test]
fn durations_read_naturally() {
    use berth_render::batch::{BlockDecor, duration_label};
    assert_eq!(duration_label(850), "850ms");
    assert_eq!(duration_label(3200), "3.2s");
    assert_eq!(duration_label(125_000), "2m 5s");
    assert_eq!(duration_label(3_780_000), "1h 3m");
    let glyphs = |ms| {
        let b = BlockDecor {
            top: 0,
            end: 2,
            duration_ms: Some(ms),
            meta_always: true,
            ..Default::default()
        };
        build_decor(
            &no_cursor(grid(b"$ x", 20, 2)),
            Decor {
                blocks: vec![b],
                ..Default::default()
            },
        )
        .iter()
        .filter(|i| matches!(i.kind & 0xff, 1 | 2))
        .count()
    };
    // "$ x" 两个字形；快的不写用时，慢的写（"3.2s" 四个）。
    assert_eq!(glyphs(400), 2);
    assert_eq!(glyphs(3200), 6);
}

fn blocks_with(b: berth_render::batch::BlockDecor) -> Vec<Instance> {
    build_decor(
        &no_cursor(grid(b"$ x", 20, 2)),
        Decor {
            blocks: vec![b],
            ..Default::default()
        },
    )
}

/// 界面重做 spec §5.2 blocks.style = line：只有分隔线，没有左边条。
#[test]
fn line_style_has_no_edge_bar() {
    use berth_render::batch::{BlockDecor, BlockLook};
    let b = BlockDecor {
        top: 0,
        end: 2,
        failed: true,
        look: BlockLook::Line,
        ..Default::default()
    };
    assert!(
        !solids(&blocks_with(b)).iter().any(|r| r[2] == 2.0),
        "{:?}",
        solids(&blocks_with(b))
    );
    let edge = BlockDecor {
        look: BlockLook::Edge,
        ..b
    };
    // 默认画法现在也不画左边竖线（用户不要块前面的「|」）。
    assert_no_left_bar(&blocks_with(edge));
}

/// blocks.style = card：每块垫一层底。
#[test]
fn card_style_paints_a_plate() {
    use berth_render::batch::{BlockDecor, BlockLook};
    let b = BlockDecor {
        top: 0,
        end: 2,
        ..Default::default()
    };
    let card = blocks_with(BlockDecor {
        look: BlockLook::Card,
        radius: 6,
        ..b
    });
    // 铺满整块（20 列 × 2 行）的一块圆角底。
    let plate = card
        .iter()
        .find(|i| i.kind & 0xff == berth_render::batch::KIND_ROUNDED)
        .expect("a rounded plate");
    assert_eq!(plate.rect, [0.0, 0.0, 160.0, 32.0]);
    assert_eq!(plate.kind >> 16, 6);
}

/// 成功的块的用时：悬停或设了「常驻」才写；失败的退出码总是写。
#[test]
fn meta_only_on_hover_unless_always() {
    use berth_render::batch::BlockDecor;
    let b = BlockDecor {
        top: 0,
        end: 2,
        duration_ms: Some(3200),
        ..Default::default()
    };
    let glyphs = |b| {
        blocks_with(b)
            .iter()
            .filter(|i| matches!(i.kind & 0xff, 1 | 2))
            .count()
    };
    assert_eq!(glyphs(b), 2);
    assert_eq!(glyphs(BlockDecor { hovered: true, ..b }), 6);
    assert_eq!(
        glyphs(BlockDecor {
            meta_always: true,
            ..b
        }),
        6
    );
    let failed = BlockDecor {
        failed: true,
        exit: Some(2),
        duration_ms: None,
        ..b
    };
    assert_eq!(glyphs(failed), 4);
}

/// agent 写的命令：提示符那一行右边多一个 ✦。
#[test]
fn agent_mark_glyph() {
    use berth_render::batch::BlockDecor;
    let b = BlockDecor {
        top: 0,
        end: 2,
        ..Default::default()
    };
    let n = |b| {
        blocks_with(b)
            .iter()
            .filter(|i| matches!(i.kind & 0xff, 1 | 2))
            .count()
    };
    assert_eq!(n(BlockDecor { agent: true, ..b }), n(b) + 1);
}

/// 块上的重跑、更多：标签末尾的「↻ ⋯」各在哪一列；放不下就没有。
#[test]
fn actions_cols_sit_at_the_right_edge() {
    use berth_render::batch::{BlockDecor, block_actions_cols, block_label};
    // "3.2s ↻ ⋯" 共 8 个字，80 列：从 71 列起，↻ 在 76，⋯ 在 78。
    assert_eq!(block_actions_cols(80, 8), Some((76, 78)));
    assert_eq!(block_actions_cols(6, 8), None);
    let b = BlockDecor {
        duration_ms: Some(3200),
        hovered: true,
        actions: true,
        ..Default::default()
    };
    assert_eq!(block_label(&b).as_deref(), Some("3.2s ↻ ⋯"));
    let quiet = BlockDecor {
        actions: true,
        ..Default::default()
    };
    assert_eq!(block_label(&quiet).as_deref(), Some("↻ ⋯"));
}

/// 翻上去时右下角的「回到底部」：两格宽、倒数第二行；画了圆角底和「↓」。
#[test]
fn jump_to_bottom_sits_bottom_right() {
    use berth_render::batch::jump_cells;
    assert_eq!(jump_cells(80, 24), Some((76, 22)));
    assert_eq!(jump_cells(3, 2), None);
    let g = no_cursor(grid(b"", 20, 6));
    let out = build_decor(
        &g,
        Decor {
            jump: true,
            ..Default::default()
        },
    );
    assert!(out.iter().any(|i| i.kind & 0xff == 3 && i.rect[1] == 64.0));
}

/// 失败的块有自己的圆角竖线：提示符那一行不再叠一道方的红条。
#[test]
fn failed_block_has_no_square_prompt_bar() {
    use berth_render::batch::BlockDecor;
    let g = no_cursor(grid(b"", 4, 4));
    let out = build_decor(
        &g,
        Decor {
            failed: vec![2],
            blocks: vec![BlockDecor {
                top: 2,
                end: 4,
                failed: true,
                ..Default::default()
            }],
            ..Default::default()
        },
    );
    assert!(
        !solids(&out).contains(&[0.0, 32.0, 2.0, 16.0]),
        "{:?}",
        solids(&out)
    );
}

/// 还在等输入的块（没跑、没退出码）不画竖线；悬停也不再垫整片灰底。
#[test]
fn waiting_prompt_block_has_no_bar_or_tint() {
    use berth_render::batch::BlockDecor;
    let g = no_cursor(grid(b"", 4, 4));
    let out = build_decor(
        &g,
        Decor {
            blocks: vec![BlockDecor {
                top: 1,
                end: 4,
                hovered: true,
                ..Default::default()
            }],
            ..Default::default()
        },
    );
    assert!(!out.iter().any(|i| i.rect[2] == 2.0), "bar");
    assert!(
        !solids(&out).iter().any(|r| r[2] == 32.0 && r[3] > 1.0),
        "tint"
    );
}

/// 现代输入框开着：终端里提示符那几行（从 `hide_from` 起）不画字、不画光标（照 Warp，不重复显示提示符）。
#[test]
fn rows_under_the_composer_are_hidden() {
    let g = grid(b"ok\r\n$ x", 8, 3);
    let glyphs = |hide_from| {
        build_decor(
            &g,
            Decor {
                hide_from,
                ..Default::default()
            },
        )
        .iter()
        .filter(|i| matches!(i.kind & 0xff, 1 | 2))
        .count()
    };
    let all = glyphs(None);
    // 第 1 行（"$ x"）藏起来：只剩 "ok" 两个字形。
    assert_eq!(glyphs(Some(1)), 2);
    assert!(all > 2);
}

/// 藏起的行上不留块的底：卡片底、选中底色、失败红底都截到 `hide_from` 为止。
#[test]
fn block_backgrounds_stop_at_hidden_rows() {
    use berth_render::batch::{BlockDecor, BlockLook};
    let g = no_cursor(grid(b"", 4, 4));
    let out = build_decor(
        &g,
        Decor {
            blocks: vec![
                BlockDecor {
                    top: 0,
                    end: 2,
                    look: BlockLook::Card,
                    exit: Some(0),
                    ..Default::default()
                },
                BlockDecor {
                    top: 2,
                    end: 4,
                    look: BlockLook::Card,
                    current: true,
                    failed: true,
                    ..Default::default()
                },
            ],
            hide_from: Some(2),
            ..Default::default()
        },
    );
    // 第 2 行（y = 32）起什么都不画。
    assert!(
        !out.iter().any(|i| i.rect[1] + i.rect[3] > 32.0),
        "{:?}",
        solids(&out)
    );
}
