//! 三平台渲染金样：用本平台的字体后端（14 pt、缩放 1）把一张固定网格画进离屏纹理，
//! 与 `tests/golden/<os>.png` 比较。
//!
//! - 金样不存在或设了 `BERTH_BLESS=1`：写入金样并通过。
//! - 在 CI 上（有 `CI` 环境变量）且金样不存在：把实际图写到 `target/golden/<os>-actual.png` 并失败，
//!   由 CI 上传为 artifact，下载后提交为金样。
//! - 比较：尺寸必须相同；各通道差 ≤ 8 视为相同；不同的像素不超过 0.5%。
//! - 金样由 CI 生成，CI 上的比较是权威的。本机（没有 `CI` 环境变量）尺寸或像素不一致时只警告并写出实际图：
//!   本机的系统版本可能与 runner 不同，CoreText 等的抗锯齿会有细微差别（macOS 上实测 0.51%）。

use std::path::{Path, PathBuf};
use std::rc::Rc;

use berth_app::fonts::platform_fonts;
use berth_render::gpu::{GpuContext, GpuOptions};
use berth_render::readback::{CpuFrame, OFFSCREEN_FORMAT, Readback};
use berth_render::renderer::{Renderer, RendererConfig};
use berth_render::sink::FrameTarget;
use term_core::{TermEngine, Terminal};

const COLS: u16 = 40;
const ROWS: u16 = 6;
const TOLERANCE: u8 = 8;
const MAX_DIFF_RATIO: f64 = 0.005;

const TEXT: &str = concat!(
    "Hello, Berth! 0123456789\r\n",
    "中文 宽字符\r\n",
    "┌──┬──┐\r\n",
    "│ab│cd│\r\n",
    "└──┴──┘\r\n",
    "\x1b[40m  \x1b[41m  \x1b[42m  \x1b[43m  \x1b[44m  \x1b[45m  \x1b[46m  \x1b[47m  \x1b[0m",
);

fn os() -> &'static str {
    std::env::consts::OS
}

fn golden_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/golden/{}.png", os()))
}

fn actual_path() -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    target.join(format!("golden/{}-actual.png", os()))
}

fn render() -> Option<(u32, u32, Vec<u8>)> {
    let gpu = match GpuContext::new(&GpuOptions::platform_default()) {
        Ok(g) => Rc::new(g),
        Err(e) if std::env::var_os("BERTH_ALLOW_NO_GPU").is_some() => {
            eprintln!("SKIP: {e}");
            return None;
        }
        Err(e) => panic!("{e}"),
    };
    let (fonts, families) = platform_fonts().expect("platform fonts");
    let mut renderer = Renderer::new(
        gpu.clone(),
        fonts,
        RendererConfig::with_families(families),
        1.0,
    )
    .expect("renderer");
    let cell = renderer.cell();
    let size = (cell.width * u32::from(COLS), cell.height * u32::from(ROWS));
    let mut term = Terminal::new(COLS, ROWS);
    let mut events = Vec::new();
    term.feed(TEXT.as_bytes(), &mut events);
    let mut grid = term.snapshot();
    grid.cursor = None;
    let mut rb = Readback::new(&gpu, size);
    let target = FrameTarget::offscreen(rb.view().clone(), size, OFFSCREEN_FORMAT);
    gpu.queue.submit([renderer.render(&grid, &target)]);
    let encoder = gpu.device.create_command_encoder(&Default::default());
    let frame = rb.read_blocking(&gpu, encoder);
    Some((size.0, size.1, tight(&frame)))
}

/// 去掉回读的行尾填充。
fn tight(f: &CpuFrame) -> Vec<u8> {
    let row = (f.width * 4) as usize;
    (0..f.height as usize)
        .flat_map(|y| f.pixels[y * f.stride as usize..][..row].iter().copied())
        .collect()
}

fn write_png(path: &Path, w: u32, h: u32, rgba: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let file = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(rgba).unwrap();
}

fn read_png(path: &Path) -> (u32, u32, Vec<u8>) {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    assert_eq!(
        info.color_type,
        png::ColorType::Rgba,
        "golden must be RGBA8"
    );
    buf.truncate(info.buffer_size());
    (info.width, info.height, buf)
}

#[test]
fn golden_matches_this_platform() {
    let Some((w, h, actual)) = render() else {
        return;
    };
    let golden = golden_path();
    let bless = std::env::var_os("BERTH_BLESS").is_some();
    if bless || !golden.exists() {
        if std::env::var_os("CI").is_some() && !bless {
            write_png(&actual_path(), w, h, &actual);
            panic!(
                "no golden for {}; actual image written to {}",
                os(),
                actual_path().display()
            );
        }
        write_png(&golden, w, h, &actual);
        eprintln!("blessed {}", golden.display());
        return;
    }
    let (gw, gh, expected) = read_png(&golden);
    if (gw, gh) != (w, h) {
        write_png(&actual_path(), w, h, &actual);
        // 本机的字体度量可能与 runner 不同（格子大小跟着变）：和像素不一致一样只警告。
        if std::env::var_os("CI").is_none() {
            eprintln!(
                "WARNING: size {w}x{h} differs from the CI golden {gw}x{gh}; local OS/fonts may differ. Actual at {}",
                actual_path().display()
            );
            return;
        }
        panic!(
            "size {w}x{h} differs from golden {gw}x{gh}; actual at {}",
            actual_path().display()
        );
    }
    let mut diff = 0usize;
    let mut first = None;
    for (i, (a, b)) in actual.chunks(4).zip(expected.chunks(4)).enumerate() {
        if a.iter().zip(b).any(|(x, y)| x.abs_diff(*y) > TOLERANCE) {
            diff += 1;
            first.get_or_insert((i as u32 % w, i as u32 / w));
        }
    }
    let ratio = diff as f64 / f64::from(w * h);
    if ratio > MAX_DIFF_RATIO && std::env::var_os("CI").is_none() {
        write_png(&actual_path(), w, h, &actual);
        eprintln!(
            "WARNING: {diff} pixels differ from the CI golden ({:.2}%); local OS/fonts may differ. Actual at {}",
            ratio * 100.0,
            actual_path().display()
        );
        return;
    }
    if ratio > MAX_DIFF_RATIO {
        write_png(&actual_path(), w, h, &actual);
        panic!(
            "{diff} pixels differ ({:.2}%), first at {:?}; actual at {}",
            ratio * 100.0,
            first.unwrap(),
            actual_path().display()
        );
    }
}
