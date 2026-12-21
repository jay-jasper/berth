//! 真字体上的字形（日常补缺规格 A）：一格几个码点、几格一个图形、真斜体。离屏画，不开窗口。
//! `BERTH_GLYPHS_PNG=<路径>` 时把一张样张写出来给人看。

use std::rc::Rc;

use berth_app::fonts::platform_fonts;
use berth_render::gpu::{GpuContext, GpuOptions};
use berth_render::readback::{OFFSCREEN_FORMAT, Readback};
use berth_render::renderer::{Renderer, RendererConfig};
use berth_render::sink::FrameTarget;
use term_core::{TermEngine, Terminal};

struct Shot {
    /// 一格多宽、一行多高（像素）。
    cell: (u32, u32),
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl Shot {
    /// 第 `y` 行第 `from` 到 `to` 格的像素。
    fn cells(&self, y: u32, from: u32, to: u32) -> Vec<[u8; 4]> {
        let (cw, ch) = self.cell;
        (y * ch..(y + 1) * ch)
            .flat_map(|py| (from * cw..to * cw).map(move |px| (px, py)))
            .map(|(px, py)| {
                let at = ((py * self.width + px) * 4) as usize;
                self.rgba[at..at + 4].try_into().unwrap()
            })
            .collect()
    }

    /// 画了多少个不是背景的像素。
    fn ink(&self, y: u32, from: u32, to: u32) -> usize {
        let bg = self.rgba[self.rgba.len() - 4..].to_vec();
        let cells = self.cells(y, from, to);
        cells.iter().filter(|p| p[..] != bg[..]).count()
    }

    #[cfg(target_os = "macos")]
    fn colorful(&self, y: u32, from: u32, to: u32) -> bool {
        let gray = |p: &[u8; 4]| p[0].abs_diff(p[1]) < 24 && p[1].abs_diff(p[2]) < 24;
        self.cells(y, from, to).iter().any(|p| !gray(p))
    }
}

/// 每个元素画一行（最后留一行空的，当背景色的样子）。没有 GPU 时是 None。
fn shoot(lines: &[&str], scale: f64) -> Option<Shot> {
    let gpu = match GpuContext::new(&GpuOptions::platform_default()) {
        Ok(g) => Rc::new(g),
        Err(e) if std::env::var_os("BERTH_ALLOW_NO_GPU").is_some() => {
            eprintln!("SKIP: {e}");
            return None;
        }
        Err(e) => panic!("{e}"),
    };
    let (fonts, families) = platform_fonts().expect("platform fonts");
    let cfg = RendererConfig::with_families(families);
    let mut renderer = Renderer::new(gpu.clone(), fonts, cfg, scale).expect("renderer");
    let (cols, rows) = (30u16, lines.len() as u16 + 1);
    let mut term = Terminal::new(cols, rows);
    term.feed(lines.join("\r\n").as_bytes(), &mut Vec::new());
    let mut grid = term.snapshot();
    grid.cursor = None;
    let cell = renderer.cell();
    let size = (cell.width * u32::from(cols), cell.height * u32::from(rows));
    let mut rb = Readback::new(&gpu, size);
    let target = FrameTarget::offscreen(rb.view().clone(), size, OFFSCREEN_FORMAT);
    // 塑形有每帧的时间预算：画到都补全为止。
    loop {
        gpu.queue.submit([renderer.render(&grid, &target)]);
        if !renderer.unfinished() {
            break;
        }
    }
    let encoder = gpu.device.create_command_encoder(&Default::default());
    let f = rb.read_blocking(&gpu, encoder);
    let row = (f.width * 4) as usize;
    let rgba = (0..f.height as usize)
        .flat_map(|y| f.pixels[y * f.stride as usize..][..row].iter().copied())
        .collect();
    Some(Shot {
        cell: (cell.width, cell.height),
        width: size.0,
        height: size.1,
        rgba,
    })
}

#[cfg(target_os = "macos")]
const CLUSTERS: &str = "\x1b[?2027h";

#[test]
fn accents_look_the_same_however_they_are_written() {
    let Some(s) = shoot(
        &[
            "\u{e9} \u{f1} \u{fc}",
            "e\u{301} n\u{303} u\u{308}",
            "e n u",
        ],
        2.0,
    ) else {
        return;
    };
    assert_eq!(s.cells(0, 0, 5), s.cells(1, 0, 5));
    assert!(s.ink(1, 0, 5) > s.ink(2, 0, 5), "the marks are drawn");
}

#[test]
fn italics_come_from_the_font_when_it_has_them() {
    let Some(s) = shoot(&["a", "\x1b[3ma", "\x1b[23;1ma", "\x1b[1;3ma"], 2.0) else {
        return;
    };
    for y in 1..4 {
        assert_ne!(s.cells(0, 0, 1), s.cells(y, 0, 1), "style {y}");
    }
    assert_ne!(s.cells(2, 0, 1), s.cells(3, 0, 1));
}

/// macOS 有彩色 emoji：国旗、家庭、肤色、心形都是一个图形，不管程序有没有打开按簇算宽度。
#[cfg(target_os = "macos")]
#[test]
fn emoji_sequences_are_one_picture() {
    let flag = "🇨🇳";
    let family = "👨\u{200d}👩\u{200d}👧";
    let thumb = "👍🏽";
    let lines = [
        format!("{CLUSTERS}{flag}|"),
        format!("{family}|"),
        format!("{thumb}|"),
        "❤\u{fe0f}|\x1b[?2027l".to_string(),
        // 没打开按簇算宽度：各占各的格子，照样合起来画。
        format!("{flag}|"),
        format!("{family}|"),
        format!("{thumb}|"),
        "👨👩👧|".to_string(),
        "👍|".to_string(),
    ];
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let Some(s) = shoot(&lines, 2.0) else { return };
    for y in 0..4 {
        assert!(s.colorful(y, 0, 2), "row {y}");
    }
    for (whole, split) in [(0, 4), (1, 5), (2, 6)] {
        assert_eq!(s.cells(whole, 0, 2), s.cells(split, 0, 2), "row {split}");
    }
    assert_eq!(
        s.ink(5, 2, 6),
        0,
        "the rest of the family's cells stay empty"
    );
    assert_ne!(s.cells(1, 0, 2), s.cells(7, 0, 2), "a family is not a man");
    assert_ne!(s.cells(2, 0, 2), s.cells(8, 0, 2), "the skin tone shows");
    // 三个人分开写的，还是三个。
    assert!(s.ink(7, 2, 4) > 0 && s.ink(7, 4, 6) > 0);
}

/// 深灰的 `✔️` 用文字颜色画：深色背景上要看得见。
#[cfg(target_os = "macos")]
#[test]
fn dark_check_marks_are_readable() {
    let Some(s) = shoot(&["\x1b[?2027h✔\u{fe0f}", "❤\u{fe0f}"], 2.0) else {
        return;
    };
    let brightest = |y| s.cells(y, 0, 2).into_iter().map(|p| p[1]).max().unwrap();
    assert!(brightest(0) > 180, "{}", brightest(0));
    assert!(s.colorful(1, 0, 2) && !s.colorful(0, 0, 2));
}

#[test]
fn a_sample_sheet() {
    let Some(path) = std::env::var_os("BERTH_GLYPHS_PNG") else {
        return;
    };
    let lines = [
        "\x1b[?2027hé e\u{301} n\u{303} ạ\u{302} ❤ ❤\u{fe0f} ✔\u{fe0f} 1\u{fe0f}\u{20e3}",
        "🇨🇳 🇯🇵 👨\u{200d}👩\u{200d}👧 👍🏽 🏳\u{fe0f}\u{200d}🌈 😀",
        "\x1b[?2027l🇨🇳 🇯🇵 👨\u{200d}👩\u{200d}👧 👍🏽 😀 end",
        "Regular \x1b[3mItalic \x1b[1mBoth\x1b[23m Bold\x1b[0m",
        "\x1b[3m斜体中文 italic\x1b[0m का नी कि ไทยที่",
        "שָׁלוֹם שלום — ok",
    ];
    let s = shoot(&lines, 2.0).unwrap();
    let file = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), s.width, s.height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = enc.write_header().unwrap();
    w.write_image_data(&s.rgba).unwrap();
}

#[test]
#[ignore = "量时间用"]
fn hostile_screens_stay_usable() {
    let gpu = Rc::new(GpuContext::new(&GpuOptions::platform_default()).unwrap());
    let (fonts, families) = platform_fonts().unwrap();
    let mut r = Renderer::new(
        gpu.clone(),
        fonts,
        RendererConfig::with_families(families),
        2.0,
    )
    .unwrap();
    let (cols, rows) = (400u16, 100u16);
    let mut seed = 7u32;
    let mut rnd = |n: u32| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) % n
    };
    let mut screen = |joined: bool| {
        let mut s = String::from("\x1b[H");
        for _ in 0..u32::from(cols) * u32::from(rows) / if joined { 16 } else { 1 } {
            if joined {
                for i in 0..8 {
                    s.push(char::from_u32(0x1F400 + rnd(60)).unwrap());
                    if i < 7 {
                        s.push('\u{200d}');
                    }
                }
            } else {
                s.push((b'a' + rnd(26) as u8) as char);
                for _ in 0..14 {
                    s.push(char::from_u32(0x300 + rnd(0x60)).unwrap());
                }
            }
        }
        s
    };
    let cell = r.cell();
    let size = (cell.width * u32::from(cols), cell.height * u32::from(rows));
    let rb = Readback::new(&gpu, size);
    let target = FrameTarget::offscreen(rb.view().clone(), size, OFFSCREEN_FORMAT);
    for (name, joined) in [("zalgo", false), ("zwj", true)] {
        let mut t = Terminal::new(cols, rows);
        for what in ["first", "new"] {
            t.feed(screen(joined).as_bytes(), &mut Vec::new());
            let g = t.snapshot();
            let (mut worst, mut frames, all) = (0f64, 0, std::time::Instant::now());
            loop {
                let at = std::time::Instant::now();
                gpu.queue.submit([r.render(&g, &target)]);
                worst = worst.max(at.elapsed().as_secs_f64() * 1e3);
                frames += 1;
                if !r.unfinished() || all.elapsed().as_secs() > 12 {
                    break;
                }
            }
            let total = all.elapsed().as_secs_f64();
            println!("{name} {what}: worst {worst:.0} ms, {frames} frames, {total:.1} s");
        }
    }
}
